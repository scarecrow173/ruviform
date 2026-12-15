//! Decode only monochrome fixture tokens. Keep this parser independent of
//! the fixture encoder and both WGC and runner elapsed-time calculations.
pub const WIDTH: usize = 192;
pub const HEIGHT: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub child: u32,
    pub generation: u16,
    pub seq: u32,
    pub event: u32,
    pub kind: u8,
    pub qpc: i64,
}

impl Token {
    fn parse(data: &[u8; 32], pid: u32) -> Option<Self> {
        let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        let checksum = data[..30].iter().fold(0xffff_u16, |v, &b| {
            let initial = v ^ (u16::from(b) << 8);
            (0..8).fold(initial, |crc, _| {
                if crc & 0x8000 != 0 {
                    (crc << 1) ^ 0x1021
                } else {
                    crc << 1
                }
            })
        });
        if data[..3] != [0xa7, 0xd3, 1] || data[30..] != checksum.to_le_bytes() || word(4) != pid {
            return None;
        }
        let token = Self {
            child: word(8),
            generation: u16::from_le_bytes([data[12], data[13]]),
            seq: word(14),
            event: word(18),
            kind: data[3],
            qpc: i64::from_le_bytes(data[22..30].try_into().unwrap()),
        };
        (token.child != 0
            && token.generation != 0
            && token.seq != 0
            && token.qpc > 0
            && token.kind <= 3
            && (token.kind == 0) == (token.event == 0))
            .then_some(token)
    }

    pub fn validate(
        self,
        last: Option<Self>,
        start: i64,
        present: i64,
    ) -> Result<bool, &'static str> {
        if self.qpc < start || self.qpc > present {
            return Err("paint outside interval");
        }
        if let Some(prev) = last {
            if self == prev {
                return Ok(false);
            }
            if self.generation != prev.generation
                || self.child != prev.child
                || self.seq <= prev.seq
                || self.qpc <= prev.qpc
                || self.event < prev.event
                || (self.event == prev.event && self.kind != prev.kind)
            {
                return Err("marker mismatch or regression");
            }
        }
        Ok(true)
    }
}

// Copy the 192x96 ROI only. The WGC frame can include nonclient margins:
// try the client coordinate first and then the bounded search area.
pub fn read(img: &[u8], pitch: usize, pid: u32, hint: &mut (usize, usize)) -> Option<Token> {
    if pitch < WIDTH * 4
        || pitch > img.len() / (HEIGHT - 1)
        || img.len() < pitch * (HEIGHT - 1) + WIDTH * 4
    {
        return None;
    }
    let at = |left: usize, top: usize| {
        let mut data = [0u8; 32];
        for bit in 0..256 {
            let pixel = pitch * (top + 2 * (bit / 32) + 1) + 4 * (left + 4 * (bit % 32) + 2);
            let on = match &img[pixel..pixel + 3] {
                [0..=48, 0..=48, 0..=48] => false,
                [207..=255, 207..=255, 207..=255] => true,
                _ => return None,
            };
            if bit < 16 && on != (0xd3a7 & (1 << bit) != 0) {
                return None;
            }
            if on {
                data[bit / 8] |= 1 << (bit % 8);
            }
        }
        Token::parse(&data, pid)
    };
    if hint.0 <= WIDTH - 128
        && hint.1 <= HEIGHT - 16
        && let Some(t) = at(hint.0, hint.1)
    {
        return Some(t);
    }
    for y in 0..=HEIGHT - 16 {
        for x in 0..=WIDTH - 128 {
            if let Some(t) = at(x, y) {
                *hint = (x, y);
                return Some(t);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const STRIDE: usize = WIDTH * 4 + 64;
    fn pixels() -> Vec<u8> {
        // Checked vector: PID 73, HWND 845, generation 7, seq 257,
        // event 6 (click), clock 0x01020304.
        let data: [u8; 32] = [
            167, 211, 1, 3, 73, 0, 0, 0, 77, 3, 0, 0, 7, 0, 1, 1, 0, 0, 6, 0, 0, 0, 4, 3, 2, 1, 0,
            0, 0, 0, 180, 120,
        ];
        let mut image = vec![129u8; STRIDE * HEIGHT];
        for y in 0..16 {
            for x in 0..128 {
                let k = (y + 39) * STRIDE + (x + 20) * 4;
                let bit = data[(y / 2) * 4 + x / 32] >> (x / 4 % 8) & 1;
                image[k..k + 3].fill(bit * 255);
            }
        }
        image
    }
    #[test]
    fn chrome_offset_pitch_pid_and_corruption() {
        let mut img = pixels();
        let mut hint = (8, 8);
        let t = read(&img, STRIDE, 73, &mut hint).unwrap();
        assert_eq!(
            t,
            Token {
                child: 845,
                generation: 7,
                seq: 257,
                event: 6,
                kind: 3,
                qpc: 0x0102_0304
            }
        );
        assert_eq!(read(&img, STRIDE, 74, &mut hint), None);
        assert_eq!(read(&img[..STRIDE * 80], STRIDE, 73, &mut hint), None);
        assert_eq!(read(&img, 120, 73, &mut hint), None);
        for y in 45..47 {
            img[y * STRIDE + 80..y * STRIDE + 96].fill(0);
        }
        assert_eq!(read(&img, STRIDE, 73, &mut hint), None);
    }
    #[test]
    fn no_duplicates_time_travel_or_binding_reuse() {
        let t = read(&pixels(), STRIDE, 73, &mut (8, 8)).unwrap();
        assert_eq!(t.validate(Some(t), 1, t.qpc), Ok(false));
        assert!(t.validate(None, 1, t.qpc - 1).is_err());
        assert!(t.validate(None, t.qpc + 1, t.qpc + 1).is_err());
        let next = Token {
            qpc: t.qpc + 1,
            seq: t.seq + 1,
            ..t
        };
        assert_eq!(next.validate(Some(t), 1, next.qpc), Ok(true));
        for x in [
            Token { child: 7, ..next },
            Token {
                generation: 6,
                ..next
            },
            Token { seq: 256, ..next },
            Token { event: 5, ..next },
        ] {
            assert!(x.validate(Some(t), 1, next.qpc).is_err());
        }
    }
}
