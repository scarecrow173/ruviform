//! Ordinary docked Views: same event handler as the headless workbench test.
//!
//! Run: `cargo run --locked -p ruviform-ui-gpui --features gpui --example dock_workbench`
//!
//! Drag a splitter, reorder the tabs, or drop one on another pane. On Mixer,
//! press "Raise gain", then "Float / dock Mixer". Change the gain in the new
//! window; press that button again to return to Analyzer's group. Closing the
//! floating window also returns Mixer; closing the main window exits the demo.
//! This button is an explicit command, not a desktop drag or a native editor.
//!
//! Windows or EWMH X11: append `-- --cross-window` to the run command.
//! On Windows first float Mixer with its button. On X11 the measured
//! path supports one scale-1 monitor with a zero desktop viewport.
//! Arrange windows fully visible and
//! non-overlapping; this fixture cannot infer other apps covering them.
//! Wait for the exposed-client measurement message in the terminal,
//! then drag a tab to the other window. Secondary close returns all
//! remaining views to the main window. The last main view cannot leave.
//! Outside all clients, a release can float onto a uniquely measured work area.
//! If the display, DPI, work area or actual position changed, the provisional
//! window is discarded without moving the original tab. On Windows only,
//! top/left work-area insets and fractional GPUI logical origins are not
//! enabled for desktop drops. X11 uses the measured EWMH work area.
//!
//! ## Windows placement check (#1683)
//!
//! Use a Windows 11 x64 interactive local session with Rust 1.100 MSVC and the
//! production feature only. Record revision, OS build, monitor/work rectangles
//! (physical screen pixels), scale, pointer release and observed outer/client
//! rectangles for the workbench HWNDs only. No synthesized input is required.
//! Float Mixer with the button, give it +1 dB and leave both clients exposed
//! and separated. Drag a tab from the main window **outside every client** to
//! the work-area center and just inside each corner; re-dock between trials.
//! Check the actual monitor, single owner, retained state and close/re-dock.
//!
//! Example (not a measurement): a left screen at 150% with physical work
//! rectangle `(-1920,0)..(0,1020)` and GPUI logical origin `(-1280,0)`.
//! Releasing at `(-960,510)` requests `(-640,340)`, size `480×320` logical,
//! hence physical edges `(-960,510)..(-240,990)`. Near the lower right the
//! origin clamps to `(-480,360)` logical. At 100% on a primary screen with
//! work rectangle `(0,0)..(1920,1040)`, the same lower-right trial clamps
//! to `(1440,720)`. Right/bottom edges themselves are outside the work area.
//!
//! Compare placement, not title-bar pixels: on each axis subtract the client
//! length from the outer length. Add half that decoration (rounded down) to
//! the outer start, then add the client length for the other edge. These
//! normalized edges must be within the physical work area, each at most one
//! physical pixel from the requested edge scaled by that display's DPI.
//! The tolerance covers GPUI rounding, not fallback to a different monitor.
//!
//! Repeat with the left monitor removed or its scale/work area changed during
//! a gesture. A stale release must not move/duplicate the tab; a provisional
//! window must not survive a failed commit. Avoid other apps' windows and
//! taskbars. Record unavailable configurations or unobserved races as `NotRun`;
//! top/left taskbar offsets or fractional logical origins as `Unsupported`.
//! Without `--cross-window`, outside releases must not create any window.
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
    if cross {
        let probe = (!cfg!(target_os = "linux"))
            .then_some(|drv: &GpuiDriver, w| drv.window_geometry(w).ok());
        app.borrow_mut().enable_cross_window(probe);
    }
    driver.run(None, Workbench::handler(&app)).expect("GPUI");
}
