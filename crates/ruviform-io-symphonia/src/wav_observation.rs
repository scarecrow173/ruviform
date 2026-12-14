//! Bounded metadata-only RIFF scan. Seek offsets are absolute.
//! Common header fields and chunk sizes are declarations; byte ranges,
//! role evidence and frame counts are derived from them, never from decoded PCM.
use ruviform_media_core::Fact;
use ruviform_media_io::{
    CONTAINER_OBSERVATION_SEMANTICS_VERSION, ContainerObservation, Error, ErrorKind,
    ExtensibleFacts, MediaSource, OrderStatus, Result, Subformat, WavChunk, WavFormat,
    WavObservation,
};
use std::io::SeekFrom;

fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
fn io(e: std::io::Error) -> Error {
    Error::with_source(ErrorKind::Io, e)
}
fn jump(source: &mut dyn MediaSource, at: u64) -> Result<()> {
    if source.seek(SeekFrom::Start(at)).map_err(io)? != at {
        return Err(Error::from_kind(ErrorKind::Io));
    }
    Ok(())
}
pub(super) fn observe(source: &mut dyn MediaSource) -> Result<Fact<ContainerObservation>> {
    let Ok(start) = source.stream_position() else {
        return Ok(Fact::Unsupported);
    };
    let result = source
        .seek(SeekFrom::End(0))
        .map_err(io)
        .and_then(|end| scan(source, start, end));
    jump(source, start)?;
    Ok(match result {
        Ok(Some(w)) => Fact::Known(ContainerObservation::Wav(w)),
        Ok(None) => {
            let fallback = crate::isobmff::observe_source(source);
            jump(source, start)?;
            fallback
        }
        Err(e) if e.kind() == ErrorKind::InvalidData => Fact::Malformed,
        Err(_) => Fact::Unsupported,
    })
}
fn word(b: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([b[pos], b[pos + 1]])
}
fn dword(b: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]])
}
fn read_extensible_fmt(
    s: &mut dyn MediaSource,
    f: WavFormat,
    size: u32,
) -> Result<Fact<ExtensibleFacts>> {
    if f.tag != 0xfffe {
        return Ok(Fact::NotDeclared);
    }
    if size < 40 {
        return Ok(Fact::Malformed);
    }
    let mut extra = [0; 24];
    s.read_exact(&mut extra).map_err(io)?;
    let cb = word(&extra, 0);
    if cb < 22 || 18 + u32::from(cb) > size {
        return Ok(Fact::Malformed);
    }
    let valid_bits = word(&extra, 2);
    let channel_mask = dword(&extra, 4);
    let mut raw_guid_le = [0; 16];
    raw_guid_le.copy_from_slice(&extra[8..]);
    let kind = match &raw_guid_le {
        b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71" => Subformat::Pcm,
        b"\x03\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71" => Subformat::IeeeFloat,
        _ => Subformat::Other,
    };
    let container_bits = f.bits_per_sample;
    if kind != Subformat::Other
        && (!geometry(f)
            || valid_bits == 0
            || valid_bits > container_bits
            || (kind == Subformat::IeeeFloat
                && (!matches!(container_bits, 32 | 64) || valid_bits != container_bits)))
    {
        return Ok(Fact::Malformed);
    }
    let order = if channel_mask == 0 {
        OrderStatus::Unspecified
    } else if channel_mask.count_ones() != u32::from(f.channels) {
        OrderStatus::Conflict
    } else if channel_mask & !0x63f != 0 {
        OrderStatus::UnsupportedBits
    } else {
        OrderStatus::Declared
    };
    Ok(Fact::Known(ExtensibleFacts {
        raw_guid_le,
        container_bits,
        valid_bits,
        channel_mask,
        channels: f.channels,
        kind,
        order,
    }))
}
fn geometry(f: WavFormat) -> bool {
    f.channels != 0
        && f.sample_rate != 0
        && f.bits_per_sample != 0
        && f.bits_per_sample.is_multiple_of(8)
        && u32::from(f.channels) * u32::from(f.bits_per_sample / 8) == u32::from(f.block_align)
        && f.sample_rate.checked_mul(u32::from(f.block_align)) == Some(f.byte_rate)
}
fn frames(f: WavFormat, ext: &Fact<ExtensibleFacts>, size: u32) -> Fact<u64> {
    match f.tag {
        1 if matches!(f.bits_per_sample, 8 | 16 | 24 | 32) => (),
        3 if matches!(f.bits_per_sample, 32 | 64) => (),
        0xfffe => match ext {
            Fact::Known(e) if e.kind != Subformat::Other => (),
            Fact::Malformed => return Fact::Malformed,
            _ => return Fact::Unsupported,
        },
        _ => return Fact::Unsupported,
    }
    let align = u32::from(f.block_align);
    if !geometry(f) || !size.is_multiple_of(align) {
        return Fact::Malformed;
    }
    Fact::Known(u64::from(size / align))
}
fn scan(s: &mut dyn MediaSource, start: u64, end: u64) -> Result<Option<WavObservation>> {
    if end.saturating_sub(start) < 12 {
        return Ok(None);
    }
    jump(s, start)?;
    let mut head = [0; 12];
    s.read_exact(&mut head).map_err(io)?;
    if &head[8..] != b"WAVE" {
        return Ok(None);
    }
    match &head[..4] {
        b"RF64" | b"RIFX" | b"BW64" => return Err(unsupported()),
        b"RIFF" => (),
        _ => return Ok(None),
    }
    let riff_size = dword(&head, 4);
    if start
        .checked_add(8)
        .and_then(|x| x.checked_add(u64::from(riff_size)))
        != Some(end)
    {
        return Err(invalid());
    }
    let mut pos = start + 12;
    let mut chunks = Vec::new();
    let mut fmt = None;
    let mut data = None;
    while pos < end {
        if chunks.len() == 65_536 {
            return Err(unsupported());
        }
        if end - pos < 8 {
            return Err(invalid());
        }
        jump(s, pos)?;
        let mut id = [0; 4];
        s.read_exact(&mut id).map_err(io)?;
        let mut raw = [0; 4];
        s.read_exact(&mut raw).map_err(io)?;
        let size = u32::from_le_bytes(raw);
        let body_offset = pos + 8;
        let padded_end = body_offset
            .checked_add(u64::from(size) + u64::from(size & 1))
            .ok_or_else(invalid)?;
        if padded_end > end {
            return Err(invalid());
        }
        if &id == b"fmt " {
            if fmt.is_some() || size < 16 {
                return Err(invalid());
            }
            let mut b = [0; 16];
            s.read_exact(&mut b).map_err(io)?;
            let f = WavFormat {
                tag: word(&b, 0),
                channels: word(&b, 2),
                sample_rate: dword(&b, 4),
                byte_rate: dword(&b, 8),
                block_align: word(&b, 12),
                bits_per_sample: word(&b, 14),
            };
            fmt = Some((f, read_extensible_fmt(s, f, size)?));
        } else if &id == b"data" && data.replace(chunks.len()).is_some() {
            return Err(invalid());
        }
        chunks.try_reserve(1).map_err(|_| unsupported())?;
        chunks.push(WavChunk {
            id,
            size,
            header_offset: pos,
            body_offset,
            padded_end,
        });
        pos = padded_end;
    }
    let (format, extensible) = fmt.ok_or_else(invalid)?;
    let data_index = data.ok_or_else(invalid)?;
    let frame_count = frames(format, &extensible, chunks[data_index].size);
    Ok(Some(WavObservation {
        semantics_version: CONTAINER_OBSERVATION_SEMANTICS_VERSION,
        riff_size,
        chunks,
        format,
        extensible,
        data_index,
        frame_count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Error as IoError, Read, Result as IoResult, Seek};
    fn wav() -> Vec<u8> {
        let mut b=b"RIFF\x38\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0JUNK\x03\0\0\0abc\0data\x08\0\0\0".to_vec();
        b.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        b
    }
    fn resize(b: &mut [u8]) {
        let n = u32::try_from(b.len() - 8).unwrap();
        b[4..8].copy_from_slice(&n.to_le_bytes());
    }
    fn facts(b: &[u8]) -> WavObservation {
        let Fact::Known(ContainerObservation::Wav(w)) = observe(&mut Cursor::new(b)).unwrap()
        else {
            panic!()
        };
        w
    }
    struct Record {
        data: Cursor<Vec<u8>>,
        read: usize,
        restore_error: bool,
        nonseek: bool,
    }
    impl Read for Record {
        fn read(&mut self, b: &mut [u8]) -> IoResult<usize> {
            assert!(self.data.position() + b.len() as u64 <= 59, "PCM read");
            self.read += b.len();
            self.data.read(b)
        }
    }
    impl Seek for Record {
        fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
            if self.nonseek || (self.restore_error && self.read > 0 && pos == SeekFrom::Start(3)) {
                return Err(IoError::other("seek"));
            }
            self.data.seek(pos)
        }
    }
    #[test]
    fn no_pcm_reads_restore_and_nonseek() {
        let mut src = Record {
            data: Cursor::new([vec![0; 3], wav()].concat()),
            read: 0,
            restore_error: false,
            nonseek: false,
        };
        src.data.set_position(3);
        let Fact::Known(ContainerObservation::Wav(w)) = observe(&mut src).unwrap() else {
            panic!()
        };
        assert_eq!(
            (
                w.riff_size,
                w.chunks[w.data_index].body_offset,
                w.frame_count
            ),
            (56, 59, Fact::Known(2))
        );
        assert_eq!((src.read, src.data.position()), (52, 3));
        src.read = 0;
        src.nonseek = true;
        assert_eq!(observe(&mut src).unwrap(), Fact::Unsupported);
        assert_eq!(src.read, 0);
        src.nonseek = false;
        src.restore_error = true;
        assert_eq!(observe(&mut src).unwrap_err().kind(), ErrorKind::Io);
    }
    #[test]
    fn opaque_ids_padding_empty_float_and_bad_geometry() {
        let mut b = wav();
        b[36] = 255;
        assert_eq!(facts(&b).chunks[1].id, [255, b'U', b'N', b'K']);
        b[32] = 3;
        assert_eq!(facts(&b).frame_count, Fact::Malformed);
        b[20] = 5;
        assert_eq!(facts(&b).frame_count, Fact::Unsupported);
        b[20..36].copy_from_slice(b"\x03\0\x01\0\x80\xbb\0\0\0\xdc\x05\0\x08\0\x40\0");
        assert_eq!(facts(&b).frame_count, Fact::Known(1));
        b[20..36].copy_from_slice(b"\x01\0\x01\0\x80\xbb\0\0\x80\xbb\0\0\x01\0\x08\0");
        b[52] = 7;
        assert_eq!(facts(&b).frame_count, Fact::Known(7));
        b[52] = 0;
        b.truncate(56);
        resize(&mut b);
        assert_eq!(facts(&b).frame_count, Fact::Known(0));
        b.extend_from_slice(b"data\0\0\0\0");
        resize(&mut b);
        assert_eq!(observe(&mut Cursor::new(b)).unwrap(), Fact::Malformed);
        let bytes = wav();
        for n in 12..64 {
            assert_eq!(
                observe(&mut Cursor::new(&bytes[..n])).unwrap(),
                Fact::Malformed
            );
        }
    }
    #[test]
    fn chunk_cap_is_inclusive() {
        let mut b = wav();
        b.extend_from_slice(&b"JUNK\0\0\0\0".repeat(65_533));
        resize(&mut b);
        assert_eq!(facts(&b).chunks.len(), 65_536);
        b.extend_from_slice(b"JUNK\0\0\0\0");
        resize(&mut b);
        assert_eq!(observe(&mut Cursor::new(b)).unwrap(), Fact::Unsupported);
    }
    fn extended(mask: u32) -> Vec<u8> {
        let mut b=b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0\xfe\xff\x06\0\x80\xbb\0\0\0\x94\x11\0\x18\0\x20\0\x16\0\x18\0".to_vec();
        b.extend_from_slice(&mask.to_le_bytes());
        b.extend_from_slice(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data\x18\0\0\0");
        for sample in [-8_388_608i32, -1, 0, 1, 257, 8_388_607] {
            b.extend_from_slice(&(sample << 8).to_le_bytes());
        }
        resize(&mut b);
        b
    }
    #[test]
    fn inspect_extension_without_modeling_unknown_data_as_pcm() {
        for (mask, order) in [
            (3, OrderStatus::Conflict),
            (0x8000_001f, OrderStatus::UnsupportedBits),
        ] {
            assert_eq!(
                facts(&extended(mask)).extensible.get().unwrap().order,
                order
            );
        }
        for (at, value) in [(16, 39), (36, 21), (36, 255), (38, 0), (38, 33), (32, 1)] {
            let mut b = extended(63);
            b[at] = value;
            if value == 255 {
                b[37] = 255;
            }
            assert_eq!(facts(&b).extensible, Fact::Malformed);
        }
        let mut b = extended(63);
        b[59] ^= 1;
        let report = facts(&b);
        assert_eq!(report.extensible.get().unwrap().kind, Subformat::Other);
        assert_eq!(report.frame_count, Fact::Unsupported);
    }
    #[test]
    fn ordinary_and_observing_entry_points_agree() {
        use ruviform_media_io::{Decoder, Demuxer, Frame};
        for (bytes, mask) in [
            (wav(), None),
            (extended(63), Some(63)),
            (extended(0x60f), Some(0x60f)),
            (extended(0), Some(0)),
        ] {
            let mut plain = crate::open_demuxer(Cursor::new(bytes.clone())).unwrap();
            let mut observed =
                crate::open_demuxer_with_wav_observation(Cursor::new(bytes)).unwrap();
            let Fact::Known(ContainerObservation::Wav(report)) = observed.container_observation()
            else {
                panic!()
            };
            let ext = report.extensible;
            let stream = observed.streams()[0].stream.id;
            let mut decoder = observed.make_native_decoder(stream).unwrap();
            let mut reference = plain.make_native_decoder(stream).unwrap();
            let packet = observed.read_packet().unwrap().unwrap();
            assert_eq!(Some(&packet), plain.read_packet().unwrap().as_ref());
            decoder.send_packet(packet.clone()).unwrap();
            reference.send_packet(packet).unwrap();
            let Some(Frame::NativeAudio(audio)) = decoder.receive_frame().unwrap() else {
                panic!()
            };
            let Some(Frame::NativeAudio(control)) = reference.receive_frame().unwrap() else {
                panic!()
            };
            assert_eq!(audio.samples(), control.samples());
            assert_eq!(audio.pts(), control.pts());
            if let Some(raw) = mask {
                let e = ext.get().unwrap();
                assert_eq!(e.channel_mask, raw);
                assert_eq!(
                    audio.samples(),
                    [
                        -2_147_483_648.0,
                        -256.0,
                        0.0,
                        256.0,
                        65_792.0,
                        2_147_483_392.0
                    ]
                );
                if raw == 0 {
                    assert_eq!(e.order, OrderStatus::Unspecified);
                    assert!(e.checked_role(0, audio.format().layout).is_err());
                } else {
                    let roles = (0..6)
                        .map(|i| e.checked_role(i, audio.format().layout).unwrap().bits())
                        .collect::<Vec<_>>();
                    assert_eq!(
                        roles,
                        if raw == 63 {
                            vec![1, 2, 4, 8, 16, 32]
                        } else {
                            vec![1, 2, 4, 8, 64, 128]
                        }
                    );
                }
            }
            assert!(observed.read_packet().unwrap().is_none());
            assert!(plain.read_packet().unwrap().is_none());
        }
    }
}
