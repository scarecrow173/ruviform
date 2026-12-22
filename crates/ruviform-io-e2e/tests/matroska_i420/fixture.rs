//! An independent uncompressed Matroska wire fixture. Its endian encoding,
//! dimensions, clock fields, and payloads do not call the product reader.
fn element(id: u32, payload: &[u8]) -> Vec<u8> {
    let id = id.to_be_bytes();
    let start = id.iter().position(|n| *n != 0).unwrap();
    let length = u64::try_from(payload.len()).unwrap();
    let size_len = (1..=8).find(|n| length < (1u64 << (n * 7)) - 1).unwrap();
    let size = ((1u64 << (size_len * 7)) | length).to_be_bytes();
    [&id[start..], &size[8 - size_len..], payload].concat()
}

fn master(id: u32, children: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    element(id, &children.into_iter().flatten().collect::<Vec<_>>())
}

fn number(id: u32, n: u64) -> Vec<u8> {
    let raw = n.to_be_bytes();
    let start = raw.iter().position(|n| *n != 0).unwrap_or(7);
    element(id, &raw[start..])
}

pub(crate) struct Spec {
    pub width: u64,
    pub height: u64,
    pub fourcc: [u8; 4],
    pub range: Option<u64>,
    pub primaries: Option<u64>,
    pub progressive: Option<u64>,
    pub cluster_time: Option<u64>,
    pub scale: Option<u64>,
    pub codec_delay: Option<u64>,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            width: 2,
            height: 2,
            fourcc: *b"I420",
            range: Some(2),
            primaries: Some(1),
            progressive: Some(2),
            cluster_time: Some(0),
            scale: Some(1_000_000),
            codec_delay: None,
        }
    }
}

pub(crate) fn track(id: u64, uid: u64, spec: &Spec) -> Vec<u8> {
    let color = master(
        0x55b0,
        [number(0x55b1, 1), number(0x55ba, 1)]
            .into_iter()
            .chain(spec.range.map(|n| number(0x55b9, n)))
            .chain(spec.primaries.map(|n| number(0x55bb, n))),
    );
    let video = master(
        0xe0,
        [
            number(0xb0, spec.width),
            number(0xba, spec.height),
            element(0x002e_b524, &spec.fourcc),
            color,
        ]
        .into_iter()
        .chain(spec.progressive.map(|n| number(0x9a, n))),
    );
    master(
        0xae,
        [
            number(0xd7, id),
            number(0x73c5, uid),
            number(0x83, 1),
            element(0x86, b"V_UNCOMPRESSED"),
            number(0x0023_e383, 40_000_000),
            video,
        ]
        .into_iter()
        .chain(spec.codec_delay.map(|ns| number(0x56aa, ns))),
    )
}

pub(crate) fn simple(track: u8, tick: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    block(0xa3, track, tick, flags, payload)
}

pub(crate) fn other_group() -> Vec<u8> {
    block_group(1, &[99, 98, 97, 96, 9, 8])
}

pub(crate) fn block_group(track: u8, payload: &[u8]) -> Vec<u8> {
    master(0xa0, [block(0xa1, track, 0, 0, payload)])
}

fn block(id: u32, track: u8, tick: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    let [a, b] = tick.to_be_bytes();
    element(id, &[&[0x80 | track, a, b, flags], payload].concat())
}

pub(crate) fn fixture(spec: &Spec, blocks: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    with_entries(
        spec,
        [track(1, 91, &Spec::default()), track(2, 92, spec)],
        blocks,
    )
}

pub(crate) fn declared_track(
    number_value: Option<u64>,
    uid: Option<u64>,
    kind: Option<u64>,
    codec: &[u8],
) -> Vec<u8> {
    master(
        0xae,
        number_value
            .map(|v| number(0xd7, v))
            .into_iter()
            .chain(uid.map(|v| number(0x73c5, v)))
            .chain(kind.map(|v| number(0x83, v)))
            .chain([element(0x86, codec)]),
    )
}

pub(crate) fn with_entries(
    spec: &Spec,
    entries: impl IntoIterator<Item = Vec<u8>>,
    blocks: impl IntoIterator<Item = Vec<u8>>,
) -> Vec<u8> {
    let header = master(
        0x1a45_dfa3,
        [
            element(0x4282, b"matroska"),
            number(0x4287, 4),
            number(0x4285, 2),
            number(0x4286, 1),
            number(0x42f7, 1),
            number(0x42f2, 4),
            number(0x42f3, 8),
        ],
    );
    let info = master(
        0x1549_a966,
        [
            element(0x4d80, b"wire oracle"),
            element(0x5741, b"wire oracle"),
        ]
        .into_iter()
        .chain(spec.scale.map(|n| number(0x002a_d7b1, n))),
    );
    let tracks = master(0x1654_ae6b, entries);
    let cluster = master(
        0x1f43_b675,
        spec.cluster_time
            .map(|t| number(0xe7, t))
            .into_iter()
            .chain(blocks),
    );
    [header, master(0x1853_8067, [info, tracks, cluster])].concat()
}
