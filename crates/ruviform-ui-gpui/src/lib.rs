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
    pub use dock_commit::{DockPublishedPair, DockPublishedSource};
    mod fixed_theme;
    #[cfg(all(test, windows, any(feature = "gpui-test", feature = "real-scenario")))]
    mod idle_slot;
    pub use fixed_theme::FixedThemeTarget;
    mod local_dialog;
    mod mounted_action;
    pub use mounted_action::MountedAction;
    pub(crate) mod mounted_image;
    pub use mounted_image::{ImagePortError, MountedImagePort};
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
    /// Host-owned popup OS ownership/placement glue (Issue #1729).
    #[cfg_attr(
        test,
        expect(
            dead_code,
            reason = "unit tests use the explicit in-memory backend seam"
        )
    )]
    pub(super) mod popup;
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
        Capability, CloseDecision, DriverEvent, Event, HostPopupAnchor, HostPopupEvent,
        HostPopupId, HostPopupSpec, Intent, LogicalRect, LogicalSize, MonitorInfo, PhysicalRect,
        PopupActivation, PopupAnchorVisibility, PopupClipPolicy, PopupCloseReason, PopupOwnerScope,
        PopupPlacement, PopupPlacementFrame, SlotState, SlotVisibility, SurfaceSlotId, UiError,
        WindowCapabilities, WindowDriver, WindowId, WindowLifecycle, WindowSpec, place_host_popup,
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
        CreatePopup {
            id: WindowId,
            popup: HostPopupId,
            spec: HostPopupSpec,
            mount: Box<ViewContent>,
        },
        ClosePopup {
            popup: HostPopupId,
        },
        SyncPopups {
            owner: WindowId,
        },
        Resize {
            id: WindowId,
            size: LogicalSize,
        },
        UpdateView {
            id: WindowId,
            spec: Box<ViewSpec>,
        },
        InvalidateNativeSlots {
            id: WindowId,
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
        /// Whether deferred window creation carries a content mount.
        mount_reserved: bool,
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
        /// Host-popup identity when this slot is the backend window of a
        /// popup. Consumer-visible window lists hide these slots; their
        /// lifecycle is reported on the owner window instead.
        popup: Option<PopupSlotLink>,
        mounted_action: Option<mounted_action::Binding>,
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

    /// Link stored on a popup's internal window slot.
    #[derive(Copy, Clone, Debug)]
    struct PopupSlotLink {
        popup: HostPopupId,
        owner: WindowId,
    }

    /// Driver-side state of one host popup. `window` is the internal GPUI
    /// window id; consumers only ever see `id` plus events on `owner`.
    #[derive(Debug)]
    struct PopupState {
        id: HostPopupId,
        window: WindowId,
        owner: WindowId,
        spec: HostPopupSpec,
        placement: Option<PopupPlacement>,
        close_reason: Option<PopupCloseReason>,
        became_active: bool,
    }

    struct Inner {
        dock: Rc<dock_drag::Router>,
        ops: VecDeque<Op>,
        events: VecDeque<DriverEvent>,
        windows: BTreeMap<WindowId, Slot>,
        popups: BTreeMap<HostPopupId, PopupState>,
        next_popup: u64,
        /// Unit-test-only measured owner frames. `gpui-test` windows have
        /// no OS handle; production and integration consumers never see
        /// this override because it is compiled only for this crate's own
        /// unit tests.
        #[cfg(test)]
        popup_geometry_override: BTreeMap<WindowId, capture::OsWindowGeometry>,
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

    impl Inner {
        fn consumer_windows(&self) -> impl Iterator<Item = (&WindowId, &Slot)> {
            self.windows.iter().filter(|(_, slot)| slot.popup.is_none())
        }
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
        // A popup forwards legacy Action to its owner, never a typed origin.
        mounted_window: Option<WindowId>,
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
                popups: BTreeMap::new(),
                next_popup: 1,
                #[cfg(test)]
                popup_geometry_override: BTreeMap::new(),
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
        /// live [`SurfaceSlotId`] and schedules a repaint. The view projects its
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
            self.inner
                .borrow_mut()
                .ops
                .push_back(Op::InvalidateNativeSlots { id: window });
            Ok(())
        }

        /// Removes `key`'s slot binding and schedules a repaint. The next frame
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
            self.inner
                .borrow_mut()
                .ops
                .push_back(Op::InvalidateNativeSlots { id: window });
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
                mounted_window: None,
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

        /// Opens a host-owned transient popup whose root is the consumer's
        /// [`ViewSpec`] renderer (Issue #1729).
        ///
        /// The popup id is reserved immediately. Its internal GPUI window is
        /// not a consumer window: lifecycle, focus, and placement are reported
        /// as [`WindowLifecycle::HostPopup`] events on the owner window. The
        /// anchor owner must be a live normal host window; surface anchors
        /// additionally require a live declared surface slot. Plugin-owned
        /// popup windows are outside this contract and are never reparented
        /// or hooked.
        ///
        /// # Errors
        /// [`UiError::Unsupported`] on platforms without an owned-popup
        /// backend; [`UiError::Host`] for an invalid anchor, unknown owner,
        /// stale surface slot, or an owner that is itself a popup backend
        /// window.
        pub fn open_host_popup(
            &mut self,
            spec: HostPopupSpec,
            mount: ViewMount,
        ) -> Result<HostPopupId, UiError> {
            let owner = validate_host_popup_spec(self, &spec)?;
            Ok(reserve_popup_with_owner(
                &self.inner,
                owner,
                spec,
                Box::new(ViewContent::Fixed(mount)),
            ))
        }

        /// Closes a live host popup. Closing is idempotent while the close
        /// is already in flight; an unknown or fully retired id is an error.
        ///
        /// # Errors
        /// [`UiError::Host`] when `popup` is unknown.
        pub fn close_host_popup(&mut self, popup: HostPopupId) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            let Some(state) = inner.popups.get_mut(&popup) else {
                return Err(UiError::host(format!("unknown host popup {}", popup.get())));
            };
            if state.close_reason.is_none() {
                state.close_reason = Some(PopupCloseReason::Explicit);
                inner.ops.push_back(Op::ClosePopup { popup });
            }
            Ok(())
        }

        /// Last measured placement of `popup`, if open.
        #[must_use]
        pub fn host_popup_placement(&self, popup: HostPopupId) -> Option<PopupPlacement> {
            self.inner.borrow().popups.get(&popup)?.placement
        }

        /// Replaces the mounted [`ViewSpec`] of `window` — the consumer
        /// side of a Panel/Tab change (e.g. switching the active tab).
        /// The update is queued like the other window ops and applied
        /// at the next drain; the next painted frame projects the new
        /// layout, so a `NativeSlot` in a now-inactive tab is
        /// suppressed through the slot port. A spec the view host
        /// rejects leaves the previous tree in place — the caller
        /// observes the outcome through the projected slot state.
        /// A window opened without a mounted view (`create_window`) rejects
        /// the update, including before its deferred creation drains.
        /// Use [`Self::queue_view_update`] when the caller needs the
        /// outcome of applying a spec to the current mount.
        ///
        /// # Errors
        /// [`UiError::Host`] when `window` is unknown or destroyed;
        /// [`UiError::Unsupported`] when it has no content mount.
        pub fn update_view(&self, window: WindowId, spec: ViewSpec) -> Result<(), UiError> {
            let mut inner = self.inner.borrow_mut();
            let Some(slot) = inner.windows.get(&window) else {
                return Err(UiError::host(format!("no window {window}")));
            };
            if slot.view.is_none() && !slot.mount_reserved {
                return Err(UiError::unsupported(
                    "update_mounted_window",
                    "window has no mounted view",
                ));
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
            // Closing the last window is a consumer policy, not app shutdown.
            let app = gpui_platform::application().with_quit_mode(gpui::QuitMode::Explicit);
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

        fn create_mounted_window(
            &mut self,
            spec: &WindowSpec,
            host: ruviform_ui::view::ViewHost,
        ) -> Result<WindowId, UiError> {
            if host.spec().is_none() {
                return Err(UiError::host("view host has no mounted spec"));
            }
            self.create_view_window(spec, ViewMount { host, theme: None })
        }

        fn update_mounted_window(
            &mut self,
            window: WindowId,
            spec: ViewSpec,
        ) -> Result<(), UiError> {
            self.update_view(window, spec)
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
                // Not-ready delivery: keep the bounded backlog until
                // the mounted view can consume it.
                let mut inbox = inbox.borrow_mut();
                if inbox.len() >= MAX_INBOX {
                    inbox.remove(0);
                }
                inbox.push(event.clone());
            }
        }

        fn windows(&self) -> Vec<WindowId> {
            self.inner
                .borrow()
                .consumer_windows()
                .map(|(&id, _)| id)
                .collect()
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
                mount_reserved: mount.is_some(),
                inbox: Rc::new(RefCell::new(Vec::new())),
                surface_bindings: Rc::new(RefCell::new(BTreeMap::new())),
                component_bounds: None,
                popup: None,
                mounted_action: None,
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

    /// `f64` logical coordinate → gpui `f32` pixel — exact for realistic
    /// window coordinates.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "logical window coordinates stay far below the f32 exact-integer range"
    )]
    fn f32_f64(v: f64) -> f32 {
        v as f32
    }

    fn valid_anchor_rect(rect: LogicalRect) -> bool {
        rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite()
            && rect.width >= 0.0
            && rect.height >= 0.0
    }

    /// Validates the synchronously knowable parts of a popup spec and
    /// resolves its owner window. Geometry/DPI resolution itself is
    /// deferred to the drain because GPUI window creation also happens
    /// there.
    fn validate_host_popup_spec(
        driver: &GpuiDriver,
        spec: &HostPopupSpec,
    ) -> Result<WindowId, UiError> {
        if !popup::BACKEND_AVAILABLE && !cfg!(test) {
            return Err(UiError::unsupported(
                "host_popup",
                "owned host popups are implemented only on Windows in this slice",
            ));
        }
        match spec.owner_scope {
            PopupOwnerScope::SameProcessOwnerWindow => {}
            _ => {
                return Err(UiError::unsupported(
                    "host_popup",
                    "popup owner scope is not implemented by this driver",
                ));
            }
        }
        if spec.size.width == 0 || spec.size.height == 0 {
            return Err(UiError::host("host popup size must be non-zero"));
        }
        if !spec.offset.x.is_finite() || !spec.offset.y.is_finite() {
            return Err(UiError::host("host popup offset must be finite"));
        }
        let owner = match spec.anchor {
            HostPopupAnchor::WindowRect { window, rect } => {
                if !valid_anchor_rect(rect) {
                    return Err(UiError::host("host popup window anchor rect is invalid"));
                }
                window
            }
            HostPopupAnchor::SurfaceSlot { slot, rect } => {
                if rect.is_some_and(|rect| !valid_anchor_rect(rect)) {
                    return Err(UiError::host("host popup surface anchor rect is invalid"));
                }
                let slot_spec = driver
                    .surface
                    .spec(slot)
                    .map_err(|_| UiError::host("surface adapter is busy"))?
                    .ok_or_else(|| UiError::host(format!("unknown surface slot {slot:?}")))?;
                slot_spec.window
            }
            _ => {
                return Err(UiError::unsupported(
                    "host_popup",
                    "popup anchor kind is not implemented by this driver",
                ));
            }
        };
        let inner = driver.inner.borrow();
        let Some(slot) = inner.windows.get(&owner) else {
            return Err(UiError::host(format!("no window {owner}")));
        };
        if slot.popup.is_some() {
            return Err(UiError::host(
                "host popups cannot be owned by another popup backend window",
            ));
        }
        Ok(owner)
    }

    /// Reserves the consumer popup id plus its internal GPUI window slot.
    fn reserve_popup_with_owner(
        inner: &Rc<RefCell<Inner>>,
        owner: WindowId,
        spec: HostPopupSpec,
        mount: Box<ViewContent>,
    ) -> HostPopupId {
        let mut inner = inner.borrow_mut();
        let window = WindowId::new(inner.next).expect("counter nonzero");
        inner.next += 1;
        let popup = HostPopupId::new(inner.next_popup).expect("counter nonzero");
        inner.next_popup += 1;
        inner.windows.insert(
            window,
            Slot {
                handle: None,
                raw_parent: None,
                root: None,
                view: None,
                mount_reserved: true,
                inbox: Rc::new(RefCell::new(Vec::new())),
                surface_bindings: Rc::new(RefCell::new(BTreeMap::new())),
                component_bounds: None,
                popup: Some(PopupSlotLink { popup, owner }),
                mounted_action: None,
                ready: false,
                pending_focus: None,
                scale_factor: 1.0,
                last_size: None,
                last_pos: None,
                close: CloseState::default(),
            },
        );
        inner.popups.insert(
            popup,
            PopupState {
                id: popup,
                window,
                owner,
                spec,
                placement: None,
                close_reason: None,
                became_active: false,
            },
        );
        inner.ops.push_back(Op::CreatePopup {
            id: window,
            popup,
            spec,
            mount,
        });
        popup
    }

    /// Queues outside-click dismissal for every transient popup owned by
    /// `owner`. The callback is installed only on owner windows; popup
    /// backend windows do not dismiss themselves through their own root.
    fn close_outside_host_popups(inner: &Rc<RefCell<Inner>>, owner: WindowId) {
        let popups: Vec<HostPopupId> = inner
            .borrow()
            .popups
            .values()
            .filter(|state| {
                state.owner == owner
                    && state.close_reason.is_none()
                    && state.spec.lifecycle.close_on_outside_click
            })
            .map(|state| state.id)
            .collect();
        for popup in popups {
            queue_host_popup_close(inner, popup, PopupCloseReason::OutsideClick);
        }
    }

    fn push_host_popup_event(
        inner: &Rc<RefCell<Inner>>,
        owner: WindowId,
        popup: HostPopupId,
        event: HostPopupEvent,
    ) {
        inner.borrow_mut().events.push_back(DriverEvent::Windowed {
            window: owner,
            event: WindowLifecycle::HostPopup { popup, event },
        });
    }

    fn queue_host_popup_close(
        inner: &Rc<RefCell<Inner>>,
        popup: HostPopupId,
        reason: PopupCloseReason,
    ) {
        let mut guard = inner.borrow_mut();
        let Some(state) = guard.popups.get_mut(&popup) else {
            return;
        };
        if state.close_reason.is_none() {
            state.close_reason = Some(reason);
            guard.ops.push_back(Op::ClosePopup { popup });
        }
    }

    struct PopupResolveError {
        anchor_gone: bool,
    }

    impl PopupResolveError {
        fn backend(_error: UiError) -> Self {
            Self { anchor_gone: false }
        }

        fn gone(_error: UiError) -> Self {
            Self { anchor_gone: true }
        }
    }

    fn intersect_or_empty(a: LogicalRect, b: LogicalRect) -> LogicalRect {
        let x = a.x.max(b.x);
        let y = a.y.max(b.y);
        let right = (a.x + a.width).min(b.x + b.width);
        let bottom = (a.y + a.height).min(b.y + b.height);
        LogicalRect {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }

    /// Owner frame source for popup placement. Production always uses the
    /// measured OS client geometry. This crate's unit tests may install an
    /// explicit virtual frame because gpui-test windows intentionally have
    /// no OS handle; the override is `cfg(test)` and cannot affect shipped
    /// driver behavior or serve as real-OS evidence.
    fn popup_owner_geometry(
        driver: &GpuiDriver,
        owner: WindowId,
    ) -> Result<capture::OsWindowGeometry, UiError> {
        #[cfg(test)]
        if let Some(geometry) = driver
            .inner
            .borrow()
            .popup_geometry_override
            .get(&owner)
            .copied()
        {
            return Ok(geometry);
        }
        driver.window_geometry(owner)
    }

    /// Applies popup ownership/placement through the OS backend. Unit tests
    /// run on gpui's in-memory window platform, where there is no HWND to
    /// own; the no-op is `cfg(test)` only and never substitutes for the real
    /// Windows lane's ownership evidence.
    #[cfg(test)]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the test seam must match the fallible production OS-backend signature"
    )]
    fn apply_owned_popup_backend(
        _owner: usize,
        _popup: usize,
        rect: PhysicalRect,
        _activation: PopupActivation,
    ) -> Result<PhysicalRect, UiError> {
        Ok(rect)
    }

    /// Applies popup ownership/placement through the OS backend.
    #[cfg(not(test))]
    fn apply_owned_popup_backend(
        owner: usize,
        popup: usize,
        rect: PhysicalRect,
        activation: PopupActivation,
    ) -> Result<PhysicalRect, UiError> {
        popup::apply_owned_popup(owner, popup, rect, activation)
    }

    /// Resolves the owner/anchor into a measured placement. This reads the
    /// owner client rect in physical screen pixels — the same measurement
    /// real input targeting uses — rather than deriving screen DPI from
    /// logical window bounds.
    fn resolve_popup_placement(
        driver: &GpuiDriver,
        spec: &HostPopupSpec,
    ) -> Result<(WindowId, PopupPlacement), PopupResolveError> {
        let owner = match validate_host_popup_spec(driver, spec) {
            Ok(owner) => owner,
            Err(error) => return Err(PopupResolveError::gone(error)),
        };
        let geometry = popup_owner_geometry(driver, owner).map_err(PopupResolveError::backend)?;
        let scale = geometry.scale_factor;
        let owner_clip = LogicalRect {
            x: 0.0,
            y: 0.0,
            width: f64::from(geometry.width) / scale,
            height: f64::from(geometry.height) / scale,
        };
        let (anchor, clip) = match spec.anchor {
            HostPopupAnchor::WindowRect { rect, .. } => (rect, Some(owner_clip)),
            HostPopupAnchor::SurfaceSlot { slot, rect } => {
                let state = driver.surface.anchor_state(slot).map_err(|error| {
                    let gone = matches!(
                        error,
                        ruviform_ui::SlotError::UnknownSlot
                            | ruviform_ui::SlotError::StaleGeneration
                            | ruviform_ui::SlotError::Released
                    );
                    let ui = UiError::host(format!("surface popup anchor unavailable: {error}"));
                    if gone {
                        PopupResolveError::gone(ui)
                    } else {
                        PopupResolveError::backend(ui)
                    }
                })?;
                if state.spec.window != owner {
                    return Err(PopupResolveError::gone(UiError::host(
                        "surface popup anchor changed owner window",
                    )));
                }
                let slot_rect = state.spec.geometry.rect;
                let local = rect.unwrap_or(LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: slot_rect.width,
                    height: slot_rect.height,
                });
                let anchor = LogicalRect {
                    x: slot_rect.x + local.x,
                    y: slot_rect.y + local.y,
                    width: local.width,
                    height: local.height,
                };
                let clip = if matches!(state.spec.visibility, SlotVisibility::Visible) {
                    let visible = state.clip.unwrap_or(owner_clip);
                    Some(intersect_or_empty(visible, owner_clip))
                } else {
                    Some(LogicalRect {
                        x: 0.0,
                        y: 0.0,
                        width: 0.0,
                        height: 0.0,
                    })
                };
                (anchor, clip)
            }
            _ => {
                return Err(PopupResolveError::backend(UiError::unsupported(
                    "host_popup",
                    "popup anchor kind is not implemented by this driver",
                )));
            }
        };
        let placement = place_host_popup(
            spec,
            PopupPlacementFrame {
                owner_physical_rect: PhysicalRect {
                    x: geometry.origin_x,
                    y: geometry.origin_y,
                    width: geometry.width,
                    height: geometry.height,
                },
                scale_factor: scale,
            },
            anchor,
            clip,
        )
        .map_err(|error| {
            PopupResolveError::backend(UiError::host(format!(
                "host popup placement failed: {error:?}"
            )))
        })?;
        Ok((owner, placement))
    }

    /// Borderless GPUI popup creation options. The initial logical rect is
    /// already the resolved placement; the physical rect is reapplied after
    /// the raw HWND exists because DPI is sampled at creation position.
    fn popup_options(spec: &HostPopupSpec, placement: PopupPlacement) -> WindowOptions {
        let rect = placement.logical_rect;
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(f32_f64(rect.x)), px(f32_f64(rect.y))),
                size: size(px(f32_f64(rect.width)), px(f32_f64(rect.height))),
            })),
            titlebar: None,
            focus: matches!(spec.activation, PopupActivation::Activate),
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: None,
            window_background: WindowBackgroundAppearance::Opaque,
            app_id: None,
            window_min_size: None,
            window_decorations: None,
            tabbing_identifier: None,
            ..WindowOptions::default()
        }
    }

    /// Opens the internal GPUI window for a host popup. All fallible
    /// anchor/DPI resolution happens before creation; failure retires the
    /// internal window through the normal popup terminal path.
    fn open_popup(
        inner: &Rc<RefCell<Inner>>,
        driver: &GpuiDriver,
        cx: &mut App,
        id: WindowId,
        popup: HostPopupId,
        spec: HostPopupSpec,
        mount: Box<ViewContent>,
    ) {
        let resolved = resolve_popup_placement(driver, &spec);
        let Ok((owner, placement)) = resolved else {
            queue_host_popup_close(inner, popup, PopupCloseReason::OpenFailed);
            apply_destroy(inner, id, cx);
            return;
        };
        if placement.anchor_visibility == PopupAnchorVisibility::FullyClipped
            && matches!(spec.clip, PopupClipPolicy::CloseWhenAnchorHidden)
        {
            queue_host_popup_close(inner, popup, PopupCloseReason::AnchorHidden);
            apply_destroy(inner, id, cx);
            return;
        }
        {
            let mut guard = inner.borrow_mut();
            if let Some(state) = guard.popups.get_mut(&popup) {
                state.owner = owner;
                state.placement = Some(placement);
            }
            if let Some(slot) = guard.windows.get_mut(&id) {
                slot.popup = Some(PopupSlotLink { popup, owner });
            }
        }

        let options = popup_options(&spec, placement);
        let inner2 = inner.clone();
        let driver2 = driver.clone();
        let inbox = inner
            .borrow()
            .windows
            .get(&id)
            .map_or_default(|s| s.inbox.clone());
        let created = cx.open_window(options, move |window, cx| {
            let scale = window.scale_factor();
            {
                let mut guard = inner2.borrow_mut();
                if let Some(slot) = guard.windows.get_mut(&id) {
                    slot.scale_factor = scale;
                    slot.raw_parent = capture_raw_parent(window);
                }
            }
            let (view, bounds) = mount_view(&inner2, &driver2, id, *mount, inbox, window, cx);
            let entity = cx.new(|cx| {
                AppRoot::new(id, view.clone().into(), inner2.clone(), driver2, window, cx)
            });
            {
                let mut guard = inner2.borrow_mut();
                if let Some(slot) = guard.windows.get_mut(&id) {
                    slot.root = Some(entity.clone());
                    slot.view = Some(view);
                    slot.mount_reserved = false;
                    slot.component_bounds = Some(bounds);
                }
            }
            entity
        });
        let inner = inner.clone();
        let driver = driver.clone();
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            let handle = created.await.ok().map(Into::into);
            let popup_backend = if handle.is_some() {
                let link = { inner.borrow().windows.get(&id).and_then(|slot| slot.popup) };
                link.map(|link| (link, apply_popup_open_backend(&inner, id, link)))
            } else {
                None
            };
            cx.update(|cx| {
                finish_open(&inner, id, handle, popup_backend, cx);
                flush_events(&inner, &driver);
            });
        })
        .detach();
    }

    /// Recomputes and applies placements for live popups owned by `owner`.
    /// Anchor loss and full clipping close through their typed lifecycle
    /// reasons; transient backend read failures leave the last good physical
    /// placement in place rather than producing a stale claimed position.
    fn sync_popups(inner: &Rc<RefCell<Inner>>, driver: &GpuiDriver, cx: &mut App, owner: WindowId) {
        let popups: Vec<(HostPopupId, WindowId, HostPopupSpec)> = inner
            .borrow()
            .popups
            .values()
            .filter(|state| state.owner == owner && state.close_reason.is_none())
            .map(|state| (state.id, state.window, state.spec))
            .collect();
        for (popup, window, spec) in popups {
            let (_, placement) = match resolve_popup_placement(driver, &spec) {
                Ok(resolved) => resolved,
                Err(error) => {
                    if error.anchor_gone {
                        queue_host_popup_close(inner, popup, PopupCloseReason::AnchorHidden);
                        apply_destroy(inner, window, cx);
                    }
                    continue;
                }
            };
            if placement.anchor_visibility == PopupAnchorVisibility::FullyClipped
                && matches!(spec.clip, PopupClipPolicy::CloseWhenAnchorHidden)
            {
                queue_host_popup_close(inner, popup, PopupCloseReason::AnchorHidden);
                apply_destroy(inner, window, cx);
                continue;
            }
            if !spec.lifecycle.follow_anchor {
                continue;
            }
            let (old, owner_raw, popup_raw, handle_open) = {
                let guard = inner.borrow();
                let state = guard.popups.get(&popup);
                let popup_slot = guard.windows.get(&window);
                let owner_slot = guard.windows.get(&owner);
                (
                    state.and_then(|state| state.placement),
                    owner_slot.and_then(|slot| slot.raw_parent),
                    popup_slot.and_then(|slot| slot.raw_parent),
                    popup_slot.is_some_and(|slot| slot.handle.is_some()),
                )
            };
            if !handle_open || old == Some(placement) {
                continue;
            }
            let (Some(owner_raw), Some(popup_raw)) = (owner_raw, popup_raw) else {
                continue;
            };
            if let Ok(measured) = apply_owned_popup_backend(
                owner_raw,
                popup_raw,
                placement.physical_rect,
                spec.activation,
            ) {
                let measured_placement = PopupPlacement {
                    physical_rect: measured,
                    ..placement
                };
                {
                    let mut guard = inner.borrow_mut();
                    if let Some(state) = guard.popups.get_mut(&popup) {
                        state.placement = Some(measured_placement);
                    }
                }
                push_host_popup_event(
                    inner,
                    owner,
                    popup,
                    HostPopupEvent::PlacementChanged {
                        placement: measured_placement,
                    },
                );
            }
        }
    }

    /// Applies a popup close op through the internal window destroy path.
    fn apply_close_popup(inner: &Rc<RefCell<Inner>>, popup: HostPopupId, cx: &mut App) {
        let window = inner.borrow().popups.get(&popup).map(|state| state.window);
        if let Some(window) = window {
            apply_destroy(inner, window, cx);
        }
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
        let popup_inner = inner.clone();
        let sub = cx.observe_keystrokes(move |event, window, cx| {
            if event.keystroke.key == "escape" {
                let popup = {
                    let guard = popup_inner.borrow();
                    let handle = window.window_handle();
                    guard.windows.values().find_map(|slot| {
                        if slot.handle == Some(handle) && slot.popup.is_some() {
                            slot.popup.and_then(|link| {
                                guard.popups.get(&link.popup).and_then(|state| {
                                    state.spec.lifecycle.close_on_escape.then_some(link.popup)
                                })
                            })
                        } else {
                            None
                        }
                    })
                };
                if let Some(popup) = popup {
                    queue_host_popup_close(&popup_inner, popup, PopupCloseReason::Escape);
                }
                return;
            }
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
            if let Op::Resize { id, .. }
            | Op::UpdateView { id, .. }
            | Op::InvalidateNativeSlots { id } = &op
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

    /// Queues the user/programmatic close request and applies its
    /// default approval on the next drain when no observer answers.
    fn apply_request_close(
        inner: &Rc<RefCell<Inner>>,
        driver: &GpuiDriver,
        id: WindowId,
        cx: &mut App,
    ) {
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
            return;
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

    /// Delivers a queued event in the same App turn as its operation.
    /// Only pre-Ready windows and unmounted fixture roots need an inbox.
    fn apply_post_event(inner: &RefCell<Inner>, id: WindowId, event: Event, cx: &mut App) {
        let (view, root, inbox) = {
            let guard = inner.borrow();
            let Some(slot) = guard.windows.get(&id) else {
                return; // retired by sweep_destroyed or an earlier op
            };
            (
                slot.view.as_ref().filter(|_| slot.ready).cloned(),
                slot.root.clone(),
                slot.inbox.clone(),
            )
        };
        // No Inner borrow survives the entity update. The live host
        // consumes each event in op order; paint must not be the consumer
        // of a lossy queue for command receipts and projections.
        if let Some(view) = view {
            view.update(cx, |view, cx| view.deliver_posted_event(&event, cx));
            return;
        }
        // A bare fixture has no ViewHost; retain the same bounded
        // drop-oldest history as a not-yet-Ready mount.
        {
            let mut inbox = inbox.borrow_mut();
            if inbox.len() >= MAX_INBOX {
                inbox.remove(0);
            }
            inbox.push(event);
        }
        if let Some(root) = root {
            root.update(cx, |_, cx| cx.notify());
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
        #[cfg(windows)]
        inner.borrow().dock.refresh_dock_work_areas(cx);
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
                Op::CreatePopup {
                    id,
                    popup,
                    spec,
                    mount,
                } => {
                    open_popup(inner, driver, cx, id, popup, spec, mount);
                }
                Op::ClosePopup { popup } => apply_close_popup(inner, popup, cx),
                Op::SyncPopups { owner } => sync_popups(inner, driver, cx, owner),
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
                Op::InvalidateNativeSlots { id } => {
                    let view = inner.borrow().windows.get(&id).and_then(|s| s.view.clone());
                    if let Some(view) = view {
                        view.update(cx, |_, cx| cx.notify());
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
                Op::RequestClose { id } => apply_request_close(inner, driver, id, cx),
                Op::Destroy { id } => apply_destroy(inner, id, cx),
                Op::PostEvent { id, event } => {
                    apply_post_event(inner, id, *event, cx);
                }
                Op::Exit => cx.quit(),
            }
        }
        inner.borrow_mut().ops = pending;
        dock_drag::Router::repaint(inner, cx);
        // ResolveTarget must not see an incompletely mounted view.
        #[cfg(any(feature = "real-scenario", feature = "uitest"))]
        if inner
            .borrow()
            .windows
            .values()
            .filter(|slot| slot.popup.is_none())
            .all(|slot| slot.ready)
        {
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
        let intent_window = inner
            .borrow()
            .windows
            .get(&id)
            .and_then(|slot| slot.popup)
            .map_or(id, |link| link.owner);
        let sink = IntentSink {
            inner: inner.clone(),
            window: intent_window,
            mounted_window: (intent_window == id).then_some(id),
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
        let outside_host_popups = {
            let is_owner_window = inner
                .borrow()
                .windows
                .get(&id)
                .is_some_and(|slot| slot.popup.is_none());
            is_owner_window.then(|| {
                let inner = inner.clone();
                Rc::new(move || close_outside_host_popups(&inner, id)) as Rc<dyn Fn()>
            })
        };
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
                    outside_host_popups,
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
        #[cfg(windows)]
        let options = {
            let pin = inner.borrow().dock.pinned_display(id);
            if let Some(pin) = pin {
                let Some(display_id) = pin.current_display(cx) else {
                    retire(inner, id);
                    return;
                };
                WindowOptions {
                    display_id: Some(display_id),
                    ..options
                }
            } else {
                options
            }
        };
        let inner2 = inner.clone();
        let driver2 = driver.clone();
        let inbox = inner
            .borrow()
            .windows
            .get(&id)
            .map_or_default(|s| s.inbox.clone());
        let title = spec.title.clone();
        #[cfg(windows)]
        let requested = size(
            px(f32_u(spec.logical_size.width)),
            px(f32_u(spec.logical_size.height)),
        );
        let build_root = move |window: &mut Window, cx: &mut App| {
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
                    slot.mount_reserved = false;
                    slot.component_bounds = component_bounds;
                }
            }
            entity
        };
        #[cfg(windows)]
        let created = cx.open_window_with_client_size(options, requested, build_root);
        #[cfg(not(windows))]
        let created = cx.open_window(options, build_root);
        // GPUI 0.3 schedules creation on its foreground executor. No
        // RefCell borrow may survive this await or a handle update.
        let inner = inner.clone();
        let driver = driver.clone();
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            let handle = created.await.ok().map(Into::into);
            cx.update(|cx| {
                finish_open(&inner, id, handle, None, cx);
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

    /// Applies the host-owned popup's owner, z-order, placement, and
    /// activation policy after its backing GPUI window exists.
    fn apply_popup_open_backend(
        inner: &Rc<RefCell<Inner>>,
        id: WindowId,
        link: PopupSlotLink,
    ) -> Result<PhysicalRect, UiError> {
        let prepared = {
            let guard = inner.borrow();
            let popup_state = guard.popups.get(&link.popup);
            let placement = popup_state.and_then(|state| state.placement);
            let activation = popup_state.map(|state| state.spec.activation);
            let owner_raw = guard
                .windows
                .get(&link.owner)
                .and_then(|slot| slot.raw_parent);
            let popup_raw = guard.windows.get(&id).and_then(|slot| slot.raw_parent);
            (placement, owner_raw, popup_raw, activation)
        };
        #[cfg(test)]
        let prepared = {
            let (placement, owner_raw, popup_raw, activation) = prepared;
            (
                placement,
                owner_raw.or(Some(1)),
                popup_raw.or(Some(1)),
                activation,
            )
        };
        match prepared {
            (Some(placement), Some(owner_raw), Some(popup_raw), Some(activation)) => {
                apply_owned_popup_backend(owner_raw, popup_raw, placement.physical_rect, activation)
            }
            _ => Err(UiError::host("host popup handles are not available")),
        }
    }

    fn finish_open(
        inner: &Rc<RefCell<Inner>>,
        id: WindowId,
        handle: Option<AnyWindowHandle>,
        popup_backend: Option<(PopupSlotLink, Result<PhysicalRect, UiError>)>,
        cx: &mut App,
    ) {
        let Some(handle) = handle else {
            let popup = {
                inner
                    .borrow()
                    .windows
                    .get(&id)
                    .and_then(|slot| slot.popup)
                    .map(|link| link.popup)
            };
            if let Some(popup) = popup {
                queue_host_popup_close(inner, popup, PopupCloseReason::OpenFailed);
            }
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
        if let Some((link, result)) = popup_backend {
            if result.is_err() {
                queue_host_popup_close(inner, link.popup, PopupCloseReason::OpenFailed);
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                retire(inner, id);
                return;
            }
            if let Ok(measured) = result {
                let mut guard = inner.borrow_mut();
                if let Some(state) = guard.popups.get_mut(&link.popup)
                    && let Some(placement) = state.placement.as_mut()
                {
                    placement.physical_rect = measured;
                }
            }
        }
        let ready = inner.clone();
        if handle
            .update(cx, |_, window, cx| {
                {
                    let mut guard = inner.borrow_mut();
                    if let Some(slot) = guard.windows.get_mut(&id) {
                        slot.handle = Some(handle);
                        if let Some(link) = slot.popup {
                            if let Some(placement) = guard
                                .popups
                                .get(&link.popup)
                                .and_then(|state| state.placement)
                            {
                                guard.events.push_back(DriverEvent::Windowed {
                                    window: link.owner,
                                    event: WindowLifecycle::HostPopup {
                                        popup: link.popup,
                                        event: HostPopupEvent::Opened { placement },
                                    },
                                });
                            }
                        } else {
                            guard.events.push_back(DriverEvent::Windowed {
                                window: id,
                                event: WindowLifecycle::Created,
                            });
                        }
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
                        if slot.popup.is_none() {
                            guard.events.push_back(DriverEvent::Windowed {
                                window: id,
                                event: WindowLifecycle::Ready,
                            });
                        }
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

        fn post_fixture_events(driver: &mut GpuiDriver, id: WindowId, seqs: std::ops::Range<u64>) {
            for seq in seqs {
                driver.post_event(
                    id,
                    &Event::Notify {
                        seq,
                        data: serde_json::Value::Null,
                    },
                );
            }
        }

        fn assert_fixture_inbox(driver: &GpuiDriver, id: WindowId, wanted: std::ops::Range<u64>) {
            let inner = driver.inner.borrow();
            let inbox = inner.windows[&id].inbox.borrow();
            assert_eq!(inbox.len(), MAX_INBOX);
            let sequences = inbox
                .iter()
                .map(|event| match event {
                    Event::Notify { seq, .. } => *seq,
                    _ => panic!("unexpected fixture event"),
                })
                .collect::<Vec<_>>();
            assert_eq!(sequences, wanted.collect::<Vec<_>>());
        }

        #[test]
        fn pre_ready_and_plain_fixture_backlogs_stay_bounded() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let id = driver.create_window(&WindowSpec::default()).unwrap();
            assert!(!driver.inner.borrow().windows[&id].ready);
            post_fixture_events(&mut driver, id, 0..40);
            assert_fixture_inbox(&driver, id, 24..40);

            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.inner.borrow().windows[&id].ready);
            post_fixture_events(&mut driver, id, 40..80);
            driver.settle_turn(&mut cx, |_, _| {});
            assert_fixture_inbox(&driver, id, 64..80);

            driver.destroy_window(id).unwrap();
            post_fixture_events(&mut driver, id, 80..120);
            driver.settle_turn(&mut cx, |_, _| {});
            assert!(!driver.inner.borrow().windows.contains_key(&id));
            assert_eq!(driver.windows(), [] as [WindowId; 0]);
        }

        #[test]
        fn failed_open_retires_once_and_never_issues_ready() {
            let cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let id = driver.create_window(&WindowSpec::default()).unwrap();
            driver.inner.borrow_mut().ops.clear();
            cx.update(|app| {
                finish_open(&driver.inner, id, None, None, app);
                finish_open(&driver.inner, id, None, None, app);
            });
            let state = driver.inner.borrow();
            assert!(state.windows.is_empty());
            assert_eq!(state.events.len(), 1);
            assert!(matches!(state.events.front(),
                Some(DriverEvent::Windowed { window, event: WindowLifecycle::Destroyed }) if *window == id));
        }
    }

    #[cfg(all(test, feature = "gpui-test"))]
    mod host_popup_tests {
        use super::*;
        use gpui::TestAppContext;
        use ruviform_ui::dock::ViewInstanceId;
        use ruviform_ui::view::{
            A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, PanelSpec,
            ViewHost, ViewSpec,
        };
        use ruviform_ui::{
            HostPopupAnchor, LogicalRect, LogicalSize, PhysicalRect, PopupActivation,
            PopupAnchorPoint, PopupGravity, PopupOffset, PopupTransientLifecycle,
        };

        fn empty_mount(id: u64) -> ViewMount {
            let mut host = ViewHost::new(
                ViewInstanceId::new(id).expect("nonzero"),
                AttachEpoch::new(1),
            );
            host.mount(ViewSpec {
                root: ComponentSpec::Panel(PanelSpec {
                    key: ComponentKey(format!("popup-root-{id}")),
                    title: None,
                    children: vec![],
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                }),
            })
            .expect("mount empty popup view");
            host.drain_events();
            ViewMount { host, theme: None }
        }

        fn open_owner(driver: &mut GpuiDriver, cx: &mut TestAppContext) -> WindowId {
            let owner = driver
                .create_window(&WindowSpec::default())
                .expect("reserve owner");
            driver.settle_turn(cx, |_, _| {});
            driver.inner.borrow_mut().popup_geometry_override.insert(
                owner,
                capture::OsWindowGeometry {
                    origin_x: 100,
                    origin_y: 200,
                    width: 600,
                    height: 450,
                    scale_factor: 1.0,
                },
            );
            owner
        }

        fn popup_spec(owner: WindowId) -> HostPopupSpec {
            HostPopupSpec {
                anchor: HostPopupAnchor::WindowRect {
                    window: owner,
                    rect: LogicalRect {
                        x: 10.0,
                        y: 20.0,
                        width: 40.0,
                        height: 10.0,
                    },
                },
                size: LogicalSize {
                    width: 100,
                    height: 50,
                },
                anchor_point: PopupAnchorPoint::Bottom,
                gravity: PopupGravity::Bottom,
                offset: PopupOffset { x: 0.0, y: 0.0 },
                activation: PopupActivation::Activate,
                owner_scope: PopupOwnerScope::SameProcessOwnerWindow,
                clip: PopupClipPolicy::CloseWhenAnchorHidden,
                lifecycle: PopupTransientLifecycle::menu(),
            }
        }

        #[test]
        fn dock_desktop_accepts_the_owner_but_not_its_host_popup_as_a_client() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let owner = open_owner(&mut driver, &mut cx);
            let popup = driver
                .open_host_popup(popup_spec(owner), empty_mount(901))
                .unwrap();
            let geometry = driver.inner.borrow().popup_geometry_override[&owner];
            let mut desktop = crate::DockDesktop {
                clients: BTreeMap::from([(owner, geometry)]),
                work_areas: vec![],
                floating: None,
            };
            driver
                .set_dock_desktop(Some(desktop.clone()))
                .expect("popup reservation must not block a ready owner");

            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.host_popup_placement(popup).is_some());
            assert_eq!(driver.windows(), [owner]);
            driver
                .set_dock_desktop(Some(desktop.clone()))
                .expect("open popup must not block the owner");

            let backing = driver.inner.borrow().popups[&popup].window;
            desktop.clients.insert(
                backing,
                capture::OsWindowGeometry {
                    origin_x: 800,
                    ..geometry
                },
            );
            assert!(driver.set_dock_desktop(Some(desktop)).is_err());
        }

        #[test]
        fn host_popup_opens_and_closes_with_owner_scoped_events() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let owner = open_owner(&mut driver, &mut cx);
            let popup = driver
                .open_host_popup(popup_spec(owner), empty_mount(901))
                .expect("open host popup");
            let events = Rc::new(RefCell::new(Vec::new()));
            let seen = events.clone();
            driver.settle_turn(&mut cx, move |event, _| {
                seen.borrow_mut().push(event);
            });

            assert_eq!(driver.windows(), vec![owner]);
            assert!(driver.host_popup_placement(popup).is_some());
            assert!(events.borrow().iter().any(|event| matches!(
                event,
                DriverEvent::Windowed {
                    window,
                    event: WindowLifecycle::HostPopup {
                        popup: id,
                        event: HostPopupEvent::Opened { placement },
                    },
                } if *window == owner
                    && *id == popup
                    && placement.physical_rect
                        == PhysicalRect {
                            x: 80,
                            y: 230,
                            width: 100,
                            height: 50,
                        }
            )));

            driver.close_host_popup(popup).expect("close popup");
            let events = Rc::new(RefCell::new(Vec::new()));
            let seen = events.clone();
            driver.settle_turn(&mut cx, move |event, _| {
                seen.borrow_mut().push(event);
            });
            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.host_popup_placement(popup).is_none());
            assert!(events.borrow().iter().any(|event| matches!(
                event,
                DriverEvent::Windowed {
                    window,
                    event: WindowLifecycle::HostPopup {
                        popup: id,
                        event: HostPopupEvent::Closed {
                            reason: PopupCloseReason::Explicit,
                        },
                    },
                } if *window == owner && *id == popup
            )));
        }

        #[test]
        fn owner_destroy_closes_popup_before_owner_destroyed() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let owner = open_owner(&mut driver, &mut cx);
            let popup = driver
                .open_host_popup(popup_spec(owner), empty_mount(902))
                .expect("open host popup");
            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.host_popup_placement(popup).is_some());

            driver.destroy_window(owner).expect("destroy owner");
            let events = Rc::new(RefCell::new(Vec::new()));
            let seen = events.clone();
            driver.settle_turn(&mut cx, move |event, _| {
                seen.borrow_mut().push(event);
            });
            driver.settle_turn(&mut cx, |_, _| {});
            let events = events.borrow();
            let closed = events.iter().position(|event| {
                matches!(
                    event,
                    DriverEvent::Windowed {
                        window,
                        event: WindowLifecycle::HostPopup {
                            popup: id,
                            event: HostPopupEvent::Closed {
                                reason: PopupCloseReason::OwnerDestroyed,
                            },
                        },
                    } if *window == owner && *id == popup
                )
            });
            let destroyed = events.iter().position(|event| {
                matches!(
                    event,
                    DriverEvent::Windowed {
                        window,
                        event: WindowLifecycle::Destroyed,
                    } if *window == owner
                )
            });
            assert!(closed.is_some(), "popup close event missing: {events:?}");
            assert!(destroyed.is_some(), "owner destroyed missing: {events:?}");
            assert!(closed < destroyed);
        }

        #[test]
        fn hidden_surface_anchor_closes_popup_instead_of_leaving_stale_anchor() {
            let mut cx = TestAppContext::single();
            let mut driver = GpuiDriver::new();
            let owner = open_owner(&mut driver, &mut cx);
            let surface = driver.surface.clone();
            let slot_spec = ruviform_ui::SlotSpec {
                window: owner,
                view: ViewInstanceId::new(910).expect("nonzero"),
                geometry: ruviform_ui::SlotGeometry {
                    rect: LogicalRect {
                        x: 10.0,
                        y: 20.0,
                        width: 40.0,
                        height: 10.0,
                    },
                    scale_factor: 1.0,
                },
                visibility: SlotVisibility::Visible,
                capabilities: ruviform_ui::SlotCapabilities {
                    hide_show: ruviform_ui::Support::Supported,
                    ..ruviform_ui::SlotCapabilities::default()
                },
            };
            #[cfg(target_os = "windows")]
            let slot = surface
                .declare_slot(slot_spec)
                .expect("declare surface slot");
            #[cfg(not(target_os = "windows"))]
            let slot = {
                assert_eq!(
                    surface.declare_slot(slot_spec),
                    Err(ruviform_ui::SlotError::Unsupported)
                );
                // Exercise the same popup lifecycle using only a logical anchor.
                // Do not promote this to native-surface support on this target.
                surface
                    .declare_popup_model_slot(slot_spec)
                    .expect("register logical popup anchor")
            };
            let mut spec = popup_spec(owner);
            spec.anchor = HostPopupAnchor::SurfaceSlot { slot, rect: None };
            let popup = driver
                .open_host_popup(spec, empty_mount(903))
                .expect("open surface popup");
            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.host_popup_placement(popup).is_some());

            surface
                .set_visibility(slot, SlotVisibility::Hidden)
                .expect("hide surface");
            let events = Rc::new(RefCell::new(Vec::new()));
            let seen = events.clone();
            driver.settle_turn(&mut cx, move |event, _| {
                seen.borrow_mut().push(event);
            });
            driver.settle_turn(&mut cx, |_, _| {});
            assert!(driver.host_popup_placement(popup).is_none());
            assert!(events.borrow().iter().any(|event| matches!(
                event,
                DriverEvent::Windowed {
                    window,
                    event: WindowLifecycle::HostPopup {
                        popup: id,
                        event: HostPopupEvent::Closed {
                            reason: PopupCloseReason::AnchorHidden,
                        },
                    },
                } if *window == owner && *id == popup
            )));
        }
    }

    /// Applies a destroy op inside `App` context: removes the OS
    /// window; the resulting `on_window_closed` (or the next
    /// `sweep_destroyed`) then retires the slot and emits
    /// `Destroyed`. If the handle update fails the window is
    /// already gone — retire inline.
    fn apply_destroy(inner: &Rc<RefCell<Inner>>, id: WindowId, cx: &mut App) {
        // Owned popups must not outlive their owner. Close them before the
        // owner so focus restoration and typed close events still have a
        // live owner handle to refer to.
        let dependents: Vec<WindowId> = {
            let guard = inner.borrow();
            if guard
                .windows
                .get(&id)
                .is_some_and(|slot| slot.popup.is_none())
            {
                guard
                    .popups
                    .values()
                    .filter(|state| state.owner == id)
                    .map(|state| state.window)
                    .collect()
            } else {
                Vec::new()
            }
        };
        for dependent in dependents {
            let popup = {
                inner
                    .borrow()
                    .windows
                    .get(&dependent)
                    .and_then(|slot| slot.popup)
                    .map(|link| link.popup)
            };
            if let Some(popup) = popup {
                queue_host_popup_close(inner, popup, PopupCloseReason::OwnerDestroyed);
            }
            apply_destroy(inner, dependent, cx);
        }

        let handle = inner.borrow().windows.get(&id).and_then(|slot| slot.handle);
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
        let Some(slot) = guard.windows.remove(&id) else {
            return;
        };
        if let Some(active) = &mut guard.active_local_dialog {
            active.retire(id, LocalDialogError::WindowUnavailable);
        }
        guard.dock.remove(id);
        guard.destroyed.insert(id);
        if let Some(link) = slot.popup {
            // Popup backend windows are internal. Their terminal lifecycle
            // is a typed `HostPopupEvent::Closed` on the owner, never a
            // synthetic owner-window `Destroyed` and never a consumer-visible
            // window id.
            if let Some(state) = guard.popups.remove(&link.popup) {
                let reason = state.close_reason.unwrap_or(PopupCloseReason::Backend);
                guard.events.push_back(DriverEvent::Windowed {
                    window: link.owner,
                    event: WindowLifecycle::HostPopup {
                        popup: link.popup,
                        event: HostPopupEvent::Closed { reason },
                    },
                });
            }
            return;
        }

        // Backend teardown can destroy owned popup HWNDs together with the
        // owner before their individual GPUI close callbacks have run.
        // Retire those internal windows here so no popup lifecycle outlives
        // its owner in driver state.
        let dependents: Vec<(HostPopupId, WindowId, WindowId, Option<PopupCloseReason>)> = guard
            .popups
            .values()
            .filter(|state| state.owner == id)
            .map(|state| (state.id, state.window, state.owner, state.close_reason))
            .collect();
        for (popup, popup_window, owner, close_reason) in dependents {
            if guard.windows.remove(&popup_window).is_some() {
                guard.dock.remove(popup_window);
                guard.destroyed.insert(popup_window);
            }
            if guard.popups.remove(&popup).is_some() {
                guard.events.push_back(DriverEvent::Windowed {
                    window: owner,
                    event: WindowLifecycle::HostPopup {
                        popup,
                        event: HostPopupEvent::Closed {
                            reason: close_reason.unwrap_or(PopupCloseReason::OwnerDestroyed),
                        },
                    },
                });
            }
        }
        guard.events.push_back(DriverEvent::Windowed {
            window: id,
            event: WindowLifecycle::Destroyed,
        });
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
        let (scale, size, pos, is_popup) = {
            let mut guard = inner.borrow_mut();
            let Some(slot) = guard.windows.get_mut(&id) else {
                return;
            };
            let is_popup = slot.popup.is_some();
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
            (scale, size, pos, is_popup)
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
        if !is_popup
            && (scale.is_some() || size.is_some() || pos.is_some())
            && guard
                .popups
                .values()
                .any(|state| state.owner == id && state.close_reason.is_none())
        {
            guard.ops.push_back(Op::SyncPopups { owner: id });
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
                    let mut close_popup = None;
                    {
                        let mut guard = this.inner.borrow_mut();
                        if let Some(link) =
                            guard.windows.get(&this.rvf_id).and_then(|slot| slot.popup)
                        {
                            if let Some(state) = guard.popups.get_mut(&link.popup) {
                                if active {
                                    state.became_active = true;
                                }
                                if !active
                                    && state.became_active
                                    && state.spec.lifecycle.close_on_outside_click
                                    && state.close_reason.is_none()
                                {
                                    close_popup = Some(link.popup);
                                }
                            }
                            guard.events.push_back(DriverEvent::Windowed {
                                window: link.owner,
                                event: WindowLifecycle::HostPopup {
                                    popup: link.popup,
                                    event: HostPopupEvent::FocusChanged { active },
                                },
                            });
                        } else {
                            guard.events.push_back(DriverEvent::Windowed {
                                window: this.rvf_id,
                                event: WindowLifecycle::Focused(active),
                            });
                        }
                    }
                    if let Some(popup) = close_popup {
                        queue_host_popup_close(&this.inner, popup, PopupCloseReason::OutsideClick);
                    }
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
    AppearanceThemes, DockPublishedPair, DockPublishedSource, FixedThemeTarget, GpuiDriver,
    ImagePortError, IntentSink, MountedAction, MountedImagePort, ViewMount, ViewMountPin,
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
    use ruviform_ui::dock::ViewInstanceId;
    use ruviform_ui::view::{
        A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState,
        PanelSpec, ViewHost, ViewSpec,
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
    fn update_view_queues_for_reserved_mount_but_rejects_plain_or_unknown_windows() {
        let mut driver = GpuiDriver::new();
        let mut epochs = AttachEpochAllocator::new();
        let view = ViewInstanceId::new(1).unwrap();
        let plain = driver.create_window(&WindowSpec::default()).unwrap();

        let host = ViewHost::new(view, epochs.mint());
        let driver_port: &mut dyn WindowDriver = &mut driver;
        assert!(matches!(
            driver_port.create_mounted_window(&WindowSpec::default(), host),
            Err(UiError::Host { .. })
        ));
        assert_eq!(driver_port.windows(), [plain]);
        assert!(matches!(
            driver_port.update_mounted_window(plain, panel_only()),
            Err(UiError::Unsupported { .. })
        ));

        let mut host = ViewHost::new(view, epochs.mint());
        host.mount(panel_only()).unwrap();
        let window = driver_port
            .create_mounted_window(&WindowSpec::default(), host)
            .unwrap();
        assert!(
            driver_port
                .update_mounted_window(window, panel_only())
                .is_ok()
        );
        assert!(matches!(
            driver.update_view(plain, panel_only()),
            Err(UiError::Unsupported { .. })
        ));
        let unknown = WindowId::new(u64::MAX).expect("nonzero");
        assert!(matches!(
            driver.update_view(unknown, panel_only()),
            Err(UiError::Host { .. })
        ));
    }
}
