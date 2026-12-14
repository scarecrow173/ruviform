//! Frame vocabulary: the source-frame / engine-frame distinction and
//! the caller-supplied mapping contract between them.
//!
//! A *source frame* is one sample instant of a decoded stream —
//! `SourceFrame(0)` is the first decoded sample. An *engine frame* is
//! one sample instant of the caller's processing clock. Clip offset
//! ("where inside the media does this clip begin"), project placement
//! ("where on the timeline does the clip start") and playback-rate
//! ratio together map engine frames onto source frames. Looping and
//! stretch are *caller semantics*: a loop restart is expressed by the
//! caller issuing a new mapping and a [`SourceReader`] seek — the
//! reader never invents media positions.
//!
//! [`SourceReader`]: crate::SourceReader
//!
//! **RT contract:** RT-suitable — all types are `Copy` value types
//! and every method is allocation-free.

/// A decoded-sample index inside one source stream — `SourceFrame(0)`
/// is the stream's first decoded sample.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceFrame(pub u64);

/// A sample index on the caller's processing clock — the engine-side
/// coordinate of [`FrameMap`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineFrame(pub u64);

impl EngineFrame {
    /// Map an epoch-stamped transport position to this reader's clock.
    /// `self` corresponds to `origin`: both clocks must refer to the same
    /// scheduler, rate and continuous interval. Renew the correspondence
    /// after seek/loop. An epoch mismatch or out-of-range result is `None`.
    /// Neither [musical offsets](ruviform_media_core::TempoMap::beat_to_media)
    /// nor [mapped stamps](ruviform_media_core::map_stamp_to_frame) alone
    /// establish a reader origin; use [`FrameMap`] for source coordinates.
    ///
    /// **RT contract:** RT-suitable — checked integer arithmetic only.
    #[must_use]
    pub fn checked_at_transport(
        self,
        origin: ruviform_media_core::EngineFrame,
        point: ruviform_media_core::EngineFrame,
    ) -> Option<Self> {
        if let Some(delta) = point.checked_offset(origin) {
            self.0.checked_add(delta).map(Self)
        } else {
            self.0.checked_sub(origin.checked_offset(point)?).map(Self)
        }
    }
}
/// A half-open span of source frames — `[start, start + frames)`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RequestedRange {
    /// First requested source frame.
    pub start: SourceFrame,
    /// Number of source frames requested.
    pub frames: u64,
}

/// The caller-supplied `EngineFrame → SourceFrame` mapping.
///
/// `engine_to_source(e) = clip_offset + (e - placement) * num / den`
/// under exact integer arithmetic:
///
/// * `clip_offset` — signed offset into the source where the clip
///   starts (negative is legal: the clip begins before the first
///   delivered sample; mapped results that land below zero are
///   reported `None`, never clamped).
/// * `placement` — the engine frame at which the clip's first mapped
///   output sits.
/// * `num/den` — playback-rate ratio (`1/1` nominal speed; `den`
///   must be non-zero).
///
/// **RT contract:** RT-suitable — `Copy` value type, `i128` math,
/// no allocation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameMap {
    /// Signed source-frame offset of the clip start.
    pub clip_offset: i64,
    /// Engine frame at which the clip begins producing mapped source
    /// frames.
    pub placement: i64,
    /// Rate-ratio numerator.
    pub num: u32,
    /// Rate-ratio denominator. A zero denominator invalidates the map.
    pub den: u32,
}

impl FrameMap {
    /// A 1:1 mapping starting source frame `clip_offset` at engine
    /// frame `placement`.
    ///
    /// **RT contract:** RT-suitable.
    #[must_use]
    pub const fn linear(clip_offset: i64, placement: i64) -> Self {
        Self {
            clip_offset,
            placement,
            num: 1,
            den: 1,
        }
    }

    /// Maps one engine frame without clamping. A zero denominator or
    /// an out-of-bounds source position returns `None`. Signed division
    /// rounds toward zero before the clip offset is applied.
    ///
    /// **RT contract:** RT-suitable — allocation-free.
    #[must_use]
    pub fn engine_to_source(&self, engine: EngineFrame) -> Option<SourceFrame> {
        let rel = i128::from(engine.0) - i128::from(self.placement);
        // |rel| < 2^65 and num < 2^32: the product and the offset
        // addition fit in i128. A caller can still supply a zero divisor.
        let numerator = rel * i128::from(self.num);
        let mapped = numerator.checked_div(i128::from(self.den))? + i128::from(self.clip_offset);
        u64::try_from(mapped).ok().map(SourceFrame)
    }

    /// Maps both boundaries of `[engine, engine + frames)`. The returned
    /// length is the source advance, not a read-ahead window: it may be
    /// zero even for nonempty input. Returns `None` if the engine end
    /// overflows or either boundary fails [`Self::engine_to_source`].
    ///
    /// **RT contract:** RT-suitable — allocation-free.
    #[must_use]
    pub fn source_range(&self, engine: EngineFrame, frames: u64) -> Option<RequestedRange> {
        let stop = engine.0.checked_add(frames)?;
        let start = self.engine_to_source(engine)?;
        let end = self.engine_to_source(EngineFrame(stop))?;
        let frames = end.0.checked_sub(start.0)?;
        Some(RequestedRange { start, frames })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_map_applies_clip_offset_and_placement() {
        let map = FrameMap::linear(1024, 2048);
        assert_eq!(
            map.engine_to_source(EngineFrame(2048)),
            Some(SourceFrame(1024))
        );
        assert_eq!(
            map.engine_to_source(EngineFrame(2560)),
            Some(SourceFrame(1536))
        );
        // Before placement the map still resolves — the clip's bounds
        // live on the caller's timeline, not inside the mapping.
        assert_eq!(
            map.engine_to_source(EngineFrame(1024)),
            Some(SourceFrame(0))
        );
        // Mapped below source frame 0 → unrepresentable → None.
        assert_eq!(map.engine_to_source(EngineFrame(1023)), None);
    }

    #[test]
    fn ratio_maps_engine_frames() {
        let map = FrameMap {
            clip_offset: 0,
            placement: 0,
            num: 1,
            den: 2,
        };
        assert_eq!(
            map.engine_to_source(EngineFrame(100)),
            Some(SourceFrame(50))
        );
    }

    #[test]
    fn source_range_computes_span() {
        let map = FrameMap::linear(10, 0);
        let range = map.source_range(EngineFrame(0), 8).unwrap();
        assert_eq!(range.start, SourceFrame(10));
        assert_eq!(range.frames, 8);
    }
}
