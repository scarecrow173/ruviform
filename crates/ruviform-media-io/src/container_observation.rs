//! Persistent container-observation fact types.
//!
//! These types carry container structure that packet streaming does not
//! expose: ISOBMFF box paths, edit lists, sync-sample declarations and
//! sample-table/chunk facts. Values are typed facts in the Ruviform
//! boundary model — consumers never reparse backend-specific text or JSON
//! to recover them. Raw declarations stay distinct from derived data:
//! `stts`/`ctts`/`stsz`/`stsc`/`stco`/`co64` tables are carried in their
//! container-declared compressed forms, while [`IsobmffChunkMap`] is an
//! explicitly derived per-chunk view over them.

use ruviform_media_core::Fact;

/// Semantics version of the container-observation fact model.
///
/// Version `1` is the initial ISOBMFF surface. Adding a fact or narrowing
/// an error classification is a compatible semantics update; changing the
/// meaning of an existing fact requires a new major semantics version and
/// a consumer migration note in the design document that owns this
/// contract.
pub const CONTAINER_OBSERVATION_SEMANTICS_VERSION: u32 = 1;

/// Whether a container fact was declared in the input or derived from
/// declared structure.
///
/// **RT contract:** non-RT only — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ContainerFactProvenance {
    /// The value was stored in the container.
    Declared,
    /// The value was computed deterministically from declared container
    /// structure. The declaration remains available separately.
    Derived,
}

/// Container-structure observation for one container family.
///
/// Backends return this through
/// [`Demuxer::container_observation`](crate::Demuxer::container_observation).
/// New families are new enum variants, keeping the surface additive.
///
/// **RT contract:** non-RT only — owns allocated tables.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerObservation {
    /// ISO Base Media File Format observation (`.mp4`/`.mov`/`.m4a`).
    Isobmff(IsobmffObservation),
    /// Opt-in classic RIFF WAVE observations, including unknown chunk positions.
    Wav(WavObservation),
    /// Opt-in AVI declarations and derived multiplex order.
    Avi(AviObservation),
}

/// ISOBMFF `ftyp` brand declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffBrands {
    /// Major brand as raw four-byte code.
    pub major_brand: [u8; 4],
    /// Brand minor version field.
    pub minor_version: u32,
    /// Every compatible brand declared in `ftyp`, as raw four-byte codes.
    pub compatible_brands: Vec<[u8; 4]>,
}

/// ISOBMFF `mvhd` timing declaration.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffMovieFacts {
    /// `mvhd` version whose fields were normalized into this struct.
    pub version: u8,
    /// Movie timescale in ticks per second.
    pub timescale: u32,
    /// Movie duration in movie-timescale ticks.
    pub duration: u64,
}

/// One skipped, uninterpreted ISOBMFF box.
///
/// `path` contains every ancestor box code plus the skipped box itself,
/// using raw bytes (`[b"moov", b"trak", b"edts", b"elst"]` is not skipped
/// when `elst` is interpreted). No display-string conversion is needed to
/// preserve non-UTF-8 box codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffSkippedBox {
    /// Ancestor-to-leaf box path as raw four-byte codes.
    pub path: Vec<[u8; 4]>,
    /// Byte offset of the box header in the source.
    pub offset: u64,
    /// Total box size in bytes, including its header.
    pub size: u64,
}

/// Complete ISOBMFF observation for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffObservation {
    /// Semantics version of this observation.
    pub semantics_version: u32,
    /// Parsed `ftyp` brands. Unlike probe-time identification this keeps
    /// the complete compatible-brand list, bounded by the observation
    /// contract's metadata budget.
    pub brands: Fact<IsobmffBrands>,
    /// `mvhd` movie timing facts.
    pub movie: Fact<IsobmffMovieFacts>,
    /// Track facts in `trak` order.
    pub tracks: Vec<IsobmffTrackFacts>,
    /// Boxes the observer skipped without interpretation. `Unsupported`
    /// means the configured skipped-box budget was exceeded; it never
    /// silently truncates the list and still calls it complete.
    pub skipped_boxes: Fact<Vec<IsobmffSkippedBox>>,
}

/// ISOBMFF `mdhd` media timing and language declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffMediaHeaderFacts {
    /// `mdhd` version whose fields were normalized into this struct.
    pub version: u8,
    /// Media timescale in ticks per second.
    pub timescale: u32,
    /// Media duration in media-timescale ticks.
    pub duration: u64,
    /// Raw packed 15-bit language field.
    pub language_packed: u16,
    /// ISO-639-2/T-style three-letter decoding of `language_packed`;
    /// `"und"` when the packed value is zero or not three lowercase
    /// letters.
    pub language: String,
}

/// One ISOBMFF edit-list entry, normalized only in integer width.
///
/// Version-0 entries are widened from 32-bit fields; version-1 entries
/// carry their full 64-bit fields. `media_time == -1` is the empty-edit
/// sentinel and is preserved as a value, never dropped.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffEditListEntry {
    /// Edit segment duration in movie-timescale units.
    pub segment_duration: u64,
    /// Media time at which the segment starts, in media-timescale ticks.
    pub media_time: i64,
    /// Integer part of the media rate.
    pub media_rate_integer: i16,
    /// Fractional part of the media rate.
    pub media_rate_fraction: u16,
}

/// Lossless semantic representation of one `elst` box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffEditList {
    /// `elst` version (0 or 1 for the currently interpreted surface).
    pub version: u8,
    /// Entries in declaration order. An empty vector is an explicitly
    /// empty edit list, distinct from `Fact::NotDeclared` for no `elst`.
    pub entries: Vec<IsobmffEditListEntry>,
}

impl IsobmffEditList {
    /// First non-empty edit entry's `media_time`, in media-timescale
    /// ticks. This is a read-only convenience derivation: the entries stay
    /// authoritative and no trimming is applied to decode output.
    #[must_use]
    pub fn first_non_empty_media_time(&self) -> Option<i64> {
        self.entries
            .iter()
            .map(|entry| entry.media_time)
            .find(|media_time| *media_time >= 0)
    }
}

/// ISOBMFF sync-sample declaration.
///
/// `stss` absence has container semantics: every sample is a sync point.
/// That state is [`IsobmffSyncSamples::All`], not an empty index list.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IsobmffSyncSamples {
    /// No `stss` box was declared, so every sample is a sync point.
    All,
    /// `stss` was present. Indices are one-based sample indices in
    /// declaration order; an empty vector is a declared empty table.
    Indices(Vec<u32>),
}

/// One declared sound sample entry's basic facts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffSoundSampleEntry {
    /// Sample-entry format fourcc.
    pub format: [u8; 4],
    /// Declared channel count.
    pub channels: u16,
    /// Declared bits per sample.
    pub bits_per_sample: u16,
    /// Declared sample rate in Hz (integer part of the 16.16 field).
    pub sample_rate: u32,
}

/// One declared visual sample entry's basic facts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffVideoSampleEntry {
    /// Sample-entry format fourcc.
    pub format: [u8; 4],
    /// Declared width in pixels.
    pub width: u16,
    /// Declared height in pixels.
    pub height: u16,
}

/// One `stsd` sample entry in declaration order.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum IsobmffSampleEntry {
    /// Sound sample entry facts.
    Sound(IsobmffSoundSampleEntry),
    /// Visual sample entry facts.
    Video(IsobmffVideoSampleEntry),
    /// A sample entry whose format is preserved but whose type-specific
    /// fields are not interpreted.
    Other {
        /// Sample-entry format fourcc.
        format: [u8; 4],
    },
}

impl IsobmffSampleEntry {
    /// The sample-entry format fourcc.
    #[must_use]
    pub const fn format(&self) -> [u8; 4] {
        match *self {
            Self::Sound(entry) => entry.format,
            Self::Video(entry) => entry.format,
            Self::Other { format } => format,
        }
    }
}

/// One `stts` run: `sample_count` consecutive samples with the same
/// decode-time delta.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffTimeToSampleEntry {
    /// Number of samples in this run.
    pub sample_count: u32,
    /// Decode-time delta per sample in media-timescale ticks.
    pub sample_delta: u32,
}

/// One `ctts` run. `composition_offset` is signed when version 1 declares
/// a signed offset and zero-extended when version 0 declares an unsigned
/// offset; `version` preserves which wire representation was used.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffCompositionOffsetEntry {
    /// Number of samples in this run.
    pub sample_count: u32,
    /// Composition-time offset in media-timescale ticks.
    pub composition_offset: i64,
}

/// `ctts` composition-offset runs in declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffCompositionOffsets {
    /// `ctts` version (0 unsigned, 1 signed for the interpreted surface).
    pub version: u8,
    /// Runs in declaration order.
    pub entries: Vec<IsobmffCompositionOffsetEntry>,
}

/// Lossless semantic representation of `stsz`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IsobmffSampleSizes {
    /// Uniform sample size: the box declared one size and a count but no
    /// per-sample list.
    Uniform {
        /// Size of every sample in bytes.
        sample_size: u32,
        /// Number of samples declared.
        sample_count: u32,
    },
    /// Per-sample sizes in decode order. The vector length is the
    /// declared sample count.
    Entries(Vec<u32>),
}

impl IsobmffSampleSizes {
    /// Declared sample count.
    #[must_use]
    pub fn sample_count(&self) -> u64 {
        match self {
            Self::Uniform { sample_count, .. } => u64::from(*sample_count),
            Self::Entries(entries) => entries.len() as u64,
        }
    }

    /// Size of sample `index` in decode order.
    #[must_use]
    pub fn size_at(&self, index: u64) -> Option<u32> {
        match self {
            Self::Uniform {
                sample_size,
                sample_count,
            } => (index < u64::from(*sample_count)).then_some(*sample_size),
            Self::Entries(entries) => usize::try_from(index)
                .ok()
                .and_then(|i| entries.get(i))
                .copied(),
        }
    }
}

/// One `stsc` run.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffSampleToChunkEntry {
    /// One-based chunk number at which this run starts.
    pub first_chunk: u32,
    /// Samples in every chunk covered by this run.
    pub samples_per_chunk: u32,
    /// One-based `stsd` sample-description index.
    pub sample_description_index: u32,
}

/// Chunk offset table exactly as declared: `stco` 32-bit offsets or
/// `co64` 64-bit offsets.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IsobmffChunkOffsets {
    /// `stco` narrow offsets.
    Offset32(Vec<u32>),
    /// `co64` wide offsets.
    Offset64(Vec<u64>),
}

impl IsobmffChunkOffsets {
    /// Number of declared chunks.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Offset32(offsets) => offsets.len(),
            Self::Offset64(offsets) => offsets.len(),
        }
    }

    /// Whether the table is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Offset of zero-based chunk `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<u64> {
        match self {
            Self::Offset32(offsets) => offsets.get(index).map(|offset| u64::from(*offset)),
            Self::Offset64(offsets) => offsets.get(index).copied(),
        }
    }
}

/// One derived chunk fact.
///
/// This is not a box field. It is computed deterministically from the
/// declared `stsz`/`stsc`/`stco`/`co64` tables after exact-consumption,
/// count-consistency and overflow validation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IsobmffChunkFact {
    /// Zero-based chunk position in decode order.
    pub index: u32,
    /// File offset declared for the chunk.
    pub file_offset: u64,
    /// Zero-based decode-order index of the first sample in the chunk.
    pub first_sample: u64,
    /// Number of samples assigned to the chunk by `stsc`.
    pub sample_count: u32,
    /// One-based `stsd` sample-description index assigned by `stsc`.
    pub sample_description_index: u32,
    /// Sum of the sizes of the chunk's samples in bytes.
    pub byte_len: u64,
}

/// Derived per-chunk view over the sample table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffChunkMap {
    /// Always [`ContainerFactProvenance::Derived`]. The raw tables remain
    /// available beside this value in [`IsobmffSampleTable`].
    pub provenance: ContainerFactProvenance,
    /// Chunk facts in decode order.
    pub chunks: Vec<IsobmffChunkFact>,
}

/// Raw sample-table declarations plus their validated derived chunk map.
///
/// The compressed declarations are authoritative and lossless in value
/// space. The chunk map is derived and therefore intentionally redundant:
/// consumers that need sample addresses do not reimplement `stsc` run
/// expansion, ordered concatenation, exact-consumption checks or offset
/// overflow validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffSampleTable {
    /// `stts` decode-time runs in declaration order.
    pub time_to_sample: Vec<IsobmffTimeToSampleEntry>,
    /// `ctts` composition-offset runs, or `NotDeclared` when no `ctts`
    /// box exists.
    pub composition_time_to_sample: Fact<IsobmffCompositionOffsets>,
    /// `stsz` sample sizes.
    pub sample_sizes: IsobmffSampleSizes,
    /// `stsc` sample-to-chunk runs in declaration order.
    pub sample_to_chunk: Vec<IsobmffSampleToChunkEntry>,
    /// `stco`/`co64` chunk offsets.
    pub chunk_offsets: IsobmffChunkOffsets,
    /// Derived per-chunk facts after cross-table validation.
    pub chunk_map: IsobmffChunkMap,
}

/// Complete observation facts for one ISOBMFF `trak`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsobmffTrackFacts {
    /// Zero-based `trak` order index in the movie box.
    pub index: u32,
    /// `tkhd` track identifier. Missing or unreadable structural facts are
    /// `Malformed`, not zero.
    pub track_id: Fact<u32>,
    /// `hdlr` handler type as raw four-byte code.
    pub handler: Fact<[u8; 4]>,
    /// `mdhd` media timing and language facts.
    pub media: Fact<IsobmffMediaHeaderFacts>,
    /// `tkhd` duration in movie-timescale ticks.
    pub movie_duration: Fact<u64>,
    /// First `stsd` sample-entry format. `NotDeclared` means the sample
    /// description table is present but empty.
    pub codec: Fact<[u8; 4]>,
    /// All `stsd` sample entries in declaration order. `Known(vec![])` is
    /// an explicitly empty table; a missing/unreadable `stsd` is
    /// `Malformed` because it is structurally required.
    pub sample_entries: Fact<Vec<IsobmffSampleEntry>>,
    /// `elst` edit list. `NotDeclared` means no edit-list box exists;
    /// `Known` with empty `entries` means an explicitly empty edit list.
    pub edit_list: Fact<IsobmffEditList>,
    /// Sync-sample declaration. Absent `stss` is
    /// `Known(IsobmffSyncSamples::All)`, never an empty list.
    pub sync_samples: Fact<IsobmffSyncSamples>,
    /// Number of samples declared by the sample table.
    pub sample_count: Fact<u64>,
    /// Raw sample-table facts plus the derived chunk map. `NotDeclared`
    /// means none of the locating tables exist; partial or inconsistent
    /// tables are `Malformed`; tables over the observation budget are
    /// `Unsupported`.
    pub sample_table: Fact<IsobmffSampleTable>,
}

/// Classic RIFF WAVE structural facts. Non-RT; no sample values retained.
/// Declared: RIFF/chunk sizes, IDs, format and extension fields.
/// Derived: absolute byte positions, data index and frame count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WavObservation {
    /// Existing observation contract version.
    pub semantics_version: u32,
    /// Declared 32-bit RIFF size, excluding signature and size.
    pub riff_size: u32,
    /// Every chunk in file order, including unknown raw IDs.
    pub chunks: Vec<WavChunk>,
    /// Raw common fields (not inferred from a decoder).
    pub format: WavFormat,
    /// Declared WAVEFORMATEXTENSIBLE fields and inferred role status.
    pub extensible: Fact<ExtensibleFacts>,
    /// Derived zero-based index into the ordered chunk list.
    pub data_index: usize,
    /// Derived per-channel frame count, never a replacement for a declaration.
    pub frame_count: Fact<u64>,
}
/// A declared RIFF chunk and its derived absolute range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavChunk {
    /// Raw four-byte identifier, not necessarily UTF-8.
    pub id: [u8; 4],
    /// Offset of the ID.
    pub header_offset: u64,
    /// Offset of the payload.
    pub body_offset: u64,
    /// Exclusive end including the optional alignment byte.
    pub padded_end: u64,
    /// Declared body size, excluding pad.
    pub size: u32,
}
/// Common first sixteen bytes of a WAV fmt body, unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavFormat {
    /// Original numeric format tag.
    pub tag: u16,
    /// Declared channel count.
    pub channels: u16,
    /// Sample frames per second.
    pub sample_rate: u32,
    /// Bytes per second.
    pub byte_rate: u32,
    /// Bytes per interleaved frame for PCM.
    pub block_align: u16,
    /// Container bits per sample.
    pub bits_per_sample: u16,
}
fn word(b: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([b[pos], b[pos + 1]])
}
fn dword(b: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]])
}

impl WavFormat {
    /// Parse only the fixed sixteen-byte prefix in wire order. No validity
    /// or decoding capability is implied by these declarations.
    #[must_use]
    pub fn from_fmt16(b: [u8; 16]) -> Self {
        Self {
            tag: word(&b, 0),
            channels: word(&b, 2),
            sample_rate: dword(&b, 4),
            byte_rate: dword(&b, 8),
            block_align: word(&b, 12),
            bits_per_sample: word(&b, 14),
        }
    }

    /// Whether non-zero PCM dimensions, alignment and byte rate agree.
    /// Does not classify the subformat or assign speakers.
    #[must_use]
    pub fn pcm_geometry_valid(self) -> bool {
        self.channels != 0
            && self.sample_rate != 0
            && self.bits_per_sample != 0
            && self.bits_per_sample.is_multiple_of(8)
            && u32::from(self.channels) * u32::from(self.bits_per_sample / 8)
                == u32::from(self.block_align)
            && self.sample_rate.checked_mul(u32::from(self.block_align)) == Some(self.byte_rate)
    }

    /// Non-RT: inspect an already bounded fmt body, starting immediately
    /// after its 16-byte prefix. `size` is the whole body excluding padding.
    /// Reads at most 24 bytes. The scanner must skip the remaining bytes
    /// and padding itself. Unknown GUIDs retain only raw evidence.
    ///
    /// # Errors
    /// A source read failed. Invalid declarations are `Fact::Malformed`.
    pub fn read_extensible_fmt(
        self,
        s: &mut (impl std::io::Read + ?Sized),
        size: u64,
    ) -> std::io::Result<Fact<ExtensibleFacts>> {
        if size < 16 {
            return Ok(Fact::Malformed);
        }
        if self.tag != 0xfffe {
            return Ok(Fact::NotDeclared);
        }
        if size < 40 {
            return Ok(Fact::Malformed);
        }
        let mut extra = [0; 24];
        s.read_exact(&mut extra)?;
        let cb = word(&extra, 0);
        if cb < 22 || 18 + u64::from(cb) > size {
            return Ok(Fact::Malformed);
        }
        let valid_bits = word(&extra, 2);
        let channel_mask = dword(&extra, 4);
        let mut raw_guid_le = [0; 16];
        raw_guid_le.copy_from_slice(&extra[8..]);
        let kind = match &raw_guid_le {
            b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71" => Subformat::Pcm,
            b"\x03\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71" => Subformat::IeeeFloat,
            _ => Subformat::Other,
        };
        let container_bits = self.bits_per_sample;
        if kind != Subformat::Other
            && (!self.pcm_geometry_valid()
                || valid_bits == 0
                || valid_bits > container_bits
                || (kind == Subformat::IeeeFloat
                    && (!matches!(container_bits, 32 | 64) || valid_bits != container_bits)))
        {
            return Ok(Fact::Malformed);
        }
        let order = if channel_mask == 0 {
            OrderStatus::Unspecified
        } else if channel_mask.count_ones() != u32::from(self.channels) {
            OrderStatus::Conflict
        } else if channel_mask & !0x63f != 0 {
            OrderStatus::UnsupportedBits
        } else {
            OrderStatus::Declared
        };
        Ok(Fact::Known(ExtensibleFacts {
            raw_guid_le,
            container_bits,
            valid_bits,
            channel_mask,
            channels: self.channels,
            kind,
            order,
        }))
    }
}

/// Full 16-byte GUID classification, not only its first word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Subformat {
    /// Integer PCM.
    Pcm,
    /// IEEE floating point.
    IeeeFloat,
    /// Only raw facts are available.
    Other,
}
/// Evidence for file speaker order, not a decoder or device report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrderStatus {
    /// All declared roles have a supported, unique file index.
    Declared,
    /// Mask was zero.
    Unspecified,
    /// Set-bit count disagrees with the declared channel count.
    Conflict,
    /// At least one role has no supported RF counterpart.
    UnsupportedBits,
}
/// Unmodified declarations from a WAVEFORMATEXTENSIBLE header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensibleFacts {
    /// Full wire GUID in little-endian file order.
    pub raw_guid_le: [u8; 16],
    /// Storage width, independent of precision.
    pub container_bits: u16,
    /// Declared precision; do not shift samples a second time.
    pub valid_bits: u16,
    /// Raw WAVE speaker mask, distinct from an RF layout.
    pub channel_mask: u32,
    /// Declared channel count.
    pub channels: u16,
    /// Subformat inferred only from an exact GUID match.
    pub kind: Subformat,
    /// Role evidence from the original mask, not the decoded layout.
    pub order: OrderStatus,
}
impl ExtensibleFacts {
    /// File layout for a supported declaration; not proof of decoder or
    /// hardware routing. A zero or conflicting mask never implies a layout.
    ///
    /// # Errors
    /// Unknown subformat, missing or inconsistent declarations, unsupported roles.
    pub fn declared_layout(self) -> crate::Result<ruviform_audio_core::ChannelLayout> {
        use crate::{Error, ErrorKind};
        use ruviform_audio_core::{ChannelLayout, SpeakerMask};
        let raw = self.channel_mask;
        let unsupported = || Error::from_kind(ErrorKind::Unsupported);
        if self.kind == Subformat::Other
            || self.order != OrderStatus::Declared
            || raw & !0x63f != 0
            || raw.count_ones() != u32::from(self.channels)
        {
            return Err(unsupported());
        }
        let mapped = (raw & 0x3f) | ((raw & 0x600) >> 3);
        Ok(match mapped {
            4 => ChannelLayout::Mono,
            3 => ChannelLayout::Stereo,
            0x33 => ChannelLayout::Quad,
            0x3f => ChannelLayout::FivePointOne,
            0xff => ChannelLayout::SevenPointOne,
            bits => {
                ChannelLayout::custom(SpeakerMask::from_bits(bits)).map_err(|_| unsupported())?
            }
        })
    }
    /// Strict mapping of one file channel to a decoded speaker role. File and
    /// RF channel indices follow their respective ascending mask bit orders.
    /// No remapping is applied to sample buffers.
    ///
    /// # Errors
    /// Out-of-range index, unknown subformat, ambiguous declaration or layout mismatch.
    pub fn checked_role(
        self,
        file_index: u16,
        decoded: ruviform_audio_core::ChannelLayout,
    ) -> crate::Result<ruviform_audio_core::SpeakerMask> {
        use crate::{Error, ErrorKind};
        use ruviform_audio_core::SpeakerMask;
        if file_index >= self.channels {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let unsupported = || Error::from_kind(ErrorKind::Unsupported);
        let mapped = self.declared_layout()?.speaker_mask().bits();
        if mapped != decoded.speaker_mask().bits() {
            return Err(unsupported());
        }
        let bit = (0..8)
            .filter(|i| mapped & (1 << i) != 0)
            .nth(usize::from(file_index))
            .ok_or_else(unsupported)?;
        Ok(SpeakerMask::from_bits(1 << bit))
    }
}

/// AVI declarations and derived mux order, not reconstructed presentation time.
/// The non-RT observation is complete or absent; packet ordinals are per stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AviObservation {
    /// Same version as all container facts.
    pub semantics_version: u32,
    /// Declared stream list in hdrl order.
    pub streams: Vec<AviStreamObservation>,
    /// Every directly contained movi chunk in file order.
    pub chunks: Vec<AviMoviChunk>,
}
/// One strl. Structural conflicts are local to the affected declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AviStreamObservation {
    /// Derived zero-based index in hdrl order.
    pub index: u32,
    /// Declared stream header.
    pub header: Fact<AviStreamHeader>,
    /// Declared format. Recognition does not imply decode support.
    pub format: Fact<AviStreamFormat>,
}
/// Declared strh values. Time base is 1/rate when scale and rate are valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AviStreamHeader {
    /// Raw stream type.
    pub fcc_type: [u8; 4],
    /// Raw codec handler.
    pub fcc_handler: [u8; 4],
    /// Stream ticks per source unit.
    pub scale: u32,
    /// Ticks per second.
    pub rate: u32,
    /// First source unit, before scaling.
    pub start: u32,
    /// Declared source units.
    pub length: u32,
    /// Bytes per fixed-size unit; zero denotes variable size.
    pub sample_size: u32,
}
/// Raw strf declarations, without inferring codec capability.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AviStreamFormat {
    /// Audio format fields shared with the classic WAV fmt structure.
    Audio(WavFormat),
    /// DIB declaration including the signed orientation.
    Video {
        /// Raw wire compression code.
        compression: u32,
        /// Declared bitmap width.
        width: i32,
        /// Negative means top-down storage.
        height: i32,
        /// Bits per pixel.
        bits_per_pixel: u16,
    },
}
/// Physical movi entry; positions and timing are derived. Unknown stream
/// numbers remain visible but cannot advance any clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AviMoviChunk {
    /// Raw identifier (not necessarily text).
    pub id: [u8; 4],
    /// Absolute chunk header position.
    pub header_offset: u64,
    /// Declared payload size, excluding pad.
    pub size: u64,
    /// Absolute payload byte range excluding pad.
    pub payload: std::ops::Range<u64>,
    /// Decimal stream number if present.
    pub stream_index: Option<u32>,
    /// Whether ordinary demux emits a packet.
    pub emitted: bool,
    /// Per-stream packet index, only for emitted packets.
    pub ordinal: Option<u64>,
    /// Derived start in 1/rate ticks, including non-emitting timed chunks.
    pub start_tick: Fact<i64>,
    /// Derived tick count, carrying fractional byte remainders across chunks.
    pub advance: Fact<u64>,
}
