//! `ruviform-ui-gpui` — GPUI adapter implementing the
//! `ruviform-ui` driver-neutral window/host contract (Issue #386).
//!
//! This crate is the **standard Driver backend** for the neutral
//! contract in [`ruviform_ui::driver`]. All `gpui` types
//! (`Application`, `App`, `Window`, `Entity`, `Context`,
//! `WindowHandle`) stay inside this crate — nothing in the public
//! surface leaks them, so consumer code binds only
//! [`ruviform_ui::WindowDriver`]/[`ruviform_ui::DriverEvent`].
//!
//! The `gpui` dependency is behind the non-default `gpui` feature so
//! `cargo check --workspace` stays a headless verification path.
//! With the feature off, this crate compiles to nothing but
//! [`version`].
//!
//! **Capability honesty:** the minimal fixture wires window
//! lifecycle (create/resize/focus/close-flow/multi-window/monitors)
//! but declares `ime` and `native_surface_slot`
//! [`ruviform_ui::Capability::Unsupported`] — real IME routing and
//! the `NativeSurfaceSlot` embedding contract belong to Issues
//! #388/#389 and must not be faked here.
//!
//! **RT contract:** non-RT only — all entry points run on the UI
//! thread.

#![warn(missing_docs)]

/// Returns the crate version string.
///
/// **RT contract:** non-RT only.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(all(test, feature = "gpui-test"))]
mod lab_binding;
#[cfg(all(test, feature = "gpui-test"))]
mod lifecycle_fixture;

#[cfg(feature = "gpui")]
mod gpui_driver {
    /// OS-level window pixel capture (Issue #314 slice 3) and
    /// client-area screen geometry for real-OS input targeting
    /// (Issue #313).
    pub mod capture;
    mod dock_commit;
    mod fixed_theme;
    pub use fixed_theme::FixedThemeTarget;
    mod local_dialog;
    mod view_update;
    pub use view_update::{ViewMountPin, ViewUpdateError};
    pub(crate) mod dock_drag;
    /// Consumer observation seam (Issue #429) — `gpui-test` only.
    #[cfg(feature = "gpui-test")]
    pub mod observe;
    /// True GPU-backed framebuffer readback while using the in-memory platform.
    #[cfg(feature = "gpui-offscreen-test")]
    pub mod offscreen;
    /// OS-level IME composition drive + delivered `WM_IME_*` message
    /// observation for real-window verification (Issue #389 —
    /// IMM32 on Windows, `Unsupported` elsewhere).
    pub mod os_ime;
    /// OS-level keyboard/pointer injection for real-OS smoke
    /// verification (Issue #313 — `SendInput` on Windows,
    /// `Unsupported` elsewhere).
    pub mod os_input;
    /// Real-window [`ruviform_ui_test::scenario::SemanticGuiTest`] +
    /// [`ruviform_ui_test::scenario::visual::VisualGuiTest`] adapter
    /// (Issue #314 slice 4) — `real-scenario` feature. Real OS windows
    /// with OS pixel capture via [`GpuiDriver::capture_window`];
    /// OS-level input stays Issue #313 scope.
    #[cfg(feature = "real-scenario")]
    pub mod real_window;
    /// Consumer-neutral scenario adapter (Issue #464) — `gpui-test` only.
    #[cfg(feature = "gpui-test")]
    pub mod scenario;
    /// The `NativeSurfaceSlot` port implementation for this backend
    /// (Issue #388) — slot ledger plus real OS surface containers.
    pub(super) mod surface;
    /// Windowed [`ruviform_ui_test::TestIo`] adapter (Issue #313
    /// slice S2) — the control-thread side of `rvf.uitest.v1` over
    /// real GPUI windows via the [`UiJob`] seam.
    #[cfg(feature = "uitest")]
    pub mod windowed_io;

    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet, VecDeque};
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{
        AnyWindowHandle, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement,
        Render, Styled, Subscription, TitlebarOptions, Window, WindowBackgroundAppearance,
        WindowBounds, WindowKind, WindowOptions, div, point, px, size,
    };
    use ruviform_ui::dialog::LocalDialogError;
    use ruviform_ui::view::{ComponentKey, ViewSpec};
    use ruviform_ui::{
        Capability, CloseDecision, DriverEvent, Event, Intent, LogicalRect, LogicalSize,
        MonitorInfo, SlotState, SurfaceSlotId, UiError, WindowCapabilities, WindowDriver, WindowId,
        WindowLifecycle, WindowSpec,
    };

    /// Default periodic tick (`DriverEvent::Tick` cadence) when the
    /// consumer does not override it.
    const DEFAULT_TICK: Duration = Duration::from_millis(16);

    /// Bounded `post_event` backlog per not-yet-`Ready` window —
    /// same bound as `ruviform-ui-test`'s `MAX_EVENT_BACKLOG`.
    const MAX_INBOX: usize = 16;

    /// Consumer event handler stored in [`Inner`].
    type Handler = Box<dyn FnMut(DriverEvent, &mut dyn WindowDriver)>;

    /// `Send` job executed inside [`drain`]'s `App` context — the
    /// real-window scenario adapter's command payload (Issue #314
    /// slice 4) and the windowed `TestIo` control channel (Issue
    /// #313 slice S2). The closure receives the driver's shared
    /// state, the driver handle, and `App`, so GPUI `Entity`/`Window`
    /// handles never cross the thread boundary: only this boxed
    /// closure's *arguments* stay on the UI thread. Wired by
    /// [`GpuiDriver::set_ui_jobs`].
    #[cfg(any(feature = "real-scenario", feature = "uitest"))]
    type UiJob = Box<dyn FnOnce(&Rc<RefCell<Inner>>, &GpuiDriver, &mut App) + Send>;

    /// `u32` logical pixel → gpui `f32` pixel — exact at all
    /// realistic window coordinates (far below 2^24).
    #[expect(
        clippy::cast_precision_loss,
        reason = "window coordinates stay far below the f32 exact-integer range"
    )]
    fn f32_u(v: u32) -> f32 {
        v as f32
    }

    /// `i32` logical pixel → gpui `f32` pixel — same bound.
    #[expect(
        clippy::cast_precision_loss,
        reason = "window coordinates stay far below the f32 exact-integer range"
    )]
    fn f32_i(v: i32) -> f32 {
        v as f32
    }

    /// gpui `f32` pixel → `u32` physical pixel — the intended
    /// round-down of OS-reported bounds.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "OS-reported pixel bounds are positive and fit u32; truncation is the intended round-down"
    )]
    fn u32_of(v: f32) -> u32 {
        v as u32
    }

    /// gpui `f32` pixel → `i32` physical position — same
    /// round-down; virtual-desktop coordinates fit `i32`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "virtual-desktop coordinates fit i32; truncation is the intended round-down"
    )]
    fn i32_of(v: f32) -> i32 {
        v as i32
    }

    type ViewCommit = Box<dyn FnOnce(&GpuiDriver, &mut App)>;

    /// Operations queued by [`WindowDriver`] calls, applied inside
    /// `App` context by [`drain`].
    enum Op {
        CommitViews(ViewCommit),
        Create {
            id: WindowId,
            spec: WindowSpec,
            mount: Option<Box<ViewContent>>,
        },
        Resize {
            id: WindowId,
            size: LogicalSize,
        },
        UpdateView {
            id: WindowId,
            spec: Box<ViewSpec>,
        },
        Focus {
            id: WindowId,
            focused: bool,
        },
        RequestClose {
            id: WindowId,
        },
        Destroy {
            id: WindowId,
        },
        PostEvent {
            id: WindowId,
            event: Box<Event>,
        },
        Exit,
    }

    /// Per-window close bookkeeping — mirrors the contract in
    /// `FakeHost`/`FakeDriver`.
    #[derive(Default)]
    struct CloseState {
        pending: bool,
        awaiting_response: bool,
        approved: bool,
    }

    /// Consumer content mounted as a window's root view — the Issue
    /// #387 seam. Backend-free: the struct carries only
    /// `ruviform-ui`/`ruviform-ui-theme` types; the driver projects
    /// it onto its internal GPUI entity at window open.
    ///
    /// Intents minted by the view land on the window's `Action`
    /// driver-event channel through [`IntentSink`]; `post_event`
    /// `Result`/`Notify` payloads are projected back into `host`
    /// (receipts route by `command_id`, projections by
    /// `control_id`).
    pub struct ViewMount {
        /// Authoritative projection host for the view — spec tree,
        /// interaction dispatchers, and command bindings. The host's
        /// [`AttachEpoch`](ruviform_ui::view::AttachEpoch) must be
        /// minted by the consumer's session-owned
        /// [`AttachEpochAllocator`](ruviform_ui::view::AttachEpochAllocator)
        /// — one allocator per session, shared across every host it
        /// creates — so a recreated host (layout restore, move) can
        /// never reuse a dead host's command-id namespace.
        pub host: ruviform_ui::view::ViewHost,
        /// One-way [`ResolvedTheme`] consumption for the palette;
        /// `None` yields the literal fallback palette.
        pub theme: Option<ruviform_ui_theme::ResolvedTheme>,
    }

    /// Resolved alternatives for a window that follows GPUI-reported
    /// appearance. The backend may report a default, not an OS preference.
    pub struct AppearanceThemes {
        /// Light and vibrant light.
        pub light: ruviform_ui_theme::ResolvedTheme,
        /// Dark and vibrant dark.
        pub dark: ruviform_ui_theme::ResolvedTheme,
    }

    enum ViewContent {
        Fixed(ViewMount),
        Follow {
            host: ruviform_ui::view::ViewHost,
            themes: AppearanceThemes,
        },
    }

    /// Live window slot. `handle` is `None` between `create_window`
    /// and the deferred `open_window` application.
    struct Slot {
        handle: Option<AnyWindowHandle>,
        /// Raw OS window identifier captured at open — the surface
        /// adapter's parent of record for surface-slot containers.
        /// `usize` keeps it pointer-width without naming OS types.
        raw_parent: Option<usize>,
        root: Option<Entity<AppRoot>>,
        /// The mounted [`ViewSpec`] renderer — set on view creation
        /// or a coordinated dock handoff; target of
        /// [`GpuiDriver::update_view`].
        view: Option<Entity<crate::render::RvfView>>,
        inbox: Rc<RefCell<Vec<Event>>>,
        /// `ComponentKey → SurfaceSlotId` associations installed by
        /// [`GpuiDriver::bind_native_slot`] — the mounted view reads
        /// the shared map each frame to project laid-out bounds onto
        /// bound slots (Issue #387 × #388 glue).
        surface_bindings: Rc<RefCell<BTreeMap<ComponentKey, SurfaceSlotId>>>,
        /// `ComponentKey → last-painted bounds` store shared with the
        /// mounted [`crate::render::RvfView`] — the paint pass records
        /// into it and [`GpuiDriver::component_bounds`] reads it for
        /// real-OS input targeting (Issue #313). `None` for windows
        /// opened without a mounted view.
        component_bounds: Option<crate::painted::ComponentBounds>,
        ready: bool,
        pending_focus: Option<bool>,
        scale_factor: f32,
        /// Last physical size reported via `Resized` — events fire
        /// on actual transitions only.
        last_size: Option<(u32, u32)>,
        /// Last physical position reported via `Moved`.
        last_pos: Option<(i32, i32)>,
        close: CloseState,
    }

    struct Inner {
        dock: Rc<dock_drag::Router>,
        ops: VecDeque<Op>,
        events: VecDeque<DriverEvent>,
        windows: BTreeMap<WindowId, Slot>,
        active_local_dialog: Option<local_dialog::ActiveLocalDialog>,
        /// Retired window ids — append-only for the driver's
        /// lifetime: the surface adapter's owner-death detection
        /// relies on entries never being dropped (`IsWindow` on the
        /// captured raw parent is the fallback for unrecorded
        /// teardown routes). `WindowId`s are never reused, so growth
        /// is bounded by total window creations.
        destroyed: BTreeSet<WindowId>,
        monitors: Vec<MonitorInfo>,
        capabilities: WindowCapabilities,
        handler: Option<Handler>,
        app_subs: Vec<Subscription>,
        /// Whether the app-level Tab/Shift-Tab keystroke observer is
        /// registered — set once by [`wire_focus_navigation`] on the
        /// first [`drain`].
        focus_nav_wired: bool,
        #[cfg(feature = "gpui-offscreen-test")]
        max_viewport: Option<u32>,
        next: u64,
        started: bool,
        exited: bool,
        /// Cross-thread UI-job inbox for the real-window scenario
        /// adapter (Issue #314 slice 4) and the windowed `TestIo`
        /// adapter (Issue #313 slice S2). [`drain`] polls it after
        /// the queued window ops each pass; `None` outside a
        /// `real-scenario`/`uitest` session.
        #[cfg(any(feature = "real-scenario", feature = "uitest"))]
        ui_jobs: Option<std::sync::mpsc::Receiver<UiJob>>,
    }

    /// GPUI-backed implementation of [`WindowDriver`] — cloneable
    /// handle over shared driver state so `App`-context callbacks
    /// can hand `&mut dyn WindowDriver` to the consumer.
    ///
    /// Operations update driver state synchronously and queue
    /// backend work applied inside `App` context at the next drain
    /// (each tick and each window callback). `create_window`
    /// reserves the [`WindowId`] immediately; if OS-level creation
    /// later fails, the window terminates with `Destroyed`.
    ///
    /// `surface` is the driver's canonical [`SharedSurface`] handle:
    /// every clone shares the same slot ledger, and mounted views
    /// project laid-out `NativeSlot` component bounds onto it.
    ///
    /// **RT contract:** non-RT only — UI thread.
    #[derive(Clone)]
    pub struct GpuiDriver {
        inner: Rc<RefCell<Inner>>,
        surface: surface::SharedSurface,
    }

    /// Typed-intent ingress for views inside a GPUI window (Issue
    /// #386 `Action` channel): pushes [`WindowLifecycle::Action`]
    /// driver events from Rust-side view code.
    #[derive(Clone)]
    pub struct IntentSink {
        inner: Rc<RefCell<Inner>>,
        window: WindowId,
    }

    impl IntentSink {
        /// Queues `intent` as an `Action` event on the bound window.
        /// Delivery follows the driver event flush — fire-and-forget;
        /// sends to unknown or destroyed windows are dropped.
        pub fn send(&self, intent: Intent) {
            let mut inner = self.inner.borrow_mut();
            if inner.windows.contains_key(&self.window) {
                inner.events.push_back(DriverEvent::Windowed {
                    window: self.window,
                    event: WindowLifecycle::Action(intent),
                });
            }
        }
    }

    impl Default for GpuiDriver {
        fn default() -> Self {
            Self::new()
        }
    }

    impl GpuiDriver {
        /// Creates a driver with no windows.
        #[must_use]
        pub fn new() -> Self {
            let inner = Rc::new(RefCell::new(Inner {
                dock: Rc::default(),
                ops: VecDeque::new(),
                events: VecDeque::new(),
                windows: BTreeMap::new(),
                active_local_dialog: None,
                destroyed: BTreeSet::new(),
                monitors: Vec::new(),
                capabilities: WindowCapabilities {
                    resize: Capability::Supported,
                    focus: Capability::Supported,
                    scale_factor: Capability::Supported,
                    multi_window: Capability::Supported,
                    // IME routing stays unwired — Issue #389 owns
                    // that contract. `native_surface_slot` is
                    // implemented by `GpuiSurfaceAdapter` on the
                    // OSes that have a container-surface backend;
                    // honest per-OS reporting, never fake support.
                    ime: Capability::Unsupported,
                    native_surface_slot: if surface::BACKEND_AVAILABLE {
                        Capability::Supported
                    } else {
                        Capability::Unsupported
                    },
                },
                handler: None,
                app_subs: Vec::new(),
                focus_nav_wired: false,
                #[cfg(feature = "gpui-offscreen-test")]
                max_viewport: None,
                next: 1,
                started: false,
                exited: false,
                #[cfg(any(feature = "real-scenario", feature = "uitest"))]
                ui_jobs: None,
            }));
            Self {
                surface: surface::SharedSurface::wrap(surface::GpuiSurfaceAdapter::bound(&inner)),
                inner,
            }
        }

        /// The driver's canonical [`SharedSurface`] handle — the one
        /// slot ledger mounted views project onto. Declare slots
        /// through this handle (not a fresh `GpuiSurfaceAdapter::new`,
        /// which would own a separate ledger) so `bind_native_slot`'s
        /// runtime check and the renderer's
        /// `set_geometry`/`set_clip`/`set_visibility` calls see them.
        /// Borrow discipline is internal to the handle — a consumer
        /// cannot hold a guard across frames, so it cannot starve the
        /// renderer's pushes.
        ///
        /// **RT contract:** non-RT only — UI-thread only.
        #[must_use]
        pub fn surface(&self) -> surface::SharedSurface {
            self.surface.clone()
        }

        /// Binds a mounted view's `NativeSlot` component (`key`) to a
        /// live [`SurfaceSlotId`] — after this, the view projects its
        /// laid-out bounds, ancestor clip, and painted/suppressed
        /// state onto `slot` each frame.
        ///
        /// The slot must already be declared on [`Self::surface`]
        /// (`spec.window == window`) and not released — binding a
        /// stale or unknown id fails here rather than silently
        /// no-oping in the paint loop.
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown, `key` is
        /// already bound, or `slot` is not a live slot on the
        /// canonical adapter.
        pub fn bind_native_slot(
            &mut self,
            window: WindowId,
            key: ComponentKey,
            slot: SurfaceSlotId,
        ) -> Result<(), UiError> {
            {
                let inner = self.inner.borrow();
                if !inner.windows.contains_key(&window) {
                    return Err(UiError::host(format!("no window {window}")));
                }
            }
            {
                match self
                    .surface
                    .state(slot)
                    .map_err(|e| UiError::host(format!("surface borrow: {e:?}")))?
                {
                    Some(SlotState::Declared | SlotState::Leased) => {}
                    Some(SlotState::Released) => {
                        return Err(UiError::host(format!("surface slot {slot:?} is released")));
                    }
                    None => {
                        return Err(UiError::host(format!("unknown surface slot {slot:?}")));
                    }
                    Some(state) => {
                        return Err(UiError::host(format!(
                            "surface slot {slot:?} in unbindable state {state:?}"
                        )));
                    }
                }
                if self
                    .surface
                    .spec(slot)
                    .map_err(|e| UiError::host(format!("surface borrow: {e:?}")))?
                    .is_some_and(|s| s.window != window)
                {
                    return Err(UiError::host(format!(
                        "surface slot {slot:?} belongs to a different window"
                    )));
                }
            }
            let bindings = self
                .slot_binding_map(window)
                .ok_or_else(|| UiError::host(format!("no window {window}")))?;
            {
                let map = bindings.borrow();
                if map.contains_key(&key) {
                    return Err(UiError::host(format!(
                        "component key {key} already bound to a surface slot"
                    )));
                }
                // One slot paints into one region — binding the same
                // slot to a second key would race its geometry.
                if map.values().any(|s| *s == slot) {
                    return Err(UiError::host(format!(
                        "surface slot {slot:?} already bound to another key"
                    )));
                }
            }
            bindings.borrow_mut().insert(key, slot);
            Ok(())
        }

        /// Removes `key`'s slot binding. The next painted frame
        /// suppresses the slot (`Hidden`) — releasing the slot itself
        /// stays the consumer's call on [`Self::surface`].
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or `key` has no
        /// binding.
        pub fn unbind_native_slot(
            &mut self,
            window: WindowId,
            key: &ComponentKey,
        ) -> Result<(), UiError> {
            let bindings = self
                .slot_binding_map(window)
                .ok_or_else(|| UiError::host(format!("no window {window}")))?;
            if bindings.borrow_mut().remove(key).is_none() {
                return Err(UiError::host(format!(
                    "component key {key} has no surface-slot binding"
                )));
            }
            Ok(())
        }

        /// The shared `key → slot` map for `window`, if live — the
        /// mounted view reads it each frame.
        pub(crate) fn slot_binding_map(
            &self,
            window: WindowId,
        ) -> Option<Rc<RefCell<BTreeMap<ComponentKey, SurfaceSlotId>>>> {
            self.inner
                .borrow()
                .windows
                .get(&window)
                .map(|s| s.surface_bindings.clone())
        }

        /// An [`IntentSink`] bound to `window` for view-side
        /// `Action` intent production.
        #[must_use]
        pub fn intent_sink(&self, window: WindowId) -> IntentSink {
            IntentSink {
                inner: self.inner.clone(),
                window,
            }
        }

        /// Installs the cross-thread UI-job inbox [`drain`] polls
        /// (Issue #314 slice 4 / Issue #313 slice S2) — the real-window
        /// scenario adapter's and windowed `TestIo`'s command channel.
        /// Jobs are `Send` closures executed inside `App` context;
        /// install before [`Self::run`].
        #[cfg(any(feature = "real-scenario", feature = "uitest"))]
        fn set_ui_jobs(&mut self, rx: std::sync::mpsc::Receiver<UiJob>) {
            self.inner.borrow_mut().ui_jobs = Some(rx);
        }

        /// Opens a window whose root is the consumer's
        /// [`ViewSpec`] renderer instead of the fixture surface —
        /// the Issue #387 mount seam. Same reservation contract as
        /// [`WindowDriver::create_window`]: the id is minted now,
        /// the OS window appears at the next `run` drain.
        ///
        /// # Errors
        /// An opt-in framebuffer observer rejects oversized or empty viewports
        /// before allocating a renderer. Other contexts reserve synchronously.
        pub fn create_view_window(
            &mut self,
            spec: &WindowSpec,
            mount: ViewMount,
        ) -> Result<WindowId, UiError> {
            #[cfg(feature = "gpui-offscreen-test")]
            offscreen::check_size(&self.inner.borrow(), spec.logical_size)?;
            Ok(reserve_window(
                &self.inner,
                spec,
                Some(Box::new(ViewContent::Fixed(mount))),
            ))
        }

        /// Open a view that follows changes in the appearance reported
        /// by GPUI. The same host, subscriptions and command bindings live
        /// across changes; fixed mounts are unaffected.
        ///
        /// # Errors
        /// Reservation follows the same contract as `create_view_window`.
        pub fn create_appearance_view_window(
            &mut self,
            spec: &WindowSpec,
            host: ruviform_ui::view::ViewHost,
            themes: AppearanceThemes,
        ) -> Result<WindowId, UiError> {
            #[cfg(feature = "gpui-offscreen-test")]
            offscreen::check_size(&self.inner.borrow(), spec.logical_size)?;
            Ok(reserve_window(
                &self.inner,
                spec,
                Some(Box::new(ViewContent::Follow { host, themes })),
            ))
        }

        /// Replaces the mounted [`ViewSpec`] of `window` — the consumer
        /// side of a Panel/Tab change (e.g. switching the active tab).
        /// The update is queued like the other window ops and applied
        /// at the next drain; the next painted frame projects the new
        /// layout, so a `NativeSlot` in a now-inactive tab is
        /// suppressed through the slot port. A spec the view host
        /// rejects leaves the previous tree in place — the caller
        /// observes the outcome through the projected slot state. A
        /// window opened without a mounted view (`create_window`) accepts
        /// the call and ignores the update.
        /// Use [`Self::queue_view_update`] when the caller needs the
        /// outcome of applying a spec to the current mount.
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or destroyed.
        pub fn update_view(&self, window: WindowId, spec: ViewSpec) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            if !inner.windows.contains_key(&window) {
                return Err(UiError::host(format!("no window {window}")));
            }
            inner.ops.push_back(Op::UpdateView {
                id: window,
                spec: Box::new(spec),
            });
            Ok(())
        }

        /// Ids the driver recorded as destroyed.
        #[must_use]
        pub fn destroyed(&self) -> BTreeSet<WindowId> {
            self.inner.borrow().destroyed.clone()
        }

        /// Whether `exit`/`quit` was requested.
        #[must_use]
        pub fn exited(&self) -> bool {
            self.inner.borrow().exited
        }

        fn paint_store(
            &self,
            window: WindowId,
        ) -> Result<(crate::painted::ComponentBounds, f64), UiError> {
            let (store, scale_factor) = {
                let inner = self.inner.borrow();
                let Some(slot) = inner.windows.get(&window) else {
                    return Err(UiError::host(format!("no window {window}")));
                };
                (slot.component_bounds.clone(), f64::from(slot.scale_factor))
            };
            let Some(store) = store else {
                return Err(UiError::host(format!(
                    "window {window} has no mounted view — no component bounds"
                )));
            };
            Ok((store, scale_factor))
        }

        /// The last-painted logical bounds of every component recorded in
        /// the current frame, in window-client logical pixels. This legacy
        /// compatibility map intentionally carries geometry only; new
        /// real-input consumers must use [`Self::painted_component`] or
        /// [`Self::painted_input_target`], which expose the mounted/hidden/
        /// disabled distinction this map cannot represent.
        ///
        /// Entries are invalidated at each render-frame boundary, so a key
        /// absent here means absent, hidden, not yet painted in the current
        /// frame, or a component kind without a recording path — callers
        /// must not treat a missing key as a successful zero-size target.
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or was opened
        /// without a mounted view (the fixture root records no
        /// component bounds).
        pub fn component_bounds(
            &self,
            window: WindowId,
        ) -> Result<BTreeMap<ComponentKey, LogicalRect>, UiError> {
            let (store, _) = self.paint_store(window)?;
            Ok(store
                .borrow()
                .entries()
                .filter_map(|(key, entry)| {
                    entry
                        .bounds
                        .map(|bounds| (key.clone(), crate::render::logical_rect_of(bounds)))
                })
                .collect())
        }

        /// Machine-readable paint/input state for every mounted component
        /// in `window`, keyed by stable component identity. The record
        /// carries the window identity, scale factor, logical bounds,
        /// capture-coordinate conversion, visible/enabled bits, and a
        /// fail-closed status. `visible` is renderer visibility in the
        /// active tree, not an OS-occlusion claim.
        ///
        /// Coordinates: `window_logical` has the window client origin;
        /// `capture_physical` is the same rectangle multiplied by
        /// `scale_factor` and is the coordinate space of
        /// [`Self::capture_window`]'s client-area pixels. OS screen input
        /// additionally needs the physical client origin from
        /// [`Self::window_geometry`].
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or has no mounted view.
        pub fn painted_components(
            &self,
            window: WindowId,
        ) -> Result<BTreeMap<ComponentKey, crate::painted::PaintedComponent>, UiError> {
            let (store, scale_factor) = self.paint_store(window)?;
            let store = store.borrow();
            let frame = store.frame();
            Ok(store
                .entries()
                .map(|(key, entry)| {
                    (
                        key.clone(),
                        crate::painted::painted_component_of(
                            window,
                            key,
                            Some(entry),
                            scale_factor,
                            frame,
                        ),
                    )
                })
                .collect())
        }

        /// Machine-readable paint/input state for one stable component key.
        /// Unlike [`Self::component_bounds`], a nonexistent key returns a
        /// structured [`crate::painted::PaintedComponentStatus::NotMounted`]
        /// record rather than looking like an empty-map pass.
        ///
        /// Tab keys are mounted addressable identities (host-level aliases
        /// of their child component), so they return a structured
        /// `not_targetable` record — never `not_mounted`. The ledger records
        /// geometry only under canonical component keys; query the child's
        /// canonical key for a tab's content geometry.
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or has no mounted view.
        pub fn painted_component(
            &self,
            window: WindowId,
            component: &ComponentKey,
        ) -> Result<crate::painted::PaintedComponent, UiError> {
            let (store, scale_factor) = self.paint_store(window)?;
            let store = store.borrow();
            Ok(crate::painted::painted_component_of(
                window,
                component,
                store.entry(component),
                scale_factor,
                store.frame(),
            ))
        }

        /// Resolves `component` in `window` to a same-run real-input target
        /// without requiring semantic knowledge of the component. Only a
        /// current, nonzero, enabled [`crate::painted::PaintedComponentStatus::Ready`]
        /// record succeeds. Hidden, not-yet-painted, disabled, degenerate,
        /// unsupported-kind, and nonexistent components are distinct errors,
        /// never an empty/default rectangle.
        ///
        /// The returned bounds are not OS screen coordinates: use
        /// `window_logical` with [`Self::window_geometry`] for input
        /// injection, or `capture_physical` for same-window capture pixels.
        ///
        /// # Errors
        /// [`crate::painted::PaintedInputTargetError::Window`] when the
        /// window oracle is unavailable, or
        /// [`crate::painted::PaintedInputTargetError::Component`] when the
        /// component is not a current enabled target.
        pub fn painted_input_target(
            &self,
            window: WindowId,
            component: &ComponentKey,
        ) -> Result<crate::painted::PaintedComponent, crate::painted::PaintedInputTargetError>
        {
            let painted = self.painted_component(window, component).map_err(|error| {
                crate::painted::PaintedInputTargetError::Window {
                    window,
                    detail: error.to_string(),
                }
            })?;
            if painted.status == crate::painted::PaintedComponentStatus::Ready {
                return Ok(painted);
            }
            Err(crate::painted::PaintedInputTargetError::Component {
                component: component.clone(),
                status: painted.status,
                detail: format!(
                    "painted input target is {}; visible={} enabled={} bounds_present={}",
                    painted.status.as_str(),
                    painted.visible,
                    painted.enabled,
                    painted.bounds.is_some()
                ),
            })
        }

        /// Runs the GPUI application event loop, delivering
        /// [`DriverEvent`]s to `on_event`.
        ///
        /// `tick` sets the `Tick` cadence and the maximum latency
        /// before queued operations are applied. `None` uses
        /// [`DEFAULT_TICK`]. This call blocks until [`exit`] runs
        /// and the platform loop returns.
        ///
        /// # Errors
        /// [`UiError::BackendUnavailable`] when the loop was already
        /// started.
        pub fn run(
            &mut self,
            tick: Option<Duration>,
            on_event: impl FnMut(DriverEvent, &mut dyn WindowDriver) + 'static,
        ) -> Result<(), UiError> {
            {
                let mut inner = self.inner.borrow_mut();
                if inner.started {
                    return Err(UiError::BackendUnavailable {
                        message: "gpui driver loop already started".to_string(),
                    });
                }
                inner.started = true;
                inner.handler = Some(Box::new(on_event));
            }
            let tick = tick.unwrap_or(DEFAULT_TICK);
            let inner = self.inner.clone();
            let driver = self.clone();
            let app = gpui_platform::application();
            app.run(move |cx| {
                // Global teardown hook: any window close sweeps
                // stale handles into the terminal `Destroyed` path.
                let closed_sub = cx.on_window_closed({
                    let inner = inner.clone();
                    let driver = driver.clone();
                    move |cx, _closed_id| {
                        sweep_destroyed(&inner, cx);
                        flush_events(&inner, &driver);
                    }
                });
                inner.borrow_mut().app_subs.push(closed_sub);
                // AsyncApp::update no longer reports application teardown.
                let quitting = Rc::new(std::cell::Cell::new(false));
                let stop = quitting.clone();
                let quit_sub = cx.on_app_quit(move |_| {
                    stop.set(true);
                    std::future::ready(())
                });
                inner.borrow_mut().app_subs.push(quit_sub);
                // Periodic pump: applies queued WindowDriver ops and
                // emits Tick — the loop-global job-drain wakeup.
                cx.spawn({
                    let inner = inner.clone();
                    let driver = driver.clone();
                    async move |cx: &mut gpui::AsyncApp| {
                        loop {
                            cx.background_executor().timer(tick).await;
                            if quitting.get() {
                                break;
                            }
                            cx.update(|cx| {
                                drain(&inner, &driver, cx);
                                if !inner.borrow().exited {
                                    inner.borrow_mut().events.push_back(DriverEvent::Tick);
                                }
                                flush_events(&inner, &driver);
                            });
                        }
                    }
                })
                .detach();
                drain(&inner, &driver, cx);
                flush_events(&inner, &driver);
            });
            self.inner.borrow_mut().exited = true;
            Ok(())
        }
    }

    impl WindowDriver for GpuiDriver {
        fn capabilities(&self) -> WindowCapabilities {
            self.inner.borrow().capabilities.clone()
        }

        fn create_window(&mut self, spec: &WindowSpec) -> Result<WindowId, UiError> {
            #[cfg(feature = "gpui-offscreen-test")]
            offscreen::check_size(&self.inner.borrow(), spec.logical_size)?;
            Ok(reserve_window(&self.inner, spec, None))
        }

        fn resize(&mut self, window: WindowId, size: LogicalSize) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            #[cfg(feature = "gpui-offscreen-test")]
            offscreen::check_size(&inner, size)?;
            if inner.capabilities.resize != Capability::Supported {
                return Err(UiError::unsupported("resize", "gpui driver cannot resize"));
            }
            if !inner.windows.contains_key(&window) {
                return Err(UiError::host(format!("no window {window}")));
            }
            inner.ops.push_back(Op::Resize { id: window, size });
            Ok(())
        }

        fn focus(&mut self, window: WindowId, focused: bool) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            if inner.capabilities.focus != Capability::Supported {
                return Err(UiError::unsupported("focus", "gpui driver cannot focus"));
            }
            let Some(slot) = inner.windows.get_mut(&window) else {
                return Err(UiError::host(format!("no window {window}")));
            };
            if !focused {
                // The driver supports window activation but no OS-level
                // deactivation — report honestly rather than silently
                // no-op.
                return Err(UiError::unsupported(
                    "focus",
                    "gpui driver cannot release window focus",
                ));
            }
            // Focus requests stay meaningful before the OS window
            // exists — applied again at open.
            slot.pending_focus = Some(focused);
            inner.ops.push_back(Op::Focus {
                id: window,
                focused,
            });
            Ok(())
        }

        fn request_close(&mut self, window: WindowId) {
            let mut inner = self.inner.borrow_mut();
            if inner.windows.contains_key(&window) {
                if let Some(active) = &mut inner.active_local_dialog {
                    active.retire(window, LocalDialogError::WindowClosing);
                }
                inner.ops.push_back(Op::RequestClose { id: window });
            }
        }

        fn respond_close(
            &mut self,
            window: WindowId,
            decision: CloseDecision,
        ) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            let Some(slot) = inner.windows.get_mut(&window) else {
                return Err(UiError::host(format!("no window {window}")));
            };
            if !slot.close.pending {
                return Err(UiError::host(format!(
                    "window {window} has no pending close"
                )));
            }
            slot.close.awaiting_response = false;
            match decision {
                CloseDecision::Approve => {
                    slot.close.approved = true;
                    inner.ops.push_back(Op::Destroy { id: window });
                }
                CloseDecision::Veto => slot.close.pending = false,
                // Defer leaves the close pending; unknown future
                // variants conservatively keep the window open.
                _ => {}
            }
            Ok(())
        }

        fn destroy_window(&mut self, window: WindowId) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            if !inner.windows.contains_key(&window) {
                return Err(UiError::host(format!("no window {window}")));
            }
            if let Some(active) = &mut inner.active_local_dialog {
                active.retire(window, LocalDialogError::WindowUnavailable);
            }
            inner.ops.push_back(Op::Destroy { id: window });
            Ok(())
        }

        fn post_event(&mut self, window: WindowId, event: &Event) {
            let mut inner = self.inner.borrow_mut();
            let Some(slot) = inner.windows.get(&window) else {
                return; // unknown/destroyed — silent drop per contract
            };
            let (ready, inbox) = (slot.ready, slot.inbox.clone());
            if ready {
                inner.ops.push_back(Op::PostEvent {
                    id: window,
                    event: Box::new(event.clone()),
                });
            } else {
                // Not-ready delivery: buffer into the window inbox —
                // the same channel `Op::PostEvent` uses once live.
                let mut inbox = inbox.borrow_mut();
                if inbox.len() >= MAX_INBOX {
                    inbox.remove(0);
                }
                inbox.push(event.clone());
            }
        }

        fn windows(&self) -> Vec<WindowId> {
            let inner = self.inner.borrow();
            inner.windows.keys().copied().collect()
        }

        fn monitors(&self) -> Vec<MonitorInfo> {
            // Snapshot refreshed at each drain — empty before `run`.
            self.inner.borrow().monitors.clone()
        }

        fn exit(&mut self) {
            let mut inner = self.inner.borrow_mut();
            inner.exited = true;
            inner.ops.push_back(Op::Exit);
        }
    }

    /// Reserves a [`WindowId`], installs the slot, and queues the
    /// create op — shared by `create_window` (fixture root) and
    /// `create_view_window` (consumer mount).
    fn reserve_window(
        inner: &Rc<RefCell<Inner>>,
        spec: &WindowSpec,
        mount: Option<Box<ViewContent>>,
    ) -> WindowId {
        let mut inner = inner.borrow_mut();
        let id = WindowId::new(inner.next).expect("counter nonzero");
        inner.next += 1;
        inner.dock.reset();
        inner.windows.insert(
            id,
            Slot {
                handle: None,
                raw_parent: None,
                root: None,
                view: None,
                inbox: Rc::new(RefCell::new(Vec::new())),
                surface_bindings: Rc::new(RefCell::new(BTreeMap::new())),
                component_bounds: None,
                ready: false,
                pending_focus: None,
                scale_factor: 1.0,
                last_size: None,
                last_pos: None,
                close: CloseState::default(),
            },
        );
        inner.ops.push_back(Op::Create {
            id,
            spec: spec.clone(),
            mount,
        });
        id
    }

    /// Delivers queued driver→consumer events to the handler.
    /// The handler is taken out while invoked so it may call back
    /// into the driver (which borrows `inner`) without a `RefCell`
    /// re-entry panic.
    fn flush_events(inner: &Rc<RefCell<Inner>>, driver: &GpuiDriver) {
        loop {
            let (ev, handler) = {
                let mut guard = inner.borrow_mut();
                match guard.events.pop_front() {
                    Some(ev) => (ev, guard.handler.take()),
                    None => return,
                }
            };
            let mut handler = handler;
            let mut drv = driver.clone();
            if let Some(h) = handler.as_mut() {
                h(ev, &mut drv);
            }
            inner.borrow_mut().handler = handler;
        }
    }

    /// Detects windows whose OS teardown bypassed the close flow
    /// (backend loss, external kill) — any slot whose handle no
    /// longer resolves is retired and emits `Destroyed`.
    fn sweep_destroyed(inner: &Rc<RefCell<Inner>>, cx: &mut App) {
        // Probe handles guard-free: `update` runs arbitrary gpui
        // post-update work whose callbacks may borrow `inner`.
        let handles: Vec<(WindowId, AnyWindowHandle)> = {
            let guard = inner.borrow();
            guard
                .windows
                .iter()
                .filter_map(|(id, s)| s.handle.map(|h| (*id, h)))
                .collect()
        };
        for (id, h) in handles {
            if h.update(cx, |_, _, _| ()).is_err() {
                retire(inner, id);
            }
        }
    }

    /// Registers the driver's Tab / Shift-Tab focus-traversal default
    /// once per app (Issue #451 FU-1b). [`App::observe_keystrokes`]
    /// fires after element dispatch has resolved, so a focused
    /// component that stops propagation keeps precedence, and the
    /// callback still runs when no element holds focus — an
    /// element-level handler cannot cover that case. The subscription
    /// lives in `app_subs` for the app's lifetime.
    ///
    /// Only the unmodified `tab` key and Shift-only `tab` are wired:
    /// `focus_next` / `focus_prev` delegate ordering and wrap-around
    /// to the rendered frame's tab-stop map. Every other modifier
    /// combination (Ctrl+Tab, Alt+Tab, platform+Tab, …) is left to
    /// focused components.
    fn wire_focus_navigation(inner: &Rc<RefCell<Inner>>, cx: &mut App) {
        if inner.borrow().focus_nav_wired {
            return;
        }
        let sub = cx.observe_keystrokes(|event, window, cx| {
            if event.keystroke.key != "tab" {
                return;
            }
            let m = event.keystroke.modifiers;
            if !m.modified() {
                window.focus_next(cx);
            } else if m.shift && !m.control && !m.alt && !m.platform && !m.function {
                window.focus_prev(cx);
            }
        });
        let mut inner = inner.borrow_mut();
        inner.focus_nav_wired = true;
        inner.app_subs.push(sub);
    }

    fn next_applicable_op(inner: &RefCell<Inner>, pending: &mut VecDeque<Op>) -> Option<Op> {
        loop {
            let op = inner.borrow_mut().ops.pop_front()?;
            if let Op::Resize { id, .. } | Op::UpdateView { id, .. } = &op
                && inner
                    .borrow()
                    .windows
                    .get(id)
                    .is_some_and(|slot| slot.handle.is_none())
            {
                pending.push_back(op);
                continue;
            }
            return Some(op);
        }
    }

    /// Applies queued [`Op`]s inside `App` context — window ops
    /// cannot run without `cx`, so `WindowDriver` calls defer here.
    ///
    /// Ordering invariant: `sweep_destroyed` retires stale slots
    /// *before* the op loop so ops never touch released entities or
    /// dead window handles.
    fn drain(inner: &Rc<RefCell<Inner>>, driver: &GpuiDriver, cx: &mut App) {
        wire_focus_navigation(inner, cx);
        refresh_monitors(inner, cx);
        sweep_destroyed(inner, cx);
        // Do not lose pre-Ready updates on an asynchronous open, and do
        // not spin: a later tick resumes them. Destroy may overtake them.
        let mut pending = VecDeque::new();
        while let Some(op) = next_applicable_op(inner, &mut pending) {
            match op {
                Op::CommitViews(commit) => commit(driver, cx),
                Op::Create { id, spec, mount } => {
                    open_window(inner, driver, cx, id, &spec, mount);
                }
                Op::Resize { id, size } => {
                    let handle = inner.borrow().windows.get(&id).and_then(|s| s.handle);
                    if let Some(h) = handle {
                        let _ = h.update(cx, |_, window, _| {
                            window
                                .resize(gpui::size(px(f32_u(size.width)), px(f32_u(size.height))));
                        });
                    }
                }
                Op::UpdateView { id, spec } => {
                    let view = inner.borrow().windows.get(&id).and_then(|s| s.view.clone());
                    if let Some(view) = view {
                        // A rejected spec leaves the mounted tree untouched
                        // (`ViewHost::update` contract); the next frame
                        // keeps the previous projection.
                        let _ = view.update(cx, |v, cx| v.update_spec(*spec, cx));
                    }
                }
                Op::Focus { id, focused } => {
                    let handle = inner.borrow().windows.get(&id).and_then(|s| s.handle);
                    if let Some(h) = handle {
                        let _ = h.update(cx, |_, window, _| {
                            if focused {
                                window.activate_window();
                            }
                        });
                    }
                }
                Op::RequestClose { id } => {
                    // Programmatic close request = the same
                    // veto-able `CloseRequested` the user close
                    // button produces; the unanswered default is
                    // Approve for this window only. Dead windows are
                    // dropped silently — same as `post_event`.
                    let known = {
                        let mut guard = inner.borrow_mut();
                        match guard.windows.get_mut(&id) {
                            Some(slot) => {
                                slot.close.pending = true;
                                slot.close.awaiting_response = true;
                                guard.events.push_back(DriverEvent::Windowed {
                                    window: id,
                                    event: WindowLifecycle::CloseRequested,
                                });
                                true
                            }
                            None => false,
                        }
                    };
                    if !known {
                        continue;
                    }
                    flush_events(inner, driver);
                    let approved = {
                        let mut guard = inner.borrow_mut();
                        match guard.windows.get_mut(&id) {
                            Some(slot) if slot.close.awaiting_response => {
                                slot.close.approved = true;
                                true
                            }
                            Some(slot) => slot.close.approved,
                            None => false,
                        }
                    };
                    if approved {
                        apply_destroy(inner, id, cx);
                    }
                }
                Op::Destroy { id } => apply_destroy(inner, id, cx),
                Op::PostEvent { id, event } => {
                    let (root, inbox) = {
                        let guard = inner.borrow();
                        match guard.windows.get(&id) {
                            Some(s) => (s.root.clone(), s.inbox.clone()),
                            None => continue,
                        }
                    };
                    // Same bounded drop-oldest bound as the pre-`Ready`
                    // backlog — the fixture inbox must not grow forever.
                    {
                        let mut inbox = inbox.borrow_mut();
                        if inbox.len() >= MAX_INBOX {
                            inbox.remove(0);
                        }
                        inbox.push(*event);
                    }
                    // Safe while `drain` runs `sweep_destroyed` first —
                    // a dead window's slot/root are retired before ops.
                    if let Some(root) = root {
                        root.update(cx, |_, cx| cx.notify());
                    }
                }
                Op::Exit => cx.quit(),
            }
        }
        inner.borrow_mut().ops = pending;
        dock_drag::Router::repaint(inner, cx);
        // ResolveTarget must not see an incompletely mounted view.
        #[cfg(any(feature = "real-scenario", feature = "uitest"))]
        if inner.borrow().windows.values().all(|slot| slot.ready) {
            drain_ui_jobs(inner, driver, cx);
        }
    }

    /// Polls the [`GpuiDriver::set_ui_jobs`] receiver and runs every
    /// queued job inside `App` context — the `real-scenario` and
    /// `uitest` adapters' only legal entity seam (Issue #314 slice 4
    /// / Issue #313 slice S2). Collected before execution so a job
    /// may borrow `inner` freely.
    #[cfg(any(feature = "real-scenario", feature = "uitest"))]
    fn drain_ui_jobs(inner: &Rc<RefCell<Inner>>, driver: &GpuiDriver, cx: &mut App) {
        let mut jobs = Vec::new();
        if let Some(rx) = inner.borrow().ui_jobs.as_ref() {
            while let Ok(job) = rx.try_recv() {
                jobs.push(job);
            }
        }
        for job in jobs {
            job(inner, driver, cx);
        }
    }

    /// The [`crate::render::RvfView`] mounted by
    /// [`GpuiDriver::create_view_window`], looked up through the
    /// window's root; `None` for fixture windows and unknown ids.
    /// Shared by the `gpui-test` observer and the `real-scenario`
    /// adapter — both need the entity inside `App` context.
    #[cfg(any(feature = "gpui-test", feature = "real-scenario"))]
    impl GpuiDriver {
        pub(crate) fn view_of(
            &self,
            app: &mut App,
            window: WindowId,
        ) -> Option<Entity<crate::render::RvfView>> {
            let root = self.inner.borrow().windows.get(&window)?.root.clone()?;
            root.update(app, |root, _cx| {
                root.content
                    .clone()
                    .downcast::<crate::render::RvfView>()
                    .ok()
            })
        }
    }

    /// Decodes one recorded [`Intent`] into a
    /// [`ruviform_ui_test::scenario::MintedIntent`] — the
    /// `rvf.ui.command.v1` params carry `command_id`/`expect_receipt`/
    /// `intent` (see `render::flush_events`). Shared by the
    /// `gpui-test` scenario adapter and the `real-scenario` adapter.
    #[cfg(any(feature = "gpui-test", feature = "real-scenario"))]
    fn minted_from_ipc(intent: &Intent) -> Option<ruviform_ui_test::scenario::MintedIntent> {
        if intent.op != crate::COMMAND_INTENT_OP {
            return None;
        }
        let params = &intent.params;
        let command_id = params.get("command_id")?.as_str()?.to_string();
        let expect_receipt = params
            .get("expect_receipt")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let intent = serde_json::from_value::<ruviform_ui::behavior::CommandIntent>(
            params.get("intent")?.clone(),
        )
        .ok()?;
        Some(ruviform_ui_test::scenario::MintedIntent {
            command_id,
            expect_receipt,
            intent,
        })
    }

    /// Mounts the consumer's [`ViewSpec`] renderer as a window root —
    /// the `Some` arm of [`open_window`]'s root choice (Issue #387 seam).
    /// Returns the view entity plus the component-bounds store the
    /// paint pass records into — the driver keeps it on the slot for
    /// [`GpuiDriver::component_bounds`].
    fn mount_view(
        inner: &Rc<RefCell<Inner>>,
        driver: &GpuiDriver,
        id: WindowId,
        mount: ViewContent,
        inbox: Rc<RefCell<Vec<Event>>>,
        window: &mut Window,
        cx: &mut App,
    ) -> (
        Entity<crate::render::RvfView>,
        crate::painted::ComponentBounds,
    ) {
        let sink = IntentSink {
            inner: inner.clone(),
            window: id,
        };
        let slots = crate::render::SlotMount {
            adapter: driver.surface.clone(),
            bindings: inner
                .borrow()
                .windows
                .get(&id)
                .map_or_default(|s| s.surface_bindings.clone()),
        };
        let bounds: crate::painted::ComponentBounds =
            Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default()));
        let view_bounds = bounds.clone();
        let view = cx.new(|cx| {
            let (host, fixed, follow) = match mount {
                ViewContent::Fixed(m) => (m.host, m.theme, None),
                ViewContent::Follow { host, themes } => (host, None, Some(themes)),
            };
            let mut view = crate::render::RvfView::mounted(
                host,
                fixed.as_ref(),
                &sink,
                crate::render::ViewChannels {
                    inbox,
                    slots,
                    bounds: view_bounds,
                },
                window,
                cx,
            );
            view.bind_dock_route(inner.borrow().dock.bind(id));
            if let Some(themes) = follow {
                view.follow_appearance(&themes, window, cx);
            }
            view
        });
        (view, bounds)
    }

    /// Maps `WindowSpec` → `WindowOptions` — the whole point of the
    /// neutral spec: title, logical size/position, resizable, nothing
    /// backend-specific.
    fn spec_options(spec: &WindowSpec, cx: &App) -> WindowOptions {
        let size = size(
            px(f32_u(spec.logical_size.width)),
            px(f32_u(spec.logical_size.height)),
        );
        // `None` = platform default placement — center on the
        // primary display rather than pinning origin (0,0).
        let bounds = spec.position.map_or_else(
            || Bounds::centered(None, size, cx),
            |p| Bounds {
                origin: point(px(f32_i(p.x)), px(f32_i(p.y))),
                size,
            },
        );
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(spec.title.clone().into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: spec.resizable,
            is_minimizable: true,
            display_id: None,
            window_background: WindowBackgroundAppearance::Opaque,
            app_id: None,
            window_min_size: None,
            window_decorations: None,
            tabbing_identifier: None,
            ..WindowOptions::default()
        }
    }

    /// The user/OS close hook — the veto-able `CloseRequested`
    /// contract. Returns the `should_close` verdict: an approved or
    /// unanswered close proceeds; `Veto`/`Defer` keeps the window
    /// open. `respond_close` decisions taken later apply through the
    /// `Op::Destroy` drain.
    fn on_should_close(inner: &Rc<RefCell<Inner>>, driver: &GpuiDriver, id: WindowId) -> bool {
        {
            let mut guard = inner.borrow_mut();
            match guard.windows.get_mut(&id) {
                Some(slot) if slot.close.approved => return true,
                Some(slot) => {
                    slot.close.pending = true;
                    slot.close.awaiting_response = true;
                }
                None => return true,
            }
            if let Some(active) = &mut guard.active_local_dialog {
                active.retire(id, LocalDialogError::WindowClosing);
            }
        }
        inner.borrow_mut().events.push_back(DriverEvent::Windowed {
            window: id,
            event: WindowLifecycle::CloseRequested,
        });
        flush_events(inner, driver);
        // Contract: unanswered defaults to Approve for this window
        // only; Veto/Defer keep it open.
        let mut guard = inner.borrow_mut();
        match guard.windows.get_mut(&id) {
            Some(slot) if slot.close.approved => true,
            Some(slot) if slot.close.awaiting_response => {
                slot.close.approved = true;
                true
            }
            _ => false,
        }
    }

    /// OS parent handle for surface containers. gpui's test platform
    /// has no OS handle and its `window_handle` panics rather than
    /// erroring, so test builds with `gpui-test` keep the parent unset —
    /// the lifecycle fixture embeds no surface.
    #[cfg(not(feature = "gpui-test"))]
    fn capture_raw_parent(window: &Window) -> Option<usize> {
        surface::raw_parent_of(window)
    }

    #[cfg(feature = "gpui-test")]
    fn capture_raw_parent(_window: &Window) -> Option<usize> {
        None
    }

    /// Maps `WindowSpec` → `WindowOptions` and opens the OS window.
    /// `mount` selects the root content: `Some` projects the
    /// consumer's [`ViewSpec`] through the Issue #387 renderer;
    /// `None` keeps the fixture surface.
    fn open_window(
        inner: &Rc<RefCell<Inner>>,
        driver: &GpuiDriver,
        cx: &mut App,
        id: WindowId,
        spec: &WindowSpec,
        mount: Option<Box<ViewContent>>,
    ) {
        let options = spec_options(spec, cx);
        let inner2 = inner.clone();
        let driver2 = driver.clone();
        let inbox = inner
            .borrow()
            .windows
            .get(&id)
            .map_or_default(|s| s.inbox.clone());
        let title = spec.title.clone();
        let created = cx.open_window(options, move |window, cx| {
            let scale = window.scale_factor();
            {
                let mut guard = inner2.borrow_mut();
                if let Some(slot) = guard.windows.get_mut(&id) {
                    slot.scale_factor = scale;
                    // Capture the OS parent handle while `&mut Window`
                    // is in scope — the surface adapter redeems leases
                    // into containers parented under this handle.
                    slot.raw_parent = capture_raw_parent(window);
                }
            }
            // User/OS close → veto-able CloseRequested contract.
            window.on_window_should_close(cx, {
                let inner = inner2.clone();
                let driver = driver2.clone();
                move |_window, _cx| on_should_close(&inner, &driver, id)
            });
            let mut component_bounds = None;
            let (content, view): (gpui::AnyView, Option<Entity<crate::render::RvfView>>) =
                match mount {
                    Some(m) => {
                        let (view, bounds) =
                            mount_view(&inner2, &driver2, id, *m, inbox, window, cx);
                        component_bounds = Some(bounds);
                        (view.clone().into(), Some(view))
                    }
                    None => (cx.new(|_| RvfRoot::new(title, inbox)).into(), None),
                };
            let entity =
                cx.new(|cx| AppRoot::new(id, content, inner2.clone(), driver2, window, cx));
            {
                let mut guard = inner2.borrow_mut();
                if let Some(slot) = guard.windows.get_mut(&id) {
                    slot.root = Some(entity.clone());
                    slot.view = view;
                    slot.component_bounds = component_bounds;
                }
            }
            entity
        });
        // GPUI 0.3 schedules creation on its foreground executor. No
        // RefCell borrow may survive this await or a handle update.
        let inner = inner.clone();
        let driver = driver.clone();
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            let handle = created.await.ok().map(Into::into);
            cx.update(|cx| {
                finish_open(&inner, id, handle, cx);
                flush_events(&inner, &driver);
            });
        })
        .detach();
    }

    fn cancelled(inner: &Inner, id: WindowId) -> bool {
        inner.exited
            || !inner.windows.contains_key(&id)
            || inner
                .ops
                .iter()
                .any(|op| matches!(op, Op::Destroy { id: other } if *other == id))
    }

    fn finish_open(
        inner: &Rc<RefCell<Inner>>,
        id: WindowId,
        handle: Option<AnyWindowHandle>,
        cx: &mut App,
    ) {
        let Some(handle) = handle else {
            retire(inner, id);
            return;
        };
        // IDs are never reused. A late open after cancellation owns
        // its OS window, not a new slot or the old slot's leases.
        if cancelled(&inner.borrow(), id) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            retire(inner, id);
            return;
        }
        let ready = inner.clone();
        if handle
            .update(cx, |_, window, cx| {
                {
                    let mut guard = inner.borrow_mut();
                    if let Some(slot) = guard.windows.get_mut(&id) {
                        slot.handle = Some(handle);
                        guard.events.push_back(DriverEvent::Windowed {
                            window: id,
                            event: WindowLifecycle::Created,
                        });
                    }
                }
                window.defer(cx, move |window, _cx| {
                    let focus = {
                        let mut guard = ready.borrow_mut();
                        if cancelled(&guard, id) {
                            return;
                        }
                        let Some(slot) = guard.windows.get_mut(&id) else {
                            return;
                        };
                        if slot.handle != Some(handle) || slot.ready {
                            return;
                        }
                        slot.ready = true;
                        slot.scale_factor = window.scale_factor();
                        let focus = slot.pending_focus.take();
                        guard.events.push_back(DriverEvent::Windowed {
                            window: id,
                            event: WindowLifecycle::Ready,
                        });
                        focus
                    };
                    if focus == Some(true) {
                        window.activate_window();
                    }
                });
            })
            .is_err()
        {
            retire(inner, id);
        }
    }

    #[cfg(all(test, feature = "gpui-test"))]
    mod asynchronous_open {
        use super::*;
        use gpui::TestAppContext;

        #[test]
        fn cancelled_create_releases_late_window_without_reusing_id() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let spec = WindowSpec::default();
            let old = driver.create_window(&spec).unwrap();
            driver.destroy_window(old).unwrap();
            let live = driver.create_window(&spec).unwrap();
            assert_ne!(old, live);
            driver.focus(live, true).unwrap();
            let trace = Rc::new(RefCell::new(Vec::new()));
            let seen = trace.clone();
            driver.settle_turn(&mut cx, move |ev, _| {
                if let DriverEvent::Windowed { window, event } = ev {
                    let name = match event {
                        WindowLifecycle::Destroyed => "destroyed",
                        WindowLifecycle::Created => "created",
                        WindowLifecycle::Ready => "ready",
                        _ => return,
                    };
                    seen.borrow_mut().push((window, name));
                }
            });
            cx.run_until_parked();
            assert_eq!(
                *trace.borrow(),
                [(old, "destroyed"), (live, "created"), (live, "ready")]
            );
            assert_eq!(cx.read(|app| app.windows().len()), 1);
            assert_eq!(driver.windows(), [live]);
            assert_eq!(driver.inner.borrow().windows[&live].pending_focus, None);
        }

        #[test]
        fn failed_open_retires_once_and_never_issues_ready() {
            let cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let id = driver.create_window(&WindowSpec::default()).unwrap();
            driver.inner.borrow_mut().ops.clear();
            cx.update(|app| {
                finish_open(&driver.inner, id, None, app);
                finish_open(&driver.inner, id, None, app);
            });
            let state = driver.inner.borrow();
            assert!(state.windows.is_empty());
            assert_eq!(state.events.len(), 1);
            assert!(matches!(state.events.front(),
                Some(DriverEvent::Windowed { window, event: WindowLifecycle::Destroyed }) if *window == id));
        }
    }

    /// Applies a destroy op inside `App` context: removes the OS
    /// window; the resulting `on_window_closed` (or the next
    /// `sweep_destroyed`) then retires the slot and emits
    /// `Destroyed`. If the handle update fails the window is
    /// already gone — retire inline.
    fn apply_destroy(inner: &Rc<RefCell<Inner>>, id: WindowId, cx: &mut App) {
        let handle = inner.borrow().windows.get(&id).and_then(|s| s.handle);
        match handle {
            Some(h) => {
                if h.update(cx, |_, window, _| window.remove_window()).is_err() {
                    retire(inner, id);
                }
            }
            None => retire(inner, id),
        }
    }

    /// Marks a window destroyed in driver state and emits
    /// `Destroyed` — the terminal retire path shared by the release
    /// observer, failed updates, and failed creation.
    fn retire(inner: &Rc<RefCell<Inner>>, id: WindowId) {
        let mut guard = inner.borrow_mut();
        if guard.windows.remove(&id).is_some() {
            if let Some(active) = &mut guard.active_local_dialog {
                active.retire(id, LocalDialogError::WindowUnavailable);
            }
            guard.dock.remove(id);
            guard.destroyed.insert(id);
            guard.events.push_back(DriverEvent::Windowed {
                window: id,
                event: WindowLifecycle::Destroyed,
            });
        }
    }

    fn refresh_monitors(inner: &Rc<RefCell<Inner>>, cx: &App) {
        // Estimate physical dimensions from logical display bounds and
        // one live window's scale. Mixed-DPI displays are approximate.
        let sf = {
            let guard = inner.borrow();
            guard
                .windows
                .values()
                .next()
                .map_or(1.0, |s| s.scale_factor)
        };
        let monitors: Vec<MonitorInfo> = cx
            .displays()
            .iter()
            .map(|d| {
                let b = d.bounds();
                MonitorInfo {
                    name: d.uuid().ok().map(|u| u.to_string()),
                    width: u32_of(f32::from(b.size.width) * sf),
                    height: u32_of(f32::from(b.size.height) * sf),
                    x: i32_of(f32::from(b.origin.x) * sf),
                    y: i32_of(f32::from(b.origin.y) * sf),
                    scale_factor: f64::from(sf),
                }
            })
            .collect();
        inner.borrow_mut().monitors = monitors;
    }

    /// Emits geometry/scale events read from a live `Window` —
    /// shared by the bounds observer.
    fn emit_window_state(inner: &Rc<RefCell<Inner>>, id: WindowId, window: &Window) {
        let sf = window.scale_factor();
        let vp = window.viewport_size();
        let b = window.bounds();
        // Geometry events fire on actual transitions only — the
        // legacy contract does not emit a `Resized` for a pure move.
        // Slot state is mutated under the borrow, events pushed
        // after it ends.
        let (scale, size, pos) = {
            let mut guard = inner.borrow_mut();
            let Some(slot) = guard.windows.get_mut(&id) else {
                return;
            };
            let scale = ((slot.scale_factor - sf).abs() > f32::EPSILON).then(|| {
                slot.scale_factor = sf;
                f64::from(sf)
            });
            let size = (
                u32_of(f32::from(vp.width) * sf),
                u32_of(f32::from(vp.height) * sf),
            );
            let size = (slot.last_size != Some(size)).then(|| {
                slot.last_size = Some(size);
                size
            });
            let pos = (
                i32_of(f32::from(b.origin.x) * sf),
                i32_of(f32::from(b.origin.y) * sf),
            );
            let pos = (slot.last_pos != Some(pos)).then(|| {
                slot.last_pos = Some(pos);
                pos
            });
            (scale, size, pos)
        };
        let mut guard = inner.borrow_mut();
        if scale.is_some() || size.is_some() || pos.is_some() {
            guard.dock.reset();
        }
        if let Some(factor) = scale {
            guard.events.push_back(DriverEvent::Windowed {
                window: id,
                event: WindowLifecycle::ScaleFactorChanged { factor },
            });
        }
        if let Some((width, height)) = size {
            guard.events.push_back(DriverEvent::Windowed {
                window: id,
                event: WindowLifecycle::Resized { width, height },
            });
        }
        if let Some((x, y)) = pos {
            guard.events.push_back(DriverEvent::Windowed {
                window: id,
                event: WindowLifecycle::Moved { x, y },
            });
        }
    }

    /// Window-level root entity — owns the lifecycle subscriptions
    /// (bounds → `Resized`/`Moved`/`ScaleFactorChanged`, activation →
    /// `Focused`) once per window, and renders the selected content
    /// view: the fixture [`RvfRoot`] or a consumer
    /// [`render::RvfView`] mounted through [`GpuiDriver::create_view_window`].
    struct AppRoot {
        rvf_id: WindowId,
        content: gpui::AnyView,
        inner: Rc<RefCell<Inner>>,
        driver: GpuiDriver,
        _subscriptions: Vec<Subscription>,
    }

    impl AppRoot {
        fn new(
            rvf_id: WindowId,
            content: gpui::AnyView,
            inner: Rc<RefCell<Inner>>,
            driver: GpuiDriver,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            let subscriptions = vec![
                cx.observe_window_bounds(window, |this, window, _cx| {
                    emit_window_state(&this.inner, this.rvf_id, window);
                    flush_events(&this.inner, &this.driver);
                }),
                cx.observe_window_activation(window, |this, window, _cx| {
                    let active = window.is_window_active();
                    this.inner
                        .borrow_mut()
                        .events
                        .push_back(DriverEvent::Windowed {
                            window: this.rvf_id,
                            event: WindowLifecycle::Focused(active),
                        });
                    flush_events(&this.inner, &this.driver);
                }),
            ];
            Self {
                rvf_id,
                content,
                inner,
                driver,
                _subscriptions: subscriptions,
            }
        }
    }

    impl Render for AppRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.content.clone()
        }
    }

    /// Minimal fixture content — renders the window title and the
    /// count of typed [`Event`]s delivered via `post_event` so the
    /// typed push path is observable on the real backend.
    struct RvfRoot {
        title: String,
        inbox: Rc<RefCell<Vec<Event>>>,
    }

    impl RvfRoot {
        fn new(title: String, inbox: Rc<RefCell<Vec<Event>>>) -> Self {
            Self { title, inbox }
        }
    }

    impl Render for RvfRoot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(format!(
                "ruviform gpui fixture — {} (events: {})",
                self.title,
                self.inbox.borrow().len()
            ))
        }
    }
}

#[cfg(feature = "gpui")]
pub use gpui_driver::capture::{OsCapturedFrame, OsWindowGeometry};
#[cfg(feature = "gpui")]
pub use gpui_driver::dock_drag::{DockDesktop, DockWorkArea};
#[cfg(feature = "gpui-offscreen-test")]
pub use gpui_driver::observe::SessionFrame;
#[cfg(feature = "gpui-test")]
pub use gpui_driver::observe::{
    ComponentDrawn, ComponentObservation, DrawnBar, DrawnCell, DrawnMark, DrawnPlan,
    DrawnWaveformChannel, GpuiObserver, ObserverClockError, ObserverTimer, SimulatedFrame,
    SimulatedInput, ViewDrawn, ViewObservation,
};
#[cfg(feature = "gpui-offscreen-test")]
pub use gpui_driver::offscreen::{OffscreenError, OffscreenFrame, render_offscreen};
#[cfg(feature = "gpui")]
pub use gpui_driver::os_ime;
#[cfg(feature = "gpui")]
pub use gpui_driver::os_input;
#[cfg(feature = "real-scenario")]
pub use gpui_driver::real_window::{
    CaptureMeta, OsForegroundState, RealOsGuiTest, RealWindowMount, RealWindowOptions,
    TextAreaObservation, WindowLifecycleEvent,
};
#[cfg(feature = "gpui-test")]
pub use gpui_driver::scenario::GpuiGuiTest;
#[cfg(feature = "gpui")]
pub use gpui_driver::surface::{DEFAULT_RETIREMENT_TIMEOUT, GpuiSurfaceAdapter, SharedSurface};
#[cfg(feature = "uitest")]
pub use gpui_driver::windowed_io::{UiSide, WindowedIo};
#[cfg(feature = "gpui")]
pub use gpui_driver::{
    AppearanceThemes, FixedThemeTarget, GpuiDriver, IntentSink, ViewMount, ViewMountPin,
    ViewUpdateError,
};

/// Issue #1245 painted-component oracle shared by the renderer and the
/// public driver surface. The module is private so GPUI types never leak;
/// its driver-neutral DTOs are re-exported below.
#[cfg(feature = "gpui")]
mod painted;

#[cfg(feature = "gpui")]
pub use painted::{
    CaptureCoordinateSpace, CaptureRect, PaintedComponent, PaintedComponentBounds,
    PaintedComponentStatus, PaintedCoordinateSpace, PaintedInputTargetError,
};

/// Issue #387 — GPUI Controls/Viz renderer: `ViewSpec` → element
/// projection, pointer/key → `ControlInput` normalization, and
/// `CommandIntent` egress through `rvf.ui.command.v1` intents.
/// Adapter-internal: `gpui` types never cross the crate surface —
/// consumers mount a view through [`ViewMount`] +
/// [`GpuiDriver::create_view_window`].
#[cfg(feature = "gpui")]
mod render;

#[cfg(feature = "gpui")]
pub use render::COMMAND_INTENT_OP;

#[cfg(all(test, feature = "gpui"))]
mod update_view_tests {
    use crate::GpuiDriver;
    use ruviform_ui::view::{
        A11ySpec, ComponentKey, ComponentSpec, ComponentVisualState, PanelSpec, ViewSpec,
    };
    use ruviform_ui::{UiError, WindowDriver, WindowId, WindowSpec};

    fn panel_only() -> ViewSpec {
        ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        }
    }

    #[test]
    fn update_view_queues_for_known_window_and_rejects_unknown() {
        let mut driver = GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &WindowSpec::default())
            .expect("reserve window");
        assert!(driver.update_view(window, panel_only()).is_ok());
        let unknown = WindowId::new(u64::MAX).expect("nonzero");
        assert!(matches!(
            driver.update_view(unknown, panel_only()),
            Err(UiError::Host { .. })
        ));
    }
}
