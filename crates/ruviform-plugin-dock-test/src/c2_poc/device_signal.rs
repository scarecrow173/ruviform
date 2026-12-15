//! Deterministic device control for the unarmed, pass-through L1 editor.
//! The two-step lookahead in this lab is in *blocks*, not samples.
pub(crate) const RATE: u32 = 48_000;
pub(crate) const WARMUP: u32 = 8;

/// Do not mistake N submitted frames for N / RATE elapsed seconds.
/// Measure until BOTH floors hold, using every actual callback, including
/// the tail. One extra second of preallocated periods bounds clock drift.
pub(crate) struct Window {
    pub(crate) capacity: usize,
    frames: u64,
    ticks: u64,
}

impl Window {
    pub(crate) fn new(seconds: u32, period: u32, hz: u64) -> Result<Self, &'static str> {
        if !matches!(seconds, 60 | 1800) {
            return Err("invalid WASAPI comparison window");
        }
        Self::build(seconds, period, hz)
    }

    // A safety ceiling for hands-on native popup steps, not a measured minimum
    // or time budget for any other lane. A successful operator cancels it.
    #[cfg(any(windows, test))]
    pub(crate) fn for_popup_operator(period: u32, hz: u64) -> Result<Self, &'static str> {
        Self::build(240, period, hz)
    }

    fn build(seconds: u32, period: u32, hz: u64) -> Result<Self, &'static str> {
        if !(256..=512).contains(&period) || hz == 0 {
            return Err("invalid WASAPI window");
        }
        Ok(Self {
            capacity: ((seconds + 1) * RATE).div_ceil(period) as usize,
            frames: u64::from(seconds * RATE),
            ticks: u64::from(seconds)
                .checked_mul(hz)
                .ok_or("QPC duration overflow")?,
        })
    }

    pub(crate) fn covered(&self, submitted: u64, first: u64, end: u64) -> bool {
        submitted >= self.frames
            && end
                .checked_sub(first)
                .is_some_and(|span| span >= self.ticks)
    }
}

// Each polarity identifies one leg. Encode the block ordinal in the
// magnitude, without ever playing the old paced test's DC waveform.
// Every block balances itself, including odd sizes. A 30-min run has
// <=337,688 measured periods, and therefore two mixed legs peak < -48 dBFS.
const SCALE: f32 = 1.0 / 536_870_912.0;
const BASE: u32 = 524_288;

pub(crate) fn token(sibling: bool, block: u32) -> f32 {
    // Exactly representable: input is bounded below 2^20 by the arm.
    #[expect(clippy::cast_precision_loss)]
    let level = (BASE + block) as f32 * SCALE;
    if sibling { -level } else { level }
}

pub(crate) fn sample(level: f32, n: usize, frame: usize) -> f32 {
    let half = n / 2;
    if frame == half * 2 {
        return 0.0;
    }
    if (frame % half / (if level.is_sign_negative() { 8 } else { 16 })).is_multiple_of(2)
        ^ (frame >= half)
    {
        level
    } else {
        -level
    }
}

pub(crate) fn matches(sibling: bool, block: u32, left: &[f32], right: &[f32]) -> bool {
    let Some(previous) = block.checked_sub(2) else {
        return false;
    };
    let expected = token(sibling, previous);
    (256..=512).contains(&left.len())
        && left.len() == right.len()
        && left.iter().zip(right).enumerate().all(|(i, (&l, &r))| {
            let v = sample(expected, left.len(), i);
            // The sign of the optional odd tail's zero is immaterial.
            if v == 0.0 {
                l == 0.0 && r == 0.0
            } else {
                l.to_bits() == v.to_bits() && r.to_bits() == (-v).to_bits()
            }
        })
}

/// The target stays anchored at the first measured audio position.
/// Convert the *remaining* device time at this callback's paired QPC:
/// a small sample-clock drift must not accumulate as synthetic overruns.
/// Never reset the target on a late wake. A late deadline can be in the past.
pub(crate) fn deadline(
    epoch_frame: u64,
    submitted_after: u64,
    position: u64,
    position_qpc: u64,
    clock_hz: u64,
    qpc_hz: u64,
) -> Option<u64> {
    if clock_hz == 0 || qpc_hz == 0 {
        return None;
    }
    let elapsed = i128::from(position.checked_sub(epoch_frame)?);
    let target = i128::from(submitted_after).checked_mul(i128::from(clock_hz))?;
    let pending = target.checked_sub(elapsed * i128::from(RATE))?;
    let ticks = pending.checked_mul(i128::from(qpc_hz))?;
    let unit = i128::from(clock_hz) * i128::from(RATE);
    let ceiling = ticks.div_euclid(unit) + i128::from(ticks.rem_euclid(unit) != 0);
    u64::try_from(i128::from(position_qpc).checked_add(ceiling)?).ok()
}

/// `IAudioClock::GetPosition` reports QPC in 100 ns units, not raw ticks.
pub(crate) fn stamp(hns: u64, qpc_hz: u64) -> Option<u64> {
    u64::try_from((u128::from(hns) * u128::from(qpc_hz)) / 10_000_000).ok()
}

/// Fail fast *between* arms. This does not certify a measurement: the
/// independent reader must reconstruct all values from the raw samples.
#[derive(Default)]
pub(crate) struct Budget {
    single: [Option<Summary>; 2],
    paired: [Option<Summary>; 2],
    resize_p99_continue: bool,
}

#[derive(Debug)]
pub(crate) struct Continuation {
    observed_p99: u64,
    closed_p99: u64,
    limit_p99: u64,
    failure: String,
}

impl Continuation {
    pub(crate) fn evidence(&self) -> serde_json::Value {
        serde_json::json!({
            "opt_in":"RVF_C4_RESIZE_P99_CONTINUE=1",
            "reason":"explicit test-only continuation after an isolated observed resize-arm callback p99 excess; measurement continuation only",
            "observed_p99_ticks":self.observed_p99,
            "closed_p99_ticks":self.closed_p99,
            "limit_p99_ticks":self.limit_p99,
            "limit_rule":"callback p99 <= closed p99 x 1.10",
            "waived_stop_conditions":[self.failure.as_str()],
            "audit_effect":"none"
        })
    }
}

struct Summary {
    p99: u64,
    late: u64,
    losses: Vec<[u64; 2]>,
}

impl Summary {
    fn from_audio(audio: &serde_json::Value, routes: usize) -> Result<Self, String> {
        let raw = &audio["acquisition"];
        let count = |v: &serde_json::Value| v.as_u64().ok_or("missing acquisition count");
        let n = count(&audio["sample_count"])?;
        let stats = &raw["callback_ticks"];
        let legs = raw["legs"].as_array().ok_or("missing audio routes")?;
        let p99 = count(&stats["p99"])?;
        let late = count(&raw["late"])?;
        if audio["complete"] != true
            || count(&stats["n"])? != n
            || n == 0
            || p99 == 0
            || late > n
            || legs.len() != routes
        {
            return Err("incomplete acquisition".into());
        }
        let mut losses = Vec::with_capacity(routes);
        for leg in legs {
            let observed = count(&leg["Observed"])?;
            let missing = count(&leg["Missing"])?;
            let dropped = count(&leg["SubmitDropped"])?;
            if observed == 0
                || observed
                    .checked_add(missing)
                    .and_then(|k| k.checked_add(dropped))
                    != Some(n)
            {
                return Err("unobserved or inconsistent audio route".into());
            }
            losses.push([missing, dropped]);
        }
        Ok(Self { p99, late, losses })
    }
}

impl Budget {
    pub(crate) fn with_resize_p99_continue(enabled: bool) -> Self {
        Self {
            resize_p99_continue: enabled,
            ..Self::default()
        }
    }

    pub(crate) fn observe(
        &mut self,
        name: &str,
        audio: &serde_json::Value,
    ) -> Result<Option<Continuation>, String> {
        let (pair, control) = match name {
            "closed" => (false, Some(0)),
            "floating" => (false, Some(1)),
            "closed2" => (true, Some(0)),
            "floating2" => (true, Some(1)),
            "composed" | "resize" | "keys" => (false, None),
            "pair" => (true, None),
            _ => return Err(format!("unknown audio arm: {name}")),
        };
        let observed = Summary::from_audio(audio, if pair { 2 } else { 1 })?;
        let refs = if pair {
            &mut self.paired
        } else {
            &mut self.single
        };
        if let Some(slot) = control {
            if refs[slot].is_some() {
                return Err(format!("{name}: duplicate audio control"));
            }
            refs[slot] = Some(observed);
            return Ok(None);
        }
        let [Some(closed), Some(floating)] = refs else {
            return Err(format!("{name}: missing audio controls"));
        };
        let mut failures = Vec::new();
        let p99_exceeded = u128::from(observed.p99) * 10 > u128::from(closed.p99) * 11;
        if p99_exceeded {
            failures.push(format!("{name}: callback p99 > closed + 10%"));
        }
        if observed.late > closed.late.min(floating.late) {
            failures.push(format!("{name}: added deadline misses"));
        }
        for (i, leg) in observed.losses.iter().enumerate() {
            for (k, field) in ["Missing", "SubmitDropped"].iter().enumerate() {
                if leg[k] > closed.losses[i][k].min(floating.losses[i][k]) {
                    failures.push(format!("{name}: route {i} added {field}"));
                }
            }
        }
        if failures.is_empty() {
            return Ok(None);
        }
        if self.resize_p99_continue && name == "resize" && p99_exceeded && failures.len() == 1 {
            let limit = u64::try_from(u128::from(closed.p99) * 11 / 10).unwrap_or(u64::MAX);
            return Ok(Some(Continuation {
                observed_p99: observed.p99,
                closed_p99: closed.p99,
                limit_p99: limit,
                failure: failures.remove(0),
            }));
        }
        Err(failures.remove(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_ceiling_is_separate_from_comparison_windows() {
        assert!(Window::new(240, 256, 10_000_000).is_err());
        let w = Window::for_popup_operator(256, 10_000_000).unwrap();
        assert_eq!(w.capacity, 45_188);
        assert!(!w.covered(11_520_000, 0, 2_399_999_999));
        assert!(w.covered(11_520_000, 0, 2_400_000_000));
    }

    #[test]
    fn frame_quota_is_not_elapsed_time_and_the_tail_is_bounded() {
        let w = Window::new(60, 480, 10_000_000).unwrap();
        let t = 1_200_000;
        assert_eq!(w.capacity, 6100);
        assert!(!w.covered(6000 * 480, t, t + 599_900_757));
        assert!(!w.covered(6001 * 480, t, t + 599_999_999));
        assert!(w.covered(6002 * 480, t, t + 600_099_999));
        assert!(!w.covered(5999 * 480, t, t + 600_000_000));
        assert!(w.covered(6000 * 480, t, t + 600_000_000));
        assert!(!w.covered(6000 * 480, t, t - 1));
        assert!(Window::new(1800, 480, u64::MAX).is_err());
        assert!(Window::new(60, 0, 10_000_000).is_err());
        let soak = Window::new(1800, 256, 10_000_000).unwrap();
        assert_eq!(soak.capacity, 337_688);
        assert!(!soak.covered(86_400_000, 0, 17_999_100_000));
        assert!(soak.covered(86_400_000 + 18 * 256, 0, 18_000_060_000));
    }

    #[test]
    fn two_distinct_balanced_outputs_detect_wrong_leg_silence_and_stale_sequences() {
        for frames in [256, 257, 441, 480, 512] {
            for sibling in [false, true] {
                for block in [WARMUP, WARMUP + 337_687] {
                    let level = token(sibling, block - 2);
                    assert!(level.abs() < 0.002);
                    let left = (0..frames)
                        .map(|i| sample(level, frames, i))
                        .collect::<Vec<_>>();
                    let mut right = left.iter().map(|v| -v).collect::<Vec<_>>();
                    assert_eq!(left.iter().map(|x| f64::from(*x)).sum::<f64>().to_bits(), 0);
                    assert!(matches(sibling, block, &left, &right));
                    assert!(!matches(!sibling, block, &left, &right));
                    assert!(!matches(sibling, block + 1, &left, &right));
                    right[frames / 2] = 0.0;
                    assert!(!matches(sibling, block, &left, &right));
                    right.fill(0.0);
                    assert!(!matches(sibling, block, &right, &right));
                }
            }
        }
    }

    #[test]
    fn mixed_monitor_is_neither_silent_nor_full_scale() {
        for n in 256..=512 {
            for block in [WARMUP, WARMUP + 337_687] {
                let mix = (0..n)
                    .map(|i| sample(token(false, block), n, i) + sample(token(true, block), n, i));
                let peak = mix.map(f32::abs).fold(0.0, f32::max);
                assert!(peak > 0.0 && peak < 0.0039);
            }
        }
    }

    #[test]
    fn device_deadlines_anchor_once_without_adding_period_roundoff() {
        assert_eq!(stamp(30_000_000, 3_579_545), Some(10_738_635));
        assert_eq!(deadline(77, 512, 77, 77, 48_000, 10_000_000), Some(106_744));
        assert_eq!(
            deadline(77, 86_400_000, 77, 77, 48_000, 3_579_545),
            Some(6_443_181_077)
        );
        assert_eq!(deadline(0, 1, 0, u64::MAX, 48_000, 10_000_000), None);
        assert_eq!(deadline(100, 512, 99, 77, 48_000, 10_000_000), None);
        assert_eq!(deadline(0, 512, 0, 77, 0, 10_000_000), None);
        assert_eq!(deadline(0, 512, 0, 77, 48_000, 0), None);
        assert_eq!(
            deadline(0, 480, 481, 10_000, 48_000, 10_000_000),
            Some(9_792)
        );
        // Unit need not be frames. A 50 ppm slow clock after 30 min
        // is not a 90 ms miss when the current audio position is on time.
        let pos = 1_000 + (86_400_000 - 480) * 8;
        assert_eq!(
            deadline(1_000, 86_400_000, pos, 18_000_800_000, 384_000, 10_000_000),
            Some(18_000_900_000)
        );
        assert_eq!(stamp(u64::MAX, u64::MAX), None);
    }

    #[test]
    fn budget_rejects_cross_cardinality_and_stricter_control_violations() {
        use serde_json::json;
        let leg = json!({"Observed":100,"Missing":0,"SubmitDropped":0});
        let mut single = json!({"complete":true,"sample_count":100,"acquisition":{
            "callback_ticks":{"n":100,"p99":100},"late":0,"legs":[leg]}});
        let mut b = Budget::default();
        assert!(b.observe("composed", &single).is_err());
        assert!(b.observe("closed2", &single).is_err());
        assert!(b.observe("closed", &single).unwrap().is_none());
        assert!(b.observe("closed", &single).is_err());
        single["acquisition"]["late"] = json!(1);
        assert!(b.observe("floating", &single).unwrap().is_none());
        assert!(b.observe("composed", &single).is_err());
        single["acquisition"]["late"] = json!(0);
        single["acquisition"]["callback_ticks"]["p99"] = json!(110);
        assert!(b.observe("resize", &single).unwrap().is_none());
        single["acquisition"]["callback_ticks"]["p99"] = json!(111);
        assert!(b.observe("keys", &single).is_err());

        let mut pair = single;
        pair["acquisition"]["legs"] = json!([leg, leg]);
        assert!(b.observe("pair", &pair).is_err());
        assert!(b.observe("closed2", &pair).unwrap().is_none());
        assert!(b.observe("floating2", &pair).unwrap().is_none());
        assert!(b.observe("pair", &pair).unwrap().is_none());
        for field in ["Missing", "SubmitDropped"] {
            let mut bad = pair.clone();
            bad["acquisition"]["legs"][1]["Observed"] = json!(99);
            bad["acquisition"]["legs"][1][field] = json!(1);
            assert!(b.observe("pair", &bad).unwrap_err().contains(field));
        }
        pair["complete"] = json!(false);
        assert!(b.observe("pair", &pair).is_err());
    }

    #[test]
    fn resize_p99_continue_applies_only_to_an_isolated_resize_excess() {
        use serde_json::json;
        let leg = json!({"Observed":100,"Missing":0,"SubmitDropped":0});
        let audio = || {
            json!({"complete":true,"sample_count":100,"acquisition":{
                "callback_ticks":{"n":100,"p99":100},"late":0,"legs":[leg]}})
        };
        let controls = |b: &mut Budget| {
            assert!(b.observe("closed", &audio()).unwrap().is_none());
            assert!(b.observe("floating", &audio()).unwrap().is_none());
        };
        let mut excess = audio();
        excess["acquisition"]["callback_ticks"]["p99"] = json!(111);

        let mut locked = Budget::default();
        controls(&mut locked);
        assert!(locked.observe("resize", &excess).is_err());

        let mut b = Budget::with_resize_p99_continue(true);
        controls(&mut b);
        let continuation = b
            .observe("resize", &excess)
            .unwrap()
            .expect("isolated resize p99 continuation");
        let evidence = continuation.evidence();
        assert_eq!(evidence["opt_in"], "RVF_C4_RESIZE_P99_CONTINUE=1");
        assert_eq!(evidence["observed_p99_ticks"], 111);
        assert_eq!(evidence["closed_p99_ticks"], 100);
        assert_eq!(evidence["limit_p99_ticks"], 110);
        assert_eq!(
            evidence["waived_stop_conditions"][0],
            "resize: callback p99 > closed + 10%"
        );
        assert!(b.observe("keys", &excess).is_err());

        let mut late = excess.clone();
        late["acquisition"]["late"] = json!(1);
        assert!(b.observe("resize", &late).is_err());
        for field in ["Missing", "SubmitDropped"] {
            let mut loss = excess.clone();
            loss["acquisition"]["legs"][0]["Observed"] = json!(99);
            loss["acquisition"]["legs"][0][field] = json!(1);
            assert!(b.observe("resize", &loss).is_err());
        }
    }
}

#[cfg(test)]
#[test]
fn isolation_polarity_and_ordinal_separate_original_replacement_and_survivor() {
    // The live runner uses a two-block lookahead; test actual PCM with
    // three windows and both negotiated 256/512-frame extremes.
    for n in [256, 480, 512] {
        for block in [8, 42, 150] {
            let windows = [
                (false, block),
                (true, 48_000 + block),
                (true, 96_000 + block),
            ];
            for (kind, source) in windows {
                let left: Vec<_> = (0..n)
                    .map(|i| sample(token(kind, source - 2), n, i))
                    .collect();
                let right: Vec<_> = left.iter().map(|v| -v).collect();
                for (other, ordinal) in windows {
                    assert_eq!(
                        matches(other, ordinal, &left, &right),
                        (kind, source) == (other, ordinal)
                    );
                }
                assert!(!matches(kind, source + 1, &left, &right));
                assert!(left.iter().all(|n| n.abs() < 0.005));
            }
        }
    }
}
