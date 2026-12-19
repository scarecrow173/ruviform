// First-party, original fixture and PCM (same terms as this workspace); no bank
// or sound was sampled from another author. Written as RIFF records, independent
// of the production parser. 0:0 selects an unlooped negative/positive pulse B;
// 42:0 selects repeating pulse A (keys 60/61), layered with B on key 61.
pub const A: [i16; 4] = [8192, -8192, 16384, -16384];
pub const B: [i16; 4] = [-4096, 4096, -12288, 12288];

fn text(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.resize(20, 0);
    b
}
fn chunk(tag: [u8; 4], bytes: &[u8]) -> Vec<u8> {
    let mut result = tag.to_vec();
    result.extend(u32::try_from(bytes.len()).unwrap().to_le_bytes());
    result.extend(bytes);
    if bytes.len() % 2 == 1 {
        result.push(0);
    }
    result
}
fn list(tag: [u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    chunk(*b"LIST", &[tag.as_slice(), &children.concat()].concat())
}
fn entry(tag: u16, arg: u16) -> Vec<u8> {
    [tag.to_le_bytes(), arg.to_le_bytes()].concat()
}
fn preset(name: &str, bank: u16, bag: u16) -> Vec<u8> {
    [
        text(name),
        entry(0, bank),
        bag.to_le_bytes().to_vec(),
        vec![0; 12],
    ]
    .concat()
}
fn instrument(name: &str, bag: u16) -> Vec<u8> {
    [text(name), bag.to_le_bytes().to_vec()].concat()
}
fn sample(name: &str, start: u32) -> Vec<u8> {
    let mut bytes = text(name);
    for v in [start, start + 128, start + 8, start + 120, 48_000] {
        bytes.extend(v.to_le_bytes());
    }
    bytes.extend([60, 0, 0, 0, 1, 0]);
    bytes
}

pub fn bank() -> Vec<u8> {
    let info = list(
        *b"INFO",
        &[
            chunk(*b"ifil", &[2, 0, 1, 0]),
            chunk(*b"isng", b"EMU8000\0"),
            chunk(*b"INAM", b"RF preview\0\0"),
        ],
    );
    let mut pcm = Vec::new();
    for wave in [A, B] {
        for i in 0..128 {
            pcm.extend(wave[i % 4].to_le_bytes());
        }
        pcm.extend([0u8; 92]);
    }
    let sdta = list(*b"sdta", &[chunk(*b"smpl", &pcm)]);
    let hdr = [
        preset("alt", 0, 0),
        preset("layers", 42, 1),
        preset("EOP", 0, 2),
    ]
    .concat();
    let pbag = [entry(0, 0), entry(1, 0), entry(2, 0)].concat();
    let pgen = [entry(41, 0), entry(41, 1), entry(0, 0)].concat();
    let inst = [
        instrument("B", 0),
        instrument("A plus B", 1),
        instrument("EOI", 3),
    ]
    .concat();
    let mut ibag = vec![];
    let mut igen = vec![];
    for (lo, hi, looping, sample) in [(60, 61, 0, 1), (60, 61, 1, 0), (61, 61, 1, 1)] {
        ibag.extend(entry(u16::try_from(igen.len() / 4).unwrap(), 0));
        for (op, val) in [
            (43, u16::from_le_bytes([lo, hi])),
            (33, 32768),
            (34, 32768),
            (54, looping),
            (53, sample),
        ] {
            igen.extend(entry(op, val));
        }
    }
    ibag.extend(entry(u16::try_from(igen.len() / 4).unwrap(), 0));
    igen.extend(entry(0, 0));
    let shdr = [sample("A", 0), sample("B", 174), text("EOS"), vec![0; 26]].concat();
    let pdta = list(
        *b"pdta",
        &[
            chunk(*b"phdr", &hdr),
            chunk(*b"pbag", &pbag),
            chunk(*b"pmod", &[0; 10]),
            chunk(*b"pgen", &pgen),
            chunk(*b"inst", &inst),
            chunk(*b"ibag", &ibag),
            chunk(*b"imod", &[0; 10]),
            chunk(*b"igen", &igen),
            chunk(*b"shdr", &shdr),
        ],
    );
    chunk(
        *b"RIFF",
        &[b"sfbk".as_slice(), &info, &sdta, &pdta].concat(),
    )
}

pub fn at(bytes: &[u8], tag: [u8; 4]) -> usize {
    bytes.windows(4).position(|x| x == tag).unwrap() + 8
}
