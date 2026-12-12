//! Deterministic multi-clock-domain scenario rig (Issue #315,
//! RF-CLK-F01 `PoC` fixtures).
//!
//! A [`ClockSyncScenario`] declares several clock domains — each a
//! [`VirtualClock`] with its own rate / epoch / offset / drift /
//! jitter — advanced together on a shared *reference grid* (engine
//! frames at `reference_rate`). [`run_scenario`] steps every domain's
//! driver by the exact rational number of nominal frames one
//! reference step represents, then records the domain clock's
//! published tick as an [`InputStamp`] — the same stamp shape device
//! callbacks carry — paired with the reference instant.
//!
//! This models the *clock observables* a backend would report
//! (sample-clock ticks per domain), not the scripted backend's
//! nominal `frame_position`/nanosecond timestamps — those stay
//! drift-free virtual time by design (see `backend::stream`). The
//! estimation `PoC` consumes these stamp series exactly the way a
//! consumer would consume `InputStamp`/`frame_position` evidence.
//!
//! Events inject the failure modes the issue names: [`ClockSyncEvent::ClockSeek`]
//! (jump / drift step / restart-to-small-elapsed epoch reset) and
//! [`ClockSyncEvent::ObservationGap`] (missing timestamp coverage —
//! the clock keeps running, observations stop).
//!
//! **RT contract:** non-RT only — owns `Vec`s; run on test/control
//! threads, never inside a callback.

use std::sync::Arc;

use ruviform_media_core::{
    ClockDomainId, ClockGap, ClockGapKind, InputStamp, TimeBase, TimestampProvenance,
};

use crate::clock::{VirtualClock, VirtualClockConfig, VirtualClockDriver};

/// One clock domain under scenario control.
#[derive(Clone, Debug)]
pub struct DomainClockSpec {
    /// Clock-domain identity the stamps carry.
    pub domain: ClockDomainId,
    /// The domain clock's sample rate — one tick is `1/sample_rate`
    /// seconds. May differ from `reference_rate` (rate-mismatch
    /// scenarios) and from other domains.
    pub sample_rate: u32,
    /// The deterministic clock configuration (offset / drift / jitter
    /// / epoch).
    pub clock: VirtualClockConfig,
}

/// A deterministic discontinuity or coverage break injected into one
/// domain at a reference-step boundary.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClockSyncEvent {
    /// Seek the domain clock's virtual elapsed — models a tick jump,
    /// a drift step, or a restart (seek to a small elapsed re-zeros
    /// the tick = epoch reset). Applied *before* that step's advance.
    ClockSeek {
        /// Domain the seek applies to.
        domain: ClockDomainId,
        /// Reference step index the seek applies at (`0..steps`).
        at_step: u64,
        /// New virtual elapsed for the domain clock, in its own
        /// nominal frames.
        elapsed_frames: u64,
    },
    /// Suspend observations for `steps` reference steps — the clock
    /// keeps advancing; stamps go missing (gap / overload model).
    /// The gap closes when the counter reaches zero; a second event
    /// while a gap is open extends it.
    ObservationGap {
        /// Domain losing coverage.
        domain: ClockDomainId,
        /// Reference step index the gap opens at.
        at_step: u64,
        /// Reference steps without observations.
        steps: u64,
    },
}

/// A deterministic two-or-more-domain clock scenario.
///
/// **RT contract:** non-RT only — owns `Vec`s.
#[derive(Clone, Debug)]
pub struct ClockSyncScenario {
    /// Scenario name — recorded into run output.
    pub name: &'static str,
    /// Reference (engine) rate in Hz — the shared virtual grid every
    /// domain is stepped against.
    pub reference_rate: u32,
    /// Reference frames advanced per step.
    pub step_frames: u64,
    /// Number of steps (`steps · step_frames` reference frames total).
    pub steps: u64,
    /// Domains under test — at least one.
    pub domains: Vec<DomainClockSpec>,
    /// Injected discontinuities / coverage breaks, applied in order.
    pub events: Vec<ClockSyncEvent>,
}

/// One observed stamp on a domain clock at a reference instant.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClockSample {
    /// Reference engine frame *after* the step's advance — the shared
    /// instant the stamp was read at.
    pub engine_frame: u64,
    /// The stamp the domain clock published — ticks on the domain's
    /// own [`InputStamp::base`], provenance `Carried` (the clock
    /// reported it; the rig does not estimate).
    pub stamp: InputStamp,
}

/// One domain's observation series plus the coverage gaps the runner
/// recorded while injecting them.
///
/// **RT contract:** non-RT only — owns `Vec`s.
#[derive(Clone, Debug)]
pub struct DomainSeries {
    /// The domain this series belongs to.
    pub domain: ClockDomainId,
    /// The domain clock's sample rate (stamp ticks' denominator).
    pub sample_rate: u32,
    /// Observed stamps in reference-frame order — gaps omitted.
    pub samples: Vec<ClockSample>,
    /// Coverage gaps recorded while the scenario ran, in step order.
    pub gaps: Vec<ClockGap>,
}

/// The output of [`run_scenario`].
///
/// **RT contract:** non-RT only — owns `Vec`s.
#[derive(Clone, Debug)]
pub struct ScenarioRun {
    /// The scenario's name.
    pub name: &'static str,
    /// Reference rate the `engine_frame` grid is denominated in.
    pub reference_rate: u32,
    /// Per-domain observation series, in `domains` order.
    pub series: Vec<DomainSeries>,
}

/// Per-domain mutable runner state.
struct DomainRunner {
    spec: DomainClockSpec,
    driver: VirtualClockDriver,
    /// `step_frames · sample_rate` accumulated numerator — the exact
    /// rational cadence of nominal frames per reference step.
    step_num: u64,
    /// Fractional-frame accumulator (< `reference_rate` after each
    /// step's division).
    acc: u64,
    /// Remaining gap steps; `0` = observing.
    gap_left: u64,
    /// Domain tick of the most recently emitted sample — `None`
    /// before the first observation. `ClockGap::at_source_ticks`
    /// anchors on this actually-observed stamp: the live clock tick
    /// can sit at a seek-mutated value no sample carries (a
    /// same-step `ClockSeek` declared before `ObservationGap`, or a
    /// seek inside the hole), which would leave the recorded anchor
    /// unmatchable downstream.
    last_sample_tick: Option<u64>,
    /// Step index of the most recent `ClockSeek` applied to this
    /// domain — lets a gap opening later in the same step's event
    /// list know the clock already moved since the last emit.
    last_seek_step: Option<u64>,
    /// Whether a `ClockSeek` landed while this gap was open — or
    /// earlier in the opening step's event list — making the
    /// measured tick span meaningless (`ticks` reports `u64::MAX`).
    gap_span_unknown: bool,
    /// Domain tick at the moment the open gap started — the last
    /// emitted sample's tick, `None` when the gap opened before any
    /// sample was emitted (or no gap is open).
    gap_start_tick: Option<u64>,
}

impl DomainRunner {
    fn new(spec: DomainClockSpec) -> Self {
        let clock =
            Arc::new(VirtualClock::new(spec.clock).expect("scenario clock config must be valid"));
        Self {
            spec,
            driver: VirtualClockDriver::new(clock),
            step_num: 0, // set by `run_scenario` before stepping
            acc: 0,
            gap_left: 0,
            last_sample_tick: None,
            last_seek_step: None,
            gap_span_unknown: false,
            gap_start_tick: None,
        }
    }
}

/// Runs `scenario` deterministically — identical input produces an
/// identical [`ScenarioRun`] on every platform (integer math only).
///
/// Per step, each domain's driver advances by the exact rational
/// count `step_frames · sample_rate / reference_rate` of its own
/// nominal frames (fraction carried in `acc`), events at that step
/// index apply first, then the clock's published tick is recorded as
/// an [`InputStamp`] unless the domain is inside an observation gap.
///
/// A recorded [`ClockGap`]'s `at_source_ticks` anchors on the last
/// *emitted* sample's tick — an actually-observed stamp — never on
/// the live clock tick, which a same-step `ClockSeek` declared
/// before `ObservationGap` (or a seek inside the hole) can move to a
/// value no sample carries. Any `ClockSeek` between the gap's open
/// and close — in either declaration order at the open step, or
/// while coverage is suspended — moves the tick axis inside the
/// hole, so `ticks` then reports `u64::MAX` (unknown) rather than a
/// span that merely looks plausible.
///
/// **RT contract:** non-RT only — allocates the series.
///
/// # Panics
///
/// Panics if a domain's `sample_rate` is zero — an invalid scenario
/// config (`TimeBase::sample_rate` rejects it while stamping).
#[must_use]
pub fn run_scenario(scenario: &ClockSyncScenario) -> ScenarioRun {
    debug_assert!(scenario.reference_rate > 0);
    debug_assert!(scenario.step_frames > 0);

    let mut runners: Vec<DomainRunner> = scenario
        .domains
        .iter()
        .cloned()
        .map(DomainRunner::new)
        .collect();
    // Exact per-domain nominal frames per step: step_frames·rate —
    // the division by reference_rate happens inside the accumulator.
    for runner in &mut runners {
        runner.step_num = scenario
            .step_frames
            .saturating_mul(u64::from(runner.spec.sample_rate));
    }

    let mut series: Vec<DomainSeries> = runners
        .iter()
        .map(|r| DomainSeries {
            domain: r.spec.domain,
            sample_rate: r.spec.sample_rate,
            samples: Vec::new(),
            gaps: Vec::new(),
        })
        .collect();

    for step in 0..scenario.steps {
        apply_events_at_step(scenario, &mut runners, step);

        for (index, runner) in runners.iter_mut().enumerate() {
            // Advance the domain clock by its exact rational share of
            // the reference step.
            runner.acc = runner.acc.saturating_add(runner.step_num);
            let frames = runner.acc / u64::from(scenario.reference_rate);
            runner.acc %= u64::from(scenario.reference_rate);
            runner.driver.advance_frames(frames);

            if runner.gap_left > 0 {
                runner.gap_left -= 1;
                if runner.gap_left == 0 {
                    // Gap closed — record the measured tick span.
                    let end = runner.driver.clock().tick();
                    push_gap_record(
                        &mut series[index].gaps,
                        runner.gap_start_tick,
                        end,
                        runner.gap_span_unknown,
                    );
                    runner.gap_start_tick = None;
                    runner.gap_span_unknown = false;
                }
                continue;
            }

            let stamp = InputStamp {
                ticks: runner.driver.clock().tick(),
                base: TimeBase::sample_rate(runner.spec.sample_rate)
                    .expect("scenario sample_rate must be nonzero"),
                domain: runner.spec.domain,
                provenance: TimestampProvenance::Carried,
            };
            runner.last_sample_tick = Some(stamp.ticks);
            series[index].samples.push(ClockSample {
                engine_frame: (step + 1) * scenario.step_frames,
                stamp,
            });
        }
    }

    // Close any gap still open at scenario end — the clock kept
    // running, so the span is measured when it is knowable (no seek
    // touched the hole). A gap opened before the first sample has no
    // observed anchor and records `u64::MAX` rather than being
    // dropped.
    for (index, runner) in runners.iter().enumerate() {
        if runner.gap_left > 0 {
            let end = runner.driver.clock().tick();
            push_gap_record(
                &mut series[index].gaps,
                runner.gap_start_tick,
                end,
                runner.gap_span_unknown,
            );
        }
    }

    ScenarioRun {
        name: scenario.name,
        reference_rate: scenario.reference_rate,
        series,
    }
}

/// Applies the events scheduled at `step`, in declaration order.
/// Seeks mutate the domain clock immediately; a seek landing while a
/// gap is open — or earlier in the same step's event list — taints
/// that gap's measured span (`gap_span_unknown`). Gap events open or
/// extend coverage holes anchored on the last *emitted* sample tick.
fn apply_events_at_step(scenario: &ClockSyncScenario, runners: &mut [DomainRunner], step: u64) {
    for event in &scenario.events {
        if event_step(event) != step {
            continue;
        }
        match *event {
            ClockSyncEvent::ClockSeek {
                domain,
                elapsed_frames,
                ..
            } => {
                if let Some(r) = runners.iter_mut().find(|r| r.spec.domain == domain) {
                    r.driver.seek_frames(elapsed_frames);
                    r.last_seek_step = Some(step);
                    // A seek while coverage is suspended moves the
                    // tick axis inside the hole — the span measured
                    // at close can no longer be trusted.
                    if r.gap_left > 0 {
                        r.gap_span_unknown = true;
                    }
                }
            }
            ClockSyncEvent::ObservationGap {
                domain,
                steps: gap_steps,
                ..
            } => {
                if let Some(r) = runners.iter_mut().find(|r| r.spec.domain == domain) {
                    if r.gap_left == 0 {
                        r.gap_start_tick = r.last_sample_tick;
                        // A seek earlier in this same step's event
                        // list also sits between the anchor and the
                        // close.
                        r.gap_span_unknown = r.last_seek_step == Some(step);
                    }
                    r.gap_left = r.gap_left.saturating_add(gap_steps);
                }
            }
        }
    }
}

/// Pushes the [`ClockGap`] record for a gap that just closed (or is
/// still open at scenario end). `start` is the captured anchor —
/// `None` becomes `u64::MAX` (no observed last-held tick). `end` is
/// the live clock tick at close. `span_unknown` is set when any
/// `ClockSeek` landed between open and close — in either declaration
/// order at the open step, or while coverage was suspended — because
/// such a seek moves the tick axis inside the hole and the measured
/// span can no longer be trusted, not even when it stays positive
/// and plausible-looking; `ticks` then reports `u64::MAX` per the
/// [`ClockGap`] contract ("unbounded/unknown"). An inverting `end`
/// reports the same way.
fn push_gap_record(gaps: &mut Vec<ClockGap>, start: Option<u64>, end: u64, span_unknown: bool) {
    let at_source_ticks = start.unwrap_or(u64::MAX);
    let ticks = if span_unknown {
        u64::MAX
    } else {
        end.checked_sub(at_source_ticks).unwrap_or(u64::MAX)
    };
    gaps.push(ClockGap {
        at_source_ticks,
        ticks,
        kind: ClockGapKind::MissingTimestamps,
    });
}

fn event_step(event: &ClockSyncEvent) -> u64 {
    match *event {
        ClockSyncEvent::ClockSeek { at_step, .. }
        | ClockSyncEvent::ObservationGap { at_step, .. } => at_step,
    }
}

// ---- scenario catalog -------------------------------------------------
//
// Reference grid: 48 kHz, 48-frame steps (1 ms), 4 800 steps (4.8 s).
// Domain clocks are independent `VirtualClock`s — the reference grid
// is perfect (no drift), so each domain's fitted drift is its own
// configured `drift_ppm`.

const REF_RATE: u32 = 48_000;
const STEP: u64 = 48;
const STEPS: u64 = 4_800;

fn domain(id: u64, rate: u32, clock: VirtualClockConfig) -> DomainClockSpec {
    DomainClockSpec {
        domain: ClockDomainId::new(id),
        sample_rate: rate,
        clock,
    }
}

fn clean_clock(rate: u32, epoch: u64) -> VirtualClockConfig {
    VirtualClockConfig {
        sample_rate: rate,
        epoch,
        offset_ticks: 0,
        drift_ppm: 0,
        jitter: crate::clock::JitterSpec::DISABLED,
    }
}

fn base_scenario(name: &'static str, domains: Vec<DomainClockSpec>) -> ClockSyncScenario {
    ClockSyncScenario {
        name,
        reference_rate: REF_RATE,
        step_frames: STEP,
        steps: STEPS,
        domains,
        events: Vec::new(),
    }
}

/// Two streams sharing one clock domain — the `Aligned` control case.
#[must_use]
pub fn same_domain_control() -> ClockSyncScenario {
    let shared = domain(100, REF_RATE, clean_clock(REF_RATE, 7));
    base_scenario(
        "same_domain_control",
        // Two specs, one domain id + identical clock config — two
        // streams driven by the same clock.
        vec![shared.clone(), shared],
    )
}

/// 48 kHz vs 44.1 kHz declared rates, zero drift — the
/// `DeclaredRatio`/`Tracked`-with-zero-drift case.
#[must_use]
pub fn rate_mismatch_declared() -> ClockSyncScenario {
    let mut fast = clean_clock(REF_RATE, 11);
    fast.offset_ticks = 500;
    base_scenario(
        "rate_mismatch_declared",
        vec![
            domain(101, REF_RATE, fast),
            domain(102, 44_100, clean_clock(44_100, 12)),
        ],
    )
}

/// Same rate, opposite-sign drift (+120 / −80 ppm) — the tracked-drift
/// case the issue's drift scenarios exercise.
#[must_use]
pub fn drift_pair() -> ClockSyncScenario {
    let mut a = clean_clock(REF_RATE, 21);
    a.drift_ppm = 120;
    a.offset_ticks = -300;
    let mut b = clean_clock(REF_RATE, 22);
    b.drift_ppm = -80;
    b.offset_ticks = 700;
    base_scenario(
        "drift_pair",
        vec![domain(103, REF_RATE, a), domain(104, REF_RATE, b)],
    )
}

/// One jittered domain (+30 ppm drift underneath) vs one clean —
/// jitter absorption of the estimators.
#[must_use]
pub fn jitter_pair() -> ClockSyncScenario {
    let mut a = clean_clock(REF_RATE, 31);
    a.drift_ppm = 30;
    a.jitter = crate::clock::JitterSpec {
        seed: 42,
        period_frames: 64,
        amplitude_ticks: 3,
    };
    base_scenario(
        "jitter_pair",
        vec![
            domain(105, REF_RATE, a),
            domain(106, REF_RATE, clean_clock(REF_RATE, 32)),
        ],
    )
}

/// A mid-run forward seek on one domain — tick jump / discontinuity;
/// estimators must not join pre- and post-jump data into one model.
#[must_use]
pub fn clock_jump() -> ClockSyncScenario {
    let mut scenario = base_scenario(
        "clock_jump",
        vec![
            domain(107, REF_RATE, clean_clock(REF_RATE, 41)),
            domain(108, REF_RATE, clean_clock(REF_RATE, 42)),
        ],
    );
    scenario.events.push(ClockSyncEvent::ClockSeek {
        domain: ClockDomainId::new(108),
        at_step: STEPS / 2,
        // Jump forward by ~1 s of nominal frames.
        elapsed_frames: (STEPS / 2) * STEP + u64::from(REF_RATE),
    });
    scenario
}

/// A mid-run backward seek to a small elapsed — clock restart /
/// epoch reset; the tick drops below its previous value.
#[must_use]
pub fn epoch_reset() -> ClockSyncScenario {
    let mut scenario = base_scenario(
        "epoch_reset",
        vec![
            domain(109, REF_RATE, clean_clock(REF_RATE, 51)),
            domain(110, REF_RATE, clean_clock(REF_RATE, 52)),
        ],
    );
    scenario.events.push(ClockSyncEvent::ClockSeek {
        domain: ClockDomainId::new(110),
        at_step: STEPS / 2,
        elapsed_frames: 100,
    });
    scenario
}

/// A mid-run observation gap on one domain — timestamps go missing
/// while the clock keeps running (disconnect/starvation model).
#[must_use]
pub fn observation_gap() -> ClockSyncScenario {
    let mut scenario = base_scenario(
        "observation_gap",
        vec![
            domain(111, REF_RATE, clean_clock(REF_RATE, 61)),
            domain(112, REF_RATE, clean_clock(REF_RATE, 62)),
        ],
    );
    scenario.events.push(ClockSyncEvent::ObservationGap {
        domain: ClockDomainId::new(112),
        at_step: STEPS / 2,
        steps: 500,
    });
    scenario
}

/// Jitter + drift + a short gap — the overload composite.
#[must_use]
pub fn overload() -> ClockSyncScenario {
    let mut a = clean_clock(REF_RATE, 71);
    a.drift_ppm = -40;
    a.jitter = crate::clock::JitterSpec {
        seed: 7,
        period_frames: 32,
        amplitude_ticks: 8,
    };
    let mut scenario = base_scenario(
        "overload",
        vec![
            domain(113, REF_RATE, a),
            domain(114, REF_RATE, clean_clock(REF_RATE, 72)),
        ],
    );
    scenario.events.push(ClockSyncEvent::ObservationGap {
        domain: ClockDomainId::new(114),
        at_step: STEPS * 3 / 4,
        steps: 120,
    });
    scenario
}

/// Extreme drift (±2 000 ppm) — probes the estimator's capture range
/// and the honest `max_drift_ppm` budget question.
#[must_use]
pub fn drift_stress() -> ClockSyncScenario {
    let mut a = clean_clock(REF_RATE, 81);
    a.drift_ppm = 2_000;
    let mut b = clean_clock(REF_RATE, 82);
    b.drift_ppm = -2_000;
    base_scenario(
        "drift_stress",
        vec![domain(115, REF_RATE, a), domain(116, REF_RATE, b)],
    )
}

/// The full deterministic catalog — every scenario the Issue #315
/// slice exercises, in stable order.
#[must_use]
pub fn catalog() -> Vec<ClockSyncScenario> {
    vec![
        same_domain_control(),
        rate_mismatch_declared(),
        drift_pair(),
        jitter_pair(),
        clock_jump(),
        epoch_reset(),
        observation_gap(),
        overload(),
        drift_stress(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_deterministic() {
        let a = run_scenario(&drift_pair());
        let b = run_scenario(&drift_pair());
        assert_eq!(a.series.len(), b.series.len());
        for (sa, sb) in a.series.iter().zip(&b.series) {
            assert_eq!(sa.samples.len(), sb.samples.len());
            for (pa, pb) in sa.samples.iter().zip(&sb.samples) {
                assert_eq!(pa, pb);
            }
        }
    }

    #[test]
    fn rate_mismatch_steps_domains_at_their_own_rates() {
        let run = run_scenario(&rate_mismatch_declared());
        assert_eq!(run.series.len(), 2);
        let fast = &run.series[0];
        let slow = &run.series[1];
        assert_eq!(fast.samples.len() as u64, STEPS);
        assert_eq!(slow.samples.len() as u64, STEPS);
        // Last stamps: 48k domain ≈ steps·step_frames ticks (+offset 500);
        // 44.1k domain ≈ steps·step_frames·44100/48000 ticks.
        let fast_last = fast.samples.last().unwrap().stamp.ticks;
        let slow_last = slow.samples.last().unwrap().stamp.ticks;
        assert_eq!(fast_last, STEPS * STEP + 500);
        // 4800·48·44100/48000 = 211 680 nominal frames — exact integer
        // here because the accumulator is exact rational.
        assert_eq!(slow_last, 211_680);
    }

    #[test]
    fn drift_pair_ticks_carry_configured_ppm() {
        let run = run_scenario(&drift_pair());
        let a = &run.series[0];
        let b = &run.series[1];
        let nominal = STEPS * STEP; // 230 400
        // +120 ppm: tick = elapsed·(1 + 120e-6) + offset(-300)
        let expected_a = nominal + nominal * 120 / 1_000_000 - 300;
        // -80 ppm: tick = elapsed·(1 - 80e-6) + offset(700)
        let expected_b = nominal - nominal * 80 / 1_000_000 + 700;
        assert_eq!(a.samples.last().unwrap().stamp.ticks, expected_a);
        assert_eq!(b.samples.last().unwrap().stamp.ticks, expected_b);
    }

    #[test]
    fn clock_seek_produces_a_tick_discontinuity() {
        let run = run_scenario(&clock_jump());
        let jumped = &run.series[1];
        // Find the interval containing the jump: tick deltas should
        // show one huge positive interval at the seek step.
        let ticks: Vec<i64> = jumped
            .samples
            .iter()
            .map(|s| i64::try_from(s.stamp.ticks).unwrap())
            .collect();
        let obs = ruviform_media_core::observe_timing(&ticks, Some(48.0));
        assert!(
            !obs.discontinuities.is_empty(),
            "jump must surface as a discontinuity, got {obs:?}"
        );
    }

    #[test]
    fn observation_gap_removes_samples_and_records_the_gap() {
        let run = run_scenario(&observation_gap());
        let gapped = &run.series[1];
        assert_eq!(gapped.samples.len() as u64, STEPS - 500);
        assert_eq!(gapped.gaps.len(), 1);
        let gap = gapped.gaps[0];
        // Gap opened at step STEPS/2; span ≈ 500 steps · 48 ticks =
        // 24 000 ticks (clean clock → exact).
        assert_eq!(gap.kind, ClockGapKind::MissingTimestamps);
        assert_eq!(gap.ticks, 500 * STEP);
        // Coverage resumes: last sample's engine_frame is the final step.
        assert_eq!(gapped.samples.last().unwrap().engine_frame, STEPS * STEP);
    }

    #[test]
    fn observation_gap_anchors_on_last_emitted_sample_tick() {
        // A same-step ClockSeek declared before ObservationGap moves
        // the live clock tick to a value no sample carries (2000
        // here — steps 0-9 emitted 48..480). The recorded anchor must
        // stay the last emitted stamp (480) in BOTH declaration
        // orders, so downstream positional resolution always finds an
        // observed sample to cut after. The forward seek also sits
        // between open and close, so the measured span is unknowable
        // — `u64::MAX`, not the fabricated 1616 ticks a naive
        // `end - start` would report.
        for seek_first in [true, false] {
            let domain_id = ClockDomainId::new(130);
            let mut events = vec![
                ClockSyncEvent::ClockSeek {
                    domain: domain_id,
                    at_step: 10,
                    elapsed_frames: 2_000,
                },
                ClockSyncEvent::ObservationGap {
                    domain: domain_id,
                    at_step: 10,
                    steps: 2,
                },
            ];
            if !seek_first {
                events.swap(0, 1);
            }
            let scenario = ClockSyncScenario {
                name: "gap_anchor_ordering",
                reference_rate: REF_RATE,
                step_frames: STEP,
                steps: 20,
                domains: vec![domain(
                    130,
                    REF_RATE,
                    VirtualClockConfig {
                        sample_rate: REF_RATE,
                        epoch: 1,
                        offset_ticks: 0,
                        drift_ppm: 0,
                        jitter: crate::clock::JitterSpec::DISABLED,
                    },
                )],
                events,
            };
            let run = run_scenario(&scenario);
            let series = &run.series[0];
            assert_eq!(series.samples.len(), 18, "seek_first={seek_first}");
            assert_eq!(series.gaps.len(), 1);
            let gap = series.gaps[0];
            assert_eq!(gap.at_source_ticks, 480, "seek_first={seek_first}");
            assert_eq!(series.samples[9].stamp.ticks, 480);
            assert_eq!(gap.ticks, u64::MAX, "seek_first={seek_first}");
        }
    }

    #[test]
    fn epoch_reset_drops_the_tick() {
        let run = run_scenario(&epoch_reset());
        let reset = &run.series[1];
        let ticks: Vec<i64> = reset
            .samples
            .iter()
            .map(|s| i64::try_from(s.stamp.ticks).unwrap())
            .collect();
        let obs = ruviform_media_core::observe_timing(&ticks, Some(48.0));
        assert!(
            obs.discontinuities.iter().any(|d| d.observed_ticks < 0),
            "epoch reset must surface a negative discontinuity, got {obs:?}"
        );
    }
}
