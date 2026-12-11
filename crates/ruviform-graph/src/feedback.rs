//! Feedback-cycle vocabulary for Issue #316 — the `(SignalDomain,
//! FeedbackClass)` capability keys and the canonical domain→class
//! mapping used by [`crate::FeedbackValidator`].
//!
//! DSP feedback and control modulation are never enabled by one
//! shared flag: admissibility is keyed on the pair, so permitting
//! `DspFeedback` on `Audio` says nothing about `ControlModulation`
//! on `Control` (or any other pairing).

use std::collections::BTreeSet;

use crate::port::SignalDomain;

/// The nature of a feedback loop — orthogonal to [`SignalDomain`].
///
/// The same `Audio` domain can carry both DSP feedback (a delay
/// line in the signal path) and audio-rate modulation; the class is
/// what the capability key discriminates on. At IR level nodes carry
/// no class declaration — the canonical mapping below is the only
/// class a [`crate::FeedbackValidator`] cycle is judged under.
/// Processor-level class declarations (`feedback_contract`) are the
/// engine layer's contract and re-check the pair at compile time.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FeedbackClass {
    /// Audio-domain DSP feedback (delay line, echo, resonator).
    DspFeedback,
    /// Control-domain modulation loop (LFO → parameter → … → LFO).
    ControlModulation,
    /// TimedEvent-domain event loop (payload semantics are M3+).
    TimedEventLoop,
}

/// The class a domain's cycles are judged under when no node-level
/// class declaration exists — the IR carries none, so the validator
/// always uses this canonical mapping:
///
/// | `SignalDomain` | `FeedbackClass` |
/// | --- | --- |
/// | `Audio` | `DspFeedback` |
/// | `Control` | `ControlModulation` |
/// | `TimedEvent` | `TimedEventLoop` |
#[must_use]
pub const fn canonical_feedback_class(domain: SignalDomain) -> FeedbackClass {
    match domain {
        SignalDomain::Audio => FeedbackClass::DspFeedback,
        SignalDomain::Control => FeedbackClass::ControlModulation,
        SignalDomain::TimedEvent => FeedbackClass::TimedEventLoop,
    }
}

/// The `(SignalDomain, FeedbackClass)` pairs a validator permits as
/// admissible feedback cycles. The default is empty — **default-deny**:
/// no feedback cycle is admissible unless the pair is explicitly
/// permitted, and DSP feedback / control modulation are never enabled
/// by one shared flag.
///
/// Permitting a pair makes a structurally delay-legal cycle
/// *admissible* — it does not make it executable. Execution
/// semantics (bounded scheduling, feedback delay lines, node
/// contracts) are the compiler's separate gate.
#[derive(Clone, Debug, Default)]
pub struct FeedbackCapabilities {
    permitted: BTreeSet<(SignalDomain, FeedbackClass)>,
}

impl FeedbackCapabilities {
    /// Empty capability set — denies every feedback class in every
    /// domain (identical admissibility to the M1 [`crate::Validator`]).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a copy that additionally permits `domain`/`class`
    /// cycles. Builder-style: `FeedbackCapabilities::new()
    /// .permit(..).permit(..)`.
    #[must_use]
    pub fn permit(mut self, domain: SignalDomain, class: FeedbackClass) -> Self {
        self.permitted.insert((domain, class));
        self
    }

    /// Whether `(domain, class)` cycles are admissible.
    #[must_use]
    pub fn is_permitted(&self, domain: SignalDomain, class: FeedbackClass) -> bool {
        self.permitted.contains(&(domain, class))
    }

    /// Every permitted pair in deterministic `(domain, class)` order.
    pub fn iter(&self) -> impl Iterator<Item = (SignalDomain, FeedbackClass)> + '_ {
        self.permitted.iter().copied()
    }
}
