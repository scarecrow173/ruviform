//! In-process toolkit input. A frame is a short-lived targeting ticket, not
//! an instruction to mutate a host or a claim that an action succeeded.
use super::GpuiObserver;
use crate::PaintedComponent;
use crate::painted::PaintedBoundsStore;
use gpui::{
    InputEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollDelta, ScrollEvent, point, px,
};
use ruviform_ui::{LogicalRect, WindowId, dock::PaintedDockLeaf, view::ComponentKey};
use ruviform_ui_test::{ScenarioError, ScenarioTarget, scenario::inspect::SemanticTree};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::{Rc, Weak},
};

/// One snapshot of the existing observer window. Logical coordinates are
/// relative to its client area. No OS focus, compositor, or pixel assertions.
/// Targeting is sealed to the original ledger and draw, not to mutable DTOs.
#[derive(Debug)]
pub struct SimulatedFrame {
    target: ScenarioTarget,
    ledger: Weak<RefCell<PaintedBoundsStore>>,
    serial: u64,
    consumed: Cell<bool>,
    /// Independent semantic projection (not an element tree).
    pub semantic: SemanticTree,
    /// Current renderer observations; non-targetable keys have no guessed bounds.
    pub components: BTreeMap<ComponentKey, PaintedComponent>,
    /// Non-empty logical bounds after the active content mask. No occlusion claim.
    pub clipped: BTreeMap<ComponentKey, LogicalRect>,
    /// Clipped header and pane rectangles of drag-enabled leaves.
    pub leaves: Vec<PaintedDockLeaf>,
    /// Cross-window destination highlight issued to the toolkit, not pixel proof.
    pub dock_highlight: Option<LogicalRect>,
    /// Clipped hit rectangles of enabled splitters, in paint order.
    pub splitters: Vec<(ComponentKey, LogicalRect)>,
    /// Feasible first-pane lengths for the same visible, interactive keys.
    pub splitter_ranges: BTreeMap<ComponentKey, ruviform_ui::view::SplitterRange>,
    /// Key for the focused component when the renderer has a keyed focus handle.
    pub focused: Option<ComponentKey>,
    /// Toolkit pointer capture, without a raw hitbox ID.
    pub captured: bool,
    /// Toolkit window activation, not OS foreground state.
    pub active: bool,
    /// Width and height in client logical pixels.
    pub viewport: [f64; 2],
}

impl SimulatedFrame {
    /// Target identity and generation used for this draw.
    #[must_use]
    pub const fn target(&self) -> &ScenarioTarget {
        &self.target
    }

    /// Render ledger counter, local to this window and session.
    #[must_use]
    pub const fn serial(&self) -> u64 {
        self.serial
    }
}

/// Window-local GPUI test events. A key stroke may include modifiers
/// (for example "shift-tab"). Text keys are not OS IME evidence.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum SimulatedInput {
    /// Send a left click to the current measured center of an enabled key.
    Click(ComponentKey),
    /// Send the two left click pairs with GPUI click counts 1 and 2.
    DoubleClick(ComponentKey),
    /// Press the primary mouse button at a logical client position.
    MouseDown {
        /// Horizontal coordinate.
        x: f64,
        /// Vertical coordinate.
        y: f64,
    },
    /// Move the pointer, optionally continuing a primary-button drag.
    MouseMove {
        /// Horizontal coordinate.
        x: f64,
        /// Vertical coordinate.
        y: f64,
        /// Whether the primary button is held.
        held: bool,
    },
    /// Release the primary mouse button.
    MouseUp {
        /// Horizontal coordinate.
        x: f64,
        /// Vertical coordinate.
        y: f64,
    },
    /// Continue an opted-in, captured dock gesture beyond the viewport.
    CapturedMove {
        /// X, logical relative to the capture client.
        x: f64,
        /// Y, logical relative to the capture client.
        y: f64,
    },
    /// Release the same captured gesture, without granting global input.
    CapturedUp {
        /// X, logical relative to the capture client.
        x: f64,
        /// Y, logical relative to the capture client.
        y: f64,
    },
    /// Scroll in logical pixels.
    Scroll {
        /// Horizontal coordinate.
        x: f64,
        /// Vertical coordinate.
        y: f64,
        /// Horizontal and vertical deltas.
        delta: [f32; 2],
    },
    /// Dispatch an accelerator or key via the current focus path.
    Key(String),
    /// Dispatch one printable text key without a semantic submit or OS IME.
    Character(char),
}

fn invalid(detail: impl std::fmt::Display) -> ScenarioError {
    ScenarioError::Driver(detail.to_string())
}

impl GpuiObserver {
    fn idle_window(&self, window: WindowId) -> Result<gpui::AnyWindowHandle, ScenarioError> {
        if !self.driver.inner.borrow().ops.is_empty() {
            return Err(invalid(
                "unapplied window operations; settle before targeting",
            ));
        }
        self.driver
            .window_of(window)
            .ok_or(ScenarioError::NoSuchWindow { window })
    }

    /// Deliver one already scheduled display tick to this test window.
    /// Returns false if nothing was scheduled. Does not refresh or advance time.
    ///
    /// # Errors
    /// Window operations are pending or the window is no longer live.
    pub fn simulate_scheduled_frame(&self, window: WindowId) -> Result<bool, ScenarioError> {
        let handle = self.idle_window(window)?;
        let target = self
            .cx
            .context()
            .platform()
            .window(handle)
            .ok_or(ScenarioError::NoSuchWindow { window })?;
        Ok(target.simulate_scheduled_frame())
    }

    /// Draw the current mounted view and collect a whole-view snapshot in
    /// the live session. Does not apply queued driver operations. Settle
    /// after mounting, updating and delivering receipts first.
    ///
    /// # Errors
    /// Unknown or stale view, queued operations, component-scoped target,
    /// or a failed draw/observation.
    pub fn inspect_frame(
        &mut self,
        target: &ScenarioTarget,
    ) -> Result<SimulatedFrame, ScenarioError> {
        let window = target.window;
        let handle = self.idle_window(window)?;
        let view = self.view(window)?;
        let (ledger, _) = self.driver.paint_store(window)?;
        self.cx
            .update_window(handle, |_, win, app| {
                check_identity(target, view.read(app).host())?;
                if target.component.is_some() {
                    return Err(invalid("a frame requires a whole-view target"));
                }
                win.refresh();
                win.draw(app).clear(app);
                let v = view.read(app);
                let size = win.viewport_size();
                Ok(SimulatedFrame {
                    target: target.clone(),
                    ledger: Rc::downgrade(&ledger),
                    serial: ledger.borrow().frame(),
                    consumed: Cell::new(false),
                    semantic: SemanticTree::read(v.host(), target)?,
                    components: self.driver.painted_components(window)?,
                    clipped: ledger
                        .borrow()
                        .entries()
                        .filter_map(|(key, entry)| entry.clipped.map(|rect| (key.clone(), rect)))
                        .collect(),
                    leaves: v.painted_dock_leaves(),
                    dock_highlight: v.painted_dock_highlight(),
                    splitters: v.painted_splitters(),
                    splitter_ranges: v.splitter_ranges(),
                    focused: v.observed_focus(win),
                    captured: win.captured_hitbox().is_some(),
                    active: win.is_window_active(),
                    viewport: [
                        f64::from(f32::from(size.width)),
                        f64::from(f32::from(size.height)),
                    ],
                })
            })
            .map_err(invalid)?
    }

    /// Send one operation through the GPUI test window's actual event
    /// handlers. Reinspect before the next operation. Use the regular
    /// observer settle, Intent and projection APIs to verify the effect:
    /// successful dispatch alone is not a successful action.
    ///
    /// # Errors
    /// Refuses a foreign, consumed, destroyed or stale frame, invalid
    /// client position/key, or unavailable component. No semantic fallback.
    pub fn simulate(
        &mut self,
        frame: &SimulatedFrame,
        input: SimulatedInput,
    ) -> Result<(), ScenarioError> {
        let window = frame.target.window;
        let handle = self.idle_window(window)?;
        let (ledger, _) = self.driver.paint_store(window)?;
        if !frame.ledger.ptr_eq(&Rc::downgrade(&ledger)) || frame.consumed.get() {
            return Err(invalid("foreign or consumed simulated frame"));
        }
        let view = self.view(window)?;
        self.cx
            .update_window(handle, |_, win, app| {
                check_identity(&frame.target, view.read(app).host())?;
                if ledger.borrow().frame() != frame.serial {
                    return Err(invalid("stale simulated frame"));
                }
                if matches!(
                    input,
                    SimulatedInput::CapturedMove { .. } | SimulatedInput::CapturedUp { .. }
                ) && !view.read(app).owns_desktop_capture(win)
                {
                    return Err(invalid("no live cross-window tab capture"));
                }
                frame.consumed.set(true);
                dispatch(input, win, app, |key| {
                    self.driver
                        .painted_input_target(window, key)
                        .map_err(invalid)?;
                    ledger
                        .borrow()
                        .entry(key)
                        .and_then(|entry| entry.clipped)
                        .ok_or_else(|| invalid("outside the active content mask"))
                })
            })
            .map_err(invalid)?
    }
}

fn check_identity(
    target: &ScenarioTarget,
    host: &ruviform_ui::view::ViewHost,
) -> Result<(), ScenarioError> {
    if host.view_id() != target.view {
        return Err(ScenarioError::NoSuchView {
            window: target.window,
            view: target.view,
        });
    }
    if host.attach_epoch() != target.attach_epoch {
        return Err(ScenarioError::StaleEpoch {
            expected: target.attach_epoch,
            got: host.attach_epoch(),
        });
    }
    if host.generation() != target.generation {
        return Err(ScenarioError::StaleGeneration {
            expected: target.generation,
            got: host.generation(),
        });
    }
    Ok(())
}

fn position(viewport: gpui::Size<Pixels>, x: f64, y: f64) -> Result<Point<Pixels>, ScenarioError> {
    #[expect(clippy::cast_possible_truncation)]
    let p = point(px(x as f32), px(y as f32));
    if x >= 0. && y >= 0. && p.x < viewport.width && p.y < viewport.height {
        Ok(p)
    } else {
        Err(invalid("point outside the logical viewport"))
    }
}

fn dispatch(
    input: SimulatedInput,
    win: &mut gpui::Window,
    app: &mut gpui::App,
    measured: impl Fn(&ComponentKey) -> Result<LogicalRect, ScenarioError>,
) -> Result<(), ScenarioError> {
    let viewport = win.viewport_size();
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    let down = |position, click_count| {
        MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        }
        .to_platform_input()
    };
    let up = |position, click_count| {
        MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        }
        .to_platform_input()
    };
    match input {
        SimulatedInput::Click(ref key) | SimulatedInput::DoubleClick(ref key) => {
            if win.captured_hitbox().is_some() {
                return Err(invalid("a gesture owns the pointer"));
            }
            let r = measured(key)?;
            let p = position(viewport, r.x + r.width * 0.5, r.y + r.height * 0.5)?;
            let clicks = if matches!(input, SimulatedInput::DoubleClick(_)) {
                2
            } else {
                1
            };
            for count in 1..=clicks {
                win.dispatch_event(down(p, count), app);
                win.dispatch_event(up(p, count), app);
            }
        }
        SimulatedInput::CapturedMove { x, y } => dispatch_captured(win, app, x, y, false)?,
        SimulatedInput::CapturedUp { x, y } => dispatch_captured(win, app, x, y, true)?,
        SimulatedInput::MouseDown { x, y } => {
            win.dispatch_event(down(position(viewport, x, y)?, 1), app);
        }
        SimulatedInput::MouseUp { x, y } => {
            win.dispatch_event(up(position(viewport, x, y)?, 1), app);
        }
        SimulatedInput::MouseMove { x, y, held } => {
            win.dispatch_event(
                MouseMoveEvent {
                    position: position(viewport, x, y)?,
                    modifiers,
                    pressed_button: held.then_some(button),
                }
                .to_platform_input(),
                app,
            );
        }
        SimulatedInput::Scroll {
            x,
            y,
            delta: [dx, dy],
        } => {
            if !dx.is_finite() || !dy.is_finite() {
                return Err(invalid("non-finite scroll delta"));
            }
            win.dispatch_event(
                ScrollEvent {
                    position: position(viewport, x, y)?,
                    modifiers,
                    delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: gpui::ScrollSource::Pointer,
                }
                .to_platform_input(),
                app,
            );
        }
        SimulatedInput::Key(key) => {
            let stroke = Keystroke::parse_with_os(&key, app.platform_info().os).map_err(invalid)?;
            win.dispatch_keystroke(stroke, app);
        }
        SimulatedInput::Character(ch) => {
            if ch.is_control() {
                return Err(invalid("expected a printable character"));
            }
            win.dispatch_keystroke(
                Keystroke {
                    modifiers,
                    key: ch.to_string(),
                    key_char: Some(ch.to_string()),
                },
                app,
            );
        }
    }
    Ok(())
}

fn dispatch_captured(
    win: &mut gpui::Window,
    app: &mut gpui::App,
    x: f64,
    y: f64,
    release: bool,
) -> Result<(), ScenarioError> {
    #[expect(clippy::cast_possible_truncation)]
    let (x, y) = (x as f32, y as f32);
    if !x.is_finite() || !y.is_finite() {
        return Err(invalid("invalid capture point"));
    }
    let position = point(px(x), px(y));
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    let input = if release {
        MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        }
        .to_platform_input()
    } else {
        MouseMoveEvent {
            position,
            modifiers,
            pressed_button: Some(button),
        }
        .to_platform_input()
    };
    win.dispatch_event(input, app);
    Ok(())
}
