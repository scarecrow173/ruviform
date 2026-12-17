//! The pinned Windows GPUI platform keys displays by HMONITOR. Match a
//! fresh primary-display identity and its Win32 work rectangle; never infer
//! a target from a client's coordinates or use primary as a fallback.
use super::geometry::measured_axis;
use super::{DockWorkArea, GpuiDriver, Router};
use gpui::{App, DisplayId};
use ruviform_ui::{DockDestination, DockDrop, LogicalPosition, WindowId, WindowSpec};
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

#[derive(Clone, PartialEq)]
struct Primary {
    id: DisplayId,
    uuid: u128,
    monitor: [i32; 4],
    work: [i32; 4],
    dpi: u32,
}

fn edges(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

impl Primary {
    #[expect(
        unsafe_code,
        reason = "inspect the pinned GPUI Windows display's HMONITOR"
    )]
    fn read(cx: &App) -> Option<Self> {
        let display = cx.primary_display()?;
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
        // Windows' rcNormalPosition is workspace-relative. Top/left taskbars
        // need an explicit conversion that this primary-only lane does not claim.
        if info.dwFlags & 1 == 0
            || full[0..2] != [0, 0]
            || work[0..2] != [0, 0]
            || work[2] <= 0
            || work[3] <= 0
            || work[2] > full[2]
            || work[3] > full[3]
        {
            return None;
        }
        // GPUI computes logical extent from this monitor's effective DPI,
        // not another window's scale. Recover integer DPI, then check both
        // axes and both work extents against independent Win32 measurements.
        let b = display.bounds();
        let v = display.visible_bounds();
        let logical = |v: gpui::Pixels| f64::from(f32::from(v));
        if [b.origin.x, b.origin.y, v.origin.x, v.origin.y]
            .into_iter()
            .any(|p| logical(p) != 0.)
        {
            return None;
        }
        let dpi = (96. * f64::from(full[2]) / logical(b.size.width)).round();
        if !(1.0..=f64::from(u32::MAX)).contains(&dpi) {
            return None;
        }
        for (extent, physical) in [
            (b.size.width, full[2]),
            (b.size.height, full[3]),
            (v.size.width, work[2]),
            (v.size.height, work[3]),
        ] {
            let measured = logical(extent) * (dpi / 96.);
            if !measured.is_finite() || (measured - f64::from(physical)).abs() > 0.25 {
                return None;
            }
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let dpi = dpi as u32;
        Some(Self {
            id,
            uuid: display.uuid().ok()?.as_u128(),
            monitor: full,
            work,
            dpi,
        })
    }

    fn area(&self) -> Option<DockWorkArea> {
        Some(DockWorkArea {
            physical: OsWindowGeometry {
                origin_x: 0,
                origin_y: 0,
                width: u32::try_from(self.work[2]).ok()?,
                height: u32::try_from(self.work[3]).ok()?,
                scale_factor: f64::from(self.dpi) / 96.,
            },
            logical_origin: LogicalPosition::new(0, 0),
        })
    }
}

#[derive(Clone)]
pub(in crate::gpui_driver) struct Pin {
    primary: Primary,
    spec: WindowSpec,
}

impl Pin {
    pub(in crate::gpui_driver) fn current_display(&self, cx: &App) -> Option<DisplayId> {
        (Primary::read(cx).as_ref() == Some(&self.primary)).then_some(self.primary.id)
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
        measured_axis(
            [outer.left, outer.right],
            [client.left, client.right],
            (at.x, self.spec.logical_size.width),
            self.primary.work[2],
            self.primary.dpi,
        ) && measured_axis(
            [outer.top, outer.bottom],
            [client.top, client.bottom],
            (at.y, self.spec.logical_size.height),
            self.primary.work[3],
            self.primary.dpi,
        )
    }
}

#[derive(Default)]
pub(super) struct PlacementState {
    template: RefCell<Option<WindowSpec>>,
    current: RefCell<Option<Primary>>,
    pending: RefCell<BTreeMap<WindowId, Pin>>,
}

impl PlacementState {
    pub(super) fn reset_capture(&self) {
        self.template.borrow_mut().take();
        self.current.borrow_mut().take();
    }

    pub(super) fn forget(&self, window: WindowId) {
        self.pending.borrow_mut().remove(&window);
    }

    pub(super) fn for_drop(&self, proposal: &DockDrop) -> Option<Pin> {
        let DockDestination::Detach(spec) = proposal.destination() else {
            return None;
        };
        Some(Pin {
            primary: self.current.borrow().clone()?,
            spec: spec.clone(),
        })
    }

    pub(super) fn pin(&self, window: WindowId, pin: Pin) {
        self.pending.borrow_mut().insert(window, pin);
    }
}

impl Router {
    pub(in crate::gpui_driver) fn refresh_primary_work_area(&self, cx: &App) {
        let Some(template) = self.native.template.borrow().clone() else {
            return;
        };
        let current = Primary::read(cx);
        if *self.native.current.borrow() == current {
            return;
        }
        self.cancel();
        let mut desktop = self.desktop.borrow_mut();
        if let Some(desktop) = desktop.as_mut() {
            let next = Rc::make_mut(desktop);
            next.work_areas = current
                .as_ref()
                .and_then(Primary::area)
                .into_iter()
                .collect();
            next.floating = (!next.work_areas.is_empty()).then_some(template);
        }
        *self.native.current.borrow_mut() = current;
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
            *router.native.template.borrow_mut() = Some(template);
        }
    }
}
