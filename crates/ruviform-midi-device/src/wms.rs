//! Opt-in Windows MIDI Services adapter for **isolated virtual loopback pairs**.
//! The system backend stays on `WinMM`. Discovery never opens a connection.
//! On a non-RT MTA control thread, select a pair and call
//! `qualify_isolated` **before** attaching other producers or consumers.
//! Qualification sends test packets in both directions. Only the two
//! connections that actually passed can be enumerated as MIDI ports.
//! Drop the backend, ports and streams to close the session. Never share
//! a qualification across sessions, devices, or a hot unplug.

#[cfg(windows)]
#[macro_use]
mod abi;
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::{Loopback, discover};

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use ruviform_audio_core::{
    device::{DeviceError, DeviceResult},
    midi_input::{
        MidiInput, MidiInputEnumerator, MidiInputInfo, MidiInputPort, MidiPortCapabilities,
        MidiPortOrigin, MidiReadStats, MidiSupport, TimedMidiInput,
    },
    midi_output::{MidiOutput, MidiOutputEnumerator, MidiOutputInfo, MidiOutputPort},
};
use ruviform_media_core::{ClockDomainId, InputStamp, MidiEvent, TimeBase, TimestampProvenance};

use crate::queue::QUEUE_CAPACITY;
use crate::ump::{PortDecoder, Record, encode_immediate};

// Distinct end-to-end signatures. No note-on or dangling pitch offset;
// MT2 and MT4 use distinct groups. An echo or reversed route fails.
const PROBES: [[&[u32]; 4]; 2] = [
    [
        &[0x2380_3c41],
        &[0x4581_3e00, 0xabcd_0000],
        &[0x45e1_0000, 0x8123_4567],
        &[0x45e1_0000, 0x8000_0000],
    ],
    [
        &[0x2682_3d42],
        &[0x4783_3f00, 0xcdef_0000],
        &[0x47e3_0000, 0x9234_5678],
        &[0x47e3_0000, 0x8000_0000],
    ],
];

fn time_base(frequency: u64) -> DeviceResult<TimeBase> {
    let hz = u32::try_from(frequency).map_err(|_| DeviceError::UnsupportedConfig)?;
    TimeBase::new(1, hz).map_err(|_| DeviceError::UnsupportedConfig)
}

fn capabilities(input: Option<ClockDomainId>) -> DeviceResult<MidiPortCapabilities> {
    let mut caps = MidiPortCapabilities::default();
    caps.supports_ump = true;
    caps.clock_domain = input;
    caps.provides_timestamps = input.is_some();
    let mut dialects = caps.protocols;
    dialects.midi1_channel_voice = MidiSupport::Unsupported;
    dialects.ump_midi1_channel_voice = if input.is_some() {
        MidiSupport::Supported
    } else {
        MidiSupport::Unsupported
    };
    dialects.ump_midi2_channel_voice = MidiSupport::Supported;
    caps.with_protocols(dialects)
        .map_err(|_| DeviceError::UnsupportedConfig)
}

struct Inbox {
    decoder: PortDecoder,
    queue: VecDeque<TimedMidiInput>,
    stats: MidiReadStats,
    domain: ClockDomainId,
}

impl Inbox {
    fn new(domain: ClockDomainId) -> Self {
        Self {
            decoder: PortDecoder::default(),
            queue: VecDeque::with_capacity(QUEUE_CAPACITY),
            stats: MidiReadStats::default(),
            domain,
        }
    }

    fn push(&mut self, words: &[u32], ticks: u64, base: TimeBase) {
        // FillWords promises a single message. A malformed surplus word
        // may not be reinterpreted as a second event under this stamp.
        if !matches!((words[0] >> 28, words.len()), (0 | 2, 1) | (4, 2)) {
            self.stats.unsupported = self.stats.unsupported.saturating_add(1);
            return;
        }
        let mut records = [Record::JrTimestamp(0); 2];
        let room = (QUEUE_CAPACITY - self.queue.len()).min(records.len());
        let stats = self.decoder.decode_callback(words, &mut records[..room]);
        self.stats.dropped = self.stats.dropped.saturating_add(stats.midi.dropped);
        // This is the channel-voice trait. JR and other utilities cannot
        // be sent as voice events or substituted for MidiClock timestamps.
        self.stats.unsupported = self
            .stats
            .unsupported
            .saturating_add(stats.midi.unsupported + stats.utility + stats.lost_timestamps);
        for &record in &records[..stats.written] {
            match record {
                Record::Event(event) => {
                    let stamp = InputStamp {
                        ticks,
                        base,
                        domain: self.domain,
                        provenance: TimestampProvenance::Carried,
                    };
                    self.queue.push_back(TimedMidiInput { stamp, event });
                }
                Record::JrTimestamp(_) => {
                    self.stats.unsupported = self.stats.unsupported.saturating_add(1);
                }
            }
        }
    }
}

// Both directions share the same qualification and invalidation boundary.
// No calls into the OS while this lock is held. WMS callbacks are not audio RT.
struct State {
    base: TimeBase,
    failure: Option<DeviceError>,
    sent: [usize; 2],
    received: [usize; 2],
    ticks: [u64; 2],
    qualified: bool,
    inputs: [Option<Inbox>; 2],
    outputs: [bool; 2],
}

impl State {
    fn new(base: TimeBase) -> Self {
        Self {
            base,
            failure: None,
            sent: [0; 2],
            received: [0; 2],
            ticks: [0; 2],
            qualified: false,
            inputs: [None, None],
            outputs: [false; 2],
        }
    }

    fn check(&self) -> DeviceResult<()> {
        self.failure.map_or(Ok(()), Err)
    }

    fn receive(&mut self, side: usize, count: u8, words: [u32; 4], ticks: u64) {
        if self.failure.is_some() {
            return;
        }
        if !(1..=4).contains(&count) {
            self.failure = Some(DeviceError::StreamInvalidated);
            return;
        }
        if ticks == 0 || ticks < self.ticks[side] {
            self.failure = Some(DeviceError::ClockDiscontinuity);
            return;
        }
        self.ticks[side] = ticks;
        let packet = &words[..usize::from(count)];
        if self.qualified {
            if let Some(input) = &mut self.inputs[side] {
                input.push(packet, ticks, self.base);
            }
            return;
        }
        let tx = 1 - side;
        let n = self.received[side];
        if n >= self.sent[tx] || PROBES[tx].get(n) != Some(&packet) {
            self.failure = Some(DeviceError::Unsupported);
            return;
        }
        self.received[side] += 1;
    }

    fn qualify(&mut self) -> DeviceResult<()> {
        self.check()?;
        if self.received != [PROBES[0].len(); 2] || self.sent != self.received {
            return Err(DeviceError::Unsupported);
        }
        self.qualified = true;
        Ok(())
    }
}

struct Shared(Mutex<State>);
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn invalidate(&self) {
        self.lock()
            .failure
            .get_or_insert(DeviceError::StreamInvalidated);
    }
}

fn accepted(flags: u32) -> DeviceResult<()> {
    // MidiSendMessageResults flags: a full queue is not a success,
    // and a dead connection is not permission to pick another device.
    match flags {
        0x8000_0000 => Ok(()),
        f if f & 0x0004_0000 != 0 => Err(DeviceError::StreamInvalidated),
        f if f & 0x0001_0000 != 0 => Err(DeviceError::Xrun),
        _ => Err(DeviceError::Backend("WMS send rejected")),
    }
}

trait Wire {
    fn send(&self, side: usize, words: &[u32]) -> DeviceResult<()>;
}

struct Session {
    wire: Box<dyn Wire>,
    shared: Arc<Shared>,
    ids: [String; 2],
    names: [String; 2],
}

/// A qualified pair, pinned to the original two live connections.
/// One input and one output lease per endpoint, per session.
pub struct WindowsMidiServices(Rc<Session>);

impl WindowsMidiServices {
    fn finish(session: Session) -> DeviceResult<Self> {
        session.shared.lock().qualify()?;
        Ok(Self(Rc::new(session)))
    }
}

struct Port<T> {
    session: RefCell<Option<Rc<Session>>>,
    side: usize,
    info: T,
}

struct Lease<const INPUT: bool> {
    session: Option<Rc<Session>>,
    side: usize,
}

impl<T> Port<T> {
    fn lease<const INPUT: bool>(
        &self,
        domain: Option<ClockDomainId>,
    ) -> DeviceResult<Lease<INPUT>> {
        let mut owner = self.session.borrow_mut();
        let session = owner.as_ref().ok_or(DeviceError::DeviceBusy)?;
        let mut state = session.shared.lock();
        state.check()?;
        if INPUT {
            let input = &mut state.inputs[self.side];
            if input.is_some() {
                return Err(DeviceError::DeviceBusy);
            }
            *input = Some(Inbox::new(domain.ok_or(DeviceError::UnsupportedConfig)?));
        } else if std::mem::replace(&mut state.outputs[self.side], true) {
            return Err(DeviceError::DeviceBusy);
        }
        drop(state);
        Ok(Lease {
            session: owner.take(),
            side: self.side,
        })
    }
}

impl MidiInputEnumerator for WindowsMidiServices {
    fn input_ports(&self) -> DeviceResult<Vec<Box<dyn MidiInputPort>>> {
        static NEXT: AtomicU64 = AtomicU64::new(u64::from_be_bytes(*b"RUVWMSC1"));
        self.0.shared.lock().check()?;
        (0..2)
            .map(|side| {
                let domain = ClockDomainId::new(NEXT.fetch_add(1, Ordering::Relaxed));
                let info = MidiInputInfo::new(
                    self.0.ids[side].clone(),
                    self.0.names[side].clone(),
                    MidiPortOrigin::Virtual,
                    capabilities(Some(domain))?,
                );
                Ok(Box::new(Port {
                    session: RefCell::new(Some(Rc::clone(&self.0))),
                    side,
                    info,
                }) as Box<dyn MidiInputPort>)
            })
            .collect()
    }
}

impl MidiOutputEnumerator for WindowsMidiServices {
    fn output_ports(&self) -> DeviceResult<Vec<Box<dyn MidiOutputPort>>> {
        self.0.shared.lock().check()?;
        (0..2)
            .map(|side| {
                let info = MidiOutputInfo::new(
                    self.0.ids[side].clone(),
                    self.0.names[side].clone(),
                    MidiPortOrigin::Virtual,
                    capabilities(None)?,
                );
                Ok(Box::new(Port {
                    session: RefCell::new(Some(Rc::clone(&self.0))),
                    side,
                    info,
                }) as Box<dyn MidiOutputPort>)
            })
            .collect()
    }
}

impl MidiInputPort for Port<MidiInputInfo> {
    fn info(&self) -> MidiInputInfo {
        self.info.clone()
    }
    fn open(&self) -> DeviceResult<Box<dyn MidiInput>> {
        Ok(Box::new(
            self.lease::<true>(self.info.capabilities.clock_domain)?,
        ))
    }
}
impl MidiOutputPort for Port<MidiOutputInfo> {
    fn info(&self) -> MidiOutputInfo {
        self.info.clone()
    }
    fn open(&self) -> DeviceResult<Box<dyn MidiOutput>> {
        Ok(Box::new(self.lease::<false>(None)?))
    }
}
impl<const INPUT: bool> Lease<INPUT> {
    fn release(&mut self) {
        if let Some(session) = self.session.take() {
            let mut state = session.shared.lock();
            if INPUT {
                state.inputs[self.side] = None;
            } else {
                state.outputs[self.side] = false;
            }
        }
    }
}
impl<const INPUT: bool> Drop for Lease<INPUT> {
    fn drop(&mut self) {
        self.release();
    }
}

impl MidiInput for Lease<true> {
    fn read(
        &mut self,
        out: &mut Vec<TimedMidiInput>,
        max_events: usize,
    ) -> DeviceResult<MidiReadStats> {
        let mut state = self
            .session
            .as_ref()
            .ok_or(DeviceError::StreamInvalidated)?
            .shared
            .lock();
        let status = state.check();
        let input = state.inputs[self.side]
            .as_mut()
            .ok_or(DeviceError::StreamInvalidated)?;
        if input.queue.is_empty() && input.stats == MidiReadStats::default() {
            status?;
        }
        let count = max_events.min(input.queue.len());
        out.extend(input.queue.drain(..count));
        Ok(std::mem::take(&mut input.stats))
    }
    fn close(&mut self) {
        self.release();
    }
}
impl MidiOutput for Lease<false> {
    fn send(&mut self, event: MidiEvent) -> DeviceResult<()> {
        let session = self
            .session
            .as_ref()
            .ok_or(DeviceError::StreamInvalidated)?;
        session.shared.lock().check()?;
        let words = encode_immediate(&event)?;
        // Reject narrowing, non-canonical fields and unpaired attributes.
        let mut record = [Record::JrTimestamp(0)];
        if PortDecoder::default()
            .decode_callback(&words, &mut record)
            .written
            != 1
            || record[0] != Record::Event(event)
        {
            return Err(DeviceError::Unsupported);
        }
        let result = session.wire.send(self.side, &words);
        if matches!(result, Err(DeviceError::StreamInvalidated)) {
            session.shared.invalidate();
        }
        result
    }
    fn close(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests;
