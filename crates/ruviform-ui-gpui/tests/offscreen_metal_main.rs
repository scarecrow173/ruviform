#[cfg(target_os = "macos")]
mod offscreen;

#[cfg(target_os = "macos")]
fn main() {
    offscreen::check_single_frame();
    offscreen::live::check_live_input();
    offscreen::live::check_viewport_and_theme();
    println!("GPUI Metal offscreen: 3 checks passed");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("NotRun: offscreen_metal_main requires macOS");
}
