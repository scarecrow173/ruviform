//! RF #1242 optical marker: 256 bits, LSB first, 4x2-pixel cells,
//! top-down BGRX, CRC-16/CCITT-FALSE over bytes 0..30.
#[derive(Clone, Copy, Default)]
pub(super) struct State {
    pub(super) window: usize,
    pub(super) generation: u16,
    pub(super) seq: u32,
    pub(super) kind: u8,
    pub(super) event: u32,
}

impl State {
    pub(super) fn pixels(self, pid: u32, qpc: i64) -> [u32; 128 * 16] {
        let mut data = [0_u8; 32];
        data[..4].copy_from_slice(&[0xa7, 0xd3, 1, self.kind]);
        data[4..8].copy_from_slice(&pid.to_le_bytes());
        // Windows uses only the low 32 bits for interoperable USER handles.
        data[8..12].copy_from_slice(&self.window.to_le_bytes()[..4]);
        data[12..14].copy_from_slice(&self.generation.to_le_bytes());
        data[14..18].copy_from_slice(&self.seq.to_le_bytes());
        data[18..22].copy_from_slice(&self.event.to_le_bytes());
        data[22..30].copy_from_slice(&qpc.to_le_bytes());
        let check = data[..30].iter().fold(0xffff_u16, |v, &b| {
            let initial = v ^ (u16::from(b) << 8);
            (0..8).fold(initial, |crc, _| {
                if crc & 0x8000 != 0 {
                    (crc << 1) ^ 0x1021
                } else {
                    crc << 1
                }
            })
        });
        data[30..].copy_from_slice(&check.to_le_bytes());
        let mut pixels = [0_u32; 128 * 16];
        for (y, row) in pixels.as_chunks_mut::<128>().0.iter_mut().enumerate() {
            for (x, cell) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let bit = y / 2 * 32 + x;
                if data[bit / 8] & (1 << (bit % 8)) != 0 {
                    cell.fill(0x00ff_ffff);
                }
            }
        }
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::State;

    #[test]
    fn matches_independent_desktop_decoder_vector() {
        let s = State {
            window: 845,
            generation: 7,
            seq: 257,
            kind: 3,
            event: 6,
        };
        let expected: [u8; 32] = [
            167, 211, 1, 3, 73, 0, 0, 0, 77, 3, 0, 0, 7, 0, 1, 1, 0, 0, 6, 0, 0, 0, 4, 3, 2, 1, 0,
            0, 0, 0, 180, 120,
        ];
        for (index, pixel) in s.pixels(73, 0x0102_0304).iter().enumerate() {
            let bit = index / 256 * 32 + index % 128 / 4;
            let on = expected[bit / 8] & (1 << (bit % 8)) != 0;
            assert_eq!(*pixel, if on { 0x00ff_ffff } else { 0 });
        }
    }
}
