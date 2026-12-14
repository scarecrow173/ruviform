use super::{
    ChunkData, ErrorKind, Event, EventKind, Limit, Mode, Position, Result, Score, SmfDocument,
    SmfLimits, channel_len, valid_tracks,
};

struct Writer {
    bytes: Vec<u8>,
    limits: SmfLimits,
    track: Option<usize>,
    events: usize,
}

impl Writer {
    fn pos(&self) -> Position {
        Position {
            offset: self.bytes.len(),
            track: self.track,
        }
    }
    fn append(&mut self, slice: &[u8]) -> Result<()> {
        let p = self.pos();
        p.budget(
            p.add(slice.len())? <= self.limits.output_bytes,
            Limit::Output,
        )?;
        self.bytes
            .try_reserve(slice.len())
            .map_err(|_| p.error(ErrorKind::Limit(Limit::Allocation)))?;
        self.bytes.extend_from_slice(slice);
        Ok(())
    }
    fn vlq(&mut self, mut n: u32) -> Result<()> {
        if n > 0x0fff_ffff {
            return Err(self.pos().error(ErrorKind::Overflow));
        }
        let mut bytes = [0; 4];
        let mut first = 3;
        bytes[first] = n.to_le_bytes()[0] & 127;
        n >>= 7;
        while n != 0 {
            first -= 1;
            bytes[first] = (n.to_le_bytes()[0] & 127) | 128;
            n >>= 7;
        }
        self.append(&bytes[first..])
    }
    fn payload(&mut self, data: &[u8]) -> Result<()> {
        self.pos()
            .budget(data.len() <= self.limits.payload_bytes, Limit::Payload)?;
        self.append(data)
    }
    fn event(&mut self, kind: EventKind<'_>) -> Result<()> {
        let pos = self.pos();
        let data = match kind {
            EventKind::Channel { status, data } => {
                pos.require(
                    (0x80..=0xef).contains(&status)
                        && data.len() == channel_len(status)
                        && data.iter().all(|&b| b < 128),
                )?;
                self.append(&[status])?;
                return self.payload(data);
            }
            EventKind::Meta { tag, payload } => {
                pos.require(tag < 128 && (tag != 0x2f || payload.is_empty()))?;
                self.append(&[0xff, tag])?;
                payload
            }
            EventKind::SysEx { status, payload } => {
                pos.require(matches!(status, 0xf0 | 0xf7))?;
                self.append(&[status])?;
                payload
            }
        };
        self.vlq(u32::try_from(data.len()).map_err(|_| pos.error(ErrorKind::Overflow))?)?;
        self.payload(data)
    }
    fn events(&mut self, events: &[Event<'_>]) -> Result<()> {
        self.pos().require(!events.is_empty())?;
        let mut last = 0;
        for (i, ev) in events.iter().enumerate() {
            let start = self.pos();
            start.budget(self.events < self.limits.events, Limit::Events)?;
            start
                .require(ev.kind.is_end() == (i == events.len() - 1) && ev.absolute_tick >= last)?;
            let delta = u32::try_from(ev.absolute_tick - last)
                .map_err(|_| start.error(ErrorKind::Overflow))?;
            self.vlq(delta)?;
            self.event(ev.kind)?;
            last = ev.absolute_tick;
            self.events += 1;
        }
        Ok(())
    }
    fn chunk(&mut self, id: [u8; 4], body: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.append(&id)?;
        let slot = self.bytes.len();
        self.append(&[0; 4])?;
        let start = self.bytes.len();
        body(self)?;
        let len = u32::try_from(self.bytes.len() - start)
            .map_err(|_| self.pos().error(ErrorKind::Overflow))?;
        self.bytes[slot..start].copy_from_slice(&len.to_be_bytes());
        Ok(())
    }
}

/// Copy the byte-exact original or emit a canonical representation. If the
/// caller tightens parse budgets, revalidate them even on the original path.
pub fn encode_smf(doc: &SmfDocument<'_>, mode: Mode, limits: SmfLimits) -> Result<Vec<u8>> {
    let old = doc.limits;
    Position::default().budget(doc.original.len() <= limits.input_bytes, Limit::Input)?;
    if mode == Mode::Canonical {
        return encode_edited(&doc.score, limits);
    }
    Position::default().budget(doc.original.len() <= limits.output_bytes, Limit::Output)?;
    if limits.chunks < old.chunks
        || limits.tracks < old.tracks
        || limits.events < old.events
        || limits.payload_bytes < old.payload_bytes
    {
        super::parse_smf(doc.original, limits)?;
    }
    let mut w = Writer {
        bytes: Vec::new(),
        limits,
        track: None,
        events: 0,
    };
    w.append(doc.original)?;
    Ok(w.bytes)
}

/// Encode in vector order with shortest VLQs and explicit channel statuses.
/// Edited data cannot access the original path. On failure no output escapes.
pub fn encode_edited(score: &Score<'_>, limits: SmfLimits) -> Result<Vec<u8>> {
    let mut w = Writer {
        bytes: Vec::new(),
        limits,
        track: None,
        events: 0,
    };
    w.pos()
        .budget(score.chunks.len() < limits.chunks, Limit::Chunks)?;
    if score.format > 2 {
        return Err(w.pos().error(ErrorKind::Unsupported));
    }
    let count = score
        .chunks
        .iter()
        .filter(|c| matches!(c.data, ChunkData::Track(_)))
        .count();
    w.pos().require(valid_tracks(score.format, count))?;
    w.pos().budget(count <= limits.tracks, Limit::Tracks)?;
    let tracks = u16::try_from(count).map_err(|_| w.pos().error(ErrorKind::Overflow))?;
    w.chunk(*b"MThd", |out| {
        out.append(&score.format.to_be_bytes())?;
        out.append(&tracks.to_be_bytes())?;
        out.append(&score.division.to_raw().to_be_bytes())?;
        out.payload(score.extension)
    })?;
    let mut index = 0;
    for chunk in &score.chunks {
        match &chunk.data {
            ChunkData::Track(events) => {
                w.track = Some(index);
                w.chunk(*b"MTrk", |out| out.events(events))?;
                index += 1;
                w.track = None;
            }
            ChunkData::Opaque { id, payload } => {
                w.pos().require(id != b"MThd" && id != b"MTrk")?;
                w.chunk(*id, |out| out.payload(payload))?;
            }
        }
    }
    Ok(w.bytes)
}
