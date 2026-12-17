//! Control-side declarations, never consulted on a render path.
use crate::{HostError, ProcessConfig};
use std::num::NonZeroU32;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

/// The processor's declaration, separate from transport buffering.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum ProcessorLatency {
    /// No successful preparation for this activation.
    NotReady,
    /// No latency interface.
    Unsupported,
    /// Additional latency in samples. Zero is a valid declaration.
    Reported(u32),
    /// A restart or change requires a fresh activation.
    Stale,
}
impl ProcessorLatency {
    /// Adds the pipeline **once**, returning no estimate if either term is unknown or overflows.
    #[must_use]
    pub const fn with_pipeline(self, pipeline: u32) -> Option<u32> {
        if let Self::Reported(n) = self {
            pipeline.checked_add(n)
        } else {
            None
        }
    }
}

/// Declared response to silence; not a block result or completion proof.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum TailFact {
    /// No usable declaration.
    Unavailable,
    /// Explicit zero samples.
    Zero,
    /// Exact non-zero sample count.
    Finite(NonZeroU32),
    /// No finite upper bound.
    Unbounded,
}
impl TailFact {
    /// Decodes a successfully resolved raw response. Missing functions are not zero.
    #[must_use]
    pub fn from_samples(raw: Option<u32>, unbounded_at: NonZeroU32) -> Self {
        match raw {
            None => Self::Unavailable,
            Some(n) if n >= unbounded_at.get() => Self::Unbounded,
            Some(n) => NonZeroU32::new(n).map_or(Self::Zero, Self::Finite),
        }
    }
}

/// Per-live-handle activation identity. Recheck before committing a render.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct TailSnapshot {
    /// Activation identity, scoped to this live instance.
    pub generation: u64,
    /// Tail change counter at sampling.
    pub revision: u64,
    /// Preparation sample rate.
    pub rate_hz: NonZeroU32,
    /// No pipeline or processor latency is included.
    pub fact: TailFact,
}

/// Control-side lookup of a tail declaration.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum DeclaredTail {
    /// No activation, or no adapter support.
    Unavailable,
    /// The old declaration cannot be used. Prepare again.
    Stale,
    /// Stable, though the plugin might not implement the extension.
    Snapshot(TailSnapshot),
}

#[derive(Debug, Clone, Copy)]
struct Activation {
    generation: u64,
    config: ProcessConfig,
    latency_revision: u64,
    latency: Result<ProcessorLatency, HostError>,
    tail_revision: u64,
    tail: TailFact,
    ready: bool,
}

/// Shared adapter plumbing. Only invalidation is callback-safe.
/// Both queries run on the owner with no locks held; audio handoff only publishes.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct ActivationFacts {
    generation: AtomicU64,
    latency_revision: AtomicU64,
    tail_revision: AtomicU64,
    staged: Mutex<Option<Activation>>,
}
fn advance(counter: &AtomicU64) {
    let mut old = counter.load(Ordering::Acquire);
    while let Some(next) = old.checked_add(1) {
        match counter.compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(observed) => old = observed,
        }
    }
}
fn stable(counter: &AtomicU64, expected: u64) -> bool {
    expected != u64::MAX && counter.load(Ordering::Acquire) == expected
}
impl ActivationFacts {
    pub fn invalidate_latency(&self) {
        advance(&self.latency_revision);
    }
    pub fn invalidate_tail(&self) {
        advance(&self.tail_revision);
    }
    pub fn invalidate_generation(&self) {
        advance(&self.generation);
    }
    pub fn clear(&self) {
        self.invalidate_generation();
        *self
            .staged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    pub fn stage(
        &self,
        config: ProcessConfig,
        query: impl FnOnce() -> (Result<ProcessorLatency, HostError>, TailFact),
    ) {
        let generation = self.generation.load(Ordering::Acquire);
        let latency_revision = self.latency_revision.load(Ordering::Acquire);
        let tail_revision = self.tail_revision.load(Ordering::Acquire);
        let (latency, tail) = query();
        *self
            .staged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Activation {
            generation,
            config,
            latency_revision,
            latency,
            tail_revision,
            tail,
            ready: false,
        });
    }
    pub fn publish(&self, config: ProcessConfig) {
        if let Some(state) = self
            .staged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            state.ready = state.config == config;
        }
    }
    fn prepared(&self) -> Option<Activation> {
        self.staged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .filter(|a| a.ready)
    }
    pub fn latency(&self) -> Result<ProcessorLatency, HostError> {
        let Some(a) = self.prepared() else {
            return Ok(ProcessorLatency::NotReady);
        };
        if stable(&self.generation, a.generation)
            && stable(&self.latency_revision, a.latency_revision)
        {
            a.latency
        } else {
            Ok(ProcessorLatency::Stale)
        }
    }
    pub fn tail(&self) -> DeclaredTail {
        let generation = self.generation.load(Ordering::Acquire);
        let revision = self.tail_revision.load(Ordering::Acquire);
        let Some(a) = self.prepared() else {
            return DeclaredTail::Unavailable;
        };
        let Some(rate_hz) = NonZeroU32::new(a.config.sample_rate().get()) else {
            return DeclaredTail::Unavailable;
        };
        let snapshot = TailSnapshot {
            generation,
            revision,
            rate_hz,
            fact: a.tail,
        };
        if a.generation == generation
            && a.tail_revision == revision
            && stable(&self.generation, generation)
            && stable(&self.tail_revision, revision)
        {
            DeclaredTail::Snapshot(snapshot)
        } else {
            DeclaredTail::Stale
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_audio_core::SampleRate;
    #[test]
    fn saturated_tail_revision_never_becomes_current_in_a_fresh_activation() {
        let facts = ActivationFacts::default();
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 64).unwrap();
        let query = || (Ok(ProcessorLatency::Reported(0)), TailFact::Zero);
        facts.tail_revision.store(u64::MAX - 1, Ordering::Release);
        facts.stage(config, query);
        facts.publish(config);
        assert!(matches!(facts.tail(), DeclaredTail::Snapshot(_)));

        for _ in 0..2 {
            facts.invalidate_tail();
            assert_eq!(facts.tail_revision.load(Ordering::Acquire), u64::MAX);
            facts.clear();
            facts.stage(config, query);
            facts.publish(config);
            assert_eq!(facts.tail(), DeclaredTail::Stale);
            assert_eq!(facts.latency(), query().0);
        }
    }

    #[test]
    fn latency_sum_never_imputes_or_wraps() {
        use ProcessorLatency::{NotReady, Reported, Stale, Unsupported};
        for (pipe, latency, expected) in [
            (0, Reported(0), Some(0)),
            (128, Reported(0), Some(128)),
            (128, Reported(512), Some(640)),
            (128, NotReady, None),
            (128, Unsupported, None),
            (128, Stale, None),
            (128, Reported(u32::MAX - 128), Some(u32::MAX)),
            (128, Reported(u32::MAX - 127), None),
        ] {
            assert_eq!(latency.with_pipeline(pipe), expected);
        }
    }
    #[test]
    fn staged_facts_reject_races_partial_handoff_and_exhaustion() {
        let stage = ActivationFacts::default();
        let cfg = |rate| ProcessConfig::new(SampleRate::new(rate).unwrap(), 1, 128).unwrap();
        let a = cfg(48000);
        let b = cfg(44100);
        let query = || {
            (
                Ok(ProcessorLatency::Reported(23)),
                TailFact::Finite(NonZeroU32::new(96).unwrap()),
            )
        };
        stage.clear();
        stage.stage(a, query);
        assert_eq!(stage.latency(), Ok(ProcessorLatency::NotReady));
        stage.publish(b);
        assert_eq!(stage.tail(), DeclaredTail::Unavailable);
        stage.publish(a);
        let DeclaredTail::Snapshot(first) = stage.tail() else {
            panic!()
        };
        assert_eq!(first.fact, query().1);
        assert_eq!(first.rate_hz.get(), 48000);
        stage.invalidate_tail();
        stage.invalidate_tail();
        assert_eq!(stage.tail(), DeclaredTail::Stale);
        assert_eq!(stage.latency(), query().0);
        stage.clear();
        stage.stage(b, || {
            stage.invalidate_latency();
            stage.invalidate_tail();
            query()
        });
        stage.publish(b);
        assert_eq!(stage.tail(), DeclaredTail::Stale);
        assert_eq!(stage.latency(), Ok(ProcessorLatency::Stale));
        stage.clear();
        stage.stage(b, query);
        stage.publish(b);
        let DeclaredTail::Snapshot(next) = stage.tail() else {
            panic!()
        };
        assert_eq!(next.rate_hz.get(), 44100);
        assert_ne!(first.generation, next.generation);
        stage.invalidate_generation();
        assert_eq!(stage.tail(), DeclaredTail::Stale);
        stage.generation.store(u64::MAX - 1, Ordering::Release);
        for _ in 0..2 {
            stage.clear();
            stage.stage(b, query);
            stage.publish(b);
            assert_eq!(stage.tail(), DeclaredTail::Stale);
            assert_eq!(stage.latency(), Ok(ProcessorLatency::Stale));
        }
    }
}
