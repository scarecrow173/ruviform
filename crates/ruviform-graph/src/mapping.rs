//! Deterministic stable↔runtime mapping.
//!
//! Node runtime order is the **condensation-DAG schedule order**
//! (Issue #316): strongly connected components of the node-level
//! graph are topo-sorted with an ascending-representative
//! `NodeId` tie-break — bit-identical to plain Kahn order for DAG
//! specs — and each region's members are emitted contiguously in a
//! deterministic intra-region order driven by the region's internal
//! [`EdgeDelay::Zero`] edges in schedule-quantum-bound domains
//! ([`SignalDomain::Audio`] today), so every intra-region edge left
//! pointing backward *in a bound domain* is necessarily
//! delay-declared and can be honored by a delay line rather than a
//! same-quantum read. Edges in unbound domains impose no
//! same-quantum ordering constraint — their quantum is not yet
//! defined (see [`SCHEDULE_BOUND_DOMAINS`]).
//! Ports take insertion order over nodes→ports; connections take
//! insertion order.
//!
//! The order is a *schedule shape*, not an executable plan: bounded
//! feedback passes and delay-line execution remain the compiler's
//! separate gate (the typed audio compiler still rejects every
//! non-zero-delay edge).

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::{Connection, EdgeDelay, GraphSpec, NodeSpec, PortSpec};
use crate::ids::{
    ConnectionId, NodeId, PortId, RuntimeConnectionIndex, RuntimeNodeIndex, RuntimePortIndex,
};
use crate::port::SignalDomain;

/// Domains whose delay quantum is bound to the node schedule
/// quantum — only [`SignalDomain::Audio`] today. The typed audio
/// compiler executes audio blocks and its `LoopAssessor` marks
/// every non-Audio feedback SCC `Unsupported`; the design doc
/// leaves the Control/TimedEvent quantum basis undecided. A `Zero`
/// edge in an unbound domain therefore imposes no same-quantum
/// ordering constraint on [`StableHandleMap::node_order`] — its
/// intra-region honesty belongs to the domain contract that
/// eventually binds its quantum, not to this schedule shape.
const SCHEDULE_BOUND_DOMAINS: &[SignalDomain] = &[SignalDomain::Audio];

/// One condensation-DAG supernode — a maximal set of nodes mutually
/// reachable in the node-level graph (Issue #316).
///
/// [`StableHandleMap::regions`] partitions
/// [`StableHandleMap::node_order`]: concatenating every region's
/// [`Self::members`] reproduces the flat order, and each region's
/// members occupy one contiguous block of it.
///
/// Singleton regions are ordinary DAG nodes. A region with more
/// than one member is a cyclic structure — the node-level view of
/// the feedback SCCs [`crate::FeedbackValidator`] judges per domain
/// — which bounded feedback scheduling must treat as a unit. A
/// singleton carrying a self-edge is cyclic too; consumers detect
/// self-edges from the spec's connections.
#[derive(Clone, Debug)]
pub struct ScheduleRegion {
    /// Member nodes in intra-region schedule order — the sequence
    /// they occupy inside [`StableHandleMap::node_order`].
    pub members: Vec<NodeId>,
}

/// Where an edge sits in the condensation-DAG schedule under
/// block-quantized bounded scheduling (Issue #316 ADR
/// `issue-316-feedback-bounded-scheduling` D2) — the positional
/// fact every delay-quantum gate consumes.
///
/// The class is a pure schedule fact, independent of delay kind:
/// consumers apply it to `EdgeDelay::Explicit` quanta — `Forward`
/// edges honor any `DelayAmount` (sub-block included) through the
/// inline-feed delay-line mechanism, while `Closing` edges need
/// `quanta >=` the scheduling quantum and the post-producer feed
/// ring.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EdgeScheduleClass {
    /// Producer precedes consumer in
    /// [`StableHandleMap::node_order`] — the consumer's materialize
    /// observes the producer's current-quantum output.
    Forward,
    /// Producer does not precede consumer (self-loops included) —
    /// the consumer materializes before the producer's current
    /// output exists, so only already-fed history is readable.
    /// `Closing` occurs only inside a [`StableHandleMap::regions`]
    /// region: inter-region edges always run forward in
    /// condensation topological order.
    Closing,
}

/// Bidirectional map between stable logical IDs and deterministic
/// runtime indexes.
#[derive(Clone, Debug)]
pub struct StableHandleMap {
    node_order: Vec<NodeId>,
    regions: Vec<ScheduleRegion>,
    port_order: Vec<PortId>,
    conn_order: Vec<ConnectionId>,
    node_index: BTreeMap<NodeId, RuntimeNodeIndex>,
    port_index: BTreeMap<PortId, RuntimePortIndex>,
    conn_index: BTreeMap<ConnectionId, RuntimeConnectionIndex>,
}

impl StableHandleMap {
    /// Builds the mapping for a spec. Called by
    /// [`crate::ValidatedGraph`] after validation. The node order is
    /// the condensation-DAG schedule order: acyclic specs get the
    /// same Kahn order as always; specs admitted by
    /// [`crate::FeedbackValidator`] with quantified-delay feedback
    /// SCCs get each cyclic region emitted as one contiguous block
    /// in deterministic intra-region order driven by bound-domain
    /// zero-delay edges (see [`Self::regions`]). The order is
    /// deterministic and total but is **not** by itself an
    /// executable schedule — bounded feedback passes and
    /// delay-line execution are still unimplemented, and the typed
    /// audio compiler rejects non-zero-delay edges outright.
    pub(crate) fn new(spec: &GraphSpec) -> Self {
        let (node_order, regions) = schedule_order(spec);
        let port_order: Vec<PortId> = spec
            .nodes()
            .iter()
            .flat_map(|n| n.ports().iter().map(PortSpec::id))
            .collect();
        let conn_order: Vec<ConnectionId> = spec.connections().iter().map(Connection::id).collect();

        let node_index = node_order
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, RuntimeNodeIndex::new(i)))
            .collect();
        let port_index = port_order
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, RuntimePortIndex::new(i)))
            .collect();
        let conn_index = conn_order
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, RuntimeConnectionIndex::new(i)))
            .collect();
        Self {
            node_order,
            regions,
            port_order,
            conn_order,
            node_index,
            port_index,
            conn_index,
        }
    }

    /// Runtime position of a node.
    #[must_use]
    pub fn node_index(&self, id: NodeId) -> Option<RuntimeNodeIndex> {
        self.node_index.get(&id).copied()
    }

    /// Node at a runtime position.
    #[must_use]
    pub fn node_id(&self, index: RuntimeNodeIndex) -> Option<NodeId> {
        self.node_order.get(index.get()).copied()
    }

    /// Runtime position of a port.
    #[must_use]
    pub fn port_index(&self, id: PortId) -> Option<RuntimePortIndex> {
        self.port_index.get(&id).copied()
    }

    /// Port at a runtime position.
    #[must_use]
    pub fn port_id(&self, index: RuntimePortIndex) -> Option<PortId> {
        self.port_order.get(index.get()).copied()
    }

    /// Runtime position of a connection.
    #[must_use]
    pub fn connection_index(&self, id: ConnectionId) -> Option<RuntimeConnectionIndex> {
        self.conn_index.get(&id).copied()
    }

    /// Connection at a runtime position.
    #[must_use]
    pub fn connection_id(&self, index: RuntimeConnectionIndex) -> Option<ConnectionId> {
        self.conn_order.get(index.get()).copied()
    }

    /// Nodes in deterministic schedule order — the condensation-DAG
    /// topological order. For acyclic specs this is the plain Kahn
    /// order; for specs with feedback SCCs each cyclic region's
    /// members appear as one contiguous block in bound-domain
    /// intra-region order (see [`Self::regions`]).
    #[must_use]
    pub fn node_order(&self) -> &[NodeId] {
        &self.node_order
    }

    /// Condensation-DAG regions in schedule order — the partition of
    /// [`Self::node_order`] into strongly connected components.
    /// Concatenating every region's [`ScheduleRegion::members`]
    /// reproduces `node_order()` exactly; each region's members
    /// occupy one contiguous block of it. Empty regions never occur.
    #[must_use]
    pub fn regions(&self) -> &[ScheduleRegion] {
        &self.regions
    }

    /// Classifies `conn`'s producer→consumer direction against
    /// [`Self::node_order`] — [`EdgeScheduleClass::Closing`] when the
    /// producer's position is not before the consumer's (self-loops
    /// included), [`EdgeScheduleClass::Forward`] otherwise. This is
    /// the single authoritative implementation of the Issue #316
    /// block-quantized forward/closing distinction (ADR D2): the
    /// `LoopAssessor` quantum gate consumes it today and the
    /// compiler applies the same rule when the execution path opens.
    ///
    /// Returns `None` when either endpoint is absent from the
    /// schedule — unreachable through [`crate::ValidatedGraph`],
    /// whose spec and mapping are built together.
    #[must_use]
    pub fn edge_schedule_class(&self, conn: &Connection) -> Option<EdgeScheduleClass> {
        let from = self.node_index.get(&conn.from().node)?;
        let to = self.node_index.get(&conn.to().node)?;
        Some(if from >= to {
            EdgeScheduleClass::Closing
        } else {
            EdgeScheduleClass::Forward
        })
    }
}

/// The condensation-DAG schedule order for `spec`: node-level SCCs
/// topo-sorted with an ascending-representative tie-break, each
/// region's members emitted contiguously in intra-region order.
/// Returns the flat node order plus the regions in emission order.
fn schedule_order(spec: &GraphSpec) -> (Vec<NodeId>, Vec<ScheduleRegion>) {
    let node_ids: BTreeSet<NodeId> = spec.nodes().iter().map(NodeSpec::id).collect();

    // Port → domain, for classifying each connection's domain (both
    // endpoints agree — validation enforces it).
    let port_domain: BTreeMap<PortId, SignalDomain> = spec
        .nodes()
        .iter()
        .flat_map(|n| n.ports().iter())
        .map(|p| (p.id(), p.format().domain()))
        .collect();

    // Node-level adjacency over every resolved connection — delay
    // kind and domain do not change reachability, so SCCs see all
    // edges. The dependency view additionally carries each edge's
    // domain for the intra-region pass. Both endpoint ports resolve
    // inside a ValidatedGraph's spec, so an unresolvable port means
    // the connection cannot constrain the schedule.
    let mut dependencies: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay, SignalDomain)>> =
        BTreeMap::new();
    for conn in spec.connections() {
        let (Some(&domain), Some(&from_domain)) = (
            port_domain.get(&conn.from().port),
            port_domain.get(&conn.to().port),
        ) else {
            continue;
        };
        debug_assert_eq!(domain, from_domain);
        dependencies.entry(conn.from().node).or_default().push((
            conn.to().node,
            conn.delay(),
            domain,
        ));
    }
    let adjacency: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>> = dependencies
        .iter()
        .map(|(src, edges)| {
            (
                *src,
                edges.iter().map(|&(dst, delay, _)| (dst, delay)).collect(),
            )
        })
        .collect();

    // Node-level SCCs — the condensation supernodes. Tarjan's
    // emission order is deterministic but not canonical, so each
    // component is sorted and the components are keyed by their
    // smallest member id.
    let mut regions: Vec<Vec<NodeId>> = crate::validate::tarjan(spec, &adjacency)
        .into_iter()
        .map(|mut members| {
            members.sort_unstable();
            members
        })
        .collect();
    regions.sort_by_key(|members| members[0]);

    let region_of: BTreeMap<NodeId, usize> = regions
        .iter()
        .enumerate()
        .flat_map(|(i, members)| members.iter().map(move |m| (*m, i)))
        .collect();

    // Condensation DAG edges between distinct regions.
    let mut successors: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for conn in spec.connections() {
        let (Some(&from), Some(&to)) = (
            region_of.get(&conn.from().node),
            region_of.get(&conn.to().node),
        ) else {
            continue;
        };
        if from != to {
            successors.entry(from).or_default().insert(to);
        }
    }
    let mut indegree = vec![0usize; regions.len()];
    for targets in successors.values() {
        for &target in targets {
            indegree[target] += 1;
        }
    }

    // Kahn over regions — the ready set is keyed by region index,
    // which is ordered by smallest member id, reproducing the
    // legacy smallest-outstanding-ID tie-break exactly on DAG specs.
    let mut ready: BTreeSet<usize> = indegree
        .iter()
        .enumerate()
        .filter(|(_, deg)| **deg == 0)
        .map(|(i, _)| i)
        .collect();
    let mut order = Vec::with_capacity(node_ids.len());
    let mut emitted = Vec::with_capacity(regions.len());
    while let Some(&region) = ready.iter().next() {
        ready.remove(&region);
        let members = intra_region_order(&regions[region], &dependencies);
        order.extend_from_slice(&members);
        emitted.push(ScheduleRegion { members });
        if let Some(targets) = successors.get(&region) {
            for &target in targets {
                indegree[target] -= 1;
                if indegree[target] == 0 {
                    ready.insert(target);
                }
            }
        }
    }
    (order, emitted)
}

/// Deterministic member order inside one condensation region.
///
/// Internal [`EdgeDelay::Zero`] edges in schedule-quantum-bound
/// domains ([`SCHEDULE_BOUND_DOMAINS`] — `Audio` today) are
/// same-quantum dependencies — the consumer must observe the
/// producer's current-quantum output — so members are Kahn-ordered
/// over exactly those edges with the same ascending-`NodeId`
/// tie-break as the region-level pass. Every internal bound-domain
/// edge left pointing backward is then necessarily delay-declared
/// (`Explicit`/`Declared`) and can be honored by a delay line
/// instead of a same-quantum read — the delay-honesty property
/// bounded scheduling relies on (design doc D6-1). Edges in
/// unbound domains carry no same-quantum constraint: their `Zero`
/// does not mean zero *schedule* quanta until the domain contract
/// binds one, so they neither order members nor can violate the
/// guarantee — non-Audio feedback SCCs are `Unsupported` at
/// assessment and the compiler rejects every non-zero delay anyway.
///
/// The bound-domain zero-edge subgraph is acyclic inside any
/// region of a validated spec — a zero-only cycle in a domain is
/// always rejected by the per-domain remainder check — so Kahn
/// fully orders every region and the leftover append below is a
/// defensive deterministic fallback, unreachable through
/// [`crate::ValidatedGraph`].
fn intra_region_order(
    members: &[NodeId],
    dependencies: &BTreeMap<NodeId, Vec<(NodeId, EdgeDelay, SignalDomain)>>,
) -> Vec<NodeId> {
    if members.len() == 1 {
        return members.to_vec();
    }
    let member_set: BTreeSet<NodeId> = members.iter().copied().collect();

    // Internal zero-delay edges in bound domains only — the
    // same-quantum dependencies.
    let mut indegree: BTreeMap<NodeId, usize> = members.iter().map(|member| (*member, 0)).collect();
    let mut successors: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for &member in members {
        if let Some(edges) = dependencies.get(&member) {
            for &(dst, delay, domain) in edges {
                if member_set.contains(&dst)
                    && delay == EdgeDelay::Zero
                    && SCHEDULE_BOUND_DOMAINS.contains(&domain)
                {
                    if let Some(deg) = indegree.get_mut(&dst) {
                        *deg += 1;
                    }
                    successors.entry(member).or_default().push(dst);
                }
            }
        }
    }

    let mut ready: BTreeSet<NodeId> = indegree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut order = Vec::with_capacity(members.len());
    while let Some(&id) = ready.iter().next() {
        ready.remove(&id);
        order.push(id);
        if let Some(succs) = successors.get(&id) {
            for &succ in succs {
                if let Some(deg) = indegree.get_mut(&succ) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(succ);
                    }
                }
            }
        }
    }
    // Defensive leftover append — unreachable for validated specs
    // (the bound-domain zero subgraph is acyclic), kept
    // deterministic regardless.
    for &member in members {
        if indegree[&member] > 0 {
            order.push(member);
        }
    }
    order
}
