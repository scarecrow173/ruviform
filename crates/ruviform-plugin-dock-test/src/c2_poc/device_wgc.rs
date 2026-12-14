//! Raw arrival and host-paint clocks, distinct from desktop presentation.
//! The shared, pure decoder reads fixture tokens, never captures screenshots.
use super::{Leg, Run, Trial, Value, json, now, require};
use crate::c2_poc::capture::{Arrival, CapturedFrame, FrameSink};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufWriter, Write},
};

#[path = "../../../../tools/dock/observer/src/marker.rs"]
mod marker;

#[derive(Default)]
pub(super) struct Paints {
    hint: (usize, usize),
    entries: Vec<Paint>,
}

struct Paint {
    seq: u64,
    submission: i64,
    returned: i64,
    token: Option<marker::Token>,
}

impl Paints {
    pub(super) fn begin(&mut self, sink: &FrameSink, seconds: u32) -> Result<(), String> {
        self.entries.reserve(61 * seconds as usize);
        sink.begin_trace(seconds)
    }

    pub(super) fn record(
        &mut self,
        frame: &CapturedFrame,
        pid: u32,
        submission: i64,
    ) -> Result<(), String> {
        let returned = now()?;
        let token = marker::read(&frame.bgra, frame.width as usize * 4, pid, &mut self.hint);
        self.entries.push(Paint {
            seq: frame.seq,
            submission,
            returned,
            token,
        });
        Ok(())
    }
}

struct Entry {
    pid: u32,
    generation: u64,
    hwnd: u64,
    arrival: Arrival,
    paint: Option<Paint>,
}

impl Leg<'_> {
    fn collect(&mut self, start: i64, end: i64, out: &mut Vec<Entry>) -> Result<(), String> {
        let generation = self.generation().ok_or("WGC generation absent")?;
        let hwnd = self.dock();
        let mut paints = std::mem::take(&mut self.paints.entries)
            .into_iter()
            .peekable();
        let arrivals = self
            .display
            .as_ref()
            .and_then(|d| d.surface.capture.as_ref())
            .ok_or("no WGC capture")?
            .sink()
            .end_trace()?;
        let mut previous = None;
        for arrival in arrivals {
            if !(start..=end).contains(&arrival.qpc) {
                continue;
            }
            while paints.peek().is_some_and(|p| p.seq < arrival.seq) {
                paints.next();
            }
            let paint = paints.next_if(|p| p.seq == arrival.seq);
            if let Some(token) = paint
                .as_ref()
                .and_then(|p| p.token)
                .filter(|t| t.qpc >= start)
                && token.validate(previous, start, arrival.qpc)?
            {
                previous = Some(token);
            }
            out.push(Entry {
                pid: self.live.pid,
                generation,
                hwnd,
                arrival,
                paint,
            });
        }
        Ok(())
    }
}

impl Trial<'_> {
    pub(super) fn write_visual(
        &mut self,
        run: &Run,
        row: &mut Value,
        start: i64,
        end: i64,
    ) -> Result<(), String> {
        if !self.mode.capture() {
            return Ok(());
        }
        let mut frames = Vec::new();
        self.a.collect(start, end, &mut frames)?;
        if let Some(second) = &mut self.b {
            second.collect(start, end, &mut frames)?;
        }
        let name = self.mode.name();
        let mut write = |kind: &str, entries: &[Entry]| -> std::io::Result<()> {
            let file = format!("{name}.{kind}.jsonl");
            let mut dst = BufWriter::new(File::create_new(run.dir.join(&file))?);
            let mut hash = Sha256::new();
            let mut line = Vec::with_capacity(512);
            for entry in entries {
                let a = &entry.arrival;
                let mut record = json!({"pid":entry.pid,"run_id":run.id,"arm":name,"qpc_hz":run.hz,
                    "seq":a.seq,"width":a.width,"height":a.height,"capture_qpc":a.qpc,
                    "wgc_generation":entry.generation,"dock_hwnd":entry.hwnd});
                if kind == "wgc" {
                    let Some(p) = &entry.paint else { continue };
                    record["submit_qpc"] = json!(p.submission);
                    record["paint_qpc"] = json!(p.returned);
                    record["token"] = p.token.filter(|t| t.qpc >= start).map_or(Value::Null, |t| {
                        json!({"child":t.child,"generation":t.generation,"seq":t.seq,
                            "event":t.event,"kind":t.kind,"qpc":t.qpc})
                    });
                }
                line.clear();
                serde_json::to_writer(&mut line, &record)?;
                line.push(b'\n');
                dst.write_all(&line)?;
                hash.update(&line);
            }
            dst.flush()?;
            row["visual"][format!("{kind}_file")] = json!(file);
            row["visual"][format!("{kind}_sha256")] = json!(format!("{:x}", hash.finalize()));
            Ok(())
        };
        frames.sort_unstable_by_key(|e| e.arrival.qpc);
        write("arrival", &frames).map_err(|e| e.to_string())?;
        frames.retain(|e| e.paint.is_some());
        frames.sort_unstable_by_key(|e| e.paint.as_ref().map(|p| p.returned));
        write("wgc", &frames).map_err(|e| e.to_string())?;
        require(!frames.is_empty(), "no WGC arrivals were painted")
    }
}
