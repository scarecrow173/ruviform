//! RFC 7845 §5.1 and RFC 6716 §3. Packet framing evidence only. These
//! helpers never enable a codec, synthesize missing PCM, or apply trim.
use ruviform_media_io::{Error, ErrorKind, Result};

/// Supported single-stream mapping-family-zero identification header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpusHead {
    /// Start trim, in 48 kHz sample frames.
    pub pre_skip: u16,
    /// Signed Q8 output gain in decibels. Not applied by this parser.
    pub gain_q8: i16,
    /// One or two output channels.
    pub channels: u8,
    /// Original input rate for information only, not a presentation clock.
    pub input_rate: u32,
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
/// Parse one exact version-1, family-zero header. Non-RT.
///
/// # Errors
/// Malformed or unsupported version, length, mapping or channel count.
pub fn parse_opus_head(data: &[u8]) -> Result<OpusHead> {
    if data.len() < 19 || !data.starts_with(b"OpusHead") || data[9] == 0 {
        return Err(invalid());
    }
    if data[8] != 1 || data[18] != 0 || data[9] > 2 {
        return Err(unsupported());
    }
    if data.len() != 19 {
        return Err(invalid());
    }
    Ok(OpusHead {
        pre_skip: u16::from_le_bytes([data[10], data[11]]),
        gain_q8: i16::from_le_bytes([data[16], data[17]]),
        channels: data[9],
        input_rate: u32::from_le_bytes([data[12], data[13], data[14], data[15]]),
    })
}
fn byte(bytes: &mut &[u8]) -> Result<u8> {
    let (&first, rest) = bytes.split_first().ok_or_else(invalid)?;
    *bytes = rest;
    Ok(first)
}
fn size(bytes: &mut &[u8]) -> Result<usize> {
    let first = usize::from(byte(bytes)?);
    if first < 252 {
        Ok(first)
    } else {
        Ok(first + 4 * usize::from(byte(bytes)?))
    }
}
fn present(n: usize) -> Result<()> {
    // Zero-byte frames are legal framing but require concealment. The
    // offline decoder profile never fabricates missing material.
    match n {
        0 => Err(unsupported()),
        1..=1275 => Ok(()),
        _ => Err(invalid()),
    }
}
fn strip_padding(bytes: &mut &[u8]) -> Result<()> {
    let mut pad = 0usize;
    loop {
        let n = byte(bytes)?;
        pad = pad
            .checked_add(usize::from(n.min(254)))
            .ok_or_else(invalid)?;
        if n != 255 {
            break;
        }
    }
    *bytes = &bytes[..bytes.len().checked_sub(pad).ok_or_else(invalid)?];
    Ok(())
}
/// Raw decoded duration before any container or decoder trim. Checks
/// framing and lengths, not entropy-coded audio content. Non-RT; no allocation.
///
/// # Errors
/// A packet is empty, exceeds 65536 bytes / 120 ms, requires concealment,
/// or has inconsistent frame lengths, counts or padding.
pub fn packet_frames_48k(mut data: &[u8]) -> Result<u32> {
    if data.len() > 65_536 {
        return Err(invalid());
    }
    let toc = byte(&mut data)?;
    let config = toc >> 3;
    let per_frame = match config {
        0..=11 => [480u32, 960, 1920, 2880][usize::from(config & 3)],
        12..=15 => 480 << (config & 1),
        _ => 120 << (config & 3),
    };
    let (count, variable) = match toc & 3 {
        0 => (1, false),
        1 => (2, false),
        2 => (2, true),
        _ => {
            let control = byte(&mut data)?;
            if control & 0x40 != 0 {
                strip_padding(&mut data)?;
            }
            (control & 0x3f, control & 0x80 != 0)
        }
    };
    let frames = u32::from(count) * per_frame;
    if !(1..=5760).contains(&frames) {
        return Err(invalid());
    }
    if variable {
        let mut total = 0usize;
        for _ in 1..count {
            let n = size(&mut data)?;
            present(n)?;
            total = total.checked_add(n).ok_or_else(invalid)?;
        }
        present(data.len().checked_sub(total).ok_or_else(invalid)?)?;
    } else {
        let n = usize::from(count);
        if !data.len().is_multiple_of(n) {
            return Err(invalid());
        }
        present(data.len() / n)?;
    }
    Ok(frames)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_and_signed_gain_are_not_output_rate_or_trim() {
        for gain in [-256i16, 0, 256] {
            for channels in 1..=2 {
                let mut b = *b"OpusHead\x01\x01\x38\x01\x44\xac\0\0\0\0\0";
                b[9] = channels;
                b[16..18].copy_from_slice(&gain.to_le_bytes());
                let head = parse_opus_head(&b).unwrap();
                assert_eq!(
                    (head.channels, head.pre_skip, head.input_rate, head.gain_q8),
                    (channels, 312, 44100, gain)
                );
                b[18] = 1;
                assert_eq!(
                    parse_opus_head(&b).unwrap_err().kind(),
                    ErrorKind::Unsupported
                );
                assert!(parse_opus_head(&b[..18]).is_err());
            }
        }
    }
    #[test]
    fn all_frame_count_codes_at_48k() {
        for (payload, n) in [
            (&[0x80, 1][..], 120),
            (&[0xf8, 0xff, 0xfe], 960),
            (&[0x18, 1], 2880),
            (&[0x19, 1, 2], 5760),
            (&[0x62, 1, 1, 2], 960),
            (&[0xfb, 6, 1, 2, 3, 4, 5, 6], 5760),
            (&[0x83, 0xc3, 1, 1, 2, 1, 2, 3, 4, 0], 360),
        ] {
            assert_eq!(packet_frames_48k(payload).unwrap(), n);
        }
        for bytes in [
            &[][..],
            &[0x80],
            &[0xf9, 1],
            &[0xfa, 2, 1],
            &[0xfb, 0],
            &[0xfb, 7, 1, 2, 3, 4, 5, 6, 7],
            &[0xfb, 0x41, 255],
            &[0; 1277],
        ] {
            assert!(packet_frames_48k(bytes).is_err());
        }
    }
}
