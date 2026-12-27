//! Windows capture regression probe. Run on an idle interactive desktop:
//! `cargo run -p ruviform-ui-gpui --features gpui --example real_os_mouse_chord -- --inject`
//!
//! Moves the real pointer and injects buttons with `SendInput`. The second
//! window is an inert landing area outside the first, even if capture fails.
//! Exit 3 means input or desktop preconditions were unavailable.

#[cfg(not(windows))]
fn main() {
    eprintln!("Requires a Windows desktop");
    std::process::exit(3);
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    probe::run()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod probe {
    use std::cell::{Cell, RefCell};
    use std::process::ExitCode;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{
        App, BackgroundExecutor, Bounds, DispatchPhase, MouseButton, MouseCaptureLostEvent,
        MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Window, WindowBounds,
        WindowOptions, canvas, point, prelude::*, px, size,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use ruviform_ui_gpui::os_input;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetCapture, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN,
                MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
                MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP,
                MOUSEINPUT, SendInput, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1,
                VK_XBUTTON2,
            },
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::{
                GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
                WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
                WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
                WindowFromPoint,
            },
        },
    };

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Event {
        Down(MouseButton),
        Up { button: MouseButton, outside: bool },
        OutsideMove(Option<MouseButton>),
        Lost,
    }

    #[derive(Default, Debug)]
    struct Trace {
        messages: Vec<u32>,
        core: Vec<Event>,
    }

    thread_local! {
        static TRACE: RefCell<Trace> = RefCell::default();
    }

    unsafe extern "system" fn observe(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if matches!(
            msg,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_XBUTTONDOWN
                | WM_XBUTTONUP
                | WM_MOUSEMOVE
                | WM_CAPTURECHANGED
        ) {
            TRACE.with_borrow_mut(|t| t.messages.push(msg));
        }
        // SAFETY: Forward the original arguments once, with no trace borrow held.
        unsafe { DefSubclassProc(hwnd, msg, w, l) }
    }

    struct View {
        target: bool,
    }

    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let target = self.target;
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    if !target {
                        return;
                    }
                    let record = |phase, event| {
                        if phase == DispatchPhase::Bubble {
                            TRACE.with_borrow_mut(|t| t.core.push(event));
                        }
                    };
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, _| {
                        record(phase, Event::Down(e.button));
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
                        record(
                            phase,
                            Event::Up {
                                button: e.button,
                                outside: !bounds.contains(&e.position),
                            },
                        );
                    });
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, _| {
                        if !bounds.contains(&e.position) {
                            record(phase, Event::OutsideMove(e.pressed_button));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseCaptureLostEvent, phase, _, _| {
                        record(phase, Event::Lost);
                    });
                },
            )
            .size_full()
        }
    }

    fn open(
        cx: &mut App,
        target: bool,
        hwnd: Rc<Cell<HWND>>,
    ) -> impl Future<Output = bool> + use<> {
        let x = if target { 100. } else { 500. };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(x), px(120.)),
                size(px(300.), px(230.)),
            ))),
            focus: target,
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::Win32(raw) = handle.as_raw()
            {
                hwnd.set(raw.hwnd.get() as HWND);
            }
            cx.new(|_| View { target })
        });
        async move { opening.await.is_ok() }
    }

    fn button_input(button: MouseButton, down: bool) -> bool {
        let (press, release, data) = match button {
            MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            MouseButton::Navigate(direction) => (
                MOUSEEVENTF_XDOWN,
                MOUSEEVENTF_XUP,
                if direction == NavigationDirection::Back {
                    1
                } else {
                    2
                },
            ),
        };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: data,
                    dwFlags: if down { press } else { release },
                    ..Default::default()
                },
            },
        };
        // SAFETY: One initialized mouse input, with the native INPUT size.
        unsafe {
            SendInput(
                1,
                &raw const input,
                i32::try_from(size_of::<INPUT>()).unwrap(),
            ) == 1
        }
    }

    struct Driver {
        target: HWND,
        helper: HWND,
        timer: BackgroundExecutor,
        held: Vec<MouseButton>,
        initial: (i32, i32),
    }

    impl Drop for Driver {
        fn drop(&mut self) {
            for &button in &self.held {
                button_input(button, false);
            }
            let _ = os_input::move_to(self.initial.0, self.initial.1);
        }
    }

    #[derive(Debug)]
    enum Error {
        Blocked(&'static str),
        Failed(&'static str),
    }

    impl Driver {
        fn check(&self, expected: Option<Event>) -> Result<(), Error> {
            let trace = TRACE.take();
            let mut info = GUITHREADINFO {
                cbSize: u32::try_from(size_of::<GUITHREADINFO>()).unwrap(),
                ..Default::default()
            };
            // SAFETY: The driver runs on the window thread. info is writable and sized.
            let owner = unsafe {
                if GetGUIThreadInfo(
                    GetWindowThreadProcessId(self.target, std::ptr::null_mut()),
                    &raw mut info,
                ) == 0
                {
                    return Err(Error::Blocked("GetGUIThreadInfo"));
                }
                GetCapture()
            };
            let captured = !self.held.is_empty();
            println!(
                "expected={expected:?} held={:?} target={:?} capture={owner:?} gui={:?} {trace:?}",
                self.held, self.target, info.hwndCapture
            );
            let expected_owner = if captured {
                self.target
            } else {
                std::ptr::null_mut()
            };
            if owner != info.hwndCapture || owner != expected_owner {
                return Err(Error::Failed("unexpected capture owner"));
            }
            let final_up = !captured && matches!(expected, Some(Event::Up { .. }));
            let changes = trace
                .messages
                .iter()
                .filter(|&&msg| msg == WM_CAPTURECHANGED)
                .count();
            if changes != usize::from(final_up) {
                return Err(Error::Failed("unexpected WM_CAPTURECHANGED count"));
            }
            // Windows can send extra moves under a stationary cursor. Only
            // button transitions must be exactly once.
            let buttons = trace
                .messages
                .iter()
                .copied()
                .filter(|&msg| msg != WM_MOUSEMOVE && msg != WM_CAPTURECHANGED);
            let expected_msg = match expected {
                Some(Event::Down(MouseButton::Left)) => Some(WM_LBUTTONDOWN),
                Some(Event::Down(MouseButton::Right)) => Some(WM_RBUTTONDOWN),
                Some(Event::Down(MouseButton::Middle)) => Some(WM_MBUTTONDOWN),
                Some(Event::Down(MouseButton::Navigate(_))) => Some(WM_XBUTTONDOWN),
                Some(Event::Up { button, .. }) => Some(match button {
                    MouseButton::Left => WM_LBUTTONUP,
                    MouseButton::Right => WM_RBUTTONUP,
                    MouseButton::Middle => WM_MBUTTONUP,
                    MouseButton::Navigate(_) => WM_XBUTTONUP,
                }),
                _ => None,
            };
            if !buttons.eq(expected_msg) {
                return Err(Error::Failed("unexpected Win32 button sequence"));
            }
            if let Some(Event::OutsideMove(_)) = expected {
                if !trace.messages.contains(&WM_MOUSEMOVE)
                    || trace.core.is_empty()
                    || trace.core.iter().any(|&event| Some(event) != expected)
                {
                    return Err(Error::Failed("outside move missing or wrong held button"));
                }
            } else if trace.core != expected.as_slice() {
                return Err(Error::Failed("unexpected GPUI event sequence"));
            }
            Ok(())
        }

        async fn move_pointer(&self, outside: bool) -> Result<(), Error> {
            let destination = if outside { self.helper } else { self.target };
            let mut point = POINT { x: 100, y: 100 };
            // SAFETY: Query a client point on our own window and check what covers it.
            if unsafe {
                ClientToScreen(destination, &raw mut point) == 0
                    || WindowFromPoint(point) != destination
            } {
                return Err(Error::Blocked("destination obscured"));
            }
            os_input::move_to(point.x, point.y).map_err(|_| Error::Blocked("move injection"))?;
            self.timer.timer(Duration::from_millis(150)).await;
            if os_input::cursor_position().ok() != Some((point.x, point.y)) {
                return Err(Error::Blocked("cursor readback"));
            }
            self.check(outside.then(|| Event::OutsideMove(self.held.first().copied())))
        }

        async fn button(
            &mut self,
            button: MouseButton,
            down: bool,
            outside: bool,
        ) -> Result<(), Error> {
            let (x, y) = os_input::cursor_position().map_err(|_| Error::Blocked("cursor"))?;
            let destination = if outside { self.helper } else { self.target };
            // SAFETY: Only inject over the two test windows on an idle desktop.
            if unsafe {
                WindowFromPoint(POINT { x, y }) != destination
                    || GetForegroundWindow() != self.target
            } {
                return Err(Error::Blocked("pointer or foreground changed"));
            }
            if !button_input(button, down) {
                return Err(Error::Blocked("button injection"));
            }
            let event = if down {
                self.held.push(button);
                Event::Down(button)
            } else {
                self.held.retain(|&b| b != button);
                Event::Up { button, outside }
            };
            self.timer.timer(Duration::from_millis(150)).await;
            self.check(Some(event))
        }

        async fn exercise(&mut self) -> Result<(), Error> {
            use MouseButton::{Left, Middle, Navigate, Right};
            use NavigationDirection::{Back, Forward};

            self.timer.timer(Duration::from_millis(700)).await;
            // SAFETY: Install on the current thread's GPUI window for its lifetime.
            if unsafe { SetWindowSubclass(self.target, Some(observe), 1, 0) } == 0 {
                return Err(Error::Blocked("subclass installation"));
            }
            self.move_pointer(false).await?;
            self.button(Left, true, false).await?;
            self.move_pointer(true).await?;
            self.button(Left, false, true).await?;
            for (first, last) in [
                (Left, Right),
                (Right, Left),
                (Middle, Navigate(Back)),
                (Navigate(Forward), Middle),
            ] {
                self.move_pointer(false).await?;
                self.button(first, true, false).await?;
                self.button(last, true, false).await?;
                self.button(first, false, false).await?;
                self.move_pointer(true).await?;
                self.button(last, false, true).await?;
                self.move_pointer(false).await?;
                self.button(Left, true, false).await?;
                self.button(Left, false, false).await?;
            }
            Ok(())
        }
    }

    pub(super) fn run() -> ExitCode {
        if std::env::args().nth(1).as_deref() != Some("--inject") {
            eprintln!("Pass --inject on an idle Windows desktop");
            return ExitCode::from(3);
        }
        // SAFETY: Read-only check of the five physical mouse buttons.
        if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .any(|key| unsafe { GetAsyncKeyState(i32::from(key)) < 0 })
            || !os_input::preflight(os_input::PreflightScope::Pointer).effective
        {
            eprintln!("environment_blocked: mouse busy or injection ineffective");
            return ExitCode::from(3);
        }
        let result = Rc::new(Cell::new(3));
        let status = result.clone();
        gpui_platform::application().run(move |cx| {
            let target = Rc::new(Cell::new(std::ptr::null_mut()));
            let helper = Rc::new(Cell::new(std::ptr::null_mut()));
            let outside = open(cx, false, helper.clone());
            let inside = open(cx, true, target.clone());
            let timer = cx.background_executor().clone();
            cx.spawn(async move |cx| {
                if outside.await
                    && inside.await
                    && !target.get().is_null()
                    && !helper.get().is_null()
                    && let Ok(initial) = os_input::cursor_position()
                {
                    let mut driver = Driver {
                        target: target.get(),
                        helper: helper.get(),
                        timer,
                        held: Vec::new(),
                        initial,
                    };
                    status.set(match driver.exercise().await {
                        Ok(()) => {
                            println!("PASS");
                            0
                        }
                        Err(Error::Blocked(reason)) => {
                            eprintln!("environment_blocked: {reason}");
                            3
                        }
                        Err(Error::Failed(reason)) => {
                            eprintln!("FAIL: {reason}");
                            1
                        }
                    });
                } else {
                    eprintln!("environment_blocked: windows or cursor unavailable");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        ExitCode::from(result.get())
    }
}
