//! Test-only Windows input measurement primitives.
//!
//! This crate exists so the VST3/CLAP fixture editors and the plugin-dock
//! harness measure the same TSF boundary with one audited unsafe FFI
//! implementation. It is not a production runtime crate.

#[cfg(windows)]
mod ime_observability;
#[cfg(windows)]
mod tsf_probe;

#[cfg(windows)]
pub use ime_observability::measure_imm32_observability;
#[cfg(windows)]
pub use tsf_probe::{measure_empty_context_boundary, probe_window_context};
