//! Shared non-cryptographic 64-bit finalizer for versioned deterministic DSP.

pub(crate) fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "only the top 53 bits enter the exact binary64 conversion"
)]
pub(crate) fn unit_f64(z: u64) -> f64 {
    (mix64(z) >> 11) as f64 * (1. / 9_007_199_254_740_992.)
}
