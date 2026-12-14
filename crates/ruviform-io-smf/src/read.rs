use super::{
    Chunk, ChunkData, ErrorKind, Event, EventKind, Limit, Position, Result, Score, SmfDivision,
    SmfDocument, SmfLimits, channel_len, valid_tracks,
};

struct Cursor<'a> {
    // Always a prefix ending at the current enclosing chunk boundary.
    bytes: &'a [u8],
    pos: Position,
    limits: SmfLimits,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.add(n)?;
        let Some(data) = self.bytes.get(self.pos.offset..end) else {
            return Err(Position {
                offset: self.bytes.len(),
                ..self.pos
            }
            .error(ErrorKind::Malformed));
        };
        self.pos.offset = end;
        Ok(data)
    }
    fn field<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?
            .try_into()
            .map_err(|_| self.pos.error(ErrorKind::Malformed))
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.field()?))
    }
    fn length(&mut self) -> Result<usize> {
        usize::try_from(u32::from_be_bytes(self.field()?))
            .map_err(|_| self.pos.error(ErrorKind::Overflow))
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.field::<1>()?[0])
    }
    fn vlq(&mut self) -> Result<u32> {
        let mut value = 0;
        for i in 0..4 {
            let at = self.pos;
            let byte = self.byte()?;
            value = (value << 7) | u32::from(byte & 127);
            if byte < 128 {
                return Ok(value);
            }
            at.require(i != 3)?;
        }
        Err(self.pos.error(ErrorKind::Malformed))
    }
    fn payload(&mut self, n: usize) -> Result<&'a [u8]> {
        self.pos
            .budget(n <= self.limits.payload_bytes, Limit::Payload)?;
        self.take(n)
    }
    fn variable(&mut self) -> Result<&'a [u8]> {
        let n = usize::try_from(self.vlq()?).map_err(|_| self.pos.error(ErrorKind::Overflow))?;
        self.payload(n)
    }

    fn kind(&mut self, running: &mut Option<u8>) -> Result<EventKind<'a>> {
        let at = self.pos;
        let first = self.byte()?;
        let status = if first < 128 {
            self.pos = at;
            running.ok_or_else(|| at.error(ErrorKind::Malformed))?
        } else {
            first
        };
        *running = None;
        match status {
            0x80..=0xef => {
                *running = Some(status);
                let start = self.pos;
                let data = self.payload(channel_len(status))?;
                if let Some(i) = data.iter().position(|byte| *byte >= 128) {
                    return Err(Position {
                        offset: start.add(i)?,
                        ..start
                    }
                    .error(ErrorKind::Malformed));
                }
                Ok(EventKind::Channel { status, data })
            }
            0xff => {
                let tag_at = self.pos;
                let tag = self.byte()?;
                tag_at.require(tag < 128)?;
                let length_at = self.pos;
                let payload = self.variable()?;
                if tag == 0x2f {
                    length_at
                        .require(payload.is_empty() && self.pos.offset == length_at.add(1)?)?;
                    self.pos.require(self.pos.offset == self.bytes.len())?;
                }
                Ok(EventKind::Meta { tag, payload })
            }
            0xf0 | 0xf7 => Ok(EventKind::SysEx {
                status,
                payload: self.variable()?,
            }),
            _ => Err(at.error(ErrorKind::Unsupported)),
        }
    }

    fn track(&mut self, track: usize, total: &mut usize) -> Result<Vec<Event<'a>>> {
        let mut events = Vec::new();
        let mut tick = 0_i64;
        let mut running = None;
        while self.pos.offset < self.bytes.len() {
            let start = self.pos;
            start.budget(*total < self.limits.events, Limit::Events)?;
            tick = tick
                .checked_add(i64::from(self.vlq()?))
                .ok_or_else(|| start.error(ErrorKind::Overflow))?;
            let kind = self.kind(&mut running)?;
            let event = Event {
                track,
                ordinal: events.len(),
                absolute_tick: tick,
                kind,
                source_range: start.offset..self.pos.offset,
            };
            start.push(&mut events, event)?;
            *total += 1;
            if kind.is_end() {
                return Ok(events);
            }
        }
        Err(self.pos.error(ErrorKind::Malformed))
    }
}

/// Parse exactly one complete SMF. Payloads borrow the original input.
pub fn parse_smf(bytes: &[u8], limits: SmfLimits) -> Result<SmfDocument<'_>> {
    let mut cur = Cursor {
        bytes,
        pos: Position::default(),
        limits,
    };
    cur.pos
        .budget(bytes.len() <= limits.input_bytes, Limit::Input)?;
    cur.pos.budget(limits.chunks > 0, Limit::Chunks)?;
    cur.pos.require(cur.field::<4>()? == *b"MThd")?;
    let size_at = cur.pos;
    let n = cur.length()?;
    size_at.require(n >= 6)?;
    let header = cur.pos;
    let format = cur.word()?;
    if format > 2 {
        return Err(header.error(ErrorKind::Unsupported));
    }
    let tracks_at = cur.pos;
    let count = usize::from(cur.word()?);
    tracks_at.require(valid_tracks(format, count))?;
    tracks_at.budget(count <= limits.tracks, Limit::Tracks)?;
    let division_at = cur.pos;
    let division =
        SmfDivision::from_raw(cur.word()?).map_err(|_| division_at.error(ErrorKind::Malformed))?;
    let extension = cur.payload(n - 6)?;
    let mut chunks = Vec::new();
    let (mut tracks, mut events) = (0, 0);
    while cur.pos.offset < bytes.len() {
        let start = cur.pos;
        start.budget(chunks.len() < limits.chunks - 1, Limit::Chunks)?;
        let id = cur.field::<4>()?;
        start.require(id != *b"MThd")?;
        if &id == b"MTrk" {
            cur.pos.track = Some(tracks);
        }
        let len = cur.length()?;
        let data = if &id == b"MTrk" {
            cur.pos.require(tracks < count)?;
            let pos = cur.pos;
            cur.take(len)?;
            let mut sub = Cursor {
                bytes: &bytes[..cur.pos.offset],
                pos,
                limits,
            };
            let parsed = sub.track(tracks, &mut events)?;
            tracks += 1;
            cur.pos.track = None;
            ChunkData::Track(parsed)
        } else {
            ChunkData::Opaque {
                id,
                payload: cur.payload(len)?,
            }
        };
        start.push(
            &mut chunks,
            Chunk {
                source_range: start.offset..cur.pos.offset,
                data,
            },
        )?;
    }
    cur.pos.require(tracks == count)?;
    Ok(SmfDocument {
        limits,
        original: bytes,
        score: Score {
            format,
            division,
            extension,
            chunks,
        },
    })
}
