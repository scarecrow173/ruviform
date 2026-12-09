//! Standard-neutral transport state: the [`TransportInfo`] snapshot
//! handed to processing.
//!
//! Positions are [`MediaTime`] (a [`TimeBase`] plus an integer count)
//! only, the same rule as the design baseline's time model. Musical
//! transport, when the host provides it, rides in the optional
//! [`MusicalTimeInfo`] field — a `Copy` ABI snapshot at fixed PPQN
//! resolution — plus an optional exact rational beat position that
//! preserves sub-tick phase across PPQN conversion. The opaque
//! `reserved` extension field carries that versioned extension without
//! changing this type's shape — the same policy as `TransportSnapshot`'s
//! `reserved` in `ruviform-media-core`.
//!
//! [`TimeBase`]: ruviform_media_core::TimeBase

use ruviform_media_core::{BeatPosition, MediaRange, MediaTime, MusicalTimeInfo, TransportStatus};

/// An immutable, standard-neutral transport snapshot for one
/// processing call: playback status, position, optional loop range and
/// optional musical transport.
///
/// `position`/`loop_range` are media times (`TimeBase` + integer
/// count); `musical` is `None` when the host supplies no musical data —
/// no implicit 4/4 or tempo is assumed. `reserved` is an opaque
/// extension field; callers must not interpret its contents. Use
/// [`Self::exact_musical_position`] for the typed exact-position view.
///
/// **RT contract:** RT-suitable — `Copy` value type.
///
/// # Examples
///
/// ```
/// use ruviform_media_core::{MediaTime, TimeBase, TransportStatus};
/// use ruviform_plugin_core::TransportInfo;
///
/// let pos = MediaTime::new(96_000, TimeBase::sample_rate(48_000).unwrap());
/// let info = TransportInfo::new(TransportStatus::Playing, pos);
/// assert_eq!(info.status(), TransportStatus::Playing);
/// assert_eq!(info.position(), pos);
/// assert_eq!(info.loop_range(), None);
/// assert_eq!(info.musical(), None);
/// assert_eq!(info.reserved(), [0; 2]);
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TransportInfo {
    status: TransportStatus,
    position: MediaTime,
    loop_range: Option<MediaRange>,
    musical: Option<MusicalTimeInfo>,
    reserved: [u64; 2],
}

const EXACT_POSITION_VERSION: u32 = 1;

const fn exact_position_payload(position: BeatPosition) -> [u64; 2] {
    [
        ((EXACT_POSITION_VERSION as u64) << 32) | position.denominator() as u64,
        position.numerator().cast_unsigned(),
    ]
}

/// Decodes the reserved transport extension. `Ok(None)` is the empty
/// payload; `Err(())` is nonzero data outside the versioned exact-position
/// layout or a non-normalized rational.
pub(crate) fn decode_exact_position_payload(
    reserved: [u64; 2],
) -> Result<Option<BeatPosition>, ()> {
    if reserved == [0; 2] {
        return Ok(None);
    }
    if reserved[0] >> 32 != u64::from(EXACT_POSITION_VERSION) {
        return Err(());
    }
    let den = u32::try_from(reserved[0] & 0xffff_ffff).map_err(|_| ())?;
    if den == 0 {
        return Err(());
    }
    let num = reserved[1].cast_signed();
    let position = BeatPosition::new(num, den).map_err(|_| ())?;
    if position.numerator() == num && position.denominator() == den {
        Ok(Some(position))
    } else {
        Err(())
    }
}

impl TransportInfo {
    /// Creates a snapshot without a loop range.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(status: TransportStatus, position: MediaTime) -> Self {
        Self {
            status,
            position,
            loop_range: None,
            musical: None,
            reserved: [0; 2],
        }
    }

    /// Returns a copy of this snapshot carrying `loop_range` — the
    /// active cycle region when the host is looping.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    ///
    /// # Examples
    ///
    /// ```
    /// use ruviform_media_core::{MediaDuration, MediaRange, MediaTime, TimeBase, TransportStatus};
    /// use ruviform_plugin_core::TransportInfo;
    ///
    /// let base = TimeBase::sample_rate(48_000).unwrap();
    /// let loop_range = MediaRange::new(
    ///     MediaTime::new(0, base),
    ///     MediaDuration::new(48_000, base),
    /// );
    /// let info = TransportInfo::new(TransportStatus::Playing, MediaTime::ZERO)
    ///     .with_loop_range(loop_range);
    /// assert_eq!(info.loop_range(), Some(loop_range));
    /// ```
    #[must_use]
    pub const fn with_loop_range(self, loop_range: MediaRange) -> Self {
        Self {
            loop_range: Some(loop_range),
            ..self
        }
    }

    /// Returns a copy of this snapshot carrying `musical` — the
    /// musical-time snapshot mapped from the host transport.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn with_musical(self, musical: MusicalTimeInfo) -> Self {
        Self {
            musical: Some(musical),
            ..self
        }
    }

    /// Returns a copy of this snapshot carrying the exact rational beat
    /// position from which the legacy musical tick projection was made.
    /// The value is stored in the versioned reserved extension and keeps
    /// sub-tick phase intact across PPQN conversion.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn with_exact_musical_position(self, position: BeatPosition) -> Self {
        Self {
            reserved: exact_position_payload(position),
            ..self
        }
    }

    /// The playback status.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn status(self) -> TransportStatus {
        self.status
    }

    /// The transport position at the start of the processing block.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn position(self) -> MediaTime {
        self.position
    }

    /// The active loop range, when the host is cycling a region.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn loop_range(self) -> Option<MediaRange> {
        self.loop_range
    }

    /// The musical-time snapshot, when the host supplied musical
    /// transport data for this block.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn musical(self) -> Option<MusicalTimeInfo> {
        self.musical
    }

    /// The exact rational beat position for musical transport, when
    /// present. Unlike the legacy integer tick projection, this value is
    /// not quantized to any PPQN grid.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)] // low 32 bits are the payload denominator by layout
    pub const fn exact_musical_position(self) -> Option<BeatPosition> {
        let [meta, num] = self.reserved;
        if meta >> 32 != EXACT_POSITION_VERSION as u64 {
            return None;
        }
        let den = (meta & 0xffff_ffff) as u32;
        if den == 0 {
            return None;
        }
        match BeatPosition::new(num.cast_signed(), den) {
            Ok(position) => Some(position),
            Err(_) => None,
        }
    }

    /// Opaque extension reserve. Callers must not interpret its
    /// contents; use the typed accessors instead.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn reserved(&self) -> [u64; 2] {
        self.reserved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_core::TimeBase;

    #[test]
    fn snapshot_carries_status_position_and_loop() {
        let base = TimeBase::sample_rate(44_100).unwrap();
        let position = MediaTime::new(44_100, base);
        let info =
            TransportInfo::new(TransportStatus::Paused, position).with_loop_range(MediaRange::new(
                MediaTime::ZERO,
                ruviform_media_core::MediaDuration::new(88_200, base),
            ));
        assert_eq!(info.status(), TransportStatus::Paused);
        assert_eq!(info.position(), position);
        assert!(info.loop_range().is_some());
        assert_eq!(info.reserved(), [0; 2]);
    }
}
