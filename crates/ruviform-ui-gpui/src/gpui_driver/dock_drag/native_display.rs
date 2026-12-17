//! The pinned Windows GPUI platform keys displays by HMONITOR. Match a
//! fresh display identity and its Win32 work rectangle; never infer
//! a target from a client's coordinates or use primary as a fallback.
use super::display_layout::{Layout, Screen, measured_axis, selected, supported};
use super::{Candidate, DockWorkArea, GpuiDriver, Router};
use gpui::{App, DisplayId, PlatformDisplay};
use ruviform_ui::{DockDestination, DockRelocationError, LogicalPosition, WindowId, WindowSpec};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem::size_of;
use std::rc::Rc;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};

use crate::OsWindowGeometry;

#[derive(Clone, Copy)]
enum Scope {
    Primary,
    All,
}

impl Scope {
    fn snapshot(self, cx: &App) -> Vec<Screen> {
        let displays = match self {
            Self::Primary => cx.primary_display().into_iter().collect(),
            Self::All => cx.displays(),
        };
        let screens: Option<Vec<_>> = displays
            .iter()
            .map(|display| Screen::read(display.as_ref(), self))
            .collect();
        supported(screens.unwrap_or_default())
    }
}

fn edges(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

impl Screen {
    #[expect(
        unsafe_code,
        reason = "inspect the pinned GPUI Windows display's HMONITOR"
    )]
    fn read(display: &dyn PlatformDisplay, scope: Scope) -> Option<Self> {
        let id = display.id();
        let monitor = usize::try_from(u64::from(id)).ok()? as HMONITOR;
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        // SAFETY: GetMonitorInfoW validates the opaque monitor handle. The
        // output is writable, correctly sized, and does not outlive the call.
        if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
            return None;
        }
        let full = edges(info.rcMonitor);
        let work = edges(info.rcWork);
        if matches!(scope, Scope::Primary) && (info.dwFlags & 1 == 0 || full[..2] != [0, 0]) {
            return None;
        }
        let dims = |r: gpui::Bounds<gpui::Pixels>| {
            [r.origin.x, r.origin.y, r.size.width, r.size.height]
                .map(|value| f64::from(f32::from(value)))
        };
        Some(Self {
            id: u64::from(id),
            uuid: display.uuid().ok()?.as_u128(),
            full,
            work,
            layout: Layout::checked(
                full,
                work,
                dims(display.bounds()),
                dims(display.visible_bounds()),
            ),
        })
    }

    fn area(&self) -> Option<DockWorkArea> {
        let layout = self.layout.as_ref()?;
        Some(DockWorkArea {
            physical: OsWindowGeometry {
                origin_x: self.work[0],
                origin_y: self.work[1],
                width: layout.size[0],
                height: layout.size[1],
                scale_factor: f64::from(layout.dpi) / 96.,
            },
            logical_origin: LogicalPosition::new(layout.origin[0], layout.origin[1]),
        })
    }
}

#[derive(Clone)]
pub(in crate::gpui_driver) struct Pin {
    scope: Scope,
    screens: Rc<[Screen]>,
    index: usize,
    spec: WindowSpec,
}

impl Pin {
    pub(in crate::gpui_driver) fn current_display(&self, cx: &App) -> Option<DisplayId> {
        selected(&self.screens, self.index, &self.scope.snapshot(cx)).map(DisplayId::new)
    }

    #[expect(
        unsafe_code,
        reason = "verify the provisional window before publishing the Dock move"
    )]
    pub(in crate::gpui_driver) fn matches_window(&self, cx: &App, raw: Option<usize>) -> bool {
        let (Some(id), Some(raw), Some(at)) = (self.current_display(cx), raw, self.spec.position)
        else {
            return false;
        };
        let hwnd = raw as HWND;
        let mut outer = RECT::default();
        let mut client = RECT::default();
        // SAFETY: HWND comes from this driver's live provisional GPUI slot.
        // The APIs check it; only caller-owned RECT buffers are written.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
        if monitor.is_null()
            || u64::try_from(monitor as usize).ok() != Some(u64::from(id))
            || unsafe { GetWindowRect(hwnd, &raw mut outer) } == 0
            || unsafe { GetClientRect(hwnd, &raw mut client) } == 0
        {
            return false;
        }
        // The pinned backend's calculate_window_rect expands the requested
        // bounds by half of the measured non-client decoration on each side
        // (odd extra pixel on right/bottom). Invert that mapping; don't use a
        // guessed titlebar size or mistake client origin for outer origin.
        let screen = &self.screens[self.index];
        let Some(layout) = &screen.layout else {
            return false;
        };
        measured_axis(
            [outer.left, outer.right],
            [client.left, client.right],
            (at.x, self.spec.logical_size.width),
            [screen.work[0], screen.work[2]],
            layout.dpi,
        ) && measured_axis(
            [outer.top, outer.bottom],
            [client.top, client.bottom],
            (at.y, self.spec.logical_size.height),
            [screen.work[1], screen.work[3]],
            layout.dpi,
        )
    }
}

#[derive(Default)]
pub(super) struct PlacementState {
    template: RefCell<Option<(Scope, WindowSpec)>>,
    current: RefCell<Rc<[Screen]>>,
    pending: RefCell<BTreeMap<WindowId, Pin>>,
}

impl PlacementState {
    pub(super) fn reset_capture(&self) {
        self.template.borrow_mut().take();
        *self.current.borrow_mut() = Rc::default();
    }

    pub(super) fn forget(&self, window: WindowId) {
        self.pending.borrow_mut().remove(&window);
    }

    pub(super) fn for_drop(
        &self,
        candidate: &Candidate,
    ) -> Result<Option<Pin>, DockRelocationError> {
        let template = self.template.borrow();
        let (Some((scope, _)), DockDestination::Detach(spec)) =
            (template.as_ref(), candidate.proposal.destination())
        else {
            return Ok(None); // manual or client-to-client, no native pin
        };
        let screens = self.current.borrow().clone();
        let index = candidate
            .work_area
            .filter(|i| *i < screens.len())
            .ok_or(DockRelocationError::LayoutChanged)?;
        Ok(Some(Pin {
            scope: *scope,
            screens,
            index,
            spec: spec.clone(),
        }))
    }

    pub(super) fn pin(&self, window: WindowId, pin: Pin) {
        self.pending.borrow_mut().insert(window, pin);
    }
}

impl Router {
    pub(in crate::gpui_driver) fn refresh_dock_work_areas(&self, cx: &App) {
        let Some((scope, template)) = self.native.template.borrow().clone() else {
            return;
        };
        let current = scope.snapshot(cx);
        if self.native.current.borrow().as_ref() == current.as_slice() {
            return;
        }
        self.cancel();
        let mut desktop = self.desktop.borrow_mut();
        if let Some(desktop) = desktop.as_mut() {
            let next = Rc::make_mut(desktop);
            next.work_areas = current.iter().filter_map(Screen::area).collect();
            next.floating = (!next.work_areas.is_empty()).then_some(template);
        }
        *self.native.current.borrow_mut() = current.into();
    }

    pub(in crate::gpui_driver) fn pinned_display(&self, window: WindowId) -> Option<Pin> {
        self.native.pending.borrow().get(&window).cloned()
    }

    pub(in crate::gpui_driver) fn clear_pinned_display(&self, window: WindowId) {
        self.native.forget(window);
    }
}

impl GpuiDriver {
    /// Opt the current client-only dock snapshot into floating drops on the
    /// Windows primary display. Requires a live OS display and exact work-area
    /// correspondence. No simulated desktop, secondary monitor or native
    /// window parenting is inferred. Publishing a new snapshot disables it.
    pub fn enable_primary_dock_floating(&self, template: WindowSpec) {
        self.enable_dock_floating(Scope::Primary, template);
    }

    /// Like [`Self::enable_primary_dock_floating`], but consider all measured
    /// Windows displays. Only integral logical work-area origins without a
    /// top/left taskbar offset are representable. Ambiguous screens disable
    /// floating; the chosen screen is rechecked before creation and commit.
    pub fn enable_measured_dock_floating(&self, template: WindowSpec) {
        self.enable_dock_floating(Scope::All, template);
    }

    fn enable_dock_floating(&self, scope: Scope, template: WindowSpec) {
        let inner = self.inner.borrow();
        let router = &inner.dock;
        // Real geometry only; enabling this path on a manually constructed
        // desktop must not turn a synthetic client origin into OS evidence.
        let matches_clients = router.desktop.borrow().as_ref().is_some_and(|desktop| {
            desktop.clients.iter().all(|(&window, &measured)| {
                self.window_geometry(window)
                    .is_ok_and(|actual| actual == measured)
            })
        });
        if matches_clients
            && !inner.windows.is_empty()
            && inner
                .windows
                .values()
                .all(|slot| slot.ready && slot.raw_parent.is_some())
            && router
                .desktop
                .borrow()
                .as_ref()
                .is_some_and(|d| d.work_areas.is_empty() && d.floating.is_none())
        {
            *router.native.template.borrow_mut() = Some((scope, template));
        }
    }
}
