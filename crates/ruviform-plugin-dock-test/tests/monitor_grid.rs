//! Portable controls for the pixel-grid part of the native monitor test.
//! Uses padded stride, non-client offsets and alternating 4×2 cells.
#[path = "../src/c2_poc/monitor_grid.rs"]
mod grid;

#[test]
fn resolves_all_subcell_offsets() {
    const S: usize = 192 * 4 + 16;
    let mut img = vec![111u8; S * 96];
    for row in 0..16 {
        for col in 0..128 {
            let start = S * (row + 44) + 4 * (col + 23);
            img[start..start + 3].fill(if (col / 4 + row / 2) % 2 == 0 { 255 } else { 0 });
        }
    }
    for x in 21..=24 {
        for y in 43..=44 {
            assert_eq!(grid::locate(&img, S, (x, y)), Some((23, 44)));
        }
    }
    // Sample points still match; one non-centre pixel is mixed.
    img[S * 44 + 4 * 23] = 99;
    assert_eq!(grid::locate(&img, S, (21, 43)), None);
}

#[test]
fn rejects_ambiguous_or_truncated_pixels() {
    let image = vec![255u8; 192 * 4 * 96];
    assert_eq!(grid::locate(&image, 192 * 4, (8, 8)), None);
    assert_eq!(grid::locate(&image, 0, (8, 8)), None);
    assert_eq!(grid::locate(&image, usize::MAX, (8, 8)), None);
    assert_eq!(grid::locate(&image[1..], 192 * 4, (64, 80)), None);
    assert_eq!(grid::locate(&image, 192 * 4, (usize::MAX, 80)), None);
}
