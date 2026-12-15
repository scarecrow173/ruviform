//! A CRC-valid sample at a cell centre is not a pixel origin: moving
//! the sample −2..+1 in X or −1..0 in Y can still decode the same token.
//! Require one unambiguous, unscaled 4×2 grid before mapping the pointer.
pub(super) fn locate(img: &[u8], stride: usize, hint: (usize, usize)) -> Option<(usize, usize)> {
    if stride < 192 * 4 || img.len() / stride < 96 || hint.0 > 64 || hint.1 > 80 {
        return None;
    }
    let tone = |x: usize, y: usize| {
        let offset = y * stride + x * 4;
        match &img[offset..offset + 3] {
            [0..=48, 0..=48, 0..=48] => Some(false),
            [207..=255, 207..=255, 207..=255] => Some(true),
            _ => None,
        }
    };
    let mut found = None;
    for y in hint.1..=(hint.1 + 1).min(80) {
        for x in hint.0.saturating_sub(1)..=(hint.0 + 2).min(64) {
            let exact = (0..256).all(|bit| {
                let left = x + 4 * (bit % 32);
                let top = y + 2 * (bit / 32);
                let Some(on) = tone(left, top) else {
                    return false;
                };
                (0..8).all(|i| tone(left + i % 4, top + i / 4) == Some(on))
            });
            if exact && found.replace((x, y)).is_some() {
                return None;
            }
        }
    }
    found
}
