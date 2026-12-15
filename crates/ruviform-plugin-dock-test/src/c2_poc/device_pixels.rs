//! C4-only, per-WGC-handler staging. Consumers can keep an arbitrary
//! immutable frame. Never modify a published copy, block, or skip a frame
//! to obtain a free slot. The audio callback does not touch this pool.
use std::sync::Arc;

const MAX_BYTES: usize = 1920 * 1080 * 4;

#[derive(Default)]
pub(crate) struct FrameCopies {
    // The sink and the UI may each pin a different image while we copy.
    slots: [Arc<Vec<u8>>; 3],
}

impl FrameCopies {
    pub(crate) fn copy(&mut self, pixels: &[u8]) -> Arc<Vec<u8>> {
        if pixels.len() <= MAX_BYTES {
            for slot in &mut self.slots {
                if let Some(bytes) = Arc::get_mut(slot) {
                    bytes.clear();
                    bytes.reserve_exact(pixels.len());
                    bytes.extend_from_slice(pixels);
                    return Arc::clone(slot);
                }
            }
        }
        // Over-profile captures and long-lived readers retain the original path.
        Arc::new(pixels.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_frames_survive_resize_and_exhaustion_without_truncation_or_stale_tail() {
        let mut copies = FrameCopies::default();
        let first = copies.copy(&[1; 32]);
        let second = copies.copy(&[2; 16]);
        let third = copies.copy(&[3; 32]);
        let overflow = copies.copy(&[4; 24]);
        assert_eq!(&**overflow, &[4; 24]);
        assert!(copies.slots.iter().all(|s| !Arc::ptr_eq(&overflow, s)));
        let ptr = first.as_ptr();
        drop(first);
        let smaller = copies.copy(&[5; 8]);
        assert_eq!(smaller.as_ptr(), ptr);
        assert_eq!(&**smaller, &[5; 8]);
        drop(smaller);
        let bigger = copies.copy(&[6; 32]);
        assert_eq!(bigger.as_ptr(), ptr);
        assert_eq!(&**bigger, &[6; 32]);
        assert_eq!(&**second, &[2; 16]);
        assert_eq!(&**third, &[3; 32]);
        assert_eq!(&**overflow, &[4; 24]);
    }

    #[test]
    fn alternating_full_hd_reuses_staging_and_does_not_retain_oversized_storage() {
        let mut copies = FrameCopies::default();
        let pixels = vec![7; MAX_BYTES + 4];
        let first = copies.copy(&pixels[..MAX_BYTES]);
        let ptr = first.as_ptr();
        drop(first);
        for len in [1904 * 1068 * 4, MAX_BYTES, 1904 * 1068 * 4] {
            let frame = copies.copy(&pixels[..len]);
            assert_eq!(frame.as_ptr(), ptr);
            assert_eq!(frame.len(), len);
        }
        let large = copies.copy(&pixels);
        assert_eq!(large.len(), MAX_BYTES + 4);
        assert!(copies.slots.iter().all(|s| !Arc::ptr_eq(&large, s)));
    }
}
