//! RFC 8794 §6.2 and RFC 9559 §10.3. A narrow, conservative proof for
//! a single finite or unknown-size Segment on an immutable snapshot. Unsupported
//! elements, unknown children and incomplete structures use the unmodified
//! demuxer. No EOF error conversion. Never inspect codec payloads.
use ruviform_media_io::MediaSource;
use std::{
    any::Any,
    io::{Cursor, Read, Result, Seek, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const EBML: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_a966;
const TRACKS: u32 = 0x1654_ae6b;
const CLUSTER: u32 = 0x1f43_b675;
const CUES: u32 = 0x1c53_bb6b;
const SEEK_HEAD: u32 = 0x114d_9b74;
const TAGS: u32 = 0x1254_c367;

pub(super) struct Budget<'a> {
    elements: usize,
    metadata: usize,
    cancel: Option<&'a AtomicBool>,
    limit_hit: bool,
}
pub(super) fn complete_unknown(bytes: &[u8], cancel: &AtomicBool) -> bool {
    prove(bytes, Some(cancel)).is_some()
}

impl<'a> Budget<'a> {
    pub(super) fn for_observation(cancel: &'a AtomicBool) -> Self {
        Self::bounded_observation(cancel, 131_072)
    }

    pub(super) fn bounded_observation(cancel: &'a AtomicBool, max_elements: usize) -> Self {
        Self {
            elements: max_elements.min(131_072),
            metadata: 2 * 1024 * 1024,
            cancel: Some(cancel),
            limit_hit: false,
        }
    }
}

impl Budget<'_> {
    pub(super) const fn limit_hit(&self) -> bool {
        self.limit_hit
    }

    fn charge(&mut self, n: usize) -> Option<()> {
        if self.cancel.is_some_and(|f| f.load(Ordering::Acquire)) {
            return None;
        }
        let Some(remaining) = self.metadata.checked_sub(n) else {
            self.limit_hit = true;
            return None;
        };
        self.metadata = remaining;
        Some(())
    }
    pub(super) fn vint(&mut self, bytes: &mut &[u8], id: bool) -> Option<(u64, usize)> {
        let width = bytes.first()?.leading_zeros() as usize + 1;
        if width > 8 || id && width > 4 {
            return None;
        }
        self.charge(width)?;
        let encoded = take(bytes, width)?;
        let raw = encoded
            .iter()
            .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let val = raw ^ (1u64 << (7 * width));
        if id && (val == maximum(width) || width > 1 && val < maximum(width - 1)) {
            return None;
        }
        Some((if id { raw } else { val }, width))
    }
    pub(super) fn header(&mut self, bytes: &mut &[u8]) -> Option<(u32, u64, usize)> {
        let Some(remaining) = self.elements.checked_sub(1) else {
            self.limit_hit = true;
            return None;
        };
        self.elements = remaining;
        let id = u32::try_from(self.vint(bytes, true)?.0).ok()?;
        let (size, width) = self.vint(bytes, false)?;
        Some((id, size, width))
    }
    pub(super) fn element<'b>(&mut self, bytes: &mut &'b [u8]) -> Option<(u32, &'b [u8])> {
        let (id, size, width) = self.header(bytes)?;
        if size == maximum(width) {
            return None;
        }
        Some((id, take(bytes, usize::try_from(size).ok()?)?))
    }
    fn children(&mut self, parent: u32, mut bytes: &[u8], depth: u8) -> Option<()> {
        if depth > 8 {
            return None;
        }
        let mut required = 0u8;
        while !bytes.is_empty() {
            let (id, body) = self.element(&mut bytes)?;
            match (parent, id) {
                (EBML, 0x4282) => {
                    if required != 0 || !matches!(body, b"matroska" | b"webm") {
                        return None;
                    }
                    required = 1;
                }
                (SEGMENT, INFO | TRACKS | CLUSTER) => {
                    let flag = match id {
                        INFO => 1,
                        TRACKS => 2,
                        _ => 4,
                    };
                    if id != CLUSTER && required & flag != 0 {
                        return None;
                    }
                    required |= flag;
                    self.children(id, body, depth + 1)?;
                }
                (TRACKS, 0xae) => {
                    required = 1;
                    self.children(id, body, depth + 1)?;
                }
                (CLUSTER, 0xe7) => {
                    if required != 0 || !(1..=8).contains(&body.len()) {
                        return None;
                    }
                    required = 1;
                    self.charge(body.len())?;
                }
                (0xa0, 0xa1) => {
                    if required != 0 {
                        return None;
                    }
                    required = 1;
                    self.block(body)?;
                }
                (CLUSTER, 0xa3) => self.block(body)?,
                (SEGMENT, SEEK_HEAD | TAGS | CUES)
                | (SEEK_HEAD, 0x4dbb)
                | (0xae, 0xe1 | 0xe0)
                | (TAGS, 0x7373)
                | (0x7373, 0x63c0 | 0x67c8)
                | (0x67c8, 0x67c8)
                | (CLUSTER, 0xa0)
                | (CUES, 0xbb)
                | (0xbb, 0xb7) => self.children(id, body, depth + 1)?,
                (_, 0xbf) if body.len() == 4 => self.charge(4)?,
                _ if leaf(parent, id) => self.charge(body.len())?,
                _ => return None,
            }
        }
        match parent {
            SEGMENT if required != 7 => None,
            EBML | TRACKS | CLUSTER | 0xa0 if required != 1 => None,
            _ => Some(()),
        }
    }
    fn block(&mut self, mut bytes: &[u8]) -> Option<()> {
        let (track, width) = self.vint(&mut bytes, false)?;
        if track == 0 || track == maximum(width) {
            return None;
        }
        self.charge(3)?;
        let flags = take(&mut bytes, 3)?[2];
        let mode = (flags >> 1) & 3;
        if mode == 0 {
            return (!bytes.is_empty()).then_some(());
        }
        self.charge(1)?;
        let count = usize::from(take(&mut bytes, 1)?[0]) + 1;
        if count < 2 {
            return None;
        }
        if mode == 2 {
            return (!bytes.is_empty() && bytes.len().is_multiple_of(count)).then_some(());
        }
        let mut sum = 0u64;
        let mut prior = 0u64;
        for index in 0..count - 1 {
            let size = if mode == 1 {
                let mut length = 0u64;
                loop {
                    self.charge(1)?;
                    let b = take(&mut bytes, 1)?[0];
                    length = length.checked_add(u64::from(b))?;
                    if b != 255 {
                        break length;
                    }
                }
            } else {
                let (raw, w) = self.vint(&mut bytes, false)?;
                if index == 0 {
                    raw
                } else {
                    let bias = maximum(w) >> 1;
                    prior.checked_add(raw)?.checked_sub(bias)?
                }
            };
            if size == 0 {
                return None;
            }
            sum = sum.checked_add(size)?;
            prior = size;
        }
        (sum < bytes.len() as u64).then_some(())
    }
}
fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (prefix, rest) = bytes.split_at_checked(n)?;
    *bytes = rest;
    Some(prefix)
}
const fn maximum(width: usize) -> u64 {
    (1u64 << (width * 7)) - 1
}
fn leaf(parent: u32, id: u32) -> bool {
    // Conservative subset: a new master never gets treated as opaque data.
    matches!(
        (parent, id),
        (_, 0xec)
            | (EBML, 0x4286 | 0x42f7 | 0x42f2 | 0x42f3 | 0x4287 | 0x4285)
            | (0x4dbb, 0x53ab | 0x53ac)
            | (
                INFO,
                0x002a_d7b1 | 0x73a4 | 0x4489 | 0x4d80 | 0x5741 | 0x4461 | 0x7ba9
            )
            | (
                0xae,
                0xd7 | 0x73c5
                    | 0x83
                    | 0xb9
                    | 0x88
                    | 0x55aa
                    | 0x9c
                    | 0x0023_e383
                    | 0x536e
                    | 0x0022_b59c
                    | 0x86
                    | 0x63a2
                    | 0x56aa
                    | 0x56bb
                    | 0x55ee
            )
            | (0xe1, 0xb5 | 0x78b5 | 0x9f | 0x6264)
            | (0xe0, 0x9a | 0x53b8 | 0xb0 | 0xba | 0x54b0 | 0x54ba | 0x54b2)
            | (0x63c0, 0x63c5 | 0x68ca | 0x63ca)
            | (0x67c8, 0x45a3 | 0x447a | 0x4484 | 0x4487 | 0x4485)
            | (CLUSTER, 0xa7 | 0xab)
            | (0xa0, 0x9b | 0xfb | 0x75a2 | 0xa4)
            | (0xbb, 0xb3)
            | (0xb7, 0xf7 | 0xf1 | 0xf0 | 0xb2 | 0x5378)
    )
}

#[derive(Debug, Clone, Copy)]
struct Patch {
    start: usize,
    encoded: [u8; 8],
    width: usize,
}
#[derive(Debug, Clone, Copy)]
enum Restart {
    Finite,
    Unknown(Patch),
}

// An eligible finite document needs no virtual length substitution. Do not
// use its proof as evidence for an unknown-size Segment in other consumers.
fn prove(bytes: &[u8], cancel: Option<&AtomicBool>) -> Option<Patch> {
    match prove_for_restart(bytes, cancel)? {
        Restart::Finite => None,
        Restart::Unknown(patch) => Some(patch),
    }
}

fn prove_for_restart(mut bytes: &[u8], cancel: Option<&AtomicBool>) -> Option<Restart> {
    let mut budget = Budget {
        elements: 131_072,
        metadata: 2 * 1024 * 1024,
        cancel,
        limit_hit: false,
    };
    let len = bytes.len();
    if !bytes.starts_with(&EBML.to_be_bytes()) {
        return None;
    }
    let (_, header) = budget.element(&mut bytes)?;
    budget.children(EBML, header, 1)?;
    let (id, size, width) = budget.header(&mut bytes)?;
    let actual = bytes.len() as u64;
    let unknown = size == maximum(width);
    if id != SEGMENT || actual >= maximum(width) || (!unknown && size != actual) {
        return None;
    }
    budget.children(SEGMENT, bytes, 1)?;
    if !unknown {
        return Some(Restart::Finite);
    }
    let start = len - bytes.len() - width;
    let encoded = ((1u64 << (width * 7)) | bytes.len() as u64).to_be_bytes();
    Some(Restart::Unknown(Patch {
        start,
        encoded,
        width,
    }))
}
#[derive(Clone)]
pub(crate) struct Snapshot(Arc<dyn AsRef<[u8]> + Send + Sync>, Restart);
impl AsRef<[u8]> for Snapshot {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref().as_ref()
    }
}
impl Snapshot {
    pub(crate) fn stream(&self) -> Box<dyn MediaSource> {
        let source = Cursor::new(self.clone());
        match self.1 {
            Restart::Finite => Box::new(source),
            Restart::Unknown(patch) => Box::new(View {
                source,
                patch,
                pos: 0,
            }),
        }
    }
}
struct View<S> {
    source: S,
    patch: Patch,
    pos: u64,
}
impl<S: Read> Read for View<S> {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        let n = self.source.read(b)?;
        let p = &self.patch;
        if let Ok(pos) = usize::try_from(self.pos) {
            let start = pos.max(p.start);
            let end = pos.saturating_add(n).min(p.start + p.width);
            if start < end {
                let offset = 8 - p.width + (start - p.start);
                b[start - pos..end - pos]
                    .copy_from_slice(&p.encoded[offset..offset + (end - start)]);
            }
        }
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}
impl<S: Seek> Seek for View<S> {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        self.pos = self.source.seek(pos)?;
        Ok(self.pos)
    }
}
fn snapshot(source: &dyn Any) -> Option<&[u8]> {
    fn bytes<T: AsRef<[u8]> + 'static>(s: &dyn Any) -> Option<&[u8]> {
        let c = s.downcast_ref::<Cursor<T>>()?;
        (c.position() == 0).then(|| c.get_ref().as_ref())
    }
    bytes::<Vec<u8>>(source)
        .or_else(|| bytes::<Box<[u8]>>(source))
        .or_else(|| bytes::<Arc<[u8]>>(source))
        .or_else(|| bytes::<&'static [u8]>(source))
}

pub(super) fn view(
    mut source: impl MediaSource + 'static,
    cancel: Option<&AtomicBool>,
) -> (Box<dyn MediaSource>, Option<Snapshot>) {
    fn own<T: Default + AsRef<[u8]> + Send + Sync + 'static>(
        source: &mut dyn Any,
        restart: Restart,
    ) -> Option<Snapshot> {
        let cursor = source.downcast_mut::<Cursor<T>>()?;
        Some(Snapshot(
            Arc::new(std::mem::take(cursor.get_mut())),
            restart,
        ))
    }
    // Reuse only a proof tied to the exact immutable bytes, across independent
    // read cursors. Never snapshot a file/live source or duplicate its payload.
    if let Some(restart) = snapshot(&source).and_then(|s| prove_for_restart(s, cancel))
        && let Some(data) = own::<Vec<u8>>(&mut source, restart)
            .or_else(|| own::<Box<[u8]>>(&mut source, restart))
            .or_else(|| own::<Arc<[u8]>>(&mut source, restart))
            .or_else(|| own::<&'static [u8]>(&mut source, restart))
    {
        return (data.stream(), Some(data));
    }
    (Box::new(source), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_io::Demuxer;
    fn element(id: u32, body: &[u8]) -> Vec<u8> {
        let bytes = id.to_be_bytes();
        let mut b = bytes[id.leading_zeros() as usize / 8..].to_vec();
        b.extend_from_slice(&(0x4000 | u16::try_from(body.len()).unwrap()).to_be_bytes());
        b.extend_from_slice(body);
        b
    }
    fn sample(unknown: bool, doctype: &[u8], block: &[u8]) -> Vec<u8> {
        let mut b = element(
            EBML,
            &[
                element(0x4282, doctype),
                element(0x4287, &[4]),
                element(0x4285, &[2]),
            ]
            .concat(),
        );
        let info = element(
            INFO,
            &[
                element(0x002a_d7b1, &[15, 66, 64]),
                element(0x4d80, b"RF"),
                element(0x5741, b"RF"),
            ]
            .concat(),
        );
        let audio = element(
            0xe1,
            &[element(0xb5, &48000f64.to_be_bytes()), element(0x9f, &[1])].concat(),
        );
        let track = element(
            0xae,
            &[
                element(0xd7, &[1]),
                element(0x73c5, &[1]),
                element(0x83, &[2]),
                element(0x86, b"A_OPUS"),
                element(0x63a2, b"OpusHead\x01\x01\0\0\x80\xbb\0\0\0\0\0"),
                audio,
            ]
            .concat(),
        );
        let tracks = element(TRACKS, &track);
        let cluster = element(
            CLUSTER,
            &[element(0xe7, &[0]), element(0xa3, block)].concat(),
        );
        let body = [info, tracks, cluster].concat();
        b.extend_from_slice(&SEGMENT.to_be_bytes());
        let size = if unknown {
            maximum(8)
        } else {
            body.len() as u64
        };
        b.extend_from_slice(&((1 << 56) | size).to_be_bytes());
        b.extend_from_slice(&body);
        b
    }
    const PACKET: &[u8] = &[0x81, 0, 0, 0x80, 0xf8, 0xff, 0xfe];
    #[test]
    fn two_containers_same_packets_and_stable_eof() {
        for doc in [b"webm".as_slice(), b"matroska"] {
            let mut expected = None;
            for unknown in [false, true] {
                let bytes = sample(unknown, doc, PACKET);
                let mut d = crate::open_demuxer(Cursor::new(bytes)).unwrap();
                let packet = d.read_packet().unwrap().unwrap();
                assert_eq!(packet.data, &PACKET[4..]);
                if unknown {
                    assert_eq!(Some(packet), expected);
                } else {
                    expected = Some(packet);
                }
                for _ in 0..2 {
                    assert!(d.read_packet().unwrap().is_none());
                    d.seek(ruviform_media_core::MediaTime::new(
                        0,
                        ruviform_media_core::TimeBase::COMMON_90K,
                    ))
                    .unwrap();
                    let again = d.read_packet().unwrap().unwrap();
                    assert_eq!(again.data, &PACKET[4..]);
                    assert_eq!(again.stream, expected.as_ref().unwrap().stream);
                    assert_eq!(again.pts, expected.as_ref().unwrap().pts);
                }
                assert!(d.read_packet().unwrap().is_none());
                assert!(d.read_packet().unwrap().is_none());
            }
        }
    }
    #[test]
    fn finite_restart_requires_one_complete_document_with_exact_size() {
        let bytes = sample(false, b"webm", PACKET);
        let (_, restart) = view(Cursor::new(bytes.clone()), None);
        let mut copy = Vec::new();
        restart.unwrap().stream().read_to_end(&mut copy).unwrap();
        assert_eq!(copy, bytes);
        let denied = |b| assert!(view(Cursor::new(b), None).1.is_none());
        for cut in [1, 10, 128] {
            denied(bytes[..bytes.len() - cut].to_vec());
        }
        denied([bytes.clone(), element(0xec, &[0])].concat());
        denied([bytes.clone(), bytes.clone()].concat());
        denied(sample(false, b"webm", &[0x81, 0, 0, 0x84, 1, 0, 1, 2]));
        let mut positioned = Cursor::new(bytes.clone());
        positioned.set_position(1);
        assert!(view(positioned, None).1.is_none());
        assert!(
            view(Cursor::new(bytes), Some(&AtomicBool::new(true)))
                .1
                .is_none()
        );
    }
    #[test]
    fn only_complete_single_documents_are_eligible() {
        let b = sample(true, b"webm", PACKET);
        assert!(prove(&b, None).is_some());
        assert!(prove(&sample(false, b"webm", PACKET), None).is_none());
        assert!(prove(&sample(true, b"unknown", PACKET), None).is_none());
        for n in [1, 10, 128] {
            assert!(prove(&b[..b.len() - n], None).is_none());
        }
        for suffix in [&[0x18][..], &[0xec, 0x01], &[0xec, 0xff], &b] {
            assert!(prove(&[&b[..], suffix].concat(), None).is_none());
        }
        assert!(
            crate::open_matroska_snapshot(b, &AtomicBool::new(true))
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn proof_is_bound_to_same_immutable_bytes_after_seek() {
        let b: Arc<[u8]> = sample(true, b"webm", PACKET).into();
        let known = sample(false, b"webm", PACKET);
        let patch = prove(&b, None).unwrap();
        let (mut view, _) = view(Cursor::new(b.clone()), None);
        for i in (patch.start - 1..=patch.start + 8).rev() {
            view.seek(SeekFrom::Start(i as u64)).unwrap();
            let mut pair = [0; 2];
            view.read_exact(&mut pair).unwrap();
            assert_eq!(pair, known[i..i + 2]);
        }
        assert_eq!(
            &b[patch.start..patch.start + 8],
            b"\x01\xff\xff\xff\xff\xff\xff\xff"
        );
    }
    #[test]
    fn all_lace_modes_and_incomplete_payloads() {
        for (flags, body) in [
            (2, &[1, 1, 20, 21][..]),
            (4, &[1, 20, 21]),
            (6, &[2, 0x81, 0xbf, 20, 21, 22]),
        ] {
            let mut block = vec![0x81, 0, 0, flags];
            block.extend_from_slice(body);
            assert!(prove(&sample(true, b"webm", &block), None).is_some());
            block.pop();
            assert!(prove(&sample(true, b"webm", &block), None).is_none());
        }
        assert!(prove(&sample(true, b"webm", &[0x81, 0, 0, 2, 1, 255]), None).is_none());
    }

    #[test]
    fn opaque_io_failure_cannot_become_a_patched_eof() {
        struct Fails(Cursor<Vec<u8>>);
        impl Read for Fails {
            fn read(&mut self, _: &mut [u8]) -> Result<usize> {
                Err(std::io::Error::other("source failed"))
            }
        }
        impl Seek for Fails {
            fn seek(&mut self, p: SeekFrom) -> Result<u64> {
                self.0.seek(p)
            }
        }
        let bytes = sample(true, b"webm", PACKET);
        let source = Fails(Cursor::new(bytes));
        assert!(snapshot(&source).is_none());
        assert!(crate::open_demuxer(source).is_err());
        let mut finite = sample(false, b"webm", PACKET);
        finite.pop();
        assert!(prove(&finite, None).is_none());
        if let Ok(mut d) = crate::open_demuxer(Cursor::new(finite)) {
            assert!(d.read_packet().is_err());
        }
    }
}
