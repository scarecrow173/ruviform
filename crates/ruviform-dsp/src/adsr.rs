//! Deterministic single-voice gate envelope on a caller-owned frame grid.
//! This is a numerical law, not a MIDI, voice, or transport scheduler.

/// Invalid input to a V1 envelope or its gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AdsrError {
    /// Sustain must be finite and within `[0, 1]`.
    InvalidSustain,
    /// The release frame precedes the gate's attack frame.
    OffBeforeOn,
}

impl core::fmt::Display for AdsrError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidSustain => f.write_str("ADSR sustain must be finite and in [0, 1]"),
            Self::OffBeforeOn => f.write_str("ADSR gate off frame precedes its on frame"),
        }
    }
}

impl core::error::Error for AdsrError {}

/// One voice's immutable gate, in signed absolute frames on the same grid
/// as its evaluation frame. The caller owns the identity and the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdsrGate {
    on: i64,
    off: Option<i64>,
}

impl AdsrGate {
    /// A gate with no scheduled release.
    #[must_use]
    pub const fn held(on_frame: i64) -> Self {
        Self {
            on: on_frame,
            off: None,
        }
    }

    /// A gate with an explicit release. Equal frames are valid: the
    /// release sees the held value at that exact frame.
    ///
    /// # Errors
    /// Returns [`AdsrError::OffBeforeOn`] if `off_frame < on_frame`.
    pub const fn released(on_frame: i64, off_frame: i64) -> Result<Self, AdsrError> {
        if off_frame < on_frame {
            return Err(AdsrError::OffBeforeOn);
        }
        Ok(Self {
            on: on_frame,
            off: Some(off_frame),
        })
    }
}

/// V1 linear attack, linear decay, constant sustain and linear release.
///
/// Attack begins at 0 and reaches 1 after its duration. Decay then reaches
/// sustain after its duration. The end frame belongs to the next segment;
/// a zero duration skips its segment instantly. Before On the value is 0.
/// At Off the release begins at the held value that would apply at Off,
/// including any instantaneous A/D transitions. A zero-length release
/// overrides that frame to zero. Release completion and later frames are 0.
///
/// Durations are `u64` frame counts, not endpoints; segment classification
/// uses integer differences, not rounded absolute times or duration sums.
/// Ratios and interpolation use binary64, so values on adjacent integer
/// frames can round together for very long durations. Zero is canonical
/// positive zero. Values are normalized gain, not PCM.
///
/// No cursor, allocation, tempo/rate conversion, voice assignment, event
/// scanning or loop/seek policy. For a retrigger the caller supplies a new
/// gate; evaluation cannot modify any existing gate.
///
/// ```
/// use ruviform_dsp::{AdsrGate, AdsrV1};
///
/// let shape = AdsrV1::new(4, 2, 0.5, 2)?;
/// let gate = AdsrGate::released(0, 6)?;
/// assert_eq!(shape.sample_at(gate, 7).to_bits(), 0.25_f64.to_bits());
/// # Ok::<(), ruviform_dsp::AdsrError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdsrV1 {
    attack: u64,
    decay: u64,
    sustain: f64,
    release: u64,
}

impl AdsrV1 {
    /// Validate the shape. Durations are nonnegative by type; zero is valid.
    ///
    /// # Errors
    /// Returns [`AdsrError::InvalidSustain`] for non-finite or out-of-range
    /// sustain.
    pub fn new(
        attack_frames: u64,
        decay_frames: u64,
        sustain: f64,
        release_frames: u64,
    ) -> Result<Self, AdsrError> {
        if !(0.0..=1.0).contains(&sustain) {
            return Err(AdsrError::InvalidSustain);
        }
        Ok(Self {
            attack: attack_frames,
            decay: decay_frames,
            sustain: if sustain == 0.0 { 0.0 } else { sustain },
            release: release_frames,
        })
    }

    /// Return the gain at an absolute frame. Reordered, repeated or
    /// partitioned queries of the same shape and gate produce the same bits.
    #[must_use]
    pub fn sample_at(self, gate: AdsrGate, frame: i64) -> f64 {
        if frame < gate.on {
            return 0.0;
        }
        if let Some(off) = gate.off
            && frame >= off
        {
            // abs_diff covers the complete signed domain without a signed
            // intermediate; the ordering checks make this a forward age.
            let release_age = frame.abs_diff(off);
            if release_age >= self.release {
                return 0.0;
            }
            let release_start = self.held_at(off.abs_diff(gate.on));
            return release_start * ratio(self.release - release_age, self.release);
        }
        self.held_at(frame.abs_diff(gate.on))
    }

    fn held_at(self, age: u64) -> f64 {
        if age < self.attack {
            return ratio(age, self.attack);
        }
        let decay_age = age - self.attack;
        if decay_age >= self.decay {
            return self.sustain;
        }
        if decay_age == 0 {
            return 1.0;
        }
        self.sustain + (1.0 - self.sustain) * ratio(self.decay - decay_age, self.decay)
    }
}

// Call sites pass a nonzero length and a numerator in [0, length].
// Convert only the relative fraction: never a gate position or stage boundary.
#[expect(
    clippy::cast_precision_loss,
    reason = "V1 produces binary64 gain from an integer ratio"
)]
fn ratio(numerator: u64, denominator: u64) -> f64 {
    numerator as f64 / denominator as f64
}
