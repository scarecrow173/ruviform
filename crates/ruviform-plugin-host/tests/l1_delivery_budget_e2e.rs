//! rf#1132 L1 delivery-budget oracle。host-side・test-local の判定であり、
//! worker の独立 PCM 変換 `out = in * 0.5` を oracle として使う。

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::ops::Range;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    EventList, HostError, HostInput, HostOutput, LifecycleState, PluginDescriptor, ProcessConfig,
    ProcessResult,
};
use ruviform_plugin_host::{
    EndpointBounds, EndpointProcessOutcome, HostCommand, HostReply, OutOfProcessSpec,
    PluginEndpoint, PluginHandle, PluginHost, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability,
};

const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};
const FRAMES: usize = 512;
const FRAMES_U32: u32 = 512;
const LOOKAHEAD_BLOCKS: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeliveryGap {
    SubmitDropped,
    Missing,
    Rejected,
    Mismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BudgetObservation {
    Delivered,
    Deficit(DeliveryGap),
    Warmup,
    Unsupported,
}

#[derive(Clone, Debug)]
struct DeliveryBudget {
    warmup_blocks: u64,
    lookahead_blocks: u64,
    measurement_window: Range<u64>,
    allowed_deficit: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DeliveryTally {
    opportunities: u64,
    delivered: u64,
    submit_dropped: u64,
    missing: u64,
    rejected: u64,
    mismatch: u64,
    unsupported: u64,
}

impl DeliveryTally {
    const fn deficits(self) -> u64 {
        self.submit_dropped + self.missing + self.rejected + self.mismatch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeliveryAttribution {
    None,
    Backpressure,
    LateDiscard,
    Starvation,
    Rejected,
    Mismatch,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeliveryVerdict {
    Pass,
    Fail,
    NotRun,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeliveryAssessment {
    verdict: DeliveryVerdict,
    attribution: DeliveryAttribution,
    tally: DeliveryTally,
}

fn attribute(tally: DeliveryTally, allowed_deficit: u64) -> DeliveryAttribution {
    let serious_classes = u64::from(tally.rejected > 0) + u64::from(tally.mismatch > 0);
    if serious_classes > 0 {
        if serious_classes > 1 || tally.missing > 0 || tally.submit_dropped > 0 {
            return DeliveryAttribution::Mixed;
        }
        return if tally.rejected > 0 {
            DeliveryAttribution::Rejected
        } else {
            DeliveryAttribution::Mismatch
        };
    }
    if tally.missing > allowed_deficit {
        return DeliveryAttribution::Starvation;
    }
    match (tally.submit_dropped > 0, tally.missing > 0) {
        (true, true) => DeliveryAttribution::Mixed,
        (true, false) => DeliveryAttribution::Backpressure,
        (false, true) => DeliveryAttribution::LateDiscard,
        (false, false) => DeliveryAttribution::None,
    }
}

/// 固定 cadence の measurement window 内 ordinal は、それぞれちょうど 1 回
/// 観測される必要がある。coverage 不足は `NotRun`、duplicate または分類不能な
/// coverage は `Unsupported` であり、Pass へ畳み込まない。
fn assess_delivery_budget(
    budget: &DeliveryBudget,
    observations: &[(u64, BudgetObservation)],
) -> DeliveryAssessment {
    if budget.lookahead_blocks == 0 || budget.measurement_window.start < budget.warmup_blocks {
        return DeliveryAssessment {
            verdict: DeliveryVerdict::Unsupported,
            attribution: DeliveryAttribution::None,
            tally: DeliveryTally::default(),
        };
    }
    let mut seen = BTreeMap::new();
    let mut duplicate = false;
    for &(call, observation) in observations {
        if budget.measurement_window.contains(&call) && seen.insert(call, observation).is_some() {
            duplicate = true;
        }
    }
    if duplicate {
        return DeliveryAssessment {
            verdict: DeliveryVerdict::Unsupported,
            attribution: DeliveryAttribution::None,
            tally: DeliveryTally::default(),
        };
    }
    let expected = budget.measurement_window.end - budget.measurement_window.start;
    if seen.len() as u64 != expected {
        return DeliveryAssessment {
            verdict: DeliveryVerdict::NotRun,
            attribution: DeliveryAttribution::None,
            tally: DeliveryTally::default(),
        };
    }

    let mut tally = DeliveryTally::default();
    for observation in seen.values() {
        tally.opportunities += 1;
        match observation {
            BudgetObservation::Delivered => tally.delivered += 1,
            BudgetObservation::Deficit(DeliveryGap::SubmitDropped) => {
                tally.submit_dropped += 1;
            }
            BudgetObservation::Deficit(DeliveryGap::Missing) => tally.missing += 1,
            BudgetObservation::Deficit(DeliveryGap::Rejected) => tally.rejected += 1,
            BudgetObservation::Deficit(DeliveryGap::Mismatch) => tally.mismatch += 1,
            BudgetObservation::Warmup | BudgetObservation::Unsupported => {
                tally.unsupported += 1;
            }
        }
    }
    let attribution = attribute(tally, budget.allowed_deficit);
    let verdict = if tally.unsupported > 0 {
        DeliveryVerdict::Unsupported
    } else if tally.deficits() <= budget.allowed_deficit {
        DeliveryVerdict::Pass
    } else {
        DeliveryVerdict::Fail
    };
    DeliveryAssessment {
        verdict,
        attribution,
        tally,
    }
}

fn classify_provenance(provenance: ProcessOutcomeProvenance) -> BudgetObservation {
    match provenance {
        ProcessOutcomeProvenance::Observed => BudgetObservation::Delivered,
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup) => {
            BudgetObservation::Warmup
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped) => {
            BudgetObservation::Deficit(DeliveryGap::SubmitDropped)
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing) => {
            BudgetObservation::Deficit(DeliveryGap::Missing)
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Rejected) => {
            BudgetObservation::Deficit(DeliveryGap::Rejected)
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch) => {
            BudgetObservation::Deficit(DeliveryGap::Mismatch)
        }
        _ => BudgetObservation::Unsupported,
    }
}

/// 固定 frame 長の `ProcessOutcomeReport.start`（物理 call position）を
/// source block start へ補正する。可変長 engine には call-index ledger が必要なので、
/// この oracle は捏造せず `None` を返す。
fn corrected_report_start(physical_start: u64, frames: u64, lookahead_blocks: u64) -> Option<u64> {
    if frames == 0 || !physical_start.is_multiple_of(frames) {
        return None;
    }
    let physical_call = physical_start / frames;
    physical_call
        .checked_sub(lookahead_blocks)
        .map(|source_call| source_call * frames)
}

fn worker_spec(args: &[&str]) -> OutOfProcessSpec {
    let mut spec = OutOfProcessSpec::new(
        WORKER_DESCRIPTOR,
        OsString::from(env!("CARGO_BIN_EXE_l1-test-worker")),
    );
    spec.args = args.iter().map(OsString::from).collect();
    spec
}

fn config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap()
}

fn instantiate(host: &mut PluginHost) -> PluginHandle {
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("unexpected reply");
    };
    handle
}

fn processing_host(args: &[&str]) -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(worker_spec(args)).unwrap();
    let handle = instantiate(&mut host);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    (host, handle)
}

/// 直列 control round-trip を 2 回行い、先行 doorbell を result channel へ
/// flush する。これは production pacing ではなく test の ordering barrier である。
fn pipeline_barrier(host: &mut PluginHost, handle: PluginHandle) {
    for _ in 0..2 {
        if let Err(error) = host.execute(HostCommand::SaveState { handle }) {
            panic!(
                "pipeline barrier failed: {error:?} — lifecycle {:?}, counters {:?}",
                host.lifecycle_state(handle),
                host.audio_counters(handle)
            );
        }
    }
}

fn endpoint_block(
    endpoint: &mut PluginEndpoint,
    input: &[f32],
    output: &mut [f32],
) -> Result<EndpointProcessOutcome, HostError> {
    let in_list = [input];
    let input_view = PlanarBufferView::new(&in_list).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut out_list = [&mut output[..]];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
    let mut outputs = [HostOutput(&mut output_view)];
    endpoint.process_with_provenance(
        &inputs,
        &mut outputs,
        EventList::empty(u32::try_from(input.len()).unwrap()),
        None,
    )
}

fn prepare_endpoint(host: &mut PluginHost, handle: PluginHandle) -> PluginEndpoint {
    host.prepare_endpoint(
        handle,
        EndpointBounds {
            max_frames: FRAMES_U32,
            channels: 1,
        },
    )
    .unwrap()
}

fn finish(host: &mut PluginHost, handle: PluginHandle, endpoint: PluginEndpoint) {
    drop(endpoint);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.lifecycle_state(handle), None);
}

/// wedged negative fixture の teardown。data plane hang 後は control command が
/// 完了しないため、host は child を kill し、定義済みの Failed 収束を観測してから
/// destroy する。
fn finish_failed(host: &mut PluginHost, handle: PluginHandle, endpoint: PluginEndpoint) {
    drop(endpoint);
    host.kill_child(handle).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.lifecycle_state(handle) != Some(LifecycleState::Failed) {
        assert!(Instant::now() < deadline, "instance never reached Failed");
        thread::sleep(Duration::from_millis(5));
    }
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.lifecycle_state(handle), None);
}

fn sample_eq(actual: f32, expected: f32) -> bool {
    actual.to_bits() == expected.to_bits()
}

#[test]
fn delivery_budget_oracle_distinguishes_backpressure_late_discard_and_starvation() {
    let budget = DeliveryBudget {
        warmup_blocks: LOOKAHEAD_BLOCKS,
        lookahead_blocks: LOOKAHEAD_BLOCKS,
        measurement_window: 2..12,
        allowed_deficit: 2,
    };
    let delivered = |range: Range<u64>| {
        range
            .map(|call| (call, BudgetObservation::Delivered))
            .collect::<Vec<_>>()
    };

    let mut backpressure = delivered(2..5);
    backpressure
        .extend((5..12).map(|call| (call, BudgetObservation::Deficit(DeliveryGap::SubmitDropped))));
    let assessment = assess_delivery_budget(&budget, &backpressure);
    assert_eq!(assessment.verdict, DeliveryVerdict::Fail);
    assert_eq!(assessment.attribution, DeliveryAttribution::Backpressure);
    assert_eq!(assessment.tally.missing, 0);

    let mut late = delivered(2..10);
    late.extend((10..12).map(|call| (call, BudgetObservation::Deficit(DeliveryGap::Missing))));
    let assessment = assess_delivery_budget(&budget, &late);
    assert_eq!(assessment.verdict, DeliveryVerdict::Pass);
    assert_eq!(assessment.attribution, DeliveryAttribution::LateDiscard);

    let starving = (2..12)
        .map(|call| (call, BudgetObservation::Deficit(DeliveryGap::Missing)))
        .collect::<Vec<_>>();
    let assessment = assess_delivery_budget(&budget, &starving);
    assert_eq!(assessment.verdict, DeliveryVerdict::Fail);
    assert_eq!(assessment.attribution, DeliveryAttribution::Starvation);

    for (gap, expected) in [
        (DeliveryGap::Rejected, DeliveryAttribution::Rejected),
        (DeliveryGap::Mismatch, DeliveryAttribution::Mismatch),
    ] {
        let observations = (2..12)
            .map(|call| (call, BudgetObservation::Deficit(gap)))
            .collect::<Vec<_>>();
        let assessment = assess_delivery_budget(&budget, &observations);
        assert_eq!(assessment.verdict, DeliveryVerdict::Fail);
        assert_eq!(assessment.attribution, expected);
    }

    let short = delivered(2..11);
    assert_eq!(
        assess_delivery_budget(&budget, &short).verdict,
        DeliveryVerdict::NotRun,
        "an incomplete measurement window is load/observation insufficiency"
    );

    let mut unsupported = delivered(2..11);
    unsupported.push((11, BudgetObservation::Unsupported));
    assert_eq!(
        assess_delivery_budget(&budget, &unsupported).verdict,
        DeliveryVerdict::Unsupported,
        "unclassifiable observability must not fold into Pass"
    );
}

#[test]
fn corrected_report_start_subtracts_lookahead_in_fixed_block_units() {
    assert_eq!(
        corrected_report_start(4 * u64::from(FRAMES_U32), u64::from(FRAMES_U32), 2),
        Some(2 * u64::from(FRAMES_U32))
    );
    assert_eq!(
        corrected_report_start(u64::from(FRAMES_U32), u64::from(FRAMES_U32), 2),
        None,
        "the warmup calls have no source block"
    );
    assert_eq!(
        corrected_report_start(17, u64::from(FRAMES_U32), 2),
        None,
        "unaligned physical positions are unsupported by the fixed-cadence oracle"
    );
}

/// deterministic positive fixture。barrier が scheduling luck を除き、
/// warmup 後の outcome はすべて `Observed`、PCM は独立 oracle
/// `0.5 × input[physical_call - lookahead]` に一致しなければならない。
#[test]
fn delivery_budget_observed_pcm_matches_independent_oracle() {
    let (mut host, handle) = processing_host(&[]);
    let mut endpoint = prepare_endpoint(&mut host, handle);
    let budget = DeliveryBudget {
        warmup_blocks: LOOKAHEAD_BLOCKS,
        lookahead_blocks: LOOKAHEAD_BLOCKS,
        measurement_window: 2..32,
        allowed_deficit: 0,
    };
    let mut inputs = Vec::new();
    let mut observations = Vec::new();

    for call in 0..32_u64 {
        let value = 0.2 + 0.01 * f32::from(u8::try_from(call % 16).unwrap() + 1);
        let input = vec![value; FRAMES];
        let mut output = vec![0.0_f32; FRAMES];
        pipeline_barrier(&mut host, handle);
        let outcome = endpoint_block(&mut endpoint, &input, &mut output).unwrap();
        assert_eq!(outcome.result, ProcessResult::CONTINUE);
        let observation = classify_provenance(outcome.provenance);
        observations.push((call, observation));
        if call < LOOKAHEAD_BLOCKS {
            assert_eq!(observation, BudgetObservation::Warmup);
            assert!(output.iter().all(|&sample| sample_eq(sample, 0.0)));
        } else {
            assert_eq!(observation, BudgetObservation::Delivered);
            let source_call = usize::try_from(call - LOOKAHEAD_BLOCKS).unwrap();
            let expected = 0.5 * inputs[source_call];
            assert!(
                output.iter().all(|&sample| sample_eq(sample, expected)),
                "physical call {call} must carry source block {source_call}: \
                 expected {expected}, got {}",
                output[0]
            );
            let physical_start = call * u64::from(FRAMES_U32);
            assert_eq!(
                corrected_report_start(physical_start, u64::from(FRAMES_U32), LOOKAHEAD_BLOCKS),
                Some(u64::try_from(source_call).unwrap() * u64::from(FRAMES_U32))
            );
        }
        inputs.push(value);
    }

    let assessment = assess_delivery_budget(&budget, &observations);
    assert_eq!(assessment.verdict, DeliveryVerdict::Pass);
    assert_eq!(assessment.attribution, DeliveryAttribution::None);
    assert_eq!(assessment.tally.delivered, 30);
    assert_eq!(assessment.tally.deficits(), 0);

    finish(&mut host, handle, endpoint);
}

/// hung-child negative fixture。初期 submit は完了せず、後続 submit は bounded
/// flow control に乗る。starvation attribution を駆動するのは `SubmitDropped` 数ではなく
/// missing 数である。
#[test]
fn delivery_budget_hung_child_is_starvation_not_backpressure() {
    // message 5 は StartProcessing。後続の BlockIn doorbell は読まれるが
    // 応答されないため、ここでは command barrier を使えない。
    let (mut host, handle) = processing_host(&["--hang-after-msgs=5"]);
    let mut endpoint = prepare_endpoint(&mut host, handle);
    let budget = DeliveryBudget {
        warmup_blocks: LOOKAHEAD_BLOCKS,
        lookahead_blocks: LOOKAHEAD_BLOCKS,
        measurement_window: 2..12,
        allowed_deficit: 2,
    };
    let input = vec![0.75_f32; FRAMES];
    let mut observations = Vec::new();

    for call in 0..12_u64 {
        let mut output = vec![1.0_f32; FRAMES];
        let outcome = endpoint_block(&mut endpoint, &input, &mut output).unwrap();
        assert_eq!(outcome.result, ProcessResult::CONTINUE);
        observations.push((call, classify_provenance(outcome.provenance)));
    }

    let assessment = assess_delivery_budget(&budget, &observations);
    assert_eq!(assessment.verdict, DeliveryVerdict::Fail);
    assert_eq!(assessment.attribution, DeliveryAttribution::Starvation);
    assert_eq!(assessment.tally.delivered, 0);
    assert_eq!(assessment.tally.missing, 3);
    assert!(assessment.tally.missing > budget.allowed_deficit);
    assert_eq!(
        assessment.tally.submit_dropped, 7,
        "the bounded ring should also exercise normal submit-side flow control"
    );

    finish_failed(&mut host, handle, endpoint);
}

/// controlled service-time knob は test-only の child load である。
/// deterministic barrier 下では、host は引き続き exact PCM を観測する。
#[test]
fn delivery_budget_controlled_service_time_still_matches_pcm_oracle() {
    let (mut host, handle) = processing_host(&["--block-service-ms=2"]);
    let mut endpoint = prepare_endpoint(&mut host, handle);
    let input = vec![0.64_f32; FRAMES];
    let mut delivered = 0_u64;

    for call in 0..8_u64 {
        let mut output = vec![0.0_f32; FRAMES];
        pipeline_barrier(&mut host, handle);
        let outcome = endpoint_block(&mut endpoint, &input, &mut output).unwrap();
        if call >= LOOKAHEAD_BLOCKS {
            assert!(matches!(
                outcome.provenance,
                ProcessOutcomeProvenance::Observed
            ));
            assert!(output.iter().all(|&sample| sample_eq(sample, 0.32)));
            delivered += 1;
        }
    }
    assert_eq!(delivered, 6);

    finish(&mut host, handle, endpoint);
}
