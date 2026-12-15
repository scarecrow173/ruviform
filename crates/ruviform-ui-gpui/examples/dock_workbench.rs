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
//! Replay: `cargo test --locked -p ruviform-ui-gpui --features gpui-test --test dock_workbench`
//! Pixels (Linux Vulkan, no OS window):
//! `cargo test --locked -p ruviform-ui-gpui --features gpui-offscreen-test --test dock_workbench -- --ignored --test-threads=1`

#[path = "dock_workbench/app.rs"]
mod app;

use app::Workbench;
use ruviform_ui_gpui::GpuiDriver;
use std::time::Instant;

fn main() {
    let mut driver = GpuiDriver::new();
    let start = Instant::now();
    let app = Workbench::open(&mut driver, move || start.elapsed());
    driver.run(None, Workbench::handler(&app)).expect("GPUI");
}
