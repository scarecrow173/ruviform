//! Opt-in, non-RT proof for carrying an unchanged signal delay across a
//! generation. A raw arena index or matching geometry is not an identity.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Weak;

use ruviform_graph::{Connection, ConnectionId, GraphSpec, NodeId, NodeSpec, PortId, PortSpec};
use ruviform_media_core::{ClockDomainId, ClockEpochId};

use super::compile::{
    AudioFeedbackOptions, CompileError, CompiledPlan, InstalledInfo, PreparedPlan,
};
use super::runtime::SharedStatus;

/// Caller-owned semantic identities for a graph publication. Keys must be
/// nonzero and unique within each namespace; they identify stable logical
/// owners, not hashes of generation-local IDs. The caller must change a
/// key whenever the underlying stream/owner/port/connection changes.
///
/// The initial publication uses an empty `retain` set to establish
/// provenance while keeping ordinary zero-history initialization. A later
/// publication explicitly names the candidate connections whose delay
/// history must continue. Unnamed rings are always cleared. All identities
/// refer to the supplied validated graph, and every node, port and
/// connection must have exactly one key.
///
/// `owner` identifies the caller's graph/stream lifetime; `clock_epoch`
/// identifies its continuous time domain. Neither may silently be reused
/// for a different owner or discontinuity. Clocked RT processing still
/// clears history on a real seek/wrap/epoch change, independently of the
/// caller's intent.
#[derive(Clone, Debug)]
pub struct DelayContinuityIntent {
    /// Stable graph/stream owner (nonzero).
    pub owner: u64,
    /// Caller-attested clock epoch.
    pub clock_epoch: u64,
    /// Logical node identities, independent of builder-issued IDs.
    pub nodes: BTreeMap<NodeId, u64>,
    /// Logical port identities, independent of builder-issued IDs.
    pub ports: BTreeMap<PortId, u64>,
    /// Logical connection identities, independent of builder-issued IDs.
    pub connections: BTreeMap<ConnectionId, u64>,
    /// Connections whose positive delay history must be retained.
    pub retain: BTreeSet<ConnectionId>,
}

/// A compile result pinned to its originating runtime and prior
/// publication. Its wiring and semantic proof cannot be modified by the
/// caller between validation and transactional publication.
pub struct ContinuityCompiledPlan {
    pub(super) compiled: CompiledPlan,
    pub(super) provenance: ContinuityProvenance,
    pub(super) runtime: Weak<SharedStatus>,
    pub(super) previous_generation: u64,
}

impl ContinuityCompiledPlan {
    /// Candidate generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.compiled.plan.generation
    }

    /// Prior published generation that this compile observed.
    #[must_use]
    pub const fn previous_generation(&self) -> u64 {
        self.previous_generation
    }

    /// Read-only candidate wiring for the caller's independent validation.
    #[must_use]
    pub const fn plan(&self) -> &PreparedPlan {
        &self.compiled.plan
    }
}

/// A requested continuation could not be proved. It is never silently
/// converted into a successful continuation; no precommit callback runs.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DelayContinuityError {
    /// Candidate belongs to a different runtime.
    ForeignRuntime,
    /// Candidate was prepared against an older publication.
    PreviousGenerationChanged {
        /// Pinned generation.
        expected: u64,
        /// Current published generation.
        actual: u64,
    },
    /// Previous publication did not establish an explicit provenance.
    NoPreviousProof,
    /// Caller owner or clock epoch changed.
    ScopeChanged,
    /// A requested connection has no positive ring on one side.
    NoDelay {
        /// Requested connection.
        connection: ConnectionId,
    },
    /// Retained for source compatibility with the original same-slot contract.
    /// Verified arena relocations no longer return this error.
    RingMoved {
        /// Requested connection.
        connection: ConnectionId,
    },
    /// The proved ring assignment is not an injective in-bounds mapping.
    InvalidPlacement,
    /// Identity, geometry, delay, processor or upstream structure changed.
    SignalChanged {
        /// Requested connection.
        connection: ConnectionId,
    },
    /// A required upstream positive delay was not explicitly retained.
    UpstreamNotRetained {
        /// Requested connection whose source depends on this ring.
        connection: ConnectionId,
        /// Unrequested upstream connection.
        upstream: ConnectionId,
    },
}

impl core::fmt::Display for DelayContinuityError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ForeignRuntime => f.write_str("delay continuation belongs to another runtime"),
            Self::PreviousGenerationChanged { expected, actual } => write!(
                f,
                "delay continuation pinned generation {expected}, current is {actual}"
            ),
            Self::NoPreviousProof => f.write_str("previous delay continuity proof is absent"),
            Self::ScopeChanged => f.write_str("delay continuity owner or clock epoch changed"),
            Self::NoDelay { connection } => {
                write!(
                    f,
                    "connection {connection} has no positive delay on both plans"
                )
            }
            Self::RingMoved { connection } => {
                write!(f, "connection {connection} changed delay arena slot")
            }
            Self::InvalidPlacement => f.write_str("invalid delay continuity ring placement"),
            Self::SignalChanged { connection } => {
                write!(
                    f,
                    "connection {connection} no longer has identical signal lineage"
                )
            }
            Self::UpstreamNotRetained {
                connection,
                upstream,
            } => write!(
                f,
                "connection {connection} requires upstream delay {upstream} to continue"
            ),
        }
    }
}

impl core::error::Error for DelayContinuityError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EdgeDelayBinding {
    line: Option<usize>,
    frames: u32,
}

pub(super) struct ContinuityProvenance {
    graph: GraphSpec,
    intent: DelayContinuityIntent,
    audio_bindings: BTreeMap<ConnectionId, EdgeDelayBinding>,
    feedback_clock: Option<(ClockDomainId, ClockEpochId)>,
}

fn complete_unique_keys<K: Ord>(
    declared: &BTreeMap<K, u64>,
    expected: impl Iterator<Item = K>,
) -> bool {
    let ids: BTreeSet<_> = expected.collect();
    let keys: BTreeSet<_> = declared.values().copied().collect();
    ids.len() == declared.len()
        && declared.keys().all(|id| ids.contains(id))
        && keys.len() == declared.len()
        && !keys.contains(&0)
}

fn invalid(reason: &'static str) -> CompileError {
    CompileError::Inconsistent { reason }
}

impl ContinuityProvenance {
    pub(super) fn new(
        graph: &GraphSpec,
        plan: &PreparedPlan,
        intent: DelayContinuityIntent,
        feedback: Option<&AudioFeedbackOptions>,
    ) -> Result<Self, CompileError> {
        if intent.owner == 0
            || !complete_unique_keys(&intent.nodes, graph.nodes().iter().map(NodeSpec::id))
            || !complete_unique_keys(
                &intent.ports,
                graph
                    .nodes()
                    .iter()
                    .flat_map(|n| n.ports().iter().map(PortSpec::id)),
            )
            || !complete_unique_keys(
                &intent.connections,
                graph.connections().iter().map(Connection::id),
            )
            || !intent
                .retain
                .iter()
                .all(|id| intent.connections.contains_key(id))
        {
            return Err(invalid(
                "incomplete, duplicate or invalid delay continuity identities",
            ));
        }
        // The compiler constructs each input binding in connection
        // declaration order. Resolve the connection here, not by a caller's
        // ring number or a producer slot (both are generation-local).
        let mut audio_bindings = BTreeMap::new();
        for node in &plan.schedule {
            for input in &node.inputs {
                let edges: Vec<_> = graph
                    .connections()
                    .iter()
                    .filter(|edge| edge.to().port == input.port)
                    .collect();
                if edges.len() != input.edges.len() {
                    return Err(invalid("delay provenance does not match compiled input"));
                }
                for (connection, binding) in edges.into_iter().zip(&input.edges) {
                    let value = EdgeDelayBinding {
                        line: binding.delay_line,
                        frames: binding.delay_frames,
                    };
                    if audio_bindings.insert(connection.id(), value).is_some() {
                        return Err(invalid("duplicate compiled delay provenance"));
                    }
                }
            }
        }
        Ok(Self {
            graph: graph.clone(),
            intent,
            audio_bindings,
            feedback_clock: feedback.map(|options| (options.clock, options.epoch)),
        })
    }

    pub(super) fn retained_lines(
        &self,
        previous: Option<&Self>,
        previous_plan: &PreparedPlan,
        candidate: &CompiledPlan,
        registry: &BTreeMap<NodeId, InstalledInfo>,
    ) -> Result<DelayPlacement, DelayContinuityError> {
        if self.intent.retain.is_empty() {
            return Ok(DelayPlacement::default());
        }
        let previous = previous.ok_or(DelayContinuityError::NoPreviousProof)?;
        if previous.intent.owner != self.intent.owner
            || previous.intent.clock_epoch != self.intent.clock_epoch
            || previous.feedback_clock != self.feedback_clock
        {
            return Err(DelayContinuityError::ScopeChanged);
        }
        let comparison = ContinuityComparison {
            old: previous,
            new: self,
            old_plan: previous_plan,
            candidate,
            registry,
        };
        let moves = self
            .intent
            .retain
            .iter()
            .map(|id| comparison.validate_retained(*id))
            .collect::<Result<Vec<_>, _>>()?;
        DelayPlacement::new(
            moves,
            previous_plan.delays.len(),
            candidate.plan.delays.len(),
        )
    }

    fn connection(&self, id: ConnectionId) -> Option<&Connection> {
        self.graph.connections().iter().find(|edge| edge.id() == id)
    }
}

struct ContinuityComparison<'a> {
    old: &'a ContinuityProvenance,
    new: &'a ContinuityProvenance,
    old_plan: &'a PreparedPlan,
    candidate: &'a CompiledPlan,
    registry: &'a BTreeMap<NodeId, InstalledInfo>,
}

impl ContinuityComparison<'_> {
    fn validate_retained(&self, id: ConnectionId) -> Result<(usize, usize), DelayContinuityError> {
        let changed = || DelayContinuityError::SignalChanged { connection: id };
        let absent = || DelayContinuityError::NoDelay { connection: id };
        let old = self.old.connection(id).ok_or_else(changed)?;
        let new = self.new.connection(id).ok_or_else(changed)?;
        let old_binding = self.old.audio_bindings.get(&id).ok_or_else(absent)?;
        let new_binding = self.new.audio_bindings.get(&id).ok_or_else(absent)?;
        let (Some(old_line), Some(line)) = (old_binding.line, new_binding.line) else {
            return Err(absent());
        };
        let old_spec = self.old_plan.delays.get(old_line).ok_or_else(changed)?;
        let new_spec = self.candidate.plan.delays.get(line).ok_or_else(changed)?;
        if old_spec.channels != new_spec.channels
            || old_spec.delay == 0
            || old_spec.delay != new_spec.delay
            || self.old_plan.feedback.rings.get(old_line)
                != self.candidate.plan.feedback.rings.get(line)
            || !self.same_connection(old, new)
            || !self.same_node(new.to().node)
        {
            return Err(changed());
        }
        self.verify_upstream(id, new.from().node)?;
        Ok((old_line, line))
    }

    fn same_connection(&self, old: &Connection, new: &Connection) -> bool {
        old.id() == new.id()
            && self.old.intent.connections.get(&old.id())
                == self.new.intent.connections.get(&new.id())
            && old.from() == new.from()
            && old.to() == new.to()
            && old.delay() == new.delay()
            && old.channel_map() == new.channel_map()
            && self.same_delay_binding(old.id(), new.id())
    }

    fn same_delay_binding(&self, old: ConnectionId, new: ConnectionId) -> bool {
        match (
            self.old.audio_bindings.get(&old),
            self.new.audio_bindings.get(&new),
        ) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                // A slot number is a physical placement, not a signal
                // identity. Every positive upstream ring must itself be
                // explicitly retained and fully checked by validate_retained.
                a.frames == b.frames && a.line.is_some() == b.line.is_some()
            }
            _ => false,
        }
    }

    fn same_node(&self, node: NodeId) -> bool {
        let (Some(old), Some(new)) = (self.old.graph.node(node), self.new.graph.node(node)) else {
            return false;
        };
        let same_key = self.old.intent.nodes.get(&node) == self.new.intent.nodes.get(&node);
        if !same_key || old.kind() != new.kind() || old.ports().len() != new.ports().len() {
            return false;
        }
        if !old.ports().iter().zip(new.ports()).all(|(old, new)| {
            self.old.intent.ports.get(&old.id()) == self.new.intent.ports.get(&new.id())
                && same_port(old, new)
        }) {
            return false;
        }
        let (Some(a), Some(b)) = (
            self.old_plan
                .schedule
                .iter()
                .find(|entry| entry.node == node),
            self.candidate
                .plan
                .schedule
                .iter()
                .find(|entry| entry.node == node),
        ) else {
            return false;
        };
        if a.pslot != b.pslot || a.own_latency != b.own_latency {
            return false;
        }
        if self
            .old_plan
            .feedback
            .reports
            .iter()
            .find(|r| r.members.contains(&node))
            != self
                .candidate
                .plan
                .feedback
                .reports
                .iter()
                .find(|r| r.members.contains(&node))
        {
            return false;
        }
        let Some(slot) = a.pslot else {
            return !self.registry.contains_key(&node);
        };
        self.registry
            .get(&node)
            .is_some_and(|info| info.pslot == slot && info.latency == a.own_latency)
            && !self
                .candidate
                .installs
                .iter()
                .any(|entry| entry.node == node || entry.pslot == slot)
            && !self
                .candidate
                .removes
                .iter()
                .any(|&(removed, pslot)| removed == node || pslot == slot)
    }

    // Walk all incoming connections, including non-audio dependencies.
    // A visited set handles unchanged feedback SCCs; an upstream delay is
    // itself part of the continuation contract, not merely its geometry.
    fn verify_upstream(&self, id: ConnectionId, start: NodeId) -> Result<(), DelayContinuityError> {
        let changed = || DelayContinuityError::SignalChanged { connection: id };
        let mut pending = vec![start];
        let mut seen = BTreeSet::new();
        while let Some(node) = pending.pop() {
            if !seen.insert(node) {
                continue;
            }
            if !self.same_node(node) {
                return Err(changed());
            }
            let old: Vec<_> = self
                .old
                .graph
                .connections()
                .iter()
                .filter(|e| e.to().node == node)
                .collect();
            let new: Vec<_> = self
                .new
                .graph
                .connections()
                .iter()
                .filter(|e| e.to().node == node)
                .collect();
            if old.len() != new.len() {
                return Err(changed());
            }
            for (a, b) in old.into_iter().zip(new) {
                if !self.same_connection(a, b) {
                    return Err(changed());
                }
                let upstream = b.id();
                if self
                    .new
                    .audio_bindings
                    .get(&upstream)
                    .is_some_and(|binding| binding.line.is_some())
                    && !self.new.intent.retain.contains(&upstream)
                {
                    return Err(DelayContinuityError::UpstreamNotRetained {
                        connection: id,
                        upstream,
                    });
                }
                pending.push(b.from().node);
            }
        }
        Ok(())
    }
}

fn same_port(old: &PortSpec, new: &PortSpec) -> bool {
    old.id() == new.id()
        && old.owner() == new.owner()
        && old.direction() == new.direction()
        && old.role() == new.role()
        && old.format() == new.format()
        && old.multiplicity() == new.multiplicity()
        && old.capabilities() == new.capabilities()
        && old.availability() == new.availability()
        && old.activation() == new.activation()
}

/// Complete, checked placement prepared away from RT. Each pair is
/// (old index, new index); swaps implement all pairs simultaneously.
#[derive(Default)]
pub(super) struct DelayPlacement {
    pub(super) moves: Vec<(usize, usize)>,
    pub(super) swaps: Vec<(usize, usize)>,
}

impl DelayPlacement {
    fn new(
        moves: Vec<(usize, usize)>,
        old_len: usize,
        new_len: usize,
    ) -> Result<Self, DelayContinuityError> {
        let n = old_len.max(new_len);
        let mut used = vec![false; n];
        let mut desired = vec![None; n];
        for &(source, destination) in &moves {
            if source >= old_len
                || destination >= new_len
                || used[source]
                || desired[destination].is_some()
            {
                return Err(DelayContinuityError::InvalidPlacement);
            }
            used[source] = true;
            desired[destination] = Some(source);
        }
        // Complete the injection to a permutation. Unrequested new
        // rings will clear, regardless of which spare storage they get.
        let mut spare = used
            .iter()
            .enumerate()
            .filter(|&(_, occupied)| !occupied)
            .map(|(i, _)| i);
        let desired: Vec<_> = desired
            .into_iter()
            .map(|entry| {
                entry
                    .or_else(|| spare.next())
                    .ok_or(DelayContinuityError::InvalidPlacement)
            })
            .collect::<Result<_, _>>()?;
        let mut source_at: Vec<_> = (0..n).collect();
        let mut position = source_at.clone();
        let mut swaps = Vec::new();
        for (destination, source) in desired.into_iter().enumerate() {
            let current = position[source];
            if current != destination {
                let displaced = source_at[destination];
                source_at.swap(current, destination);
                position[source] = destination;
                position[displaced] = current;
                swaps.push((current, destination));
            }
        }
        Ok(Self { moves, swaps })
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn relocation_validates_partial_injection_and_completes_cycles() {
        // Two disjoint cycles, a 3-cycle and a 2-cycle, plus an
        // independent move into an unused slot. Distinguishable
        // histories make overwriting even one old slot detectable.
        let moves = vec![(0, 1), (1, 2), (2, 0), (3, 4), (4, 3), (5, 6)];
        let placement = DelayPlacement::new(moves.clone(), 6, 7).unwrap();
        let mut histories = [11, 22, 33, 44, 55, 66, 77];
        for &(a, b) in &placement.swaps {
            histories.swap(a, b);
        }
        assert_eq!(histories, [33, 11, 22, 55, 44, 77, 66]);
        assert_eq!(placement.moves, moves);
        assert_eq!(placement.swaps.len(), 4);

        for invalid in [
            vec![(6, 0)],
            vec![(0, 7)],
            vec![(0, 0), (0, 1)],
            vec![(0, 0), (1, 0)],
        ] {
            assert!(matches!(
                DelayPlacement::new(invalid, 6, 7),
                Err(DelayContinuityError::InvalidPlacement)
            ));
        }
    }
}
