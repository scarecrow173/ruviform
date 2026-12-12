//! Standards-neutral MIDI vocabulary: channel/group/key validated
//! newtypes, [`MidiKind`]/[`MidiEvent`] message values, scale-to-max
//! canonical value conversion ([`MidiValue`]) and the bounded
//! [`NoteLedger`] active-note tracker used for stuck-note fail-safe
//! release.
//!
//! Values use a canonical scale-to-max representation so that both
//! MIDI 1.0 widths (7-bit data, 14-bit pitch bend) and MIDI 2.0 / UMP
//! widths (16-bit velocity, 32-bit pitch bend) round-trip losslessly;
//! narrowing to a target protocol's width is the adapter's
//! responsibility, never a silent truncation here.
//!
//! **RT contract:** every type is `Copy` and allocation-free; all
//! validation and ledger operations are bounded pure integer work —
//! no allocation, no blocking, no I/O.

/// The bounded capacity of [`NoteLedger`] — active `(group, channel,
/// key)` notes tracked simultaneously. Sized generously for MIDI 1.0
/// (16 channels × 128 keys cannot all be legibly held on real devices)
/// while remaining a small fixed allocation.
pub const NOTE_LEDGER_CAPACITY: usize = 128;

/// A validated 0..=127 value used by [`MidiKind`] variants that carry a
/// seven-bit controller number or program number.
macro_rules! u7_newtype {
    ($name:ident, $variant:ident, $doc:literal) => {
        #[doc = $doc]
        ///
        /// **RT contract:** RT-suitable — `const`, pure.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u8);

        impl $name {
            /// Largest representable value.
            pub const MAX: u8 = 127;

            /// Creates the value when `v <= 127`.
            ///
            /// **RT contract:** RT-suitable — `const`, pure.
            pub const fn new(v: u8) -> Result<Self, MidiRangeError> {
                if v <= Self::MAX {
                    Ok(Self(v))
                } else {
                    Err(MidiRangeError::$variant(v))
                }
            }

            /// The raw value.
            ///
            /// **RT contract:** RT-suitable — `const`, pure.
            #[must_use]
            pub const fn get(self) -> u8 {
                self.0
            }
        }

        impl TryFrom<u8> for $name {
            type Error = MidiRangeError;
            fn try_from(v: u8) -> Result<Self, Self::Error> {
                Self::new(v)
            }
        }
    };
}

u7_newtype!(
    NoteKey,
    Key,
    "A MIDI note key number, `0..=127` (60 = middle C)."
);
u7_newtype!(
    MidiController,
    Controller,
    "A MIDI 1.0 control-change controller number, `0..=127`."
);
u7_newtype!(
    MidiProgram,
    Program,
    "A MIDI 1.0 program number, `0..=127`."
);
u7_newtype!(
    MidiBankSelect,
    BankSelect,
    "A MIDI bank-select value (CC0 bank MSB / CC32 bank LSB), `0..=127`."
);

impl MidiController {
    /// CC0 — bank select MSB (the MIDI 1.0 bank-select message).
    pub const BANK_MSB: Self = Self(0);
    /// CC32 — bank select LSB.
    pub const BANK_LSB: Self = Self(32);
}

/// A MIDI channel number, `0..=15` (MIDI 1.0 channels 1–16 map to
/// `0..=15`; MIDI 2.0/UMP channels are the same range per group).
///
/// **RT contract:** RT-suitable — `const`, pure.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MidiChannel(u8);

impl MidiChannel {
    /// Largest representable channel.
    pub const MAX: u8 = 15;

    /// Creates a channel when `v <= 15`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn new(v: u8) -> Result<Self, MidiRangeError> {
        if v <= Self::MAX {
            Ok(Self(v))
        } else {
            Err(MidiRangeError::Channel(v))
        }
    }

    /// The raw channel number.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for MidiChannel {
    type Error = MidiRangeError;
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Self::new(v)
    }
}

/// A UMP MIDI group number, `0..=15`. MIDI 1.0 traffic always belongs to
/// group `0` ([`MidiGroup::ZERO`]).
///
/// **RT contract:** RT-suitable — `const`, pure.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MidiGroup(u8);

impl MidiGroup {
    /// Largest representable group.
    pub const MAX: u8 = 15;
    /// Group `0` — the only group MIDI 1.0 traffic can occupy.
    pub const ZERO: Self = Self(0);

    /// Creates a group when `v <= 15`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn new(v: u8) -> Result<Self, MidiRangeError> {
        if v <= Self::MAX {
            Ok(Self(v))
        } else {
            Err(MidiRangeError::Group(v))
        }
    }

    /// The raw group number.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for MidiGroup {
    type Error = MidiRangeError;
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Self::new(v)
    }
}

/// A 14-bit registered/assignable controller number (UMP RPN/NRPN),
/// `0..=0x3FFF` — the `(bank << 7) | index` composition of the two
/// 7-bit wire fields.
///
/// **RT contract:** RT-suitable — `const`, pure.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MidiController14(u16);

impl MidiController14 {
    /// Largest representable controller number.
    pub const MAX: u16 = 0x3FFF;

    /// Creates a controller number when `v <= 0x3FFF`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn new(v: u16) -> Result<Self, MidiRangeError> {
        if v <= Self::MAX {
            Ok(Self(v))
        } else {
            Err(MidiRangeError::Controller14(v))
        }
    }

    /// The raw controller number.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for MidiController14 {
    type Error = MidiRangeError;
    fn try_from(v: u16) -> Result<Self, Self::Error> {
        Self::new(v)
    }
}

/// The reason a raw value failed range validation.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MidiRangeError {
    /// Channel number exceeded 15.
    Channel(u8),
    /// Group number exceeded 15.
    Group(u8),
    /// Note key number exceeded 127.
    Key(u8),
    /// Controller number exceeded 127.
    Controller(u8),
    /// Program number exceeded 127.
    Program(u8),
    /// Bank-select value exceeded 127.
    BankSelect(u8),
    /// 14-bit controller number exceeded `0x3FFF`.
    Controller14(u16),
}

impl core::fmt::Display for MidiRangeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::Channel(v) => write!(f, "midi channel out of range: {v}"),
            Self::Group(v) => write!(f, "midi group out of range: {v}"),
            Self::Key(v) => write!(f, "midi note key out of range: {v}"),
            Self::Controller(v) => write!(f, "midi controller out of range: {v}"),
            Self::Program(v) => write!(f, "midi program out of range: {v}"),
            Self::BankSelect(v) => write!(f, "midi bank-select value out of range: {v}"),
            Self::Controller14(v) => write!(f, "midi 14-bit controller out of range: {v}"),
        }
    }
}

impl core::error::Error for MidiRangeError {}

/// A per-note association id — the canonical form of CLAP `note_id`
/// (`u32`) and VST3 `noteId` (`i32`, `-1` = none). Wire and ABI
/// sentinels are normalized to `Option<NoteId>` at the adapter
/// boundary.
///
/// `NoteId` is assigned by the *supplying* side (plugin instance or
/// ABI); RF never assigns, reuses or reinterprets the value, and ids
/// from different sources are never compared for equality or order.
/// MIDI 2.0/UMP wire messages carry no instance id — events decoded
/// from UMP always have `note_id = None`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoteId(pub u32);

/// The identity under which a note-scoped message addresses its note:
/// `(group, channel, key)` plus an optional supplier-assigned
/// [`NoteId`]. `note_id = None` matches the wire protocols' own
/// distinction ability — same-pitch simultaneous notes on one
/// `(group, channel, key)` share one identity, exactly as UMP/MIDI 1.0
/// cannot tell them apart.
///
/// This is the addressing vocabulary for note-targeted variants
/// ([`MidiKind::NoteExpression`] and future per-note ABI events) and
/// the identity [`NoteLedger`] keys on — `note_id = Some` events track
/// independently of same-pitch wire traffic per D9.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoteIdentity {
    /// UMP group.
    pub group: MidiGroup,
    /// Channel.
    pub channel: MidiChannel,
    /// Note key.
    pub key: NoteKey,
    /// Supplier-assigned note instance id, `None` for wire-derived
    /// events.
    pub note_id: Option<NoteId>,
}

/// The index space of a per-note or RPN/NRPN controller: `Registered`
/// numbers have MMA/AMEI-defined functions, `Assignable` numbers are
/// device/application-defined.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MidiControllerSpace {
    /// Registered controller space (spec-defined functions).
    Registered,
    /// Assignable controller space (implementation-defined).
    Assignable,
}

impl MidiControllerSpace {
    /// Stable wire/ABI code: `0` = registered, `1` = assignable.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Registered => 0,
            Self::Assignable => 1,
        }
    }

    /// The space for a wire code, `None` for unassigned values.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Registered),
            1 => Some(Self::Assignable),
            _ => None,
        }
    }
}

/// A MIDI 2.0 per-note controller address: an 8-bit index (`0..=255`)
/// in either the registered or assignable space. This is a separate
/// index space from MIDI 1.0 [`MidiController`] (`0..=127`) — the two
/// must not be conflated.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PerNoteController {
    /// Registered vs assignable index space.
    pub space: MidiControllerSpace,
    /// 8-bit controller index.
    pub index: u8,
}

/// The kind of a [`MidiKind::NoteExpression`] value — the neutral
/// vocabulary shared by CLAP `NoteExpressionEvent` and VST3
/// `kNoteExpressionValueEvent`.
///
/// Each kind has its own unit domain (documented per variant); the
/// canonical value is always a finite `f64` scale. Adapters map their
/// ABI's expression ids to these kinds and defined-skip ids they do
/// not model.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NoteExpressionKind {
    /// Volume/gain offset. Domain: linear gain factor (`> 0`),
    /// `1.0` = unity (CLAP `CLAP_NOTE_EXPRESSION_VOLUME`).
    Volume,
    /// Stereo pan position. Domain: `0.0` = hard left, `0.5` = center,
    /// `1.0` = hard right (CLAP `CLAP_NOTE_EXPRESSION_PAN`).
    Pan,
    /// Tuning offset in semitones, `-120.0..=+120.0` (CLAP
    /// `CLAP_NOTE_EXPRESSION_TUNING`).
    Tuning,
    /// Vibrato amount. Domain: `0.0..=1.0` (CLAP
    /// `CLAP_NOTE_EXPRESSION_VIBRATO`).
    Vibrato,
    /// Expression (MIDI CC11 analog). Domain: `0.0..=1.0` (CLAP
    /// `CLAP_NOTE_EXPRESSION_EXPRESSION`).
    Expression,
    /// Brightness/timbre amount. Domain: `0.0..=1.0` (CLAP
    /// `CLAP_NOTE_EXPRESSION_BRIGHTNESS`).
    Brightness,
    /// Pressure amount. Domain: `0.0..=1.0` (CLAP
    /// `CLAP_NOTE_EXPRESSION_PRESSURE`).
    Pressure,
}

impl NoteExpressionKind {
    /// Stable canonical wire code `0..=6` — adapters map ABI ids to
    /// and from these kinds; the codes are RF's own vocabulary, not
    /// any ABI's raw ids.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Volume => 0,
            Self::Pan => 1,
            Self::Tuning => 2,
            Self::Vibrato => 3,
            Self::Expression => 4,
            Self::Brightness => 5,
            Self::Pressure => 6,
        }
    }

    /// The kind for a canonical wire code, `None` for unassigned
    /// values.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Volume),
            1 => Some(Self::Pan),
            2 => Some(Self::Tuning),
            3 => Some(Self::Vibrato),
            4 => Some(Self::Expression),
            5 => Some(Self::Brightness),
            6 => Some(Self::Pressure),
            _ => None,
        }
    }
}

/// A finite `f64` note-expression value — the canonical payload of
/// [`MidiKind::NoteExpression`]. Non-finite values are rejected at
/// construction (the same rule parameter values follow), so `Eq`,
/// `Hash` and wire round-trips stay total.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug)]
pub struct NoteExpressionValue(f64);

impl NoteExpressionValue {
    /// Wraps `v` when finite; `None` for NaN/infinite.
    ///
    /// **RT contract:** RT-suitable — pure.
    #[must_use]
    pub fn new(v: f64) -> Option<Self> {
        v.is_finite().then_some(Self(v))
    }

    /// The raw `f64` value.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for NoteExpressionValue {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for NoteExpressionValue {}

impl core::hash::Hash for NoteExpressionValue {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

/// Canonical value conversion helpers.
///
/// MIDI 1.0 data bytes are seven-bit and pitch bend is fourteen-bit;
/// MIDI 2.0/UMP velocity and pressures are sixteen-bit and pitch bend is
/// thirty-two-bit. Canonical fields preserve the source losslessly
/// **and** keep equal semantic magnitudes equal across widths:
///
/// - unsigned values (velocity, pressure, CC) are **scaled to the full
///   `u32` range** — `from_u7(0x7F) == from_u16(0xFFFF) == u32::MAX` is
///   "maximum", `0` is minimum.
/// - pitch bend is a signed `i32` where `0` is center; the asymmetric
///   source range (`-8192..=8191`) maps onto the equally asymmetric
///   `i32` range (`i32::MIN..=i32::MAX`).
///
/// `as_*` narrow with round-to-nearest — the defined, documented
/// narrowing an adapter applies when the target protocol is narrower
/// than the source. Narrowing a value that came from a wider source
/// loses information by definition; adapters that care must check
/// capability first (honest capability, never silent truncation).
///
/// **RT contract:** RT-suitable — `const` integer math (`u64`
/// intermediates; source widths are ≤ 32 bits so products cannot
/// overflow `u64`).
pub struct MidiValue;

impl MidiValue {
    /// Widens a 7-bit source value to canonical `u32` (scale-to-max).
    /// The result is provably `<= u32::MAX` — the `as` never truncates.
    #[must_use]
    #[expect(clippy::cast_possible_truncation)]
    pub const fn from_u7(v: u8) -> u32 {
        (v as u64 * u32::MAX as u64 / 0x7F) as u32
    }

    /// Widens a 14-bit source value to canonical `u32` (scale-to-max).
    /// The result is provably `<= u32::MAX` — the `as` never truncates.
    #[must_use]
    #[expect(clippy::cast_possible_truncation)]
    pub const fn from_u14(v: u16) -> u32 {
        (v as u64 * u32::MAX as u64 / 0x3FFF) as u32
    }

    /// Widens a 16-bit source value to canonical `u32` (exact
    /// replication — identical to scale-to-max).
    #[must_use]
    pub const fn from_u16(v: u16) -> u32 {
        (v as u32) << 16 | v as u32
    }

    /// Canonical `u32` passthrough (identity).
    #[must_use]
    pub const fn from_u32(v: u32) -> u32 {
        v
    }

    /// Narrows a canonical value to 7 bits, round-to-nearest.
    /// The numerator fits `u64` and the quotient `<= 0x7F`.
    #[must_use]
    #[expect(clippy::cast_possible_truncation)]
    pub const fn as_u7(v: u32) -> u8 {
        ((v as u64 * 0x7F + (u32::MAX as u64 >> 1)) / u32::MAX as u64) as u8
    }

    /// Narrows a canonical value to 14 bits, round-to-nearest.
    /// The quotient is `<= 0x3FFF` — the `as` never truncates.
    #[must_use]
    #[expect(clippy::cast_possible_truncation)]
    pub const fn as_u14(v: u32) -> u16 {
        ((v as u64 * 0x3FFF + (u32::MAX as u64 >> 1)) / u32::MAX as u64) as u16
    }

    /// Narrows a canonical value to 16 bits, round-to-nearest.
    /// The quotient is `<= 0xFFFF` — the `as` never truncates.
    #[must_use]
    #[expect(clippy::cast_possible_truncation)]
    pub const fn as_u16(v: u32) -> u16 {
        ((v as u64 * 0xFFFF + (u32::MAX as u64 >> 1)) / u32::MAX as u64) as u16
    }

    /// Widens a raw 14-bit pitch bend (`0..=0x3FFF`, `0x2000` = center)
    /// to canonical `i32` (`0` = center). Negative side scales by the
    /// exact `0x40000` factor, positive side scales to `i32::MAX`.
    #[must_use]
    pub const fn bend_from_u14(v: u16) -> i32 {
        let clamped = if v > 0x3FFF { 0x3FFF } else { v };
        let d = clamped as i32 - 0x2000;
        if d < 0 {
            d << 18
        } else {
            // `d <= 0x1FFF` so the scaled result fits `i32`.
            #[expect(clippy::cast_possible_truncation)]
            let narrowed = (d as i64 * i32::MAX as i64 / 0x1FFF) as i32;
            narrowed
        }
    }

    /// Widens a raw 32-bit UMP pitch bend (`0x8000_0000` = center) to
    /// canonical `i32` — the wrap is the intended signed re-centering.
    #[must_use]
    #[expect(clippy::cast_possible_wrap)]
    pub const fn bend_from_u32(v: u32) -> i32 {
        v.wrapping_sub(0x8000_0000) as i32
    }

    /// Narrows a canonical `i32` pitch bend to raw 14-bit
    /// (`0x2000` = center), round-to-nearest. Both branches produce
    /// `0..=0x3FFF` by construction.
    #[must_use]
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub const fn bend_as_u14(v: i32) -> u16 {
        if v < 0 {
            // (v + 2^31) * 0x2000 / 2^31, round-to-nearest.
            (((v as i64 + (1 << 31)) * 0x2000 + (1 << 30)) >> 31) as u16
        } else {
            (0x2000 + (v as i64 * 0x1FFF + (i32::MAX as i64 >> 1)) / i32::MAX as i64) as u16
        }
    }

    /// Narrows a canonical `i32` pitch bend to raw 32-bit UMP
    /// (`0x8000_0000` = center) — the wrap is the intended
    /// unsigned re-centering.
    #[must_use]
    #[expect(clippy::cast_sign_loss)]
    pub const fn bend_as_u32(v: i32) -> u32 {
        (v as u32).wrapping_add(0x8000_0000)
    }
}

/// A channel voice message payload.
///
/// `velocity`/`pressure`/`value` fields are canonical scale-to-max
/// `u32`; `PitchBend::value` is a canonical `i32` with `0` at center —
/// see [`MidiValue`].
///
/// System messages and `SysEx` are deliberately absent: the wire
/// vocabulary is channel-voice only. Future variants extend this
/// `#[non_exhaustive]` enum additively.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MidiKind {
    /// Key press. `velocity == 0` is the MIDI 1.0 running-status
    /// convention for Note Off — consumers that only track note state
    /// should use [`MidiEvent::effective_note_state`].
    NoteOn {
        /// The struck key.
        key: NoteKey,
        /// Canonical velocity (scale-to-max).
        velocity: u32,
    },
    /// Key release.
    NoteOff {
        /// The released key.
        key: NoteKey,
        /// Canonical release velocity (scale-to-max).
        velocity: u32,
    },
    /// Control change.
    ControlChange {
        /// Controller number.
        controller: MidiController,
        /// Canonical controller value (scale-to-max).
        value: u32,
    },
    /// Channel pitch bend, `0` at center.
    PitchBend {
        /// Canonical signed bend (0 = center).
        value: i32,
    },
    /// Per-key polyphonic pressure.
    PolyPressure {
        /// The pressed key.
        key: NoteKey,
        /// Canonical pressure (scale-to-max).
        pressure: u32,
    },
    /// Whole-channel pressure.
    ChannelPressure {
        /// Canonical pressure (scale-to-max).
        pressure: u32,
    },
    /// Program change.
    ProgramChange {
        /// Program number.
        program: MidiProgram,
    },
    /// MIDI 2.0 per-note controller change (UMP MT `0x4` opcodes
    /// `0x0`/`0x1`, M2-104-UM §7.4.4). Targets a note number on the
    /// event's `(group, channel)`; the 8-bit controller index lives
    /// in its own space ([`PerNoteController`]) — never a MIDI 1.0
    /// [`MidiController`]. `value` is the raw 32-bit wire data carried
    /// at canonical `u32` width.
    ///
    /// Cannot be produced from MIDI 1.0 wire or ABI traffic.
    PerNoteControlChange {
        /// The target note.
        key: NoteKey,
        /// Controller address (space + 8-bit index).
        controller: PerNoteController,
        /// 32-bit controller data (canonical `u32`).
        value: u32,
    },
    /// MIDI 2.0 per-note pitch bend (UMP MT `0x4` opcode `0x6`,
    /// §7.4.12). Same 32-bit unsigned-bipolar format as channel
    /// [`MidiKind::PitchBend`] (center `0x8000_0000`), canonicalized
    /// to `i32` with `0` at center.
    PerNotePitchBend {
        /// The target note.
        key: NoteKey,
        /// Canonical signed bend (0 = center).
        value: i32,
    },
    /// MIDI 2.0 per-note management (UMP MT `0x4` opcode `0xF`,
    /// §7.4.5): detach (`D`) / reset (`S`) of per-note controller
    /// bindings for the note number. `detach == false && reset ==
    /// false` is a valid wire message with no defined function and is
    /// preserved as received.
    PerNoteManagement {
        /// The target note.
        key: NoteKey,
        /// Detach per-note controllers from previously received notes.
        detach: bool,
        /// Reset per-note controllers to default values.
        reset: bool,
    },
    /// The attribute field of a MIDI 2.0 Note On/Off (M2-104-UM Table
    /// 8): `attribute_type` is the raw 8-bit type (`0x00`–`0x03`
    /// defined, `0x04`–`0xFF` reserved — reserved values are carried
    /// for wire-truth, interpretation is the consumer's) and `data`
    /// the raw 16-bit attribute data. Decoders emit this event
    /// immediately *before* its note event at the same timestamp.
    NoteAttribute {
        /// The note the attribute applies to.
        key: NoteKey,
        /// Raw attribute type octet.
        attribute_type: u8,
        /// Raw 16-bit attribute data.
        data: u16,
    },
    /// MIDI 2.0 registered/assignable controller (RPN/NRPN) message
    /// (UMP MT `0x4` opcodes `0x2`/`0x3`, §7.4.7): a 14-bit controller
    /// number plus 32-bit data — the first-class form of the MIDI 1.0
    /// CC-pair select + data-entry sequence.
    RegisteredController {
        /// Registered (RPN) vs assignable (NRPN) space.
        space: MidiControllerSpace,
        /// 14-bit controller number.
        number: MidiController14,
        /// 32-bit controller data (canonical `u32`).
        value: u32,
    },
    /// MIDI 2.0 Program Change with bank selection (UMP MT `0x4`
    /// opcode `0xC` with Bank Valid = 1, §7.4.9). `bank_msb`/`bank_lsb`
    /// correspond to MIDI 1.0 CC0/CC32; lowering to MIDI 1.0 is the
    /// explicit conversion's job (CC0 + CC32 + `ProgramChange`), never
    /// a silent drop of the bank fields.
    ///
    /// MIDI 1.0 wire never produces this variant — MIDI 1.0 bank
    /// select remains the ordinary `ControlChange` + `ProgramChange`
    /// event sequence.
    BankedProgramChange {
        /// Program number.
        program: MidiProgram,
        /// Bank select MSB (CC0 equivalent).
        bank_msb: MidiBankSelect,
        /// Bank select LSB (CC32 equivalent).
        bank_lsb: MidiBankSelect,
    },
    /// A plugin-ABI note expression (CLAP `NoteExpressionEvent`, VST3
    /// `kNoteExpressionValueEvent`) in neutral form — or the product
    /// of an explicit MIDI 2.0 per-note → expression conversion.
    /// `note_id` carries the supplier-assigned instance id when the
    /// source ABI has one (`Some`); wire-derived expressions always
    /// have `note_id = None`.
    ///
    /// `value` must be finite — construct via
    /// [`NoteExpressionValue::new`]; non-finite values are rejected at
    /// adapter and wire boundaries.
    NoteExpression {
        /// The target note.
        key: NoteKey,
        /// Supplier-assigned note instance id, `None` when the source
        /// has none.
        note_id: Option<NoteId>,
        /// Expression kind (unit domain per kind).
        kind: NoteExpressionKind,
        /// Finite canonical value.
        value: NoteExpressionValue,
    },
}

/// A single MIDI message with its routing (group + channel).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MidiEvent {
    /// UMP group; [`MidiGroup::ZERO`] for MIDI 1.0 traffic.
    pub group: MidiGroup,
    /// Channel `0..=15`.
    pub channel: MidiChannel,
    /// The message payload.
    pub kind: MidiKind,
}

impl MidiEvent {
    /// A filler value for fixed-capacity decode buffers — never a
    /// meaningful event (group/channel `0`, `NoteOff` key `0`
    /// velocity `0`). Only slots `< event_count` of a decode result
    /// are ever observed.
    pub(crate) const PLACEHOLDER: Self = Self {
        group: MidiGroup(0),
        channel: MidiChannel(0),
        kind: MidiKind::NoteOff {
            key: NoteKey(0),
            velocity: 0,
        },
    };

    /// The [`NoteIdentity`] this event tracks in a [`NoteLedger`], or
    /// `None` for events outside the ledger's tracked set (every
    /// note-keyed variant *except* the per-note/attribute/expression
    /// messages — see [`MidiEvent::note_identity`] for the full
    /// addressing vocabulary).
    ///
    /// Every tracked variant is wire-derived, so `note_id` is always
    /// `None`; the field rides along so a future note-state variant
    /// carrying a supplier id keys independently per D9.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn ledger_key(&self) -> Option<NoteIdentity> {
        match self.kind {
            MidiKind::NoteOn { key, .. }
            | MidiKind::NoteOff { key, .. }
            | MidiKind::PolyPressure { key, .. } => Some(NoteIdentity {
                group: self.group,
                channel: self.channel,
                key,
                note_id: None,
            }),
            _ => None,
        }
    }

    /// Whether this event turns a note on (`Some(true)`), turns it off
    /// (`Some(false)` — including `NoteOn` with `velocity == 0`), or does
    /// not affect note state (`None`). The MIDI 1.0
    /// velocity-zero-means-off convention is resolved here once.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn effective_note_state(&self) -> Option<bool> {
        match self.kind {
            MidiKind::NoteOn { velocity, .. } => Some(velocity != 0),
            MidiKind::NoteOff { .. } => Some(false),
            _ => None,
        }
    }

    /// Whether this is a Note Off for ordering purposes — including
    /// `NoteOn` with `velocity == 0`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn is_note_off(&self) -> bool {
        matches!(self.effective_note_state(), Some(false))
    }

    /// The [`NoteIdentity`] this event addresses, or `None` for
    /// channel-scoped messages (control change, program change,
    /// channel pressure, pitch bend, registered controller, banked
    /// program change).
    ///
    /// Every note-keyed variant resolves here; `note_id` is `Some`
    /// only for [`MidiKind::NoteExpression`] events whose source ABI
    /// supplied an instance id — UMP-decoded events always report
    /// `note_id = None`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn note_identity(&self) -> Option<NoteIdentity> {
        let (key, note_id) = match self.kind {
            MidiKind::NoteOn { key, .. }
            | MidiKind::NoteOff { key, .. }
            | MidiKind::PolyPressure { key, .. }
            | MidiKind::PerNoteControlChange { key, .. }
            | MidiKind::PerNotePitchBend { key, .. }
            | MidiKind::PerNoteManagement { key, .. }
            | MidiKind::NoteAttribute { key, .. } => (key, None),
            MidiKind::NoteExpression { key, note_id, .. } => (key, note_id),
            _ => return None,
        };
        Some(NoteIdentity {
            group: self.group,
            channel: self.channel,
            key,
            note_id,
        })
    }
}

#[derive(Copy, Clone, Debug)]
struct LedgerEntry {
    key: NoteIdentity,
    /// Re-trigger count for MIDI 1.0 duplicate-pitch (multiple Note Ons
    /// on the same key before its Note Offs). Voice-level identity
    /// cannot be reconstructed from MIDI 1.0 traffic; the count is the
    /// honest tracking unit.
    count: u32,
    /// Insertion order for oldest-first force release.
    order: u32,
}

/// Bounded active-note ledger — the generic stuck-note fail-safe
/// authority.
///
/// Tracks [`NoteIdentity`] state fed by delivered [`MidiEvent`]s —
/// `(group, channel, key)` plus the supplier-assigned `note_id` when a
/// tracked variant carries one (none do today, so every live identity
/// has `note_id = None`).
/// MIDI 1.0 duplicate-pitch (a second Note On before the first Note Off)
/// is tracked as a re-trigger **count** on the same [`NoteIdentity`]: a
/// single Note Off decrements but does not clear the entry, matching the
/// common instrument retrigger behaviour. Voice-level identity cannot be
/// reconstructed from MIDI 1.0 traffic — that ambiguity is a protocol
/// fact, not a ledger deficiency.
///
/// On capacity exhaustion the **oldest** entry is force-released: its
/// key is queued in `evicted` so a synthetic Note Off is emitted on the
/// next [`Self::drain_evicted`]/[`Self::release_all`] drain and the loss
/// is recorded via [`Self::take_overflow`] — releasing is the safe
/// failure mode; dropping the new note or silently forgetting the old
/// one would both risk stuck notes. A key whose state has since been
/// re-authored (a delivered on/off for it reached the plugin) is dropped
/// from the queue — its pending synthetic off would otherwise kill the
/// newer state.
///
/// **RT contract:** RT-suitable — fixed-size, no allocation, bounded
/// scans (`O(NOTE_LEDGER_CAPACITY)`).
pub struct NoteLedger {
    entries: [Option<LedgerEntry>; NOTE_LEDGER_CAPACITY],
    /// Keys force-released on capacity exhaustion, owed a synthetic
    /// Note Off at the next drain. Bounded like `entries`; a full
    /// queue is defined loss covered by the overflow flag.
    evicted: [Option<NoteIdentity>; NOTE_LEDGER_CAPACITY],
    evicted_len: usize,
    order: u32,
    overflow: bool,
}

impl Default for NoteLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl NoteLedger {
    /// An empty ledger.
    ///
    /// **RT contract:** construct on non-RT (large fixed array); all
    /// `&mut` methods are RT-suitable.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; NOTE_LEDGER_CAPACITY],
            evicted: [None; NOTE_LEDGER_CAPACITY],
            evicted_len: 0,
            order: 0,
            overflow: false,
        }
    }

    /// Number of distinct active keys.
    ///
    /// **RT contract:** RT-suitable — bounded scan.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Whether `key` currently has an active note.
    ///
    /// **RT contract:** RT-suitable — bounded scan.
    #[must_use]
    pub fn is_active(&self, key: NoteIdentity) -> bool {
        self.find(key).is_some()
    }

    fn find(&self, key: NoteIdentity) -> Option<usize> {
        self.entries
            .iter()
            .position(|slot| matches!(slot, Some(e) if e.key == key))
    }

    /// Feeds one delivered event. Returns `true` when note state changed.
    ///
    /// `NoteOn` with `velocity == 0` resolves to note-off here
    /// ([`MidiEvent::effective_note_state`]). Note-offs on inactive keys
    /// are ignored (state was already clear). Capacity exhaustion
    /// force-releases the oldest entry and sets the overflow flag.
    ///
    /// **RT contract:** RT-suitable — bounded scan, no allocation.
    pub fn feed(&mut self, event: &MidiEvent) -> bool {
        let Some(key) = event.ledger_key() else {
            return false;
        };
        // A delivered note-state event is newer authority than a
        // pending synthetic off for the same key — cancel the debt so
        // it cannot kill the fresh state.
        self.forget_evicted(key);
        match event.effective_note_state() {
            Some(true) => self.note_on(key),
            Some(false) => self.note_off(key),
            None => false,
        }
    }

    fn note_on(&mut self, key: NoteIdentity) -> bool {
        if let Some(i) = self.find(key) {
            // Duplicate pitch: same key re-triggered before its Note
            // Off. Bump the count — the note stays active until as many
            // Note Offs arrive (see type docs for the ambiguity).
            if let Some(e) = &mut self.entries[i] {
                e.count = e.count.saturating_add(1);
            }
            return false;
        }
        if let Some(slot) = self.entries.iter_mut().find(|s| s.is_none()) {
            *slot = Some(LedgerEntry {
                key,
                count: 1,
                order: self.order,
            });
            self.order = self.order.wrapping_add(1);
            return true;
        }
        // Capacity exhausted: force-release the oldest entry, queue its
        // key for a synthetic Note Off, flag it, and still register the
        // incoming note. Releasing is the safe failure mode (silent
        // drop would stick the note).
        let oldest = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|e| (i, e.order)))
            .min_by_key(|&(_, order)| order)
            .map(|(i, _)| i);
        if let Some(i) = oldest
            && let Some(entry) = self.entries[i].take()
        {
            self.queue_evicted(entry.key);
        }
        self.overflow = true;
        self.note_on(key)
    }

    /// Queues a force-released key for its synthetic Note Off. A
    /// duplicate key is not re-queued (one owed off per key); a full
    /// queue is defined loss already covered by the overflow flag.
    fn queue_evicted(&mut self, key: NoteIdentity) {
        if self.evicted[..self.evicted_len]
            .iter()
            .flatten()
            .any(|k| *k == key)
        {
            return;
        }
        if let Some(slot) = self.evicted.get_mut(self.evicted_len) {
            *slot = Some(key);
            self.evicted_len += 1;
        }
    }

    /// Drops a pending synthetic-off debt — a delivered event just
    /// re-authored the key's state at the plugin.
    fn forget_evicted(&mut self, key: NoteIdentity) {
        if let Some(i) = self.evicted[..self.evicted_len]
            .iter()
            .position(|slot| *slot == Some(key))
        {
            self.evicted[i] = self.evicted[self.evicted_len - 1];
            self.evicted[self.evicted_len - 1] = None;
            self.evicted_len -= 1;
        }
    }

    fn note_off(&mut self, key: NoteIdentity) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        let entry = &mut self.entries[i];
        if let Some(e) = entry {
            e.count = e.count.saturating_sub(1);
            if e.count > 0 {
                return false;
            }
        }
        self.entries[i] = None;
        true
    }

    /// Whether a capacity force-release happened since the last call —
    /// report this as a fault (an active note was cut early).
    ///
    /// **RT contract:** RT-suitable — flag read.
    pub fn take_overflow(&mut self) -> bool {
        core::mem::replace(&mut self.overflow, false)
    }

    /// Emits a release `MidiEvent` (Note Off, canonical zero velocity)
    /// for every pending evicted-key debt and every active entry into
    /// `scratch`, clears both, and returns the number written. Callers
    /// deliver these at block offset `0` on transport discontinuity
    /// (stop/seek/generation change/device restart) — the stuck-note
    /// fail-safe.
    ///
    /// Releases beyond `scratch.len()` are still cleared from the
    /// ledger (the fail-safe must not retain phantom notes); the caller
    /// detects the shortfall via the return count.
    ///
    /// **RT contract:** RT-suitable — bounded write, no allocation.
    pub fn release_all(&mut self, scratch: &mut [MidiEvent]) -> usize {
        let mut written = self.drain_evicted(scratch);
        for slot in &mut self.entries {
            if let Some(entry) = slot.take() {
                if let Some(out) = scratch.get_mut(written) {
                    *out = Self::release_off(entry.key);
                }
                written += 1;
            }
        }
        written
    }

    /// Emits the pending synthetic Note Offs for capacity-evicted keys
    /// into `scratch`, clears the queue, and returns the number
    /// written. Callers drain this every call so an evicted note's
    /// release reaches the plugin promptly instead of waiting for the
    /// next [`Self::release_all`] discontinuity.
    ///
    /// Emissions beyond `scratch.len()` are still cleared; the caller
    /// detects the shortfall via the return count.
    ///
    /// **RT contract:** RT-suitable — bounded write, no allocation.
    pub fn drain_evicted(&mut self, scratch: &mut [MidiEvent]) -> usize {
        let mut written = 0usize;
        for i in 0..self.evicted_len {
            if let Some(key) = self.evicted[i].take()
                && let Some(out) = scratch.get_mut(written)
            {
                *out = Self::release_off(key);
            }
            written += 1;
        }
        self.evicted_len = 0;
        written
    }

    /// The synthetic release is a wire-level Note Off: it carries
    /// `(group, channel, key)` but no `note_id` — no tracked variant
    /// can produce a `note_id = Some` identity today, so the emitted
    /// off always addresses the full tracked identity. A future
    /// note-state variant carrying a supplier id must extend this
    /// emission to stay honest.
    const fn release_off(key: NoteIdentity) -> MidiEvent {
        MidiEvent {
            group: key.group,
            channel: key.channel,
            kind: MidiKind::NoteOff {
                key: key.key,
                velocity: 0,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(v: u8) -> MidiChannel {
        MidiChannel::new(v).unwrap()
    }

    fn key(v: u8) -> NoteKey {
        NoteKey::new(v).unwrap()
    }

    fn on(k: u8, v: u32) -> MidiEvent {
        MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(0),
            kind: MidiKind::NoteOn {
                key: key(k),
                velocity: v,
            },
        }
    }

    fn off(k: u8) -> MidiEvent {
        MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(0),
            kind: MidiKind::NoteOff {
                key: key(k),
                velocity: 0,
            },
        }
    }

    #[test]
    fn validated_newtypes_reject_out_of_range() {
        assert_eq!(MidiChannel::new(15).unwrap().get(), 15);
        assert_eq!(MidiChannel::new(16), Err(MidiRangeError::Channel(16)));
        assert_eq!(MidiGroup::new(16), Err(MidiRangeError::Group(16)));
        assert_eq!(NoteKey::new(128), Err(MidiRangeError::Key(128)));
        assert_eq!(
            MidiController::new(128),
            Err(MidiRangeError::Controller(128))
        );
        assert_eq!(MidiProgram::new(128), Err(MidiRangeError::Program(128)));
    }

    #[test]
    fn midi_value_scale_to_max_roundtrips() {
        // Semantic equality across widths: max is max, zero is zero.
        assert_eq!(MidiValue::from_u7(0x7F), u32::MAX);
        assert_eq!(MidiValue::from_u16(0xFFFF), u32::MAX);
        assert_eq!(MidiValue::from_u14(0x3FFF), u32::MAX);
        assert_eq!(MidiValue::from_u7(0), 0);
        // Exhaustive round-trips for MIDI 1.0 widths.
        for v in 0..=0x7Fu8 {
            assert_eq!(MidiValue::as_u7(MidiValue::from_u7(v)), v);
        }
        for v in 0..=0x3FFFu16 {
            assert_eq!(MidiValue::as_u14(MidiValue::from_u14(v)), v);
        }
        for v in [0u16, 1, 0x1234, 0x7FFF, 0x8000, 0xBEEF, 0xFFFF] {
            assert_eq!(MidiValue::as_u16(MidiValue::from_u16(v)), v);
        }
        // Bend center/extremes.
        assert_eq!(MidiValue::bend_from_u14(0x2000), 0);
        assert_eq!(MidiValue::bend_from_u14(0), i32::MIN);
        assert_eq!(MidiValue::bend_from_u14(0x3FFF), i32::MAX);
        assert_eq!(MidiValue::bend_as_u14(0), 0x2000);
        assert_eq!(MidiValue::bend_as_u14(i32::MIN), 0);
        assert_eq!(MidiValue::bend_as_u14(i32::MAX), 0x3FFF);
        // 32-bit UMP bend is a reinterpretation: exact round-trip.
        for v in [0u32, 0x8000_0000, 0xFFFF_FFFF, 0x1234_5678] {
            assert_eq!(MidiValue::bend_as_u32(MidiValue::bend_from_u32(v)), v);
        }
        // 14-bit round-trip through canonical.
        for v in [0u16, 0x2000, 0x3FFF, 0x1000, 0x3000] {
            assert_eq!(MidiValue::bend_as_u14(MidiValue::bend_from_u14(v)), v);
        }
    }

    #[test]
    fn effective_note_state_resolves_velocity_zero() {
        assert_eq!(on(60, 1).effective_note_state(), Some(true));
        assert_eq!(on(60, 0).effective_note_state(), Some(false));
        assert!(on(60, 0).is_note_off());
        assert!(off(60).is_note_off());
    }

    #[test]
    fn ledger_tracks_on_off_and_retrigger_count() {
        let mut l = NoteLedger::new();
        assert!(l.feed(&on(60, 1)));
        assert!(l.is_active(NoteIdentity {
            group: MidiGroup::ZERO,
            channel: ch(0),
            key: key(60),
            note_id: None,
        }));
        // Duplicate pitch: second Note On bumps count.
        assert!(!l.feed(&on(60, 1)));
        // First Note Off decrements but stays active.
        assert!(!l.feed(&off(60)));
        assert_eq!(l.active_count(), 1);
        // Second Note Off clears.
        assert!(l.feed(&off(60)));
        assert_eq!(l.active_count(), 0);
        // Velocity-zero Note On is a note-off.
        assert!(l.feed(&on(61, 1)));
        assert!(l.feed(&on(61, 0)));
        assert_eq!(l.active_count(), 0);
    }

    /// Issue #317 (c)/D9: the ledger keys on the full
    /// [`NoteIdentity`] — the same key on different groups or
    /// channels is independent state, and a `note_id = Some` query
    /// never matches the wire-derived `note_id = None` entries.
    #[test]
    fn ledger_tracks_each_note_identity_independently() {
        let mut l = NoteLedger::new();
        let at = |g: u8, c: u8, k: u8| MidiEvent {
            group: MidiGroup::new(g).unwrap(),
            channel: ch(c),
            kind: MidiKind::NoteOn {
                key: key(k),
                velocity: 1,
            },
        };
        let ident = |g: u8, c: u8, k: u8, id: Option<NoteId>| NoteIdentity {
            group: MidiGroup::new(g).unwrap(),
            channel: ch(c),
            key: key(k),
            note_id: id,
        };
        // Same key 60 on g0c0 and g1c0: two independent entries.
        assert!(l.feed(&at(0, 0, 60)));
        assert!(l.feed(&at(1, 0, 60)));
        assert_eq!(l.active_count(), 2);
        // Releasing one identity leaves the other sounding.
        assert!(l.feed(&MidiEvent {
            group: MidiGroup::new(1).unwrap(),
            channel: ch(0),
            kind: MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        }));
        assert!(!l.is_active(ident(1, 0, 60, None)));
        assert!(l.is_active(ident(0, 0, 60, None)));
        // `note_id` is part of the key: a supplier-id'd query misses
        // the wire-derived entry even though group/channel/key match.
        assert!(!l.is_active(ident(0, 0, 60, Some(NoteId(7)))));
        // release_all emits the surviving identity's off with its own
        // group — the release is per-identity, not per-key.
        let mut scratch = [off(0); 8];
        assert_eq!(l.release_all(&mut scratch), 1);
        assert_eq!(scratch[0].group, MidiGroup::ZERO);
        assert!(scratch[0].is_note_off());
    }

    #[test]
    fn ledger_release_all_emits_and_clears() {
        let mut l = NoteLedger::new();
        l.feed(&on(60, 1));
        l.feed(&on(64, 1));
        let mut scratch = [MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(0),
            kind: MidiKind::ProgramChange {
                program: MidiProgram::new(0).unwrap(),
            },
        }; 8];
        let n = l.release_all(&mut scratch);
        assert_eq!(n, 2);
        assert_eq!(l.active_count(), 0);
        assert!(scratch[..2].iter().all(MidiEvent::is_note_off));
    }

    #[test]
    fn ledger_overflow_force_releases_oldest() {
        let mut l = NoteLedger::new();
        for i in 0..NOTE_LEDGER_CAPACITY {
            l.feed(&MidiEvent {
                group: MidiGroup::ZERO,
                channel: ch(0),
                kind: MidiKind::NoteOn {
                    key: key(u8::try_from(i).unwrap()),
                    velocity: 1,
                },
            });
        }
        assert_eq!(l.active_count(), NOTE_LEDGER_CAPACITY);
        // Next distinct key (same channel only has 128 keys; use ch1).
        l.feed(&MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(1),
            kind: MidiKind::NoteOn {
                key: key(0),
                velocity: 1,
            },
        });
        assert!(l.take_overflow());
        assert!(!l.take_overflow());
        // Oldest entry (key 0 on ch 0) was released.
        assert!(!l.is_active(NoteIdentity {
            group: MidiGroup::ZERO,
            channel: ch(0),
            key: key(0),
            note_id: None,
        }));
        assert!(l.is_active(NoteIdentity {
            group: MidiGroup::ZERO,
            channel: ch(1),
            key: key(0),
            note_id: None,
        }));
    }

    #[test]
    fn ledger_evicted_key_drains_as_synthetic_off() {
        let mut l = NoteLedger::new();
        let on_key = |c: u8, k: u8| MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(c),
            kind: MidiKind::NoteOn {
                key: key(k),
                velocity: 1,
            },
        };
        for i in 0..NOTE_LEDGER_CAPACITY {
            l.feed(&on_key(0, u8::try_from(i).unwrap()));
        }
        // Overflow → oldest (ch0 k0) evicted, debt queued.
        l.feed(&on_key(1, 0));
        let mut scratch = [off(0); NOTE_LEDGER_CAPACITY];
        let n = l.drain_evicted(&mut scratch);
        assert_eq!(n, 1, "the evicted key owes a synthetic Note Off");
        assert!(matches!(
            scratch[0].kind,
            MidiKind::NoteOff { key: k, .. } if k == key(0)
        ));
        assert_eq!(scratch[0].channel, ch(0));
        // Queue cleared — the next drain is empty.
        assert_eq!(l.drain_evicted(&mut scratch), 0);
    }

    #[test]
    fn ledger_evicted_debt_forgotten_on_delivered_state() {
        let mut l = NoteLedger::new();
        let on_key = |c: u8, k: u8| MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(c),
            kind: MidiKind::NoteOn {
                key: key(k),
                velocity: 1,
            },
        };
        for i in 0..NOTE_LEDGER_CAPACITY {
            l.feed(&on_key(0, u8::try_from(i).unwrap()));
        }
        l.feed(&on_key(1, 0));
        // A delivered off re-authored key (0,0)'s state at the plugin —
        // the owed synthetic off must not kill the fresh state.
        l.feed(&off(0));
        let mut scratch = [off(0); NOTE_LEDGER_CAPACITY];
        assert_eq!(l.drain_evicted(&mut scratch), 0);
    }

    #[test]
    fn ledger_release_all_includes_evicted_keys() {
        let mut l = NoteLedger::new();
        let on_key = |c: u8, k: u8| MidiEvent {
            group: MidiGroup::ZERO,
            channel: ch(c),
            kind: MidiKind::NoteOn {
                key: key(k),
                velocity: 1,
            },
        };
        for i in 0..NOTE_LEDGER_CAPACITY {
            l.feed(&on_key(0, u8::try_from(i).unwrap()));
        }
        l.feed(&on_key(1, 0));
        l.feed(&on_key(1, 1));
        // Two evictions, 128 actives: release_all emits all 130 offs.
        let mut scratch = [off(0); NOTE_LEDGER_CAPACITY + 8];
        assert_eq!(l.release_all(&mut scratch), NOTE_LEDGER_CAPACITY + 2);
        assert!(
            scratch[..NOTE_LEDGER_CAPACITY + 2]
                .iter()
                .all(MidiEvent::is_note_off)
        );
    }

    /// RT contract: ledger feed/release scans are bounded and
    /// allocation-free.
    #[test]
    fn rt_ledger_no_alloc() {
        let mut l = NoteLedger::new();
        let mut scratch = [off(0); NOTE_LEDGER_CAPACITY];
        assert_no_alloc::assert_no_alloc(|| {
            for i in 0..64u8 {
                l.feed(&on(i, 1));
            }
            l.release_all(&mut scratch);
            l.feed(&off(10));
        });
    }
}
