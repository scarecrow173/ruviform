//! Deterministic stable↔runtime mapping.
//!
//! Node runtime order is the **condensation-DAG schedule order**
//! (Issue #316): strongly connected components of the node-level
//! graph are topo-sorted with an ascending-representative
//! `NodeId` tie-break — bit-identical to plain Kahn order for DAG
//! specs — and each region's members are emitted contiguously in a
//! deterministic intra-region order driven by the region's internal
//! [`EdgeDelay::Zero`] edges, so every intra-region edge left
//! pointing backward is necessarily delay-declared and can be
//! honored by a delay line rather than a same-quantum read.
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
    /// in deterministic intra-region order (see
    /// [`Self::regions`]). The order is deterministic and total but
    /// is **not** by itself an executable schedule — bounded
    /// feedback passes and delay-line execution are still
    /// unimplemented, and the typed audio compiler rejects
    /// non-zero-delay edges outright.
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
    /// members appear as one contiguous block in intra-region order
    /// (see [`Self::regions`]).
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
}

/// The condensation-DAG schedule order for `spec`: node-level SCCs
/// topo-sorted with an ascending-representative tie-break, each
/// region's members emitted contiguously in intra-region order.
/// Returns the flat node order plus the regions in emission order.
fn schedule_order(spec: &GraphSpec) -> (Vec<NodeId>, Vec<ScheduleRegion>) {
    let node_ids: BTreeSet<NodeId> = spec.nodes().iter().map(NodeSpec::id).collect();

    // Node-level adjacency over every resolved connection — delay
    // kind does not change reachability, so SCCs see all edges.
    let mut adjacency: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>> = BTreeMap::new();
    for conn in spec.connections() {
        if node_ids.contains(&conn.from().node) && node_ids.contains(&conn.to().node) {
            adjacency
                .entry(conn.from().node)
                .or_default()
                .push((conn.to().node, conn.delay()));
        }
    }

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
        let members = intra_region_order(&regions[region], &adjacency);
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
/// Internal [`EdgeDelay::Zero`] edges are same-quantum dependencies —
/// the consumer must observe the producer's current-quantum output —
/// so members are Kahn-ordered over exactly those edges with the
/// same ascending-`NodeId` tie-break as the region-level pass. Every
/// internal edge left pointing backward is then necessarily
/// delay-declared (`Explicit`/`Declared`) and can be honored by a
/// delay line instead of a same-quantum read — the delay-honesty
/// property bounded scheduling relies on (design doc D6-1).
///
/// The internal zero-edge subgraph is acyclic for every domain
/// projection of a validated spec — a zero-only cycle is always
/// rejected — so leftovers can only arise from *cross-domain* zero
/// cycles: nodes sharing a region through domain projections that
/// are each acyclic alone but mutually inconsistent in one node
/// order. Those append in `NodeId` order — a deterministic fallback
/// whose honesty for the affected domain belongs to that domain's
/// contract (only `Audio` quanta are bound today, and they are
/// acyclic inside any region).
fn intra_region_order(
    members: &[NodeId],
    adjacency: &BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>>,
) -> Vec<NodeId> {
    if members.len() == 1 {
        return members.to_vec();
    }
    let member_set: BTreeSet<NodeId> = members.iter().copied().collect();

    // Internal zero-delay edges only — the same-quantum dependencies.
    let mut indegree: BTreeMap<NodeId, usize> = members.iter().map(|member| (*member, 0)).collect();
    let mut successors: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for &member in members {
        if let Some(edges) = adjacency.get(&member) {
            for &(dst, delay) in edges {
                if member_set.contains(&dst) && delay == EdgeDelay::Zero {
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
    // Cross-domain zero-cycle leftovers — deterministic ID order.
    for &member in members {
        if indegree[&member] > 0 {
            order.push(member);
        }
    }
    order
}
