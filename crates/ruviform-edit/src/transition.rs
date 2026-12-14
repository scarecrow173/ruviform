//! Explicit video dissolve projection, separate from the single-winner timeline evaluation.
use crate::{
    Clip, ClipAttributes, ClipId, ClipSource, Error, Result, Timeline, TrackId, TrackKind,
};
use ruviform_media_core::{MediaDuration, MediaTime, Rounding};

/// Snapshot for one point in the overlap. Refresh after every edit.
/// Divide elapsed by duration only at the final compositing boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoDissolve {
    pub at: MediaTime,
    pub from: ClipId,
    pub to: ClipId,
    pub from_source: ClipSource,
    pub to_source: ClipSource,
    pub from_time: MediaTime,
    pub to_time: MediaTime,
    pub elapsed_ticks: u64,
    pub duration_ticks: u64,
}

fn source_at(clip: Clip, at: MediaTime) -> Result<MediaTime> {
    let offset = at
        .value()
        .checked_sub(clip.range().start().value())
        .ok_or(Error::TimeOverflow)?;
    let selection = clip.source_range();
    let instant = selection
        .start()
        .checked_add(MediaDuration::new(offset, at.base()))?;
    let end = selection
        .start()
        .checked_add(clip.range().duration())?
        .min(selection.end());
    if instant >= end {
        return Err(Error::InvalidRange("source_range"));
    }
    Ok(instant)
}

impl Timeline {
    /// Projects a strictly ordered, isolated overlap of fully opaque video clips.
    /// Returns None outside the overlap or on a disabled track after validation.
    /// **RT contract:** non-RT only.
    pub fn evaluate_video_dissolve(
        &self,
        track: TrackId,
        from: ClipId,
        to: ClipId,
        at: MediaTime,
    ) -> Result<Option<VideoDissolve>> {
        let layer = self.track(track).ok_or(Error::TrackNotFound)?;
        let find = |id| self.clip(track, id).copied().ok_or(Error::ClipNotFound);
        let a = find(from)?;
        let b = find(to)?;
        if from == to {
            return Err(Error::InvalidValue("clip"));
        }
        if layer.kind() != TrackKind::Video {
            return Err(Error::KindMismatch);
        }
        for clip in [a, b] {
            if !matches!(clip.attributes(), ClipAttributes::Video { opacity: 1.0 }) {
                return Err(Error::InvalidValue("opacity"));
            }
        }
        let lo = b.range().start();
        let hi = a.range().end();
        if !(a.range().start() < lo && lo < hi && hi < b.range().end()) {
            return Err(Error::InvalidRange("transition"));
        }
        if layer.clips().iter().any(|c| {
            c.id() != from && c.id() != to && c.range().start() < hi && lo < c.range().end()
        }) {
            return Err(Error::InvalidValue("ambiguous_transition"));
        }
        let at = at.convert(self.base(), Rounding::NearestEven)?;
        if !layer.enabled() || at < lo || at >= hi {
            return Ok(None);
        }
        Ok(Some(VideoDissolve {
            at,
            from,
            to,
            from_source: a.source(),
            to_source: b.source(),
            from_time: source_at(a, at)?,
            to_time: source_at(b, at)?,
            elapsed_ticks: at.value().abs_diff(lo.value()),
            duration_ticks: hi.value().abs_diff(lo.value()),
        }))
    }
}
