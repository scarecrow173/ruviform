//! Test-only RF #1242 sidecar. Successful acquisition is not certification.
#[cfg(any(windows, test))]
mod gpu;
#[cfg(any(windows, test))]
mod marker;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::run;

#[cfg(not(windows))]
pub fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    Err("NotRun: Windows interactive desktop required".into())
}
