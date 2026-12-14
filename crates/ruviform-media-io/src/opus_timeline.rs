//! Checked 48 kHz PCM coordinates. These values describe decoded sample
//! ranges, not a codec implementation or a container timestamp.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimelineError {
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
    UnknownTrim,
    MissingSamples,
    Stale,
    Cancelled,
}

/// Non-RT admission limits. Input bytes include all tracks and headers;
/// packet count includes skipped media packets but not codec headers.
#[derive(Clone, Copy, Debug)]
pub struct TimelineLimits {
    pub max_bytes: usize,
    pub max_header_bytes: usize,
    pub max_packet_bytes: usize,
    pub max_packets: usize,
    pub max_pending_samples: u64,
}

/// The caller retains the active generation and cancellation flag.
/// Stale results must never be delivered to a newer job.
#[derive(Clone, Copy, Debug)]
pub struct TimelineJob<'a> {
    pub generation: u64,
    pub active: &'a AtomicU64,
    pub cancel: &'a AtomicBool,
    pub limits: TimelineLimits,
}

impl TimelineJob<'_> {
    pub fn check(&self) -> Result<(), TimelineError> {
        if self.active.load(Ordering::Acquire) != self.generation {
            return Err(TimelineError::Stale);
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(TimelineError::Cancelled);
        }
        Ok(())
    }
    pub fn admit(&self, bytes: usize) -> Result<(), TimelineError> {
        self.check()?;
        if bytes > self.limits.max_bytes {
            return Err(TimelineError::Limit("input bytes"));
        }
        Ok(())
    }
}

/// Half-open frame range, in the untrimmed decoded stream for one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleSpan {
    pub start: u64,
    pub end: u64,
}

impl SampleSpan {
    pub fn frames(self) -> Result<u64, TimelineError> {
        self.end
            .checked_sub(self.start)
            .ok_or(TimelineError::Invalid("reversed interval"))
    }
}

/// Visible portion of one packet before a seek. Presentation positions
/// are absolute, including after a seek or a decoder-applied trim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketWindow {
    pub raw: SampleSpan,
    pub keep: SampleSpan,
    pub presentation_start: u64,
}

/// Offset indexes the decoder's *actual* delivered range, not the raw packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleSlice {
    pub offset: u64,
    pub frames: u64,
    pub presentation_start: u64,
}

impl PacketWindow {
    /// Clip once to a requested presentation position. An absent evidence
    /// range is unknown, never a reason to subtract packet trim twice.
    pub fn project(
        self,
        actual: Option<SampleSpan>,
        requested: u64,
    ) -> Result<Option<SampleSlice>, TimelineError> {
        let actual = actual.ok_or(TimelineError::UnknownTrim)?;
        actual.frames()?;
        let length = self.keep.frames()?;
        if self.raw.start > self.keep.start || self.raw.end < self.keep.end {
            return Err(TimelineError::Invalid("packet window"));
        }
        let skip = requested.saturating_sub(self.presentation_start);
        if skip >= length {
            return Ok(None);
        }
        let first = self.keep.start + skip;
        if actual.start > first || actual.end < self.keep.end {
            return Err(TimelineError::MissingSamples);
        }
        Ok(Some(SampleSlice {
            offset: first - actual.start,
            frames: length - skip,
            presentation_start: self
                .presentation_start
                .checked_add(skip)
                .ok_or(TimelineError::Invalid("presentation overflow"))?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoder_coverage_is_evidence_not_a_second_trim() {
        let raw = SampleSpan { start: 0, end: 960 };
        let keep = SampleSpan {
            start: 312,
            end: 900,
        };
        let packet = PacketWindow {
            raw,
            keep,
            presentation_start: 80,
        };
        for actual in [raw, SampleSpan { start: 0, end: 900 }, keep] {
            let part = packet.project(Some(actual), 100).unwrap().unwrap();
            assert_eq!((part.presentation_start, part.frames), (100, 568));
            assert_eq!(part.offset, 332 - actual.start);
        }
        assert_eq!(packet.project(None, 0), Err(TimelineError::UnknownTrim));
        assert_eq!(
            packet.project(
                Some(SampleSpan {
                    start: 313,
                    end: 960
                }),
                0
            ),
            Err(TimelineError::MissingSamples)
        );
        assert_eq!(packet.project(Some(raw), 668).unwrap(), None);
    }
}
