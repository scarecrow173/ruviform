//! Bounded callback→reader event queue with observable loss counters.
//!
//! The OS driver callback pushes [`TimedMidiLive1`]s here on a system
//! thread; the control thread drains them in `MidiInput::read`. The
//! queue is pre-reserved to a fixed capacity at open so `push` never
//! allocates — overflow increments `dropped` instead of growing, which
//! is what makes loss observable through [`MidiReadStats`]. Received
//! messages that cannot be translated into the channel-voice
//! vocabulary are counted as `unsupported`, separately from `dropped`
//! (steady-state excluded traffic, not overload).
//!
//! **RT contract:** these driver callbacks are not audio RT: they take a mutex and
//! perform no allocation (capacity is reserved up front); `drain` is
//! non-RT control-path work.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ruviform_audio_core::device::{DeviceError, DeviceResult};
use ruviform_audio_core::midi_input::{MidiReadStats, TimedMidiInput};
use ruviform_media_core::{
    ClockDomainId, InputStamp, MidiLive1, MidiSync1, SongPosition14, TimeBase, TimedInputEvent,
    TimedMidiLive1, TimestampProvenance,
};

#[derive(Clone, Copy)]
pub(crate) enum InputMode {
    VoiceOnly,
    VoiceAndSync,
}

fn decode(mode: InputMode, packed: u32) -> Option<MidiLive1> {
    let [status, d1, d2, _] = packed.to_le_bytes();
    if status < 0xf0 {
        let used = if matches!(status, 0xc0..=0xdf) { 0 } else { d2 };
        return crate::midi::decode_message(status, d1, used).map(MidiLive1::Voice);
    }
    if matches!(mode, InputMode::VoiceOnly) {
        return None;
    }
    Some(MidiLive1::Sync(match status {
        0xf8 => MidiSync1::Clock,
        0xfa => MidiSync1::Start,
        0xfb => MidiSync1::Continue,
        0xfc => MidiSync1::Stop,
        0xf2 if d1 | d2 < 128 => {
            MidiSync1::SongPosition(SongPosition14::new(u16::from(d1) | (u16::from(d2) << 7))?)
        }
        _ => return None,
    }))
}

/// Default queue capacity — comfortably above real-time MIDI event
/// rates while bounding worst-case memory per subscription.
pub(crate) const QUEUE_CAPACITY: usize = 1024;

/// Shared state behind the subscription: the bounded event queue, the
/// stamp domain every pushed event carries, and the death flag the
/// driver callback sets on stream close.
///
/// `Mutex` (not lock-free) is deliberate: the OS callback contract
/// permits critical-section-class synchronization, and the critical
/// section is held only for a bounded `VecDeque` push/drain — the same
/// shape the `midi_input` port contract documents for `read`.
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    mode: InputMode,
    /// Clock domain stamped onto every queued event — fixed for the
    /// subscription's lifetime.
    pub(crate) domain: ClockDomainId,
    /// Time base stamped alongside `domain` (`WinMM`: 1/1000 s).
    pub(crate) stamp_base: TimeBase,
    /// Set once `close` begins; the callback checks it first so no new
    /// events are enqueued while the subscription tears down. The
    /// `Arc<Shared>` outlives the native handle, so the callback's raw
    /// pointer stays valid for the handle's whole lifetime.
    pub(crate) closing: AtomicBool,
}

struct Inner {
    events: VecDeque<TimedMidiLive1>,
    pressure: u64,
    capacity: usize,
    dropped: u64,
    unsupported: u64,
    dead: bool,
}

impl Shared {
    /// Creates the shared state with a pre-reserved queue.
    pub(crate) fn new(domain: ClockDomainId, mode: InputMode) -> Self {
        Self {
            mode,
            inner: Mutex::new(Inner {
                events: VecDeque::with_capacity(QUEUE_CAPACITY),
                capacity: QUEUE_CAPACITY,
                dropped: 0,
                pressure: 0,
                unsupported: 0,
                dead: false,
            }),
            domain,
            stamp_base: TimeBase::new(1, 1_000).expect("1/1000 is a valid timebase"),
            closing: AtomicBool::new(false),
        }
    }

    /// Both DATA and MOREDATA deliver a complete packet. Pressure and
    /// disposition share one lock so a drain cannot split them.
    pub(crate) fn short(&self, packed: u32, ticks: u64, pressure: bool) {
        let message = decode(self.mode, packed);
        let mut inner = self.lock();
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        if pressure {
            inner.pressure = inner.pressure.saturating_add(1);
        }
        if let Some(event) = message {
            if inner.events.len() == inner.capacity {
                inner.dropped = inner.dropped.saturating_add(1);
            } else {
                let stamp = InputStamp {
                    ticks,
                    base: self.stamp_base,
                    domain: self.domain,
                    provenance: TimestampProvenance::Carried,
                };
                inner.events.push_back(TimedInputEvent { stamp, event });
            }
        } else {
            inner.unsupported = inner.unsupported.saturating_add(1);
        }
    }

    /// Callback-side counter for received-but-untranslatable traffic
    /// (`MIM_LONGDATA`/`MIM_ERROR`/`MIM_LONGERROR`, non-channel-voice
    /// `MIM_DATA`).
    pub(crate) fn push_unsupported(&self) {
        let mut inner = self.lock();
        inner.unsupported = inner.unsupported.saturating_add(1);
    }

    /// Callback-side stream-death notification (`MIM_CLOSE`).
    pub(crate) fn mark_dead(&self) {
        self.lock().dead = true;
    }

    /// Non-RT drain for `MidiInput::read`: appends up to `max_events`
    /// in arrival order and returns the since-last-read counters.
    ///
    /// Returns `Err(StreamInvalidated)` once the stream is dead *and*
    /// the queue is fully drained *and* no unreported counters remain —
    /// pending events and final loss counters are still delivered as
    /// `Ok` first so nothing received is silently abandoned.
    pub(crate) fn drain(
        &self,
        out: &mut Vec<TimedMidiInput>,
        max_events: usize,
    ) -> DeviceResult<MidiReadStats> {
        self.drain_into(max_events, |e| {
            if let MidiLive1::Voice(event) = e.event {
                out.push(TimedInputEvent {
                    stamp: e.stamp,
                    event,
                });
            }
        })
    }
    pub(crate) fn drain_live(
        &self,
        out: &mut Vec<TimedMidiLive1>,
        max_events: usize,
    ) -> DeviceResult<MidiReadStats> {
        self.drain_into(max_events, |e| out.push(e))
    }
    fn drain_into(
        &self,
        max_events: usize,
        mut append: impl FnMut(TimedMidiLive1),
    ) -> DeviceResult<MidiReadStats> {
        let mut inner = self.lock();
        if inner.dead
            && inner.pressure == 0
            && inner.events.is_empty()
            && inner.dropped == 0
            && inner.unsupported == 0
        {
            return Err(DeviceError::StreamInvalidated);
        }
        let n = inner.events.len().min(max_events);
        for event in inner.events.drain(..n) {
            append(event);
        }
        let stats = MidiReadStats::with_pressure(
            core::mem::take(&mut inner.dropped),
            core::mem::take(&mut inner.unsupported),
            core::mem::take(&mut inner.pressure),
        );
        Ok(stats)
    }

    /// Locks the inner state, recovering from poisoning — a panicking
    /// callback must not wedge the subscription.
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drains_in_arrival_order_up_to_max() {
        let shared = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        for i in 0..5 {
            shared.short(0x0064_3c90, i, false);
        }
        let mut out = Vec::new();
        let stats = shared.drain(&mut out, 3).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].stamp.ticks, 0);
        assert_eq!(out[2].stamp.ticks, 2);
        assert_eq!(stats, MidiReadStats::new(0));
        shared.drain(&mut out, 10).unwrap();
        assert_eq!(out.len(), 5);
        assert_eq!(out[4].stamp.ticks, 4);
    }

    #[test]
    fn overflow_counts_dropped_without_growing() {
        let shared = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        for i in 0..(QUEUE_CAPACITY + 3) {
            shared.short(0x0064_3c90, i as u64, false);
        }
        let mut out = Vec::new();
        let stats = shared.drain(&mut out, QUEUE_CAPACITY * 2).unwrap();
        assert_eq!(out.len(), QUEUE_CAPACITY);
        assert_eq!(stats.dropped, 3);
        assert_eq!(stats.unsupported, 0);
    }

    #[test]
    fn unsupported_is_tracked_separately_and_consumed_per_read() {
        let shared = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        shared.push_unsupported();
        shared.push_unsupported();
        shared.lock().dropped = 1;
        let mut out = Vec::new();
        let stats = shared.drain(&mut out, 8).unwrap();
        assert_eq!(stats, MidiReadStats::with_unsupported(1, 2));
        // Counters are since-last-read: the next read reports zero.
        let stats = shared.drain(&mut out, 8).unwrap();
        assert_eq!(stats, MidiReadStats::new(0));
    }

    #[test]
    fn dead_stream_reports_invalidation_only_after_drain() {
        let shared = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        shared.short(0x0064_3c90, 1, false);
        shared.mark_dead();
        let mut out = Vec::new();
        // Pending event still drains first — received data is not
        // silently abandoned by the death notification.
        shared.drain(&mut out, 8).unwrap();
        assert_eq!(out.len(), 1);
        // Queue empty, counters consumed → StreamInvalidated.
        assert_eq!(
            shared.drain(&mut out, 8).unwrap_err(),
            DeviceError::StreamInvalidated
        );
    }

    #[test]
    fn final_loss_counters_are_delivered_before_invalidation() {
        let shared = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        shared.lock().dropped = 1;
        shared.mark_dead();
        let mut out = Vec::new();
        // The last dropped count is still reported once.
        let stats = shared.drain(&mut out, 8).unwrap();
        assert_eq!(stats.dropped, 1);
        assert_eq!(
            shared.drain(&mut out, 8).unwrap_err(),
            DeviceError::StreamInvalidated
        );
    }

    #[test]
    fn pressure_packet_is_preserved_and_counted_once() {
        let q = Shared::new(ClockDomainId::new(7), InputMode::VoiceOnly);
        q.short(0x0064_3c90, 17, false);
        q.short(0x0040_3c80, 19, true);
        let mut out = Vec::new();
        assert_eq!(
            q.drain(&mut out, 1).unwrap(),
            MidiReadStats::with_pressure(0, 0, 1)
        );
        assert_eq!(q.drain(&mut out, 1).unwrap(), MidiReadStats::default());
        assert_eq!(out[0].stamp.ticks, 17);
        assert_eq!(out[1].stamp.ticks, 19);
        assert_eq!(
            crate::midi::encode_message(out[1].event),
            Some((0x80, 60, 64))
        );
        q.short(0x00ff_0fc1, 20, true);
        q.short(0x00ff_0fc1, 20, true);
        q.short(0xf8, 21, true);
        q.short(0x0080_3c80, 21, false);
        q.short(0x00ff_80d1, 21, false);
        assert_eq!(
            q.drain(&mut out, 0).unwrap(),
            MidiReadStats::with_pressure(0, 3, 3)
        );
        assert_eq!(q.drain(&mut out, 2).unwrap(), MidiReadStats::default());
        assert_eq!(out[2], out[3]);
        assert_eq!(
            crate::midi::encode_message(out[2].event),
            Some((0xc1, 15, 0))
        );
        for cap in [1, QUEUE_CAPACITY] {
            q.lock().capacity = cap;
            for _ in 0..cap {
                q.short(0x0064_3c90, 9, false);
            }
            q.short(0x0040_3c80, 10, true);
            assert_eq!(
                q.drain(&mut out, cap).unwrap(),
                MidiReadStats::with_pressure(1, 0, 1)
            );
        }
        q.lock().pressure = u64::MAX;
        q.short(0xf8, 0, true);
        q.closing.store(true, Ordering::Release);
        q.short(0x0064_3c90, 9, true);
        q.mark_dead();
        assert_eq!(
            q.drain(&mut out, 0).unwrap(),
            MidiReadStats::with_pressure(0, 1, u64::MAX)
        );
        assert!(matches!(
            q.drain(&mut out, 1),
            Err(DeviceError::StreamInvalidated)
        ));
    }
    #[test]
    fn pointer_roundtrips_all_values_and_rejects_unused_statuses() {
        for n in 0..16384u16 {
            let packet = 0xf2 | (u32::from(n & 127) << 8) | (u32::from(n >> 7) << 16);
            let pos = SongPosition14::new(n).unwrap();
            assert_eq!(pos.get(), n);
            assert_eq!(pos.clock_pulses(), u32::from(n) * 6);
            assert_eq!(
                decode(InputMode::VoiceAndSync, packet),
                Some(MidiLive1::Sync(MidiSync1::SongPosition(pos)))
            );
        }
        assert_eq!(SongPosition14::new(16384), None);
        for p in [
            0x0000_80f2,
            0x0080_00f2,
            0xf1,
            0xf3,
            0xf6,
            0xf9,
            0xfd,
            0xfe,
            0xff,
        ] {
            assert!(decode(InputMode::VoiceAndSync, p).is_none());
        }
    }
    #[test]
    fn mixed_messages_order_and_legacy_filter_are_chunk_invariant() {
        use MidiLive1::{Sync, Voice};
        let domain = ClockDomainId::new(17);
        let run = |mode| {
            let q = Shared::new(domain, mode);
            for (ms, p) in [
                (4, 0xfa),
                (4, 0x0040_3c90),
                (4, 0x00ff_fff8),
                (5, 0x0002_01f2),
                (5, 0xfc),
                (6, 0xfb),
                (6, 0x0020_3c80),
            ] {
                q.short(p, ms, ms == 5);
            }
            q
        };
        let mut out = Vec::new();
        let q = run(InputMode::VoiceOnly);
        assert_eq!(
            q.drain(&mut out, 7).unwrap(),
            MidiReadStats::with_pressure(0, 5, 2)
        );
        assert_eq!(out.len(), 2);
        let mut live = Vec::new();
        let q = run(InputMode::VoiceAndSync);
        assert_eq!(
            q.drain_live(&mut live, 0).unwrap(),
            MidiReadStats::with_pressure(0, 0, 2)
        );
        for n in [2, 5] {
            assert_eq!(
                q.drain_live(&mut live, n).unwrap(),
                MidiReadStats::default()
            );
        }
        let mut whole = Vec::new();
        assert_eq!(
            run(InputMode::VoiceAndSync)
                .drain_live(&mut whole, 7)
                .unwrap(),
            MidiReadStats::with_pressure(0, 0, 2)
        );
        assert_eq!(live, whole);
        assert_eq!(
            live.iter().map(|e| e.stamp.ticks).collect::<Vec<_>>(),
            [4, 4, 4, 5, 5, 6, 6]
        );
        assert!(live.iter().all(|e| e.stamp.domain == domain
            && e.stamp.provenance == TimestampProvenance::Carried
            && e.stamp.base == TimeBase::new(1, 1000).unwrap()));
        assert_eq!(
            live.iter().map(|e| e.event).collect::<Vec<_>>(),
            [
                Sync(MidiSync1::Start),
                Voice(out[0].event),
                Sync(MidiSync1::Clock),
                Sync(MidiSync1::SongPosition(SongPosition14::new(257).unwrap())),
                Sync(MidiSync1::Stop),
                Sync(MidiSync1::Continue),
                Voice(out[1].event)
            ]
        );
    }
}
