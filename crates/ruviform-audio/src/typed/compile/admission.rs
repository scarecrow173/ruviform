//! Admission and collapsed latency for a fixed-clock, single-pass audio loop.
use super::{CompileError, CompilerConfig, Install};
use crate::typed::{
    FeedbackContract, FeedbackPlan, FeedbackResourceBudget, FeedbackRingSpec, GainBound,
    LoopAssessment, LoopAssessmentOutcome, LoopAssessor, LoopLatency,
};
use ruviform_graph::{
    EdgeDelay, FeedbackCapabilities, FeedbackClass, GraphSpec, NodeId, PortFormat, SignalDomain,
    ValidatedGraph,
};
use ruviform_media_core::{ClockDomainId, ClockEpochId};
use std::collections::BTreeMap;

/// A group declaration names actual members, not a potentially stale SCC index.
#[derive(Clone, Debug)]
pub struct AudioLoopDeclaration {
    pub members: Vec<NodeId>,
    pub epoch: ClockEpochId,
    pub latency: LoopLatency,
}

/// Explicit opt-in. Group declarations follow validated SCC order.
/// Logical payload counts D+M samples per channel per explicit line.
/// The separate runtime arena is dimensioned by the compiler configuration.
#[derive(Clone, Debug)]
pub struct AudioFeedbackOptions {
    pub capabilities: FeedbackCapabilities,
    pub budget: FeedbackResourceBudget,
    pub max_payload_bytes: usize,
    pub clock: ClockDomainId,
    pub epoch: ClockEpochId,
    pub groups: Vec<AudioLoopDeclaration>,
}

pub(super) fn invalid(reason: &'static str) -> CompileError {
    CompileError::Inconsistent { reason }
}

fn check_edges(
    graph: &ValidatedGraph,
    config: &CompilerConfig,
    options: &AudioFeedbackOptions,
) -> Result<(), CompileError> {
    if options.clock != ClockDomainId::SAMPLE_CLOCK
        || options.groups.is_empty()
        || options.groups.len() != graph.feedback_sccs().len()
    {
        return Err(invalid("missing sample-clock SCC declarations"));
    }
    if options.budget.max_loop_passes == 0
        || options.budget.max_segments == 0
        || config.max_frames == 0
    {
        return Err(invalid("feedback requires one pass and one segment"));
    }
    let mut remaining = options.max_payload_bytes;
    let mut rate = None;
    for node in graph.spec().nodes() {
        for port in node.ports() {
            let PortFormat::Audio(format) = port.format() else {
                return Err(invalid("mixed feedback domains unsupported"));
            };
            if rate
                .replace(format.sample_rate)
                .is_some_and(|old| old != format.sample_rate)
                || format.sample_format != ruviform_audio_core::SampleFormat::F32
                || format.layout.channels() as usize > config.max_channels
            {
                return Err(invalid("feedback format exceeds runtime geometry"));
            }
        }
    }
    for conn in graph.spec().connections() {
        if conn.delay() == EdgeDelay::Zero {
            continue;
        }
        let EdgeDelay::Explicit(amount) = conn.delay() else {
            return Err(invalid("unquantified feedback delay"));
        };
        if !graph.feedback_sccs().iter().any(|scc| {
            scc.members.contains(&conn.from().node) && scc.members.contains(&conn.to().node)
        }) {
            return Err(invalid("explicit edge outside an audio feedback SCC"));
        }
        if amount.quanta() > u64::from(config.max_delay_frames) {
            return Err(invalid("feedback delay exceeds physical arena"));
        }
        let Some(PortFormat::Audio(format)) = graph
            .spec()
            .port(conn.to().port)
            .map(ruviform_graph::PortSpec::format)
        else {
            return Err(invalid("missing feedback port"));
        };
        let bytes = usize::try_from(amount.quanta())
            .ok()
            .and_then(|d| d.checked_add(config.max_frames))
            .and_then(|n| n.checked_mul(format.layout.channels() as usize))
            .and_then(|n| n.checked_mul(size_of::<f32>()))
            .ok_or_else(|| invalid("feedback byte count overflow"))?;
        remaining = remaining
            .checked_sub(bytes)
            .ok_or_else(|| invalid("feedback payload limit"))?;
    }
    Ok(())
}

pub(super) fn admit(
    graph: &ValidatedGraph,
    config: &CompilerConfig,
    options: &AudioFeedbackOptions,
    installs: &[Install],
    mirror: &BTreeMap<NodeId, FeedbackContract>,
) -> Result<FeedbackPlan, CompileError> {
    check_edges(graph, config, options)?;
    let assessor = LoopAssessor::new(
        options.capabilities.clone(),
        options.budget,
        config.max_frames as u64,
    );
    let outcome = assessor.assess(graph, |node| {
        installs
            .iter()
            .find(|i| i.node == node)
            .map(|i| i.processor.feedback_contract())
            .or_else(|| mirror.get(&node).copied())
            .unwrap_or(FeedbackContract::UNSPECIFIED)
    });
    let LoopAssessmentOutcome::Assessed { assessments } = outcome else {
        return Err(invalid("feedback resource budget"));
    };
    let mut reports = vec![];
    for (assessment, group) in assessments.into_iter().zip(&options.groups) {
        let mut report = match assessment {
            LoopAssessment::Stable { report } => report,
            LoopAssessment::Unsupported { reason } => return Err(invalid(reason)),
            LoopAssessment::ResourceBudgetExceeded { .. } => {
                return Err(invalid("feedback ring budget"));
            }
            LoopAssessment::RequiresUserDecision { .. } => {
                return Err(invalid("feedback stability or clipping not verified"));
            }
        };
        if report.class != FeedbackClass::DspFeedback
            || report.domain != SignalDomain::Audio
            || report.members != group.members
            || group.epoch != options.epoch
            || !matches!(group.latency, LoopLatency::Declared { .. })
        {
            return Err(invalid("stale or undetermined audio SCC declaration"));
        }
        if !matches!(report.gain,GainBound::Bounded{bound} if bound<1.) {
            return Err(invalid("feedback loop gain is not contractive"));
        }
        // The product bound is valid only for a single cycle with no
        // channel duplication. External fan-in is not a feedback path.
        for &node in &report.members {
            let mut edges = graph.spec().connections().iter().filter(|edge| {
                edge.to().node == node && report.members.contains(&edge.from().node)
            });
            let edge = edges.next().ok_or_else(|| invalid("missing cycle edge"))?;
            if edges.next().is_some() {
                return Err(invalid(
                    "branched feedback SCC requires a stronger stability proof",
                ));
            }
            if let Some(map) = edge.channel_map() {
                let mut src = std::collections::BTreeSet::new();
                let mut dst = std::collections::BTreeSet::new();
                if !map
                    .entries
                    .iter()
                    .all(|&(a, b)| src.insert(a) && dst.insert(b))
                {
                    return Err(invalid("feedback map can amplify"));
                }
            }
        }
        report.latency = group.latency;
        reports.push(report);
    }
    let rings = FeedbackRingSpec::closing(graph, config.max_frames as u64)
        .map_err(|_| invalid("invalid closing feedback capacity"))?;
    Ok(FeedbackPlan { reports, rings })
}

/// A group shares one external input latency and contributes its declaration once.
/// Loop signal delay is never a second PDC contribution.
pub(super) fn accumulate(
    spec: &GraphSpec,
    feedback: &FeedbackPlan,
    order: &[super::ScheduledNode],
    own: &BTreeMap<NodeId, u32>,
) -> Result<BTreeMap<NodeId, u32>, CompileError> {
    let mut accum = BTreeMap::new();
    for node in order {
        let group = feedback
            .reports
            .iter()
            .find(|r| r.members.contains(&node.node));
        let members = group.map_or(std::slice::from_ref(&node.node), |r| r.members.as_slice());
        if accum.contains_key(&node.node) {
            continue;
        }
        let mut parent = 0u32;
        for edge in spec.connections() {
            if members.contains(&edge.to().node) && !members.contains(&edge.from().node) {
                parent = parent.max(
                    *accum
                        .get(&edge.from().node)
                        .ok_or_else(|| invalid("invalid condensed order"))?,
                );
            }
        }
        let contribution = match group.map(|g| g.latency) {
            None => own[&node.node],
            Some(LoopLatency::Declared { frames }) => frames,
            _ => return Err(invalid("missing SCC latency")),
        };
        let total = parent
            .checked_add(contribution)
            .ok_or_else(|| invalid("feedback PDC overflow"))?;
        for member in members {
            accum.insert(*member, total);
        }
    }
    Ok(accum)
}
