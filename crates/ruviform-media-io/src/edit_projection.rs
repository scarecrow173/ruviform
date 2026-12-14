//! Exact projection of movie-time edits onto a selected track's PCM.
//! These are sample-start ranges, not rounded duration estimates.
use crate::{Error, ErrorKind, IsobmffEditListEntry, IsobmffMovieFacts, IsobmffTrackFacts, Result};
use ruviform_audio_core::SampleRate;
use ruviform_media_core::Fact;
use std::ops::Range;
fn overflow() -> Error {
    Error::from_kind(ErrorKind::TimeOverflow)
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}

/// One verified contiguous decoded interval on the raw frame axis.
/// Construction is a caller assertion of measured trim, not a request to
/// infer consumption from packet declarations.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodedExtent {
    /// Length before any trim.
    pub raw_frames: u64,
    /// Actually consumed at the beginning by the decoder.
    pub decoder_front: u64,
    /// Actually consumed at the end by the decoder.
    pub decoder_back: u64,
    /// Contiguous remaining frames.
    pub delivered_frames: u64,
}
impl DecodedExtent {
    /// Construct only when the decoder's actual edge consumption is proven.
    /// Non-RT; rejects inconsistent counts.
    ///
    /// # Errors
    /// Overflow or a sum that differs from the raw count.
    pub fn new(
        raw_frames: u64,
        decoder_front: u64,
        decoder_back: u64,
        delivered_frames: u64,
    ) -> Result<Self> {
        let count = decoder_front
            .checked_add(delivered_frames)
            .and_then(|n| n.checked_add(decoder_back))
            .ok_or_else(overflow)?;
        if count != raw_frames {
            return Err(invalid());
        }
        Ok(Self {
            raw_frames,
            decoder_front,
            decoder_back,
            delivered_frames,
        })
    }
}
/// How the output edges precede or follow this selected segment.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppliedEdges {
    /// Already removed from the original prefix.
    pub decoder_front: u64,
    /// Already removed from the original suffix.
    pub decoder_back: u64,
    /// Additional omitted prefix on the delivered axis.
    pub additional_front: u64,
    /// Additional omitted suffix on the delivered axis.
    pub additional_back: u64,
}
/// One declared edit. Repetitions and gaps preserve source order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AudioEdit {
    /// Movie time only, no manufactured samples.
    Gap {
        /// Half-open range in movie ticks.
        movie_ticks: Range<u64>,
    },
    /// A sample range in both coordinate spaces.
    Media {
        /// Half-open range in movie ticks.
        movie_ticks: Range<u64>,
        /// Original pre-trim frames.
        raw_frames: Range<u64>,
        /// Frames relative to the first actual decoder output.
        delivered_frames: Range<u64>,
        /// Attribution of the excluded edges.
        applied_edges: AppliedEdges,
    },
}
/// Distinguish absence from an explicit list with no entries.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditDisposition {
    /// Use the entire already-delivered extent, without another trim.
    NoEdits,
    /// No ranges were requested.
    DeclaredEmpty,
    /// Declared order of the projected segments.
    Edits(Vec<AudioEdit>),
}
/// A single selected audio track; no inferred edits or PCM storage.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AudioEditProjection {
    /// Source track index.
    pub track_index: u32,
    /// Declared identity, preserving absence or malformed facts.
    pub track_id: Fact<u32>,
    /// Movie ticks per second.
    pub movie_timescale: u32,
    /// Original media ticks per second.
    pub media_timescale: u32,
    /// PCM sample frames per second.
    pub rate: SampleRate,
    /// Original measured delivery interval.
    pub extent: DecodedExtent,
    /// Edit presence and ordered ranges.
    pub disposition: EditDisposition,
}
fn declared<T>(value: &Fact<T>) -> Result<&T> {
    match value {
        Fact::Known(v) => Ok(v),
        Fact::Malformed => Err(invalid()),
        _ => Err(unsupported()),
    }
}
struct Clocks {
    movie: u128,
    media: u128,
    rate: u128,
    duration: u128,
}
impl Clocks {
    fn project(
        &self,
        edit: &IsobmffEditListEntry,
        movie_ticks: Range<u64>,
        extent: DecodedExtent,
    ) -> Result<AudioEdit> {
        if (edit.media_rate_integer, edit.media_rate_fraction) != (1, 0) {
            return Err(unsupported());
        }
        if edit.media_time == -1 {
            return Ok(AudioEdit::Gap { movie_ticks });
        }
        let start = u128::try_from(edit.media_time).map_err(|_| invalid())?;
        let end = start
            .checked_mul(self.movie)
            .and_then(|x| x.checked_add(u128::from(edit.segment_duration) * self.media))
            .ok_or_else(overflow)?;
        if end > self.duration * self.movie {
            return Err(invalid());
        }
        let sample = |ticks: u128, scale: u128| -> Result<u64> {
            let n = ticks.checked_mul(self.rate).ok_or_else(overflow)?;
            u64::try_from(n.div_ceil(scale)).map_err(|_| overflow())
        };
        let first = sample(start, self.media)?;
        let last = sample(end, self.media * self.movie)?;
        let available_end = extent.raw_frames - extent.decoder_back;
        if first < extent.decoder_front || last > available_end {
            return Err(invalid());
        }
        let additional_front = first - extent.decoder_front;
        Ok(AudioEdit::Media {
            movie_ticks,
            raw_frames: first..last,
            delivered_frames: additional_front..last - extent.decoder_front,
            applied_edges: AppliedEdges {
                decoder_front: extent.decoder_front,
                decoder_back: extent.decoder_back,
                additional_front,
                additional_back: available_end - last,
            },
        })
    }
}
/// Project unit-rate edits, taking the ceiling of each absolute endpoint
/// separately. Non-RT; linear in edit count, without copying audio.
///
/// # Errors
/// Unsupported track, clock, version or rate, malformed time/extent,
/// unrepresentable arithmetic, or an allocation/count limit.
pub fn project_audio_edits(
    movie: &IsobmffMovieFacts,
    track: &IsobmffTrackFacts,
    rate: SampleRate,
    extent: DecodedExtent,
    max_edits: usize,
) -> Result<AudioEditProjection> {
    if declared(&track.handler)? != b"soun" {
        return Err(unsupported());
    }
    let media = declared(&track.media)?;
    if movie.timescale == 0 || media.timescale == 0 {
        return Err(invalid());
    }
    if movie.version > 1 || media.version > 1 {
        return Err(unsupported());
    }
    DecodedExtent::new(
        extent.raw_frames,
        extent.decoder_front,
        extent.decoder_back,
        extent.delivered_frames,
    )?;
    let clocks = Clocks {
        movie: movie.timescale.into(),
        media: media.timescale.into(),
        rate: rate.get().into(),
        duration: media.duration.into(),
    };
    let disposition = match &track.edit_list {
        Fact::NotDeclared => EditDisposition::NoEdits,
        Fact::Known(list) if list.version > 1 => return Err(unsupported()),
        Fact::Known(list) if list.entries.is_empty() => EditDisposition::DeclaredEmpty,
        Fact::Known(list) => {
            if list.entries.len() > max_edits {
                return Err(Error::from_kind(ErrorKind::InvalidValue));
            }
            let mut edits = Vec::new();
            edits
                .try_reserve_exact(list.entries.len())
                .map_err(|_| unsupported())?;
            let mut cursor = 0u64;
            for entry in &list.entries {
                let end = cursor
                    .checked_add(entry.segment_duration)
                    .ok_or_else(overflow)?;
                edits.push(clocks.project(entry, cursor..end, extent)?);
                cursor = end;
            }
            EditDisposition::Edits(edits)
        }
        Fact::Malformed => return Err(invalid()),
        _ => return Err(unsupported()),
    };
    Ok(AudioEditProjection {
        track_index: track.index,
        track_id: track.track_id,
        movie_timescale: movie.timescale,
        media_timescale: media.timescale,
        rate,
        extent,
        disposition,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IsobmffEditList, IsobmffMediaHeaderFacts};
    const MOVIE: IsobmffMovieFacts = IsobmffMovieFacts {
        version: 1,
        timescale: 1000,
        duration: 0,
    };
    fn track(entries: &[(u64, i64)]) -> IsobmffTrackFacts {
        IsobmffTrackFacts {
            index: 2,
            track_id: Fact::Known(3),
            handler: Fact::Known(*b"soun"),
            media: Fact::Known(IsobmffMediaHeaderFacts {
                version: 0,
                timescale: 48000,
                duration: 49536,
                language_packed: 0,
                language: String::new(),
            }),
            movie_duration: Fact::NotDeclared,
            codec: Fact::NotDeclared,
            sample_entries: Fact::NotDeclared,
            edit_list: Fact::Known(IsobmffEditList {
                version: 1,
                entries: entries
                    .iter()
                    .map(|&(segment_duration, media_time)| IsobmffEditListEntry {
                        segment_duration,
                        media_time,
                        media_rate_integer: 1,
                        media_rate_fraction: 0,
                    })
                    .collect(),
            }),
            sync_samples: Fact::NotDeclared,
            sample_count: Fact::NotDeclared,
            sample_table: Fact::NotDeclared,
        }
    }
    fn apply(
        track: &IsobmffTrackFacts,
        extent: DecodedExtent,
        limit: usize,
    ) -> Result<AudioEditProjection> {
        project_audio_edits(
            &MOVIE,
            track,
            SampleRate::new(48000).unwrap(),
            extent,
            limit,
        )
    }
    #[test]
    fn decoder_and_container_do_not_double_trim() {
        let t = track(&[(250, -1), (1000, 1024)]);
        for (front, back) in [(0, 0), (1024, 512)] {
            let extent = DecodedExtent::new(49536, front, back, 49536 - front - back).unwrap();
            let p = apply(&t, extent, 2).unwrap();
            assert_eq!((p.track_index, p.track_id), (2, Fact::Known(3)));
            let EditDisposition::Edits(edits) = p.disposition else {
                panic!()
            };
            assert_eq!(
                edits,
                vec![
                    AudioEdit::Gap {
                        movie_ticks: 0..250
                    },
                    AudioEdit::Media {
                        movie_ticks: 250..1250,
                        raw_frames: 1024..49024,
                        delivered_frames: 1024 - front..49024 - front,
                        applied_edges: AppliedEdges {
                            decoder_front: front,
                            decoder_back: back,
                            additional_front: 1024 - front,
                            additional_back: 512 - back
                        }
                    }
                ]
            );
        }
        assert!(apply(&t, DecodedExtent::new(49536, 1025, 0, 48511).unwrap(), 2).is_err());
        assert!(DecodedExtent::new(10, 2, 1, 8).is_err());
        assert_eq!(
            DecodedExtent::new(0, u64::MAX, 0, 1).unwrap_err().kind(),
            ErrorKind::TimeOverflow
        );
    }
    #[test]
    fn boundaries_are_ceil_of_absolute_endpoints() {
        let list = (0..10).map(|k| (1, k * 48)).collect::<Vec<_>>();
        let mut t = track(&list);
        if let Fact::Known(edits) = &mut t.edit_list {
            edits.version = 0;
        }
        let ext = DecodedExtent::new(441, 0, 0, 441).unwrap();
        let p = project_audio_edits(&MOVIE, &t, SampleRate::new(44_100).unwrap(), ext, 10).unwrap();
        let EditDisposition::Edits(edits) = p.disposition else {
            panic!()
        };
        let ends = [0, 45, 89, 133, 177, 221, 265, 309, 353, 397, 441];
        assert_eq!(edits.len(), 10);
        for (edit, pair) in edits.iter().zip(ends.windows(2)) {
            let AudioEdit::Media { raw_frames, .. } = edit else {
                panic!()
            };
            assert_eq!(*raw_frames, pair[0]..pair[1]);
        }
    }
    #[test]
    fn absence_empty_order_and_invalid_declarations() {
        let ext = DecodedExtent::new(49536, 0, 0, 49536).unwrap();
        let mut t = track(&[]);
        assert_eq!(
            apply(&t, ext, 0).unwrap().disposition,
            EditDisposition::DeclaredEmpty
        );
        for (fact, kind) in [
            (Fact::Malformed, ErrorKind::InvalidData),
            (Fact::Unsupported, ErrorKind::Unsupported),
        ] {
            t.edit_list = fact;
            assert_eq!(apply(&t, ext, 0).unwrap_err().kind(), kind);
        }
        t.edit_list = Fact::NotDeclared;
        assert_eq!(
            apply(&t, ext, 0).unwrap().disposition,
            EditDisposition::NoEdits
        );
        let mut t = track(&[(0, 49536), (1, 480), (1, 480), (1, 0)]);
        assert_eq!(
            apply(&t, ext, 3).unwrap_err().kind(),
            ErrorKind::InvalidValue
        );
        let EditDisposition::Edits(edits) = apply(&t, ext, 4).unwrap().disposition else {
            panic!()
        };
        assert_eq!(edits.len(), 4);
        for (edit, start) in edits.iter().zip([49536, 480, 480, 0]) {
            let AudioEdit::Media { raw_frames, .. } = edit else {
                panic!()
            };
            assert_eq!(raw_frames.start, start);
        }
        if let Fact::Known(list) = &mut t.edit_list {
            list.entries[0].media_rate_integer = 0;
        }
        assert_eq!(
            apply(&t, ext, 4).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        for entries in [&[(1, -2)][..], &[(1, 49536)][..]] {
            assert!(apply(&track(entries), ext, 1).is_err());
        }
        assert_eq!(
            apply(&track(&[(u64::MAX, -1), (1, -1)]), ext, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::TimeOverflow
        );
    }
}
