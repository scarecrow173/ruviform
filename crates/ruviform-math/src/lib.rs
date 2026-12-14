//! `ruviform-math` — numeric operations, vectors, SIMD kernels, CPU feature
//! detection, and numeric utilities for the Ruviform media foundation.
//!
//! This crate holds no media-specific concepts, I/O, or threads.
//!
//! No dependencies on other workspace crates. SIMD backends are private
//! implementation details of [`dsp`].
//!
//! Prepare a [`dsp::SimdToken`] before RT processing. Under their input
//! preconditions the production kernels are allocation-free and bounded by
//! buffer sizes. The hidden `simd_poc` module includes allocating test
//! helpers and is not part of that RT contract.
#[doc(hidden)]
pub mod simd_poc;

/// SIMD-dispatched DSP kernels — Issue #53 production dispatch layer.
/// See the module docs for the precision contract and RT guarantees.
pub mod dsp;

/// Returns the crate version string.
///
/// # Examples
///
/// ```
/// assert_ne!(ruviform_math::version(), "");
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_not_empty() {
        assert_ne!(version(), "");
    }
}
