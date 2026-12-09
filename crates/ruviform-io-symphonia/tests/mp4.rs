//! Integration coverage for ISOBMFF (MP4) demux/decode through the
//! media-io boundary.
//!
//! Fixtures are generated in-test by a minimal MP4 writer (ported from
//! the `AudioLens` `al-testkit` synthetic writer, trimmed to what the
//! coverage needs) — no binary assets. MP4 coverage is feature-gated:
//! `mp4` enables the isomp4 demuxer, `aac` additionally enables the AAC
//! decoder.
// The byte-writer is fixture plumbing: fourcc-shaped binding names and
// fixed-width field casts are the point, and the writer is one long
// serialization routine by nature.
#![allow(
    clippy::cast_possible_truncation,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref
)]

use ruviform_io_symphonia as io_symphonia;

// ---------------------------------------------------------------------------
// Minimal synthetic MP4 writer (ftyp + mdat + moov).
// ---------------------------------------------------------------------------

fn put_box(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
}

fn full_body(version_flags: u32, rest: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(rest.len() + 4);
    b.extend_from_slice(&version_flags.to_be_bytes());
    b.extend_from_slice(rest);
    b
}

enum Entry {
    Sound {
        codec: [u8; 4],
        channels: u16,
        bits: u16,
        rate: u32,
    },
    #[cfg(feature = "mp4")]
    Video {
        codec: [u8; 4],
        width: u16,
        height: u16,
    },
}

// Fixture switches mirror independent box-emission choices; a state machine would
// make mutually compatible combinations harder to express.
#[allow(clippy::struct_excessive_bools)]
struct Track {
    id: u32,
    handler: [u8; 4],
    timescale: u32,
    duration: u32,
    entry: Entry,
    /// `stts` runs: (`sample_count`, delta ticks).
    stts: Vec<(u32, u32)>,
    /// `stsc` runs: (`first_chunk`, `samples_per_chunk`, `desc_index`).
    stsc: Vec<(u32, u32, u32)>,
    /// `stss` sync sample indices (1-based); `None` = all sync.
    stss: Option<Vec<u32>>,
    /// `ctts` runs (`sample_count`, unsigned offset).
    ctts: Option<Vec<(u32, u32)>>,
    /// `elst` entries (`segment_duration`, signed media time).
    elst: Option<Vec<(u32, i32)>>,
    /// Emit `co64` instead of `stco`.
    wide_offsets: bool,
    /// Emit unknown boxes for skipped-path observation coverage.
    skip_in_trak: bool,
    skip_in_stbl: bool,
    skip_in_sample_entry: bool,
    /// Chunk payloads in mdat order.
    chunks: Vec<Vec<u8>>,
    /// `stsz` per-sample sizes.
    sizes: Vec<u32>,
}

struct Spec {
    tracks: Vec<Track>,
}

fn sound_body(channels: u16, bits: u16, rate: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0u8; 6]); // reserved
    b.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    b.extend_from_slice(&0u16.to_be_bytes()); // version 0
    b.extend_from_slice(&0u16.to_be_bytes()); // revision
    b.extend_from_slice(&0u32.to_be_bytes()); // vendor
    b.extend_from_slice(&channels.to_be_bytes());
    b.extend_from_slice(&bits.to_be_bytes());
    b.extend_from_slice(&0u16.to_be_bytes()); // compression id
    b.extend_from_slice(&0u16.to_be_bytes()); // packet size
    b.extend_from_slice(&(rate << 16).to_be_bytes()); // 16.16 rate
    b
}

#[cfg(feature = "mp4")]
fn video_body(width: u16, height: u16) -> Vec<u8> {
    let mut b = vec![0u8; 78];
    b[6..8].copy_from_slice(&1u16.to_be_bytes()); // data_reference_index
    b[24..26].copy_from_slice(&width.to_be_bytes());
    b[26..28].copy_from_slice(&height.to_be_bytes());
    b[40..42].copy_from_slice(&1u16.to_be_bytes()); // frame_count
    b[74..76].copy_from_slice(&24u16.to_be_bytes()); // depth
    b[76..78].copy_from_slice(&(-1i16).to_be_bytes()); // pre_defined
    b
}

/// Serializes `ftyp`, `mdat`, `moov` — `moov` last so `stco` offsets
/// are known (offsets assume no extra top-level boxes before `mdat`).
fn write_mp4(spec: &Spec) -> Vec<u8> {
    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(b"isom");
    ftyp.extend_from_slice(&0u32.to_be_bytes());
    ftyp.extend_from_slice(b"isom");

    let mdat_start = 8 + ftyp.len() + 8;
    let mut chunk_offsets: Vec<Vec<u64>> = Vec::new();
    let mut mdat = Vec::new();
    let mut off = mdat_start as u64;
    for t in &spec.tracks {
        let mut offs = Vec::new();
        for c in &t.chunks {
            offs.push(off);
            off += c.len() as u64;
            mdat.extend_from_slice(c);
        }
        chunk_offsets.push(offs);
    }

    let mut moov = Vec::new();
    let mut mvhd = full_body(0, &[]);
    mvhd.extend_from_slice(&[0u8; 8]);
    mvhd.extend_from_slice(&1000u32.to_be_bytes()); // movie timescale
    mvhd.extend_from_slice(&0u32.to_be_bytes()); // duration
    mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate
    mvhd.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
    mvhd.extend_from_slice(&[0u8; 10]);
    mvhd.extend_from_slice(&[0u8; 36]);
    mvhd.extend_from_slice(&[0u8; 24]);
    mvhd.extend_from_slice(&1u32.to_be_bytes());
    put_box(&mut moov, b"mvhd", &mvhd);

    for (ti, t) in spec.tracks.iter().enumerate() {
        let mut tkhd = full_body(7, &[]);
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&t.id.to_be_bytes());
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&t.duration.to_be_bytes());
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&[0u8; 4]); // layer + alt group
        tkhd.extend_from_slice(&if t.handler == *b"soun" { 0x0100u16 } else { 0 }.to_be_bytes());
        tkhd.extend_from_slice(&[0u8; 2]);
        tkhd.extend_from_slice(&[0u8; 36]);
        let (w, h) = match &t.entry {
            #[cfg(feature = "mp4")]
            Entry::Video { width, height, .. } => (*width, *height),
            _ => (0u16, 0u16),
        };
        tkhd.extend_from_slice(&(u32::from(w) << 16).to_be_bytes());
        tkhd.extend_from_slice(&(u32::from(h) << 16).to_be_bytes());

        let mut mdhd = full_body(0, &[]);
        mdhd.extend_from_slice(&[0u8; 8]);
        mdhd.extend_from_slice(&t.timescale.to_be_bytes());
        mdhd.extend_from_slice(&t.duration.to_be_bytes());
        mdhd.extend_from_slice(&0u16.to_be_bytes()); // language: und
        mdhd.extend_from_slice(&0u16.to_be_bytes()); // quality

        let mut hdlr = full_body(0, &[]);
        hdlr.extend_from_slice(&0u32.to_be_bytes());
        hdlr.extend_from_slice(&t.handler);
        hdlr.extend_from_slice(&[0u8; 12]);
        hdlr.push(0);

        let (mhtag, mhbody) = if t.handler == *b"soun" {
            (b"smhd", full_body(0, &[0u8; 4]))
        } else {
            (b"vmhd", full_body(1, &[0u8; 8]))
        };
        let mut minf = Vec::new();
        put_box(&mut minf, mhtag, &mhbody);
        let mut dref = full_body(0, &[]);
        dref.extend_from_slice(&1u32.to_be_bytes());
        put_box(&mut dref, b"url ", &full_body(1, &[]));
        let mut dinf = Vec::new();
        put_box(&mut dinf, b"dref", &dref);
        minf.extend_from_slice(&dinf);

        let mut stbl = Vec::new();
        let mut stsd = full_body(0, &[]);
        stsd.extend_from_slice(&1u32.to_be_bytes());
        let (etag, mut ebody) = match &t.entry {
            Entry::Sound {
                codec,
                channels,
                bits,
                rate,
            } => (codec, sound_body(*channels, *bits, *rate)),
            #[cfg(feature = "mp4")]
            Entry::Video {
                codec,
                width,
                height,
            } => (codec, video_body(*width, *height)),
        };
        if t.skip_in_sample_entry && matches!(t.entry, Entry::Sound { .. }) {
            // Codec-specific child boxes are part of the sample-entry
            // byte layout even though the observer does not interpret them.
            let esds = [
                0, 0, 0, 0, // full-box header
                0x03, 0x15, 0, 1, 0, // ES descriptor, length 21
                0x04, 0x0d, 0, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x06, 0x01,
                0x02, // SL config, predefined MP4
            ];
            put_box(&mut ebody, b"esds", &esds);
            let mut wave = Vec::new();
            put_box(&mut wave, b"zzwv", b"nested-unknown");
            put_box(&mut ebody, b"wave", &wave);
        }
        put_box(&mut stsd, etag, &ebody);
        put_box(&mut stbl, b"stsd", &stsd);

        let mut stts = full_body(0, &[]);
        stts.extend_from_slice(&(t.stts.len() as u32).to_be_bytes());
        for &(count, delta) in &t.stts {
            stts.extend_from_slice(&count.to_be_bytes());
            stts.extend_from_slice(&delta.to_be_bytes());
        }
        put_box(&mut stbl, b"stts", &stts);

        if let Some(ctts) = &t.ctts {
            let mut body = full_body(0, &[]);
            body.extend_from_slice(&(ctts.len() as u32).to_be_bytes());
            for &(count, offset) in ctts {
                body.extend_from_slice(&count.to_be_bytes());
                body.extend_from_slice(&offset.to_be_bytes());
            }
            put_box(&mut stbl, b"ctts", &body);
        }

        if t.skip_in_stbl {
            put_box(&mut stbl, b"zzst", b"stbl-skip");
        }

        let mut stsc = full_body(0, &[]);
        stsc.extend_from_slice(&(t.stsc.len() as u32).to_be_bytes());
        for &(first, spc, sd) in &t.stsc {
            stsc.extend_from_slice(&first.to_be_bytes());
            stsc.extend_from_slice(&spc.to_be_bytes());
            stsc.extend_from_slice(&sd.to_be_bytes());
        }
        put_box(&mut stbl, b"stsc", &stsc);

        if let Some(stss) = &t.stss {
            let mut body = full_body(0, &[]);
            body.extend_from_slice(&(stss.len() as u32).to_be_bytes());
            for &i in stss {
                body.extend_from_slice(&i.to_be_bytes());
            }
            put_box(&mut stbl, b"stss", &body);
        }

        let mut stsz = full_body(0, &[]);
        stsz.extend_from_slice(&0u32.to_be_bytes());
        stsz.extend_from_slice(&(t.sizes.len() as u32).to_be_bytes());
        for &s in &t.sizes {
            stsz.extend_from_slice(&s.to_be_bytes());
        }
        put_box(&mut stbl, b"stsz", &stsz);

        let offsets_tag = if t.wide_offsets { b"co64" } else { b"stco" };
        let mut stco = full_body(0, &[]);
        stco.extend_from_slice(&(chunk_offsets[ti].len() as u32).to_be_bytes());
        for &o in &chunk_offsets[ti] {
            if t.wide_offsets {
                stco.extend_from_slice(&o.to_be_bytes());
            } else {
                stco.extend_from_slice(&(o as u32).to_be_bytes());
            }
        }
        put_box(&mut stbl, offsets_tag, &stco);

        put_box(&mut minf, b"stbl", &stbl);
        let mut mdia = Vec::new();
        put_box(&mut mdia, b"mdhd", &mdhd);
        put_box(&mut mdia, b"hdlr", &hdlr);
        put_box(&mut mdia, b"minf", &minf);
        let mut trak = Vec::new();
        put_box(&mut trak, b"tkhd", &tkhd);
        if let Some(entries) = &t.elst {
            let mut elst = full_body(0, &[]);
            elst.extend_from_slice(&(entries.len() as u32).to_be_bytes());
            for &(segment_duration, media_time) in entries {
                elst.extend_from_slice(&segment_duration.to_be_bytes());
                elst.extend_from_slice(&media_time.to_be_bytes());
                elst.extend_from_slice(&1i16.to_be_bytes());
                elst.extend_from_slice(&0u16.to_be_bytes());
            }
            let mut edts = Vec::new();
            put_box(&mut edts, b"elst", &elst);
            put_box(&mut trak, b"edts", &edts);
        }
        if t.skip_in_trak {
            put_box(&mut trak, b"zztr", b"trak-skip");
        }
        put_box(&mut trak, b"mdia", &mdia);
        put_box(&mut moov, b"trak", &trak);
    }

    let mut out = Vec::new();
    put_box(&mut out, b"ftyp", &ftyp);
    put_box(&mut out, b"mdat", &mdat);
    put_box(&mut out, b"moov", &moov);
    out
}

/// One 16-bit stereo PCM `sowt` track: 4 samples × 4 bytes, 1 kHz
/// timescale, one chunk — interleaved little-endian samples.
fn pcm_mp4() -> Vec<u8> {
    let samples: [i16; 8] = [1000, -1000, 2000, -2000, 3000, -3000, 4000, -4000];
    let mut chunk = Vec::new();
    for s in samples {
        chunk.extend_from_slice(&s.to_le_bytes());
    }
    write_mp4(&Spec {
        tracks: vec![Track {
            id: 1,
            handler: *b"soun",
            timescale: 1000,
            duration: 4,
            entry: Entry::Sound {
                codec: *b"sowt",
                channels: 2,
                bits: 16,
                rate: 1000,
            },
            stts: vec![(4, 250)],
            stsc: vec![(1, 4, 1)],
            stss: None,
            ctts: None,
            elst: None,
            wide_offsets: false,
            skip_in_trak: false,
            skip_in_stbl: false,
            skip_in_sample_entry: false,
            chunks: vec![chunk],
            sizes: vec![4; 4],
        }],
    })
}

/// One `avc1` video track (undecodable payloads — demux/facts only).
#[cfg(feature = "mp4")]
fn av_mp4() -> Vec<u8> {
    write_mp4(&Spec {
        tracks: vec![
            Track {
                id: 1,
                handler: *b"soun",
                timescale: 1000,
                duration: 4,
                entry: Entry::Sound {
                    codec: *b"sowt",
                    channels: 1,
                    bits: 16,
                    rate: 1000,
                },
                stts: vec![(4, 250)],
                stsc: vec![(1, 4, 1)],
                stss: None,
                ctts: None,
                elst: None,
                wide_offsets: false,
                skip_in_trak: false,
                skip_in_stbl: false,
                skip_in_sample_entry: false,
                chunks: vec![vec![0u8; 8]],
                sizes: vec![2; 4],
            },
            Track {
                id: 2,
                handler: *b"vide",
                timescale: 90000,
                duration: 60000,
                entry: Entry::Video {
                    codec: *b"avc1",
                    width: 64,
                    height: 36,
                },
                stts: vec![(2, 3000)],
                stsc: vec![(1, 2, 1)],
                stss: Some(vec![1]),
                ctts: None,
                elst: None,
                wide_offsets: false,
                skip_in_trak: false,
                skip_in_stbl: false,
                skip_in_sample_entry: false,
                chunks: vec![vec![0xAAu8; 8]],
                sizes: vec![4; 2],
            },
        ],
    })
}

/// Six PCM samples spread over four chunks and two `stsc` runs, with
/// optional edit/sync declarations. Payloads are zeroes because these
/// tests observe structure rather than decode sample content.
#[cfg(feature = "mp4")]
fn rich_mp4(elst: Option<Vec<(u32, i32)>>, stss: Option<Vec<u32>>) -> Vec<u8> {
    write_mp4(&Spec {
        tracks: vec![Track {
            id: 7,
            handler: *b"soun",
            timescale: 48000,
            duration: 6,
            entry: Entry::Sound {
                codec: *b"sowt",
                channels: 1,
                bits: 16,
                rate: 48000,
            },
            stts: vec![(6, 100)],
            stsc: vec![(1, 2, 1), (3, 1, 1)],
            stss,
            ctts: Some(vec![(6, 0)]),
            elst,
            wide_offsets: true,
            skip_in_trak: true,
            skip_in_stbl: true,
            skip_in_sample_entry: true,
            chunks: vec![vec![0; 4], vec![0; 4], vec![0; 2], vec![0; 2]],
            sizes: vec![2; 6],
        }],
    })
}

// ---------------------------------------------------------------------------
// Tests — `mp4` feature (container demux, PCM decode, video facts).
// ---------------------------------------------------------------------------

/// Without the `mp4` feature an ISOBMFF file must fail explicitly as
/// `Unsupported` — never silently decoded or misprobed.
#[cfg(not(feature = "mp4"))]
#[test]
fn mp4_without_feature_fails_unsupported() {
    use ruviform_media_io::ErrorKind;
    let Err(err) = io_symphonia::open_demuxer(std::io::Cursor::new(pcm_mp4())) else {
        panic!("mp4 probe must fail without the mp4 feature");
    };
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[cfg(feature = "mp4")]
mod mp4 {
    use super::*;
    use ruviform_media_core::{Fact, StreamId, StreamKind, TimestampProvenance};
    use ruviform_media_io::{
        Capabilities, CodecId, ContainerFormat, Decoder, Demuxer, ErrorKind, Frame,
    };

    #[test]
    fn capabilities_reflect_aac_feature() {
        let caps: Capabilities = io_symphonia::capabilities();
        assert!(caps.decode_codecs.contains(&CodecId::Pcm));
        #[cfg(feature = "aac")]
        assert!(caps.decode_codecs.contains(&CodecId::Aac));
        #[cfg(not(feature = "aac"))]
        assert!(!caps.decode_codecs.contains(&CodecId::Aac));
    }

    #[test]
    fn pcm_track_demuxes_with_timescale_and_ticks() {
        let demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(pcm_mp4())).unwrap();
        assert_eq!(demuxer.container().format, ContainerFormat::Isobmff);
        let streams = demuxer.streams();
        assert_eq!(streams.len(), 1);
        let info = &streams[0];
        assert_eq!(info.stream.kind, StreamKind::Audio);
        assert_eq!(info.codec.codec, CodecId::Pcm);
        assert_eq!(info.facts.decodable, Fact::Known(()));
        // mdhd timescale 1000 → time base 1/1000.
        let Fact::Known(base) = info.stream.time_base else {
            panic!("expected known time base");
        };
        assert_eq!(base.denominator(), 1000);

        let mut demuxer = demuxer;
        let packet = demuxer.read_packet().unwrap().unwrap();
        assert_eq!(packet.stream, StreamId(1));
        let pts = packet.pts.expect("mp4 carries pts");
        assert_eq!(pts.ticks, 0);
        assert_eq!(pts.provenance, TimestampProvenance::Carried);
        assert_eq!(packet.duration, Some(250));
    }

    #[test]
    fn pcm_track_decodes_canonical_and_native() {
        let mut demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(pcm_mp4())).unwrap();
        let stream_id = demuxer.streams()[0].stream.id;
        let packet = demuxer.read_packet().unwrap().unwrap();
        assert_eq!(packet.data.len(), 4); // one sample per packet: 2 ch × 2 B

        let mut decoder = demuxer.make_decoder(stream_id).unwrap();
        decoder.send_packet(packet).unwrap();
        match decoder.receive_frame().unwrap() {
            Some(Frame::Audio(frame)) => {
                assert_eq!(frame.buffer().frames(), 1);
                assert_eq!(frame.buffer().channels(), 2);
                // First interleaved sample pair: 1000 / -1000.
                let buf = frame.buffer();
                assert!((buf.channel(0).unwrap()[0] - 1000.0 / 32768.0).abs() < 1e-7);
                assert!((buf.channel(1).unwrap()[0] - (-1000.0 / 32768.0)).abs() < 1e-7);
            }
            _ => panic!("expected canonical audio frame"),
        }

        let mut demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(pcm_mp4())).unwrap();
        let packet = demuxer.read_packet().unwrap().unwrap();
        let mut native = demuxer.make_native_decoder(stream_id).unwrap();
        native.send_packet(packet).unwrap();
        match native.receive_frame().unwrap() {
            Some(Frame::NativeAudio(frame)) => {
                assert_eq!(
                    frame.format().sample_format,
                    ruviform_audio_core::SampleFormat::S16
                );
                assert_eq!(frame.samples()[0], 1000.0);
            }
            _ => panic!("expected native audio frame"),
        }
    }

    #[test]
    fn video_track_carries_facts_but_decode_is_unsupported() {
        let mut demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(av_mp4())).unwrap();
        let streams = demuxer.streams();
        assert_eq!(streams.len(), 2);
        let video_id = {
            let video = &streams[1];
            assert_eq!(video.stream.kind, StreamKind::Video);
            let facts = video.facts.video.as_ref().expect("video facts declared");
            assert_eq!(facts.width, Some(64));
            assert_eq!(facts.height, Some(36));
            assert_eq!(video.facts.decodable, Fact::Unsupported);
            video.stream.id
        };
        match demuxer.make_decoder(video_id) {
            Err(e) => assert_eq!(e.kind(), ErrorKind::Unsupported),
            Ok(_) => panic!("no video decoder may exist"),
        }

        // Packets still demux with carried ticks from stts.
        let mut video_packets = 0;
        while let Some(packet) = demuxer.read_packet().unwrap() {
            if packet.stream == video_id {
                video_packets += 1;
            }
        }
        assert_eq!(video_packets, 2);
    }

    fn isobmff_observation(demuxer: &impl Demuxer) -> &ruviform_media_io::IsobmffObservation {
        let Fact::Known(ruviform_media_io::ContainerObservation::Isobmff(observation)) =
            demuxer.container_observation()
        else {
            panic!("expected a known ISOBMFF observation");
        };
        observation
    }

    fn box_header_offset(bytes: &[u8], tag: &[u8; 4]) -> u64 {
        let tag_at = bytes
            .windows(4)
            .position(|window| window == tag)
            .expect("box tag must exist");
        u64::try_from(tag_at - 4).unwrap()
    }

    fn skipped_box<'a>(
        skipped: &'a [ruviform_media_io::IsobmffSkippedBox],
        path: &[[u8; 4]],
    ) -> &'a ruviform_media_io::IsobmffSkippedBox {
        skipped
            .iter()
            .find(|item| item.path == path)
            .unwrap_or_else(|| panic!("missing skipped box path {path:?}"))
    }

    #[test]
    fn observation_exposes_lossless_tables_chunks_and_skipped_paths() {
        use ruviform_media_io as mio;
        let bytes = rich_mp4(Some(vec![(4, 2)]), Some(vec![1, 5]));
        let demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(bytes.clone())).unwrap();
        let observation = isobmff_observation(&demuxer);
        assert_eq!(observation.semantics_version, 1);
        assert_eq!(
            observation.brands,
            Fact::Known(mio::IsobmffBrands {
                major_brand: *b"isom",
                minor_version: 0,
                compatible_brands: vec![*b"isom"],
            })
        );
        assert_eq!(
            observation.movie,
            Fact::Known(mio::IsobmffMovieFacts {
                version: 0,
                timescale: 1000,
                duration: 0,
            })
        );
        assert_eq!(observation.tracks.len(), 1);
        let track = &observation.tracks[0];
        assert_eq!(track.track_id, Fact::Known(7));
        assert_eq!(track.handler, Fact::Known(*b"soun"));
        assert_eq!(
            track.media,
            Fact::Known(mio::IsobmffMediaHeaderFacts {
                version: 0,
                timescale: 48000,
                duration: 6,
                language_packed: 0,
                language: "und".into(),
            })
        );
        assert_eq!(track.codec, Fact::Known(*b"sowt"));
        assert_eq!(track.sample_count, Fact::Known(6));
        assert_eq!(
            track.edit_list,
            Fact::Known(mio::IsobmffEditList {
                version: 0,
                entries: vec![mio::IsobmffEditListEntry {
                    segment_duration: 4,
                    media_time: 2,
                    media_rate_integer: 1,
                    media_rate_fraction: 0,
                }],
            })
        );
        assert_eq!(
            track.sync_samples,
            Fact::Known(mio::IsobmffSyncSamples::Indices(vec![1, 5]))
        );
        let Fact::Known(entries) = &track.sample_entries else {
            panic!("sample entries must be known");
        };
        assert_eq!(
            entries,
            &vec![mio::IsobmffSampleEntry::Sound(
                mio::IsobmffSoundSampleEntry {
                    format: *b"sowt",
                    channels: 1,
                    bits_per_sample: 16,
                    sample_rate: 48000,
                }
            )]
        );
        let Fact::Known(table) = &track.sample_table else {
            panic!("sample table must be known");
        };
        assert_eq!(
            table.time_to_sample,
            vec![mio::IsobmffTimeToSampleEntry {
                sample_count: 6,
                sample_delta: 100,
            }]
        );
        assert_eq!(
            table.sample_to_chunk,
            vec![
                mio::IsobmffSampleToChunkEntry {
                    first_chunk: 1,
                    samples_per_chunk: 2,
                    sample_description_index: 1,
                },
                mio::IsobmffSampleToChunkEntry {
                    first_chunk: 3,
                    samples_per_chunk: 1,
                    sample_description_index: 1,
                },
            ]
        );
        let mio::IsobmffChunkOffsets::Offset64(offsets) = &table.chunk_offsets else {
            panic!("fixture must use co64");
        };
        assert_eq!(offsets.len(), 4);
        assert_eq!(
            table
                .chunk_map
                .chunks
                .iter()
                .map(|chunk| chunk.sample_count)
                .collect::<Vec<_>>(),
            vec![2, 2, 1, 1]
        );
        assert_eq!(
            table
                .chunk_map
                .chunks
                .iter()
                .map(|chunk| chunk.first_sample)
                .collect::<Vec<_>>(),
            vec![0, 2, 4, 5]
        );
        assert_eq!(
            table
                .chunk_map
                .chunks
                .iter()
                .map(|chunk| chunk.byte_len)
                .collect::<Vec<_>>(),
            vec![4, 4, 2, 2]
        );
        let Fact::Known(skipped) = &observation.skipped_boxes else {
            panic!("skipped boxes must be known");
        };
        assert!(skipped.iter().any(|item| item.path == vec![*b"mdat"]));
        assert!(
            skipped
                .iter()
                .any(|item| item.path == vec![*b"moov", *b"trak", *b"zztr"])
        );

        let minf_child = skipped_box(skipped, &[*b"moov", *b"trak", *b"mdia", *b"minf", *b"smhd"]);
        assert_eq!(minf_child.offset, box_header_offset(&bytes, b"smhd"));
        assert_eq!(minf_child.size, 16);

        let stbl_child = skipped_box(
            skipped,
            &[*b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"zzst"],
        );
        assert_eq!(stbl_child.offset, box_header_offset(&bytes, b"zzst"));
        assert_eq!(stbl_child.size, 17);

        let esds = skipped_box(
            skipped,
            &[
                *b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"stsd", *b"sowt", *b"esds",
            ],
        );
        assert_eq!(esds.offset, box_header_offset(&bytes, b"esds"));
        assert_eq!(esds.size, 35);

        let wave = skipped_box(
            skipped,
            &[
                *b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"stsd", *b"sowt", *b"wave",
            ],
        );
        assert_eq!(wave.offset, box_header_offset(&bytes, b"wave"));
        assert_eq!(wave.size, 30);

        let nested = skipped_box(
            skipped,
            &[
                *b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"stsd", *b"sowt", *b"wave",
                *b"zzwv",
            ],
        );
        assert_eq!(nested.offset, box_header_offset(&bytes, b"zzwv"));
        assert_eq!(nested.size, 22);
    }

    #[test]
    fn observation_distinguishes_absent_and_empty_edit_and_sync_lists() {
        use ruviform_media_io as mio;
        let demuxer =
            io_symphonia::open_demuxer(std::io::Cursor::new(rich_mp4(None, None))).unwrap();
        let track = &isobmff_observation(&demuxer).tracks[0];
        assert_eq!(track.edit_list, Fact::NotDeclared);
        assert_eq!(
            track.sync_samples,
            Fact::Known(mio::IsobmffSyncSamples::All)
        );

        let demuxer =
            io_symphonia::open_demuxer(std::io::Cursor::new(rich_mp4(Some(vec![]), Some(vec![]))))
                .unwrap();
        let track = &isobmff_observation(&demuxer).tracks[0];
        assert_eq!(
            track.edit_list,
            Fact::Known(mio::IsobmffEditList {
                version: 0,
                entries: vec![],
            })
        );
        assert_eq!(
            track.sync_samples,
            Fact::Known(mio::IsobmffSyncSamples::Indices(vec![]))
        );
    }

    fn patch_u32_after_tag(bytes: &mut [u8], tag: &[u8; 4], body_offset: usize, value: u32) {
        let position = bytes
            .windows(4)
            .position(|window| window == tag)
            .expect("tag must exist");
        let at = position + 4 + body_offset;
        bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn malformed_sample_table(mut bytes: Vec<u8>, tag: &[u8; 4], body_offset: usize, value: u32) {
        patch_u32_after_tag(&mut bytes, tag, body_offset, value);
        let demuxer = io_symphonia::open_demuxer(std::io::Cursor::new(bytes)).unwrap();
        let track = &isobmff_observation(&demuxer).tracks[0];
        assert_eq!(track.sample_table, Fact::Malformed);
        assert_eq!(track.sample_count, Fact::Malformed);
    }

    #[test]
    fn observation_reports_table_truncation_overlong_and_count_mismatch_as_malformed() {
        // co64 declares two entries while the box body contains one (truncated table).
        malformed_sample_table(rich_mp4(None, None), b"co64", 4, 2);
        // stts expands to seven samples while stsz declares six (count mismatch).
        malformed_sample_table(rich_mp4(None, None), b"stts", 8, 7);
        // stsc coverage expands beyond the declared sample sizes (overlong table).
        malformed_sample_table(rich_mp4(None, None), b"stsc", 12, 3);
    }
}
