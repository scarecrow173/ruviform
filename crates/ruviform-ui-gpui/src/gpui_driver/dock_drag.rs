//! In-process routing only. One captured source owns a gesture and uses
//! current painted leaves. Neither the model nor a new window is touched
//! by hover. The driver consumes the matching release on the next turn.
#[cfg(any(windows, test))]
mod display_layout;
mod geometry;
#[cfg(windows)]
mod native_display;

use super::{GpuiDriver, Inner, Op, cancelled};
use crate::OsWindowGeometry;
use geometry::Location;
use ruviform_ui::{
    DockDestination, DockDrop, DockExternalFailure, DockExternalMount, DockOperation,
    DockRelocationError, DockRelocator, DockView, LogicalPosition, LogicalRect, UiError,
    ViewInstanceId, WindowId, WindowSpec,
    dock::{PaintedDockLeaf, TabDrag},
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::{Rc, Weak},
    time::Duration,
};

/// One usable display region excluding taskbars etc. Obtain the logical
/// origin from the same coordinate system used for [`WindowSpec`] placement.
/// Dividing an absolute physical origin by scale is wrong on mixed DPI.
#[derive(Debug, Clone, PartialEq)]
pub struct DockWorkArea {
    /// Physical bounds and scale factor of the usable region.
    pub physical: OsWindowGeometry,
    /// Virtual desktop logical position of its upper-left corner.
    pub logical_origin: LogicalPosition,
}

/// One synchronous measurement of all windows returned by
/// [`WindowDriver::windows`](ruviform_ui::WindowDriver::windows). Host popups
/// are excluded. Do not use for occluded, minimized or unmeasurable clients.
/// Without reliable work area data leave `floating` unset. No OS-global
/// pointer hooks or automatic cross-process drop targets are installed.
#[derive(Debug, Clone, PartialEq)]
pub struct DockDesktop {
    /// Physical client rectangles keyed by the issuing driver.
    pub clients: BTreeMap<WindowId, OsWindowGeometry>,
    /// Work areas for floating releases; overlapping hits are refused.
    pub work_areas: Vec<DockWorkArea>,
    /// Optional template for a new window. Position is replaced; dimensions
    /// are constrained to the work area, in logical units.
    pub floating: Option<WindowSpec>,
}

struct Frame {
    leaves: Weak<RefCell<Vec<PaintedDockLeaf>>>,
    viewport: [f64; 2],
    native: bool,
}

#[derive(Default)]
pub(crate) struct Router {
    desktop: RefCell<Option<Rc<DockDesktop>>>,
    #[cfg(feature = "gpui-test")]
    simulated: RefCell<Option<DockDesktop>>,
    measured_x11: Cell<bool>,
    frames: RefCell<BTreeMap<WindowId, Frame>>,
    active: RefCell<Weak<Capture>>,
    released: RefCell<Option<(WindowId, Candidate)>>,
    dirty: RefCell<BTreeSet<WindowId>>,
    #[cfg(windows)]
    native: native_display::PlacementState,
}

pub(crate) struct Route {
    router: Rc<Router>,
    origin: WindowId,
}

// An index identifies a work area only for this capture's immutable desktop
// snapshot. Republishing the desktop invalidates the capture and any release.
// Logical placement alone can alias across distinct physical displays.
#[derive(PartialEq)]
struct Candidate {
    proposal: DockDrop,
    work_area: Option<usize>,
}

pub(crate) struct Capture {
    router: Rc<Router>,
    origin: WindowId,
    preview: RefCell<Option<Candidate>>,
}

impl Router {
    pub(super) fn reset(&self) {
        self.cancel();
        self.desktop.borrow_mut().take();
        self.measured_x11.set(false);
        #[cfg(windows)]
        self.native.reset_capture();
    }

    pub(super) fn remove(&self, id: WindowId) {
        self.reset();
        self.frames.borrow_mut().remove(&id);
        #[cfg(windows)]
        self.native.forget(id);
    }

    pub(super) fn cancel(&self) {
        self.released.borrow_mut().take();
        if let Some(active) = self.active.take().upgrade() {
            self.dirty.borrow_mut().insert(active.origin);
            active.show(None);
        }
    }

    pub(super) fn bind(self: &Rc<Self>, origin: WindowId) -> Route {
        Route {
            router: self.clone(),
            origin,
        }
    }

    fn frame(&self, window: WindowId) -> Option<Rc<RefCell<Vec<PaintedDockLeaf>>>> {
        let desktop = self.desktop.borrow();
        let g = desktop.as_ref()?.clients.get(&window)?;
        let frames = self.frames.borrow();
        let f = frames.get(&window)?;
        if f.native
            || f.viewport
                .iter()
                .zip([g.width, g.height])
                .any(|(&length, physical)| {
                    !length.is_finite()
                        || length <= 0.
                        || (length * g.scale_factor - f64::from(physical)).abs() > 1.
                })
        {
            return None;
        }
        f.leaves.upgrade()
    }

    fn valid(&self, origin: WindowId, candidate: &DockDrop) -> bool {
        let Some(source) = self.frame(origin) else {
            return false;
        };
        if let Some((window, _)) = candidate.highlight() {
            self.frame(window)
                .is_some_and(|other| candidate.current(&source.borrow(), &other.borrow()))
        } else {
            candidate.current(&source.borrow(), &[])
        }
    }

    pub(super) fn repaint(inner: &Rc<RefCell<Inner>>, cx: &mut gpui::App) {
        let dirty = inner.borrow().dock.dirty.take();
        for window in dirty {
            let view = inner
                .borrow()
                .windows
                .get(&window)
                .and_then(|s| s.view.clone());
            if let Some(view) = view {
                view.update(cx, |_, cx| cx.notify());
            }
        }
    }
}

impl Route {
    pub(crate) fn register(
        &self,
        leaves: &Rc<RefCell<Vec<PaintedDockLeaf>>>,
        viewport: [f64; 2],
        native: bool,
    ) {
        let previous = self.router.frames.borrow_mut().insert(
            self.origin,
            Frame {
                leaves: Rc::downgrade(leaves),
                viewport,
                native,
            },
        );
        if previous.is_some_and(|f| {
            !f.leaves.ptr_eq(&Rc::downgrade(leaves))
                || f.native != native
                || f.viewport.map(f64::to_bits) != viewport.map(f64::to_bits)
        }) {
            self.router.cancel();
        }
    }

    pub(crate) fn cancel(&self) {
        self.router.cancel();
    }

    pub(crate) fn start(&self) -> Option<Rc<Capture>> {
        self.router.frame(self.origin)?;
        self.router.cancel();
        let capture = Rc::new(Capture {
            origin: self.origin,
            router: self.router.clone(),
            preview: RefCell::default(),
        });
        *self.router.active.borrow_mut() = Rc::downgrade(&capture);
        Some(capture)
    }

    pub(crate) fn highlight(&self, frame: &[PaintedDockLeaf]) -> Option<LogicalRect> {
        let active = self.router.active.borrow().upgrade()?;
        let preview = active.preview.borrow();
        let candidate = preview.as_ref()?;
        if !candidate.proposal.highlights(self.origin, frame) {
            return None;
        }
        Some(candidate.proposal.highlight()?.1)
    }
}

impl Capture {
    pub(crate) fn current(&self) -> bool {
        self.router.active.borrow().as_ptr() == std::ptr::from_ref(self)
            && self.router.frame(self.origin).is_some()
            && self
                .preview
                .borrow()
                .as_ref()
                .is_none_or(|p| self.router.valid(self.origin, &p.proposal))
    }

    fn resolve(&self, gesture: &TabDrag, at: [f64; 2]) -> Option<Candidate> {
        let source = self.router.frame(self.origin)?;
        let location = self.router.desktop.borrow().as_ref()?.locate(
            self.origin,
            at,
            self.router.measured_x11.get(),
            #[cfg(windows)]
            &self.router.native.frames.borrow(),
            #[cfg(not(windows))]
            &geometry::WindowFrames::new(),
        )?;
        match location {
            Location::Outside { area, spec } => Some(Candidate {
                proposal: gesture.preview_detach(self.origin, &source.borrow(), spec)?,
                work_area: Some(area),
            }),
            Location::Client(window, local) => {
                let other = self.router.frame(window)?;
                let proposal = gesture.preview_redock(
                    self.origin,
                    &source.borrow(),
                    window,
                    &other.borrow(),
                    local,
                )?;
                Some(Candidate {
                    proposal,
                    work_area: None,
                })
            }
        }
    }

    fn show(&self, next: Option<Candidate>) {
        let mut preview = self.preview.borrow_mut();
        if *preview != next {
            for candidate in preview.iter().chain(next.iter()) {
                if let Some((window, _)) = candidate.proposal.highlight() {
                    self.router.dirty.borrow_mut().insert(window);
                }
            }
            *preview = next;
        }
    }

    pub(crate) fn advance(&self, gesture: &TabDrag, outside: bool, at: [f64; 2]) {
        self.show(if outside {
            self.resolve(gesture, at)
        } else {
            None
        });
    }

    pub(crate) fn release(&self, gesture: &TabDrag, at: [f64; 2]) {
        if self.current()
            && let Some(hit) = self.resolve(gesture, at)
            && Some(&hit) == self.preview.borrow().as_ref()
        {
            *self.router.released.borrow_mut() = Some((self.origin, hit));
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.show(None);
    }
}

fn matches(inner: &Inner, desktop: &DockDesktop) -> bool {
    desktop
        .clients
        .keys()
        .eq(inner.consumer_windows().map(|(id, _)| id))
        && inner.consumer_windows().all(|(&w, slot)| {
            slot.ready && !slot.close.pending && !slot.close.approved && !cancelled(inner, w)
        })
        && !inner.ops.iter().any(|op| {
            matches!(
                op,
                Op::Resize { .. }
                    | Op::UpdateView { .. }
                    | Op::RequestClose { .. }
                    | Op::CommitViews(_)
            )
        })
}

fn within_x11_root(rect: OsWindowGeometry, extent: [u32; 2]) -> bool {
    rect.usable()
        && rect.scale_factor.to_bits() == 1.0_f64.to_bits()
        && u32::try_from(rect.origin_x)
            .ok()
            .and_then(|x| x.checked_add(rect.width))
            .is_some_and(|right| right <= extent[0])
        && u32::try_from(rect.origin_y)
            .ok()
            .and_then(|y| y.checked_add(rect.height))
            .is_some_and(|bottom| bottom <= extent[1])
}

fn separate_clients(first: OsWindowGeometry, second: OsWindowGeometry) -> bool {
    let ends_before = |a: i32, len: u32, b: i32| i64::from(a) + i64::from(len) <= i64::from(b);
    ends_before(first.origin_x, first.width, second.origin_x)
        || ends_before(second.origin_x, second.width, first.origin_x)
        || ends_before(first.origin_y, first.height, second.origin_y)
        || ends_before(second.origin_y, second.height, first.origin_y)
}

#[cfg(feature = "gpui-test")]
impl super::observe::GpuiObserver {
    /// Supply physical measurements for the next and subsequent calls to
    /// [`GpuiDriver::refresh_dock_desktop`] on the simulated platform.
    /// Does not enable routing, supply a floating template or imply OS input.
    pub fn set_simulated_dock_geometry(
        &mut self,
        clients: BTreeMap<WindowId, OsWindowGeometry>,
        work_areas: Vec<DockWorkArea>,
    ) {
        *self.driver().inner.borrow().dock.simulated.borrow_mut() = Some(DockDesktop {
            clients,
            work_areas,
            floating: None,
        });
    }
}

impl GpuiDriver {
    /// Enable cross-window pointer routing for freshly measured client
    /// rectangles (see [`Self::window_geometry`]). Every call cancels in-flight
    /// and queued releases. Republish after window set, position, size or DPI
    /// changes; pass `None` whenever measurements cannot be trusted.
    ///
    /// # Errors
    /// Incomplete, invalid or unready snapshots disable routing.
    pub fn set_dock_desktop(&self, desktop: Option<DockDesktop>) -> Result<(), UiError> {
        let inner = self.inner.borrow();
        inner.dock.reset();
        if let Some(desktop) = desktop {
            if !matches(&inner, &desktop)
                || !desktop.clients.values().all(|c| c.usable())
                || !desktop.work_areas.iter().all(|a| a.physical.usable())
            {
                return Err(UiError::host(
                    "dock desktop requires fresh ready client and work area geometry",
                ));
            }
            *inner.dock.desktop.borrow_mut() = Some(Rc::new(desktop));
        }
        Ok(())
    }

    /// Measure exposed Dock clients before consuming a release with
    /// [`Self::begin_dock_drop`] or [`Self::begin_external_dock_drop`].
    /// Call each tick, including while there is only one window. Unchanged
    /// measurements preserve capture. A floating release uses the template's
    /// size and the measured work area, never a fallback screen position.
    ///
    /// Windows rechecks the display and provisional placement at publication.
    /// On Linux this uses the single-monitor EWMH X11 route. Neither detects
    /// occlusion by other applications.
    ///
    /// # Errors
    /// Missing, overlapping or unready clients disable the snapshot. An
    /// unsupported backend cannot route desktop drops.
    pub fn refresh_dock_desktop(&self, floating: &WindowSpec) -> Result<(), UiError> {
        #[cfg(feature = "gpui-test")]
        if let Some(mut next) = self.inner.borrow().dock.simulated.borrow().clone() {
            next.floating = Some(floating.clone());
            return self.refresh_measured_desktop(next, false);
        }
        #[cfg(windows)]
        {
            self.refresh_windows_dock_desktop(floating)
        }
        #[cfg(target_os = "linux")]
        {
            self.refresh_x11_dock_desktop(Some(floating.clone()))
                .map(|_| ())
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = floating;
            self.set_dock_desktop(None)?;
            Err(UiError::unsupported("dock_desktop", "no measured desktop"))
        }
    }

    #[cfg(any(windows, target_os = "linux", feature = "gpui-test"))]
    fn refresh_measured_desktop(&self, next: DockDesktop, x11: bool) -> Result<(), UiError> {
        if next.clients.is_empty()
            || next.clients.values().enumerate().any(|(index, &client)| {
                next.clients
                    .values()
                    .take(index)
                    .any(|&other| !separate_clients(client, other))
            })
        {
            self.set_dock_desktop(None)?;
            return Err(UiError::host(
                "Dock requires non-overlapping exposed clients",
            ));
        }
        let unchanged = {
            let inner = self.inner.borrow();
            inner.dock.measured_x11.get() == x11
                && matches(&inner, &next)
                && inner.dock.desktop.borrow().as_deref() == Some(&next)
        };
        if unchanged {
            return Ok(());
        }
        self.set_dock_desktop(Some(next))?;
        self.inner.borrow().dock.measured_x11.set(x11);
        Ok(())
    }

    /// Refresh the opt-in X11 desktop from the actual per-window
    /// client rectangles and the current EWMH work area. This finite
    /// measured path supports one root and one scale-1 monitor.
    /// Call on geometry/Ready changes. Consumption remeasures a pending
    /// release; unchanged measurements do not cancel the capture.
    /// Floating previews require the entire clamped client to be clear.
    /// Refresh again after Ready to check the actual WM placement.
    ///
    /// This is still an in-application routing snapshot. It does not
    /// discover third-party occlusion; use it only for exposed clients,
    /// as required by [`DockDesktop`]. The caller retains the floating
    /// window template and close policy.
    ///
    /// # Errors
    /// Missing/malformed EWMH state, unsupported displays, hidden or
    /// unready clients, overlaps, or failed geometry query disable
    /// routing rather than substituting guessed geometry.
    #[cfg(target_os = "linux")]
    pub fn refresh_x11_dock_desktop(
        &self,
        floating: Option<WindowSpec>,
    ) -> Result<DockDesktop, UiError> {
        let next = match self.measure_x11_desktop(floating) {
            Ok(next) => next,
            Err(error) => {
                self.set_dock_desktop(None)?;
                return Err(error);
            }
        };
        self.refresh_measured_desktop(next.clone(), true)?;
        Ok(next)
    }

    #[cfg(target_os = "linux")]
    fn measure_x11_desktop(&self, floating: Option<WindowSpec>) -> Result<DockDesktop, UiError> {
        let (work, extent) = super::capture::x11_work_area()?;
        let monitors = ruviform_ui::WindowDriver::monitors(self);
        let [monitor] = monitors.as_slice() else {
            return Err(UiError::unsupported(
                "x11_dock_desktop",
                "requires one monitor",
            ));
        };
        if monitor.x != 0
            || monitor.y != 0
            || [monitor.width, monitor.height] != extent
            || monitor.scale_factor.to_bits() != 1.0_f64.to_bits()
        {
            return Err(UiError::unsupported(
                "x11_dock_desktop",
                "unsupported monitor origin, extent or scale",
            ));
        }
        let mut clients = BTreeMap::new();
        for window in ruviform_ui::WindowDriver::windows(self) {
            let geometry = self.window_geometry(window)?;
            if !within_x11_root(geometry, extent) {
                return Err(UiError::host("X11 client outside the measured root"));
            }
            clients.insert(window, geometry);
        }
        Ok(DockDesktop {
            clients,
            work_areas: vec![DockWorkArea {
                physical: work,
                logical_origin: LogicalPosition::new(work.origin_x, work.origin_y),
            }],
            floating,
        })
    }

    /// Current candidate, not evidence of commitment. The pane highlight
    /// is drawn inside the target window. Desktop placement creates nothing
    /// until [`Self::begin_dock_drop`].
    #[must_use]
    pub fn dock_preview(&self) -> Option<DockDestination> {
        let active = self.inner.borrow().dock.active.borrow().upgrade()?;
        if !active.current() {
            return None;
        }
        active
            .preview
            .borrow()
            .as_ref()
            .map(|p| p.proposal.destination().clone())
    }

    /// Consume one validated release in the app's next turn. The same
    /// coordinator must own the mounted interactive projections. Follow a
    /// returned operation with [`DockRelocator::mount`], Ready observation and
    /// [`Self::queue_dock_commit`], or cancel/expire normally.
    ///
    /// # Errors
    /// A changed destination or projection fails closed. Errors consume the
    /// release, never the source. No release is `Ok(None)`.
    pub fn begin_dock_drop(
        &mut self,
        dock: &mut DockRelocator,
        deadline: Duration,
        lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<DockOperation>, DockRelocationError> {
        self.consume_dock_drop(|driver, proposal| {
            let op = dock.begin_drop(driver, proposal, deadline, lookup)?;
            Ok((op.target(), op))
        })
    }

    /// Consume the same validated live painted release using an external
    /// model authority. The callback must validate the opaque proposal
    /// via the corresponding external relocator and call
    /// its `prepare_drop` for that exact model token. The adapter retains Windows display placement for
    /// the prepared target just as on the owned route.
    ///
    /// # Errors
    /// Stale frame/desktop, or an authority/prepare rejection. An error
    /// consumes the release, not the published source.
    pub fn begin_external_dock_drop(
        &mut self,
        prepare: impl FnOnce(&mut Self, DockDrop) -> Result<DockExternalMount, DockExternalFailure>,
    ) -> Result<Option<DockExternalMount>, DockExternalFailure> {
        self.consume_dock_drop(|driver, proposal| {
            let mount = prepare(driver, proposal)?;
            Ok((mount.receipt().operation().target(), mount))
        })
    }

    fn consume_dock_drop<T, E: From<DockRelocationError>>(
        &mut self,
        begin: impl FnOnce(&mut Self, DockDrop) -> Result<(WindowId, T), E>,
    ) -> Result<Option<T>, E> {
        #[cfg(target_os = "linux")]
        {
            let router = self.inner.borrow().dock.clone();
            if router.measured_x11.get() && router.released.borrow().is_some() {
                let snapshot = router
                    .desktop
                    .borrow()
                    .clone()
                    .ok_or(DockRelocationError::LayoutChanged)?;
                let current = self
                    .refresh_x11_dock_desktop(snapshot.floating.clone())
                    .map_err(DockRelocationError::Driver)?;
                if current != *snapshot {
                    return Err(DockRelocationError::LayoutChanged.into());
                }
            }
        }
        let candidate = {
            let inner = self.inner.borrow();
            let Some((origin, candidate)) = inner.dock.released.take() else {
                return Ok(None);
            };
            if !inner
                .dock
                .desktop
                .borrow()
                .as_ref()
                .is_some_and(|d| matches(&inner, d))
                || !inner.dock.valid(origin, &candidate.proposal)
            {
                return Err(DockRelocationError::LayoutChanged.into());
            }
            candidate
        };
        // Reserving the new window deliberately resets capture geometry. Keep
        // the native pin independent of that reset, only for this operation.
        #[cfg(windows)]
        let placement = self.inner.borrow().dock.native.for_drop(&candidate)?;
        let (target, result) = begin(self, candidate.proposal)?;
        #[cfg(windows)]
        if let Some(placement) = placement {
            self.inner.borrow().dock.native.pin(target, placement);
        }
        #[cfg(not(windows))]
        let _ = target;
        Ok(Some(result))
    }
}
