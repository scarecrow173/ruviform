//! Prepare one complete canonical source range before transferring the RT end.

use std::sync::Arc;

use ruviform_audio_core::AudioFormat;
use ruviform_media_core::Fact;
use ruviform_media_io::{DecodeMode, Error, ErrorKind, Result};
use ruviform_rt::RtContext;

use super::{
    FaultCounts, Prefetch, PrefetchConsumer, PrefetchHandle, PrefetchProducer, PumpOutcome,
    SourceFault, Step,
};
use crate::{RequestedRange, SourceFrame};

fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidValue)
}

fn corrupt() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}

fn checked_frames(
    range: RequestedRange,
    declared: Fact<u64>,
    channels: usize,
    limit: usize,
) -> Result<usize> {
    let end = range
        .start
        .0
        .checked_add(range.frames)
        .ok_or_else(invalid)?;
    if range.frames == 0 || !matches!(declared, Fact::Known(count) if end <= count) {
        return Err(invalid());
    }
    let frames = usize::try_from(range.frames).map_err(|_| invalid())?;
    let bytes = frames
        .checked_mul(channels)
        .and_then(|n| n.checked_mul(size_of::<f32>()))
        .ok_or_else(invalid)?;
    if bytes == 0 || bytes > limit {
        return Err(invalid());
    }
    Ok(frames)
}

impl Prefetch {
    /// Seeks a **manual** pipeline and returns exactly the requested planar
    /// source frames, at the source's canonical rate and layout. On success
    /// the consumer is positioned just after that range. This intentionally
    /// discards prior buffered data, including ring-resident boundaries.
    ///
    /// All three endpoints must come from one [`Self::manual`] call. Pump
    /// any outstanding control commands before calling. The byte limit
    /// covers the returned PCM payload only, not the pool or decoder.
    ///
    /// **RT contract:** non-RT only — allocates, seeks and decodes.
    ///
    /// # Errors
    ///
    /// Rejects mismatched endpoints or format, pending commands, unknown
    /// length, an empty or out-of-bounds range, or insufficient budget.
    /// A failed or inexact seek, fault or short decode never returns
    /// partial or zero-substituted audio. After a streaming error, seek
    /// again before reuse; the old stream position is not restored.
    pub fn prepare_exact_planar(
        handle: &mut PrefetchHandle,
        producer: &mut PrefetchProducer,
        consumer: &mut PrefetchConsumer,
        expected: AudioFormat,
        range: RequestedRange,
        max_pcm_bytes: usize,
    ) -> Result<Vec<Vec<f32>>> {
        let meta = producer.reader.metadata();
        if !Arc::ptr_eq(&handle.telemetry.inner, &producer.telemetry.inner)
            || !Arc::ptr_eq(&handle.telemetry.inner, &consumer.telemetry.inner)
            || handle.next_gen != producer.generation
            || handle.next_gen == u64::MAX
            || meta.mode != DecodeMode::Canonical
            || meta.canonical != expected
        {
            return Err(invalid());
        }
        let frames = checked_frames(range, meta.frame_count, consumer.channels, max_pcm_bytes)?;
        let mut planes = Vec::new();
        planes
            .try_reserve_exact(consumer.channels)
            .map_err(|_| invalid())?;
        for _ in 0..consumer.channels {
            let mut plane = Vec::new();
            plane.try_reserve_exact(frames).map_err(|_| invalid())?;
            plane.resize(frames, 0.0);
            planes.push(plane);
        }

        handle.seek_discard_pending(range.start)?;
        let ctx = RtContext::mint();
        // No producer is running: each successful iteration removes at
        // least one old marker from the finite ring. Only now pump the seek.
        while consumer.discard_pending(&ctx).boundary.is_some() {}
        if producer.pump()? != PumpOutcome::Pushed
            || consumer.discard_pending(&ctx).boundary != Some(range.start.0)
            || consumer.generation() != handle.next_gen
        {
            return Err(corrupt());
        }

        let mut done = 0;
        while done < frames {
            let first = SourceFrame(range.start.0 + done as u64);
            let take = next_block(producer, consumer, first)?.min(frames - done);
            let mut dst: Vec<_> = planes
                .iter_mut()
                .map(|p| &mut p[done..done + take])
                .collect();
            let report = consumer.fill(&mut dst, first, &ctx);
            if report.written != take
                || report.mismatch
                || report.faulted != 0
                || report.faults != FaultCounts::default()
            {
                return Err(corrupt());
            }
            done += take;
        }
        Ok(planes)
    }
}

// Ask fill for only the samples that actually arrived. A pool of one
// must neither spin on backpressure nor record a fictitious underrun.
fn next_block(
    producer: &mut PrefetchProducer,
    consumer: &mut PrefetchConsumer,
    first: SourceFrame,
) -> Result<usize> {
    producer.pump()?;
    // A fatal read queues a point fault for the next pump, not a block.
    if !producer.pending.is_empty() {
        producer.pump()?;
    }
    match consumer.step() {
        Step::Block => consumer
            .current
            .as_ref()
            .filter(|b| b.first_frame == first.0 && b.valid_frames > 0)
            .map(|b| b.valid_frames)
            .ok_or_else(corrupt),
        Step::Ended | Step::Faulted(SourceFault::Truncated) => {
            Err(Error::from_kind(ErrorKind::UnexpectedEos))
        }
        Step::Faulted(SourceFault::Io) => Err(Error::from_kind(ErrorKind::Io)),
        Step::Faulted(SourceFault::Unsupported | SourceFault::Unseekable) => {
            Err(Error::from_kind(ErrorKind::Unsupported))
        }
        Step::Faulted(_) | Step::Underrun => Err(corrupt()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_planar_budget_arithmetic_cannot_wrap_or_assume_length() {
        let mut range = RequestedRange {
            start: SourceFrame(0),
            frames: u64::MAX,
        };
        assert!(checked_frames(range, Fact::Known(u64::MAX), 2, usize::MAX).is_err());
        range.frames = 1;
        assert!(checked_frames(range, Fact::NotDeclared, 2, 8).is_err());
        assert!(checked_frames(range, Fact::Known(1), usize::MAX, usize::MAX).is_err());
    }
}
