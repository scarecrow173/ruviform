//! Borrow the input; allocate nothing. These are admission checks for the
//! pinned `RustySynth` reader, not a parallel soundfont decoder.
use crate::Error;

const TABLE_LIMIT: usize = 65_536;
const ZONE_GEN_LIMIT: usize = 64;
const TABLES: [(&[u8; 4], usize); 9] = [
    (b"phdr", 38),
    (b"pbag", 4),
    (b"pmod", 10),
    (b"pgen", 4),
    (b"inst", 22),
    (b"ibag", 4),
    (b"imod", 10),
    (b"igen", 4),
    (b"shdr", 46),
];

fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn dword(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn require(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::Malformed) }
}

fn chunk<'a>(cursor: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8]), Error> {
    let (header, tail) = cursor.split_at_checked(8).ok_or(Error::Malformed)?;
    let size = usize::try_from(dword(header, 4)).map_err(|_| Error::InputLimit)?;
    let (data, after) = tail.split_at_checked(size).ok_or(Error::Malformed)?;
    if size % 2 != 0 {
        // RIFF pad excluded from declared size. This parser does not consume
        // it: distinguish missing/bad padding from valid but unsupported input.
        require(after.first() == Some(&0))?;
        return Err(Error::Unsupported);
    }
    *cursor = after;
    Ok((&header[..4], data))
}

fn list<'a>(cursor: &mut &'a [u8], expected: &[u8]) -> Result<&'a [u8], Error> {
    let (id, contents) = chunk(cursor)?;
    require(id == b"LIST")?;
    contents.strip_prefix(expected).ok_or(Error::Malformed)
}

fn info(mut data: &[u8]) -> Result<(), Error> {
    let ids = [
        *b"ifil", *b"isng", *b"INAM", *b"irom", *b"iver", *b"ICRD", *b"IENG", *b"IPRD", *b"ICOP",
        *b"ICMT", *b"ISFT",
    ];
    let mut seen = 0u16;
    while !data.is_empty() {
        let (id, value) = chunk(&mut data)?;
        let index = ids
            .iter()
            .position(|x| x.as_slice() == id)
            .ok_or(Error::Unsupported)?;
        let bit = 1u16 << index;
        require(seen & bit == 0)?;
        seen |= bit;
        match id {
            b"ifil" | b"iver" => {
                require(value.len() == 4)?;
                if id == b"ifil" && (word(value, 0) != 2 || word(value, 2) > 4) {
                    return Err(Error::Unsupported);
                }
            }
            _ => {
                // The parser allocates each declared INFO string. Bound before
                // parsing; require the SF2 zero terminator (possibly padded).
                if value.len() > 65_536 {
                    return Err(Error::RecordLimit);
                }
                require(value.last() == Some(&0))?;
            }
        }
    }
    require(seen & 7 == 7)
}

fn sample_payload(mut data: &[u8]) -> Result<&[u8], Error> {
    let (id, samples) = chunk(&mut data)?;
    require(id == b"smpl" && samples.len() >= 4)?;
    if samples.starts_with(b"OggS") {
        return Err(Error::Unsupported);
    }
    if !data.is_empty() {
        let (id, _) = chunk(&mut data)?;
        return Err(if id == b"smpl" {
            Error::Malformed
        } else {
            Error::Unsupported
        });
    }
    Ok(samples)
}

struct Table<'a> {
    bytes: &'a [u8],
    width: usize,
}

impl Table<'_> {
    fn count(&self) -> usize {
        self.bytes.len() / self.width
    }

    fn record(&self, idx: usize) -> &[u8] {
        &self.bytes[idx * self.width..(idx + 1) * self.width]
    }

    fn index(&self, idx: usize, field: usize) -> usize {
        usize::from(word(self.record(idx), field))
    }

    fn terminal(&self, label: &[u8], mutable_field: Option<usize>) -> Result<(), Error> {
        let last = self.record(self.count() - 1);
        require(last.starts_with(label) && last[label.len()] == 0)?;
        for (i, byte) in last.iter().enumerate().skip(20) {
            let changed = mutable_field.is_some_and(|n| i == n || i == n + 1);
            require(changed || *byte == 0)?;
        }
        Ok(())
    }
}

fn table<'a>(pdta: &mut &'a [u8], slot: usize) -> Result<Table<'a>, Error> {
    let (id, bytes) = chunk(pdta)?;
    let (expected, width) = TABLES[slot];
    require(id == expected && !bytes.is_empty() && bytes.len().is_multiple_of(width))?;
    if bytes.len() / width > TABLE_LIMIT {
        return Err(Error::RecordLimit);
    }
    Ok(Table { bytes, width })
}

/// Require whole-table ownership, monotonic ranges, genuine terminal
/// records, bounded zone work, and valid (never terminal) local targets.
fn hierarchy(
    headers: &Table<'_>,
    bag_offset: usize,
    bags: &Table<'_>,
    mods: &Table<'_>,
    gens: &Table<'_>,
    selector: u16,
    target_count: usize,
) -> Result<(), Error> {
    require(headers.count() >= 2 && bags.count() >= 2)?;
    require(headers.index(0, bag_offset) == 0)?;
    require(headers.index(headers.count() - 1, bag_offset) == bags.count() - 1)?;
    require(bags.index(0, 0) == 0 && bags.index(0, 2) == 0)?;
    let end = bags.count() - 1;
    require(bags.index(end, 0) == gens.count() - 1 && bags.index(end, 2) == mods.count() - 1)?;
    require(gens.record(gens.count() - 1).iter().all(|&x| x == 0))?;
    require(mods.record(mods.count() - 1).iter().all(|&x| x == 0))?;
    for header in 0..headers.count() - 1 {
        // Do not present the backend's lossy replacement as the actual name.
        if !headers.record(header)[..20]
            .iter()
            .take_while(|x| **x != 0)
            .all(|x| (32..=126).contains(x))
        {
            return Err(Error::Unsupported);
        }
        let start = headers.index(header, bag_offset);
        let stop = headers.index(header + 1, bag_offset);
        require(start < stop && stop <= end)?;
        for i in start..stop {
            let first = bags.index(i, 0);
            let next = bags.index(i + 1, 0);
            let mod_start = bags.index(i, 2);
            let mod_stop = bags.index(i + 1, 2);
            require(first <= next && next < gens.count())?;
            require(mod_start <= mod_stop && mod_stop < mods.count())?;
            if next - first > ZONE_GEN_LIMIT {
                return Err(Error::RecordLimit);
            }
            let mut has_target = false;
            let mut seen = 0u64;
            for g in first..next {
                let op = word(gens.record(g), 0);
                if op >= 60 {
                    return Err(Error::Unsupported);
                }
                require(seen & (1u64 << op) == 0)?;
                seen |= 1u64 << op;
                if op == 41 || op == 53 {
                    require(op == selector && g + 1 == next && gens.index(g, 2) < target_count)?;
                    has_target = true;
                }
            }
            // Only the first zone may omit its selector (a global zone);
            // a global-only header has no local region.
            require(has_target || (i == start && i + 1 < stop))?;
        }
    }
    Ok(())
}

fn samples(table: &Table<'_>, frames: usize) -> Result<(), Error> {
    require(table.count() >= 2)?;
    table.terminal(b"EOS", None)?;
    for i in 0..table.count() - 1 {
        let s = table.record(i);
        let offsets = [20, 24, 28, 32].map(|n| u64::from(dword(s, n)));
        let [start, end, loop_start, loop_end] = offsets;
        require(start < end && end < frames as u64)?;
        require(start <= loop_start && loop_start < loop_end && loop_end <= end)?;
        require(dword(s, 36) > 0 && i32::try_from(dword(s, 36)).is_ok())?;
        let kind = word(s, 44);
        if !matches!(kind, 1 | 2 | 4 | 8) {
            return Err(Error::Unsupported);
        }
        if kind != 1 {
            let link = usize::from(word(s, 42));
            require(link < table.count() - 1 && link != i)?;
            let other = table.record(link);
            let paired_kind = match kind {
                2 => 4,
                4 => 2,
                _ => 8,
            };
            require(word(other, 44) == paired_kind && usize::from(word(other, 42)) == i)?;
        }
    }
    Ok(())
}

struct Hydra<'a> {
    sample_data: &'a [u8],
    ph: Table<'a>,
    pb: Table<'a>,
    pm: Table<'a>,
    pg: Table<'a>,
    ih: Table<'a>,
    ib: Table<'a>,
    im: Table<'a>,
    ig: Table<'a>,
    sh: Table<'a>,
}

fn hydra(bytes: &[u8]) -> Result<Hydra<'_>, Error> {
    if !bytes.starts_with(b"RIFF") {
        return Err(Error::Unsupported);
    }
    let mut whole = bytes;
    let (_, body) = chunk(&mut whole)?;
    require(whole.is_empty())?;
    let mut lists = body.strip_prefix(b"sfbk").ok_or(Error::Unsupported)?;
    info(list(&mut lists, b"INFO")?)?;
    let sample_data = sample_payload(list(&mut lists, b"sdta")?)?;
    let mut pdta = list(&mut lists, b"pdta")?;
    require(lists.is_empty())?;
    let ph = table(&mut pdta, 0)?;
    let pb = table(&mut pdta, 1)?;
    let pm = table(&mut pdta, 2)?;
    let pg = table(&mut pdta, 3)?;
    let ih = table(&mut pdta, 4)?;
    let ib = table(&mut pdta, 5)?;
    let im = table(&mut pdta, 6)?;
    let ig = table(&mut pdta, 7)?;
    let sh = table(&mut pdta, 8)?;
    require(pdta.is_empty())?;
    Ok(Hydra {
        sample_data,
        ph,
        pb,
        pm,
        pg,
        ih,
        ib,
        im,
        ig,
        sh,
    })
}

pub(super) fn validate(bytes: &[u8]) -> Result<(), Error> {
    let Hydra {
        sample_data,
        ph,
        pb,
        pm,
        pg,
        ih,
        ib,
        im,
        ig,
        sh,
    } = hydra(bytes)?;
    let frames = sample_data.len() / 2;
    ph.terminal(b"EOP", Some(24))?;
    ih.terminal(b"EOI", Some(20))?;
    samples(&sh, frames)?;
    hierarchy(&ph, 24, &pb, &pm, &pg, 41, ih.count() - 1)?;
    hierarchy(&ih, 20, &ib, &im, &ig, 53, sh.count() - 1)
}

mod playback;
pub(super) use playback::sample_zones;
