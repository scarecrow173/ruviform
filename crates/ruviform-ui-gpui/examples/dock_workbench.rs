//! Ordinary docked Views: same event handler as the headless workbench test.
//!
//! Run: `cargo run --locked -p ruviform-ui-gpui --features gpui --example dock_workbench`
//!
//! On Windows, start with no arguments. Drag any tab, for example Analyzer,
//! outside every Dock window and release it on a measured work area. Only
//! the release opens a floating window. Escape cancels. You can still reorder
//! tabs, drop on a pane's center to join it or on an edge to split it.
//!
//! Drag back into a main pane to re-dock, or close the floating window to
//! return all its views. Try "Raise gain" before moving Mixer and check the
//! value after returning it. "Float / dock Mixer" is an optional shortcut.
//! The last main view stays in place. Closing the main window exits.
//!
//! On EWMH X11, append `-- --cross-window` (also accepted on Windows).
//! X11 supports one scale-1 monitor with a zero desktop viewport. Keep all
//! clients exposed and non-overlapping for cross-window drags. Move windows
//! apart if needed. Other applications' occlusion cannot be detected.
//! A changed display, DPI, work area or unexpected Windows placement aborts
//! the move. Windows work areas with top/left insets or fractional logical
//! origins are unsupported.
//!
//! ## Windows placement check (#1683)
//!
//! Use a Windows 11 x64 interactive local session with Rust 1.100 MSVC and the
//! production feature only. Record revision, OS build, monitor/work rectangles
//! (physical screen pixels), scale, pointer release and observed outer/client
//! rectangles for the workbench HWNDs only. No synthesized input is required.
//! Start with just the main window. Drag a tab outside every window to
//! the work-area center and just inside each corner; re-dock between trials.
//! Check the actual monitor, single owner, retained state and close/re-dock.
//!
//! Example at 100%: a `960×640` client in a visible `962×672` frame needs
//! `2×32` extra pixels. On a work area `(1920,0)..(3840,1032)`, a drop at
//! `(2176,396)` requests that origin and a `480×320` client. Near the bottom
//! right the origin clamps to `(3358,680)` to fit the `482×352` frame.
//! Right/bottom edges themselves are outside the work area.
//! A maximized source hides its resize borders. The placement calculation
//! reserves its full non-client extent for the new, restored window.
//!
//! Read the visible frame origin with `DWMWA_EXTENDED_FRAME_BOUNDS` and the
//! client size with `GetClientRect`. The entire visible frame must fit in
//! the work area. On each axis the origin, client length and their sum
//! must each be within one physical pixel of the corresponding request
//! scaled by the target display's DPI. If the target's actual decoration
//! exceeds the space reserved from the source, a clipped move is rejected.
//!
//! Repeat with the left monitor removed or its scale/work area changed during
//! a gesture. A stale release must not move/duplicate the tab; a provisional
//! window must not survive a failed commit. Avoid other apps' windows and
//! taskbars. Record unavailable configurations or unobserved races as `NotRun`;
//! top/left taskbar offsets or fractional logical origins as `Unsupported`.
//!
//! Replay: `cargo test --locked -p ruviform-ui-gpui --features gpui-test --test dock_workbench`
//! Pixels (Linux Vulkan, no OS window):
//! `cargo test --locked -p ruviform-ui-gpui --features gpui-offscreen-test --test dock_workbench -- --ignored --test-threads=1`

#[path = "dock_workbench/app.rs"]
mod app;

use app::Workbench;
use ruviform_ui_gpui::GpuiDriver;
use std::time::Instant;

fn main() {
    let cross = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--cross-window");
    if cross && !cfg!(any(windows, target_os = "linux")) {
        eprintln!("Unsupported: --cross-window requires Windows or measured EWMH X11 clients");
        std::process::exit(2);
    }
    let mut driver = GpuiDriver::new();
    let start = Instant::now();
    let app = Workbench::open(&mut driver, move || start.elapsed());
    if cross && !cfg!(windows) {
        app.borrow_mut().enable_cross_window();
    }
    driver.run(None, Workbench::handler(&app)).expect("GPUI");
}
