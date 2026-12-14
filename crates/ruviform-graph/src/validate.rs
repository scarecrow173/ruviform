//! Non-RT graph validation: referential integrity, direction, domain,
//! format hierarchy, explicit channel maps, capacity, required
//! connections, and cycle policy.
//!
//! Every rule collects *all* failures into [`ValidationErrors`] — the
//! validator never stops at the first problem so a caller can repair a
//! spec in one pass. Success yields the immutable [`ValidatedGraph`]
//! snapshot. Only [`Validator::validate`] guarantees a node-level DAG;
//! [`FeedbackValidator`] judges each signal domain separately.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ruviform_audio_core::AudioFormat;

use crate::feedback::{FeedbackCapabilities, FeedbackClass, FeedbackScc, canonical_feedback_class};
use crate::graph::{Connection, EdgeDelay, GraphSpec, PortRef, PortSpec};
use crate::ids::{ConnectionId, NodeId, PortId};
use crate::mapping::StableHandleMap;
use crate::port::{Activation, Availability, Direction, PortFormat, SignalDomain};

/// One validation failure — the variant identifies the violated rule.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    /// A connection endpoint references a node that does not exist.
    MissingNode {
        /// Offending connection.
        connection: ConnectionId,
        /// Referenced node that is absent.
        node: NodeId,
    },
    /// A connection endpoint references a port that does not exist.
    MissingPort {
        /// Offending connection.
        connection: ConnectionId,
        /// Referenced port that is absent.
        port: PortId,
    },
    /// The port exists but is owned by a different node than the
    /// endpoint's `PortRef::node`.
    PortNotOnNode {
        /// Offending connection.
        connection: ConnectionId,
        /// Node the endpoint claims owns the port.
        node: NodeId,
        /// Port actually owned elsewhere.
        port: PortId,
    },
    /// `from` is not an `Output` or `to` is not an `Input`.
    InvalidDirection {
        /// Offending connection.
        connection: ConnectionId,
        /// Actual direction of the `from` port.
        from: Direction,
        /// Actual direction of the `to` port.
        to: Direction,
    },
    /// The two ports' `PortFormat::domain()` values differ.
    DomainMismatch {
        /// Offending connection.
        connection: ConnectionId,
    },
    /// Audio formats differ in sample rate or sample format
    /// (lower-level attributes checked before layout/map).
    FormatMismatch {
        /// Offending connection.
        connection: ConnectionId,
    },
    /// Audio layouts differ and no explicit `ChannelMap` was declared.
    ImplicitConversionRequired {
        /// Offending connection.
        connection: ConnectionId,
    },
    /// A declared `ChannelMap` is malformed or inapplicable.
    InvalidChannelMap {
        /// Offending connection.
        connection: ConnectionId,
        /// Why the map is rejected.
        reason: &'static str,
    },
    /// Connection count on a port exceeds `Multiplicity::max`.
    CapacityExceeded {
        /// Over-capacity port.
        port: PortId,
        /// Whether the count is fan-in (`Input`) or fan-out (`Output`).
        direction: Direction,
        /// Observed connection count.
        have: u16,
        /// Declared maximum.
        max: u16,
    },
    /// An `Enabled` + `Always` port has fewer connections than
    /// `Multiplicity::min`.
    RequiredConnections {
        /// Under-connected port.
        port: PortId,
        /// Observed connection count.
        have: u16,
        /// Declared minimum.
        min: u16,
    },
    /// A cyclic strongly-connected component whose edges are all
    /// `EdgeDelay::Zero` — includes self-loops.
    ZeroDelayCycle {
        /// Nodes forming the cyclic SCC (sorted by ID).
        nodes: Vec<NodeId>,
    },
    /// A cyclic SCC containing at least one non-`Zero` edge delay
    /// (`Declared` or `Explicit`) under the M1 [`Validator`] — every
    /// cycle is rejected there regardless of quantity.
    DelayedCycleUnsupported {
        /// Nodes forming the cyclic SCC (sorted by ID).
        nodes: Vec<NodeId>,
        /// Why the cycle is rejected.
        reason: &'static str,
    },
    /// A delay-legal feedback SCC (every directed cycle in its domain
    /// projection carries at least one `EdgeDelay::Explicit` quantum
    /// and no `Declared` edge) whose `(domain, FeedbackClass)` pair is
    /// not in the [`FeedbackValidator`]'s [`FeedbackCapabilities`].
    FeedbackNotPermitted {
        /// Nodes forming the admissible SCC (sorted by ID).
        nodes: Vec<NodeId>,
        /// Domain the cycle was judged in.
        domain: SignalDomain,
        /// Canonical class the cycle was judged under.
        class: FeedbackClass,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingNode { connection, node } => {
                write!(f, "{connection} references missing node {node}")
            }
            Self::MissingPort { connection, port } => {
                write!(f, "{connection} references missing port {port}")
            }
            Self::PortNotOnNode {
                connection,
                node,
                port,
            } => write!(f, "{connection} references {port} not owned by {node}"),
            Self::InvalidDirection {
                connection,
                from,
                to,
            } => write!(
                f,
                "{connection} has invalid direction {from:?} -> {to:?} (requires Output -> Input)"
            ),
            Self::DomainMismatch { connection } => {
                write!(f, "{connection} connects ports of different signal domains")
            }
            Self::FormatMismatch { connection } => {
                write!(
                    f,
                    "{connection} audio formats differ in sample rate or sample format"
                )
            }
            Self::ImplicitConversionRequired { connection } => write!(
                f,
                "{connection} audio layouts differ; an explicit ChannelMap is required"
            ),
            Self::InvalidChannelMap { connection, reason } => {
                write!(f, "{connection} channel map invalid: {reason}")
            }
            Self::CapacityExceeded {
                port,
                direction,
                have,
                max,
            } => write!(
                f,
                "{port} ({direction:?}) has {have} connections, exceeding max {max}"
            ),
            Self::RequiredConnections { port, have, min } => {
                write!(f, "{port} has {have} connections, below required min {min}")
            }
            Self::ZeroDelayCycle { nodes } => {
                write!(f, "zero-delay cycle over nodes {nodes:?}")
            }
            Self::DelayedCycleUnsupported { nodes, reason } => {
                write!(f, "delayed cycle over nodes {nodes:?}: {reason}")
            }
            Self::FeedbackNotPermitted {
                nodes,
                domain,
                class,
            } => write!(
                f,
                "feedback cycle over nodes {nodes:?} in domain {domain:?} class {class:?} is not permitted"
            ),
        }
    }
}

impl core::error::Error for ValidationError {}

/// All failures found in one validation pass — never a partial list.
#[derive(Clone, Debug, Default)]
pub struct ValidationErrors {
    errors: Vec<ValidationError>,
}

impl ValidationErrors {
    /// Every collected error, in detection order.
    #[must_use]
    pub fn errors(&self) -> &[ValidationError] {
        &self.errors
    }

    /// Number of collected errors.
    #[must_use]
    pub fn len(&self) -> usize {
        self.errors.len()
    }

    /// Whether no errors were collected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    fn push(&mut self, error: ValidationError) {
        self.errors.push(error);
    }
}

impl fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} validation error(s):", self.errors.len())?;
        for error in &self.errors {
            write!(f, " {error};")?;
        }
        Ok(())
    }
}

impl core::error::Error for ValidationErrors {}

/// The non-RT validator. Stateless — construction is free and there
/// is no configuration in M1.
#[derive(Copy, Clone, Debug, Default)]
pub struct Validator;

impl Validator {
    /// Builds a stateless validator.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Runs every rule over `spec`. On success returns the immutable
    /// [`ValidatedGraph`] snapshot with its stable↔runtime mapping;
    /// on failure returns every detected error.
    ///
    /// All rules are evaluated — the validator does not stop early —
    /// except that per-connection checks are skipped once an
    /// endpoint cannot be resolved (its port attributes are unknown).
    ///
    /// This is the frozen M1 contract: the cycle check is node-level
    /// and rejects **every** cycle — `EdgeDelay::Zero`, `Declared`,
    /// and `Explicit` alike — so the returned graph is always a DAG.
    /// Quantified-delay feedback cycles are judged per domain by
    /// [`FeedbackValidator`] instead.
    ///
    /// # Errors
    /// Returns [`ValidationErrors`] containing all detected failures.
    pub fn validate(spec: &GraphSpec) -> Result<ValidatedGraph, ValidationErrors> {
        validate_inner(spec, &CyclePolicy::Legacy)
    }

    /// Builds a [`FeedbackValidator`] over `capabilities` — the
    /// Issue #316 entry point for quantified-delay feedback cycles.
    /// The returned validator shares every non-cycle rule with
    /// [`Validator::validate`]; only cycle judgment differs.
    #[must_use]
    pub fn with_capabilities(capabilities: FeedbackCapabilities) -> FeedbackValidator {
        FeedbackValidator { capabilities }
    }
}

/// The Issue #316 validator: identical structural rules to
/// [`Validator`], but cycles are judged per [`SignalDomain`]
/// projection with quantified-delay legality and
/// `(domain, FeedbackClass)` capability gating (design doc
/// `f0fccbd03243:docs/designs/issue-316-explicit-delay-feedback-graph-design.md`
/// D3/D4).
///
/// A successfully validated graph may contain *admissible* feedback
/// SCCs — strongly connected components in which every directed cycle
/// carries at least one [`crate::DelayAmount`] quantum and no
/// `Declared` edge, and whose canonical `(domain, class)` pair is
/// permitted. Such a [`ValidatedGraph`] is **not** a DAG; its
/// [`StableHandleMap`] order is the formal condensation-DAG schedule
/// order — deterministic, with a bound-domain-aware intra-region
/// member order — a schedule *shape*, not an executable plan.
/// Even with no admitted per-domain SCC, edges in different domains
/// can form a node-level cycle. Use [`ValidatedGraph::is_node_dag`]
/// to test that property. Execution requires separate admission by
/// the relevant compiler.
#[derive(Clone, Debug)]
pub struct FeedbackValidator {
    capabilities: FeedbackCapabilities,
}

impl FeedbackValidator {
    /// Builds a validator over `capabilities`.
    #[must_use]
    pub const fn new(capabilities: FeedbackCapabilities) -> Self {
        Self { capabilities }
    }

    /// The permitted `(domain, class)` pairs.
    #[must_use]
    pub const fn capabilities(&self) -> &FeedbackCapabilities {
        &self.capabilities
    }

    /// Runs every rule over `spec` with per-domain cycle judgment.
    ///
    /// # Errors
    /// Returns [`ValidationErrors`] containing all detected failures.
    pub fn validate(&self, spec: &GraphSpec) -> Result<ValidatedGraph, ValidationErrors> {
        validate_inner(
            spec,
            &CyclePolicy::Feedback {
                capabilities: &self.capabilities,
            },
        )
    }
}

/// How [`check_cycles`] judges strongly connected components.
enum CyclePolicy<'a> {
    /// M1 frozen contract — node-level SCC, every cycle rejected.
    Legacy,
    /// Issue #316 contract — per-domain projection, quantified-delay
    /// legality, capability-gated admissibility.
    Feedback {
        /// Permitted `(domain, class)` pairs.
        capabilities: &'a FeedbackCapabilities,
    },
}

/// Shared validation pipeline: per-endpoint resolution, structural
/// checks, multiplicity, then cycle judgment per `policy`.
fn validate_inner(
    spec: &GraphSpec,
    policy: &CyclePolicy<'_>,
) -> Result<ValidatedGraph, ValidationErrors> {
    let mut errors = ValidationErrors::default();

    // Per-endpoint resolution + structural checks.
    let mut resolved: Vec<(&Connection, &PortSpec, &PortSpec)> = Vec::new();
    for conn in spec.connections() {
        let from = resolve_endpoint(spec, conn, conn.from(), &mut errors);
        let to = resolve_endpoint(spec, conn, conn.to(), &mut errors);
        if let (Some(from), Some(to)) = (from, to) {
            check_structure(conn, from, to, &mut errors);
            resolved.push((conn, from, to));
        }
    }

    // Capacity + required checks count resolved connections only.
    check_multiplicity(spec, &resolved, &mut errors);

    // Cycle check over resolvable edges (delay semantics per policy);
    // the Feedback policy also records the SCCs it admits.
    let mut feedback_sccs = Vec::new();
    check_cycles(spec, &resolved, &mut errors, policy, &mut feedback_sccs);

    if errors.is_empty() {
        Ok(ValidatedGraph::new(spec.clone(), feedback_sccs))
    } else {
        Err(errors)
    }
}

/// Resolves an endpoint's node/port/owner. Returns the `PortSpec`
/// when fully resolvable; records the first applicable error.
fn resolve_endpoint<'a>(
    spec: &'a GraphSpec,
    conn: &Connection,
    endpoint: PortRef,
    errors: &mut ValidationErrors,
) -> Option<&'a PortSpec> {
    if spec.node(endpoint.node).is_none() {
        errors.push(ValidationError::MissingNode {
            connection: conn.id(),
            node: endpoint.node,
        });
        return None;
    }
    let port = spec.port(endpoint.port);
    let Some(port) = port else {
        errors.push(ValidationError::MissingPort {
            connection: conn.id(),
            port: endpoint.port,
        });
        return None;
    };
    if port.owner() != endpoint.node {
        errors.push(ValidationError::PortNotOnNode {
            connection: conn.id(),
            node: endpoint.node,
            port: endpoint.port,
        });
        return None;
    }
    Some(port)
}

/// Direction, domain, format, layout, and channel-map checks for a
/// fully resolved connection.
fn check_structure(
    conn: &Connection,
    from: &PortSpec,
    to: &PortSpec,
    errors: &mut ValidationErrors,
) {
    if from.direction() != Direction::Output || to.direction() != Direction::Input {
        errors.push(ValidationError::InvalidDirection {
            connection: conn.id(),
            from: from.direction(),
            to: to.direction(),
        });
    }

    if from.format().domain() != to.format().domain() {
        errors.push(ValidationError::DomainMismatch {
            connection: conn.id(),
        });
        return;
    }

    match (from.format(), to.format()) {
        (PortFormat::Audio(fa), PortFormat::Audio(ta)) => {
            check_audio(conn, fa, ta, errors);
        }
        _ => {
            // Matched non-audio domain — only the map rule applies.
            if conn.channel_map().is_some() {
                errors.push(ValidationError::InvalidChannelMap {
                    connection: conn.id(),
                    reason: "channel map declared on a non-audio connection",
                });
            }
        }
    }
}

/// Audio-only checks: sample rate / sample format first
/// (`FormatMismatch`), then layout (`ImplicitConversionRequired` or
/// `ChannelMap` validation). An explicit map on equal layouts is
/// validated as a declared permutation.
fn check_audio(
    conn: &Connection,
    from: AudioFormat,
    to: AudioFormat,
    errors: &mut ValidationErrors,
) {
    if from.sample_rate != to.sample_rate || from.sample_format != to.sample_format {
        errors.push(ValidationError::FormatMismatch {
            connection: conn.id(),
        });
        return;
    }

    let layouts_differ = from.layout != to.layout;
    match conn.channel_map() {
        None => {
            if layouts_differ {
                errors.push(ValidationError::ImplicitConversionRequired {
                    connection: conn.id(),
                });
            }
        }
        Some(map) => {
            let src_ch = from.layout.channels();
            let dst_ch = to.layout.channels();
            let mut seen_dst = BTreeSet::new();
            let mut ok = !map.entries.is_empty();
            for &(src, dst) in &map.entries {
                if u32::from(src) >= src_ch {
                    errors.push(ValidationError::InvalidChannelMap {
                        connection: conn.id(),
                        reason: "source channel index out of range",
                    });
                    ok = false;
                }
                if u32::from(dst) >= dst_ch {
                    errors.push(ValidationError::InvalidChannelMap {
                        connection: conn.id(),
                        reason: "destination channel index out of range",
                    });
                    ok = false;
                } else if !seen_dst.insert(dst) {
                    errors.push(ValidationError::InvalidChannelMap {
                        connection: conn.id(),
                        reason: "destination channel mapped more than once",
                    });
                    ok = false;
                }
            }
            if ok && seen_dst.len() != usize::try_from(dst_ch).unwrap_or(usize::MAX) {
                errors.push(ValidationError::InvalidChannelMap {
                    connection: conn.id(),
                    reason: "destination channels not fully covered",
                });
            }
        }
    }
}

/// `max` (capacity) and `min` (required) checks, counting only
/// connections whose endpoints resolved.
fn check_multiplicity(
    spec: &GraphSpec,
    resolved: &[(&Connection, &PortSpec, &PortSpec)],
    errors: &mut ValidationErrors,
) {
    let mut counts: BTreeMap<PortId, u16> = BTreeMap::new();
    for (_, from, to) in resolved {
        *counts.entry(from.id()).or_default() += 1;
        *counts.entry(to.id()).or_default() += 1;
    }
    for node in spec.nodes() {
        for port in node.ports() {
            let have = counts.get(&port.id()).copied().unwrap_or(0);
            let mult = port.multiplicity();
            if have > mult.max {
                errors.push(ValidationError::CapacityExceeded {
                    port: port.id(),
                    direction: port.direction(),
                    have,
                    max: mult.max,
                });
            }
            if port.activation() == Activation::Enabled
                && port.availability() == Availability::Always
                && have < mult.min
            {
                errors.push(ValidationError::RequiredConnections {
                    port: port.id(),
                    have,
                    min: mult.min,
                });
            }
        }
    }
}

/// Dispatches cycle judgment to the policy's implementation.
/// `feedback_sccs` collects the SCCs a [`CyclePolicy::Feedback`]
/// admits; the legacy policy never records any.
fn check_cycles(
    spec: &GraphSpec,
    resolved: &[(&Connection, &PortSpec, &PortSpec)],
    errors: &mut ValidationErrors,
    policy: &CyclePolicy<'_>,
    feedback_sccs: &mut Vec<FeedbackScc>,
) {
    match policy {
        CyclePolicy::Legacy => check_cycles_legacy(spec, resolved, errors),
        CyclePolicy::Feedback { capabilities } => {
            check_cycles_feedback(spec, resolved, capabilities, errors, feedback_sccs);
        }
    }
}

/// M1 frozen contract — full-graph node-level SCC analysis. Every
/// cyclic SCC is rejected: any non-`Zero` edge (`Declared` or
/// `Explicit`) → `DelayedCycleUnsupported`; all-zero edges →
/// `ZeroDelayCycle`. Only this policy guarantees a node-level DAG.
fn check_cycles_legacy(
    spec: &GraphSpec,
    resolved: &[(&Connection, &PortSpec, &PortSpec)],
    errors: &mut ValidationErrors,
) {
    // Node-level adjacency, keeping the edge delay per edge.
    let mut adjacency: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>> = BTreeMap::new();
    for (conn, from, to) in resolved {
        adjacency
            .entry(from.owner())
            .or_default()
            .push((to.owner(), conn.delay()));
    }

    let sccs = tarjan(spec, &adjacency);
    for component in sccs {
        let is_cycle = component.len() > 1
            || component.iter().any(|n| {
                adjacency
                    .get(n)
                    .is_some_and(|edges| edges.iter().any(|(dst, _)| dst == n))
            });
        if !is_cycle {
            continue;
        }
        let member: BTreeSet<NodeId> = component.iter().copied().collect();
        let mut nodes: Vec<NodeId> = component;
        nodes.sort_unstable();
        let has_delayed = adjacency.iter().any(|(src, edges)| {
            member.contains(src)
                && edges
                    .iter()
                    .any(|(dst, delay)| member.contains(dst) && *delay != EdgeDelay::Zero)
        });
        if has_delayed {
            errors.push(ValidationError::DelayedCycleUnsupported {
                nodes,
                reason: "delayed feedback cycles are unsupported in M1",
            });
        } else {
            errors.push(ValidationError::ZeroDelayCycle { nodes });
        }
    }
}

/// Issue #316 contract — per-`SignalDomain` SCC projection. Each
/// domain's subgraph keeps only edges whose endpoints agree on that
/// domain (domain-mismatched edges already failed structural checks
/// and carry no valid projection). Every cyclic SCC is then judged
/// by [`judge_feedback_scc`].
fn check_cycles_feedback(
    spec: &GraphSpec,
    resolved: &[(&Connection, &PortSpec, &PortSpec)],
    capabilities: &FeedbackCapabilities,
    errors: &mut ValidationErrors,
    feedback_sccs: &mut Vec<FeedbackScc>,
) {
    for domain in [
        SignalDomain::Audio,
        SignalDomain::TimedEvent,
        SignalDomain::Control,
    ] {
        let mut adjacency: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>> = BTreeMap::new();
        for (conn, from, to) in resolved {
            if from.format().domain() == domain && to.format().domain() == domain {
                adjacency
                    .entry(from.owner())
                    .or_default()
                    .push((to.owner(), conn.delay()));
            }
        }
        for component in tarjan(spec, &adjacency) {
            let is_cycle = component.len() > 1
                || component.iter().any(|n| {
                    adjacency
                        .get(n)
                        .is_some_and(|edges| edges.iter().any(|(dst, _)| dst == n))
                });
            if is_cycle {
                judge_feedback_scc(
                    spec,
                    &adjacency,
                    &component,
                    domain,
                    capabilities,
                    errors,
                    feedback_sccs,
                );
            }
        }
    }
}

/// Judges one cyclic SCC of a domain projection (design doc D3):
///
/// 1. Drop `Explicit` edges — the remainder (`Zero` + `Declared`)
///    must be acyclic, else each cyclic remainder SCC is a
///    zero-total-delay (`ZeroDelayCycle`) or unquantified-delay
///    (`DelayedCycleUnsupported`) cycle.
/// 2. A `Declared` edge that lies only on cycles also carrying
///    `Explicit` edges makes the SCC's total delay unprovable →
///    `DelayedCycleUnsupported` (the mixed-cycle hole).
/// 3. Otherwise every directed cycle carries at least one
///    `Explicit(>=1)` quantum — delay-legal. Admissibility then
///    requires the canonical `(domain, FeedbackClass)` pair in
///    `capabilities`, else `FeedbackNotPermitted`.
fn judge_feedback_scc(
    spec: &GraphSpec,
    adjacency: &BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>>,
    component: &[NodeId],
    domain: SignalDomain,
    capabilities: &FeedbackCapabilities,
    errors: &mut ValidationErrors,
    feedback_sccs: &mut Vec<FeedbackScc>,
) {
    let member: BTreeSet<NodeId> = component.iter().copied().collect();
    let mut nodes: Vec<NodeId> = component.to_vec();
    nodes.sort_unstable();

    // Remainder adjacency: SCC-internal edges minus `Explicit`.
    let mut remainder: BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>> = BTreeMap::new();
    for (src, edges) in adjacency {
        if !member.contains(src) {
            continue;
        }
        for &(dst, delay) in edges {
            if member.contains(&dst) && !matches!(delay, EdgeDelay::Explicit(_)) {
                remainder.entry(*src).or_default().push((dst, delay));
            }
        }
    }

    // Cyclic remainder SCCs — zero/declared cycles that survive
    // without any quantified delay.
    let mut reported = false;
    let mut cyclic_remainder: Vec<BTreeSet<NodeId>> = Vec::new();
    for sub in tarjan(spec, &remainder) {
        let sub_cycle = sub.len() > 1
            || sub.iter().any(|n| {
                remainder
                    .get(n)
                    .is_some_and(|edges| edges.iter().any(|(dst, _)| dst == n))
            });
        if !sub_cycle {
            continue;
        }
        let sub_member: BTreeSet<NodeId> = sub.iter().copied().collect();
        let has_declared = remainder.iter().any(|(src, edges)| {
            sub_member.contains(src)
                && edges
                    .iter()
                    .any(|(dst, delay)| sub_member.contains(dst) && *delay == EdgeDelay::Declared)
        });
        let mut sub_nodes = sub;
        sub_nodes.sort_unstable();
        if has_declared {
            errors.push(ValidationError::DelayedCycleUnsupported {
                nodes: sub_nodes,
                reason: "cycle contains unquantified declared delay",
            });
        } else {
            errors.push(ValidationError::ZeroDelayCycle { nodes: sub_nodes });
        }
        reported = true;
        cyclic_remainder.push(sub_member);
    }

    // Mixed Explicit+Declared cycles: every edge of an SCC lies on
    // some cycle, so a `Declared` edge whose endpoints are not inside
    // the same cyclic remainder SCC can only close cycles that also
    // carry `Explicit` — its total delay is unprovable.
    let mixed = adjacency.iter().any(|(src, edges)| {
        member.contains(src)
            && edges.iter().any(|(dst, delay)| {
                member.contains(dst)
                    && *delay == EdgeDelay::Declared
                    && !cyclic_remainder
                        .iter()
                        .any(|c| c.contains(src) && c.contains(dst))
            })
    });
    if mixed {
        errors.push(ValidationError::DelayedCycleUnsupported {
            nodes: nodes.clone(),
            reason: "cycle mixes quantified and unquantified delay",
        });
        reported = true;
    }

    if reported {
        return;
    }

    // Delay-legal candidate — admissibility is capability-gated on
    // the canonical (domain, class) pair. An admitted SCC is recorded
    // on the ValidatedGraph so compile-time consumers assess exactly
    // the loops validation accepted.
    let class = canonical_feedback_class(domain);
    if !capabilities.is_permitted(domain, class) {
        errors.push(ValidationError::FeedbackNotPermitted {
            nodes,
            domain,
            class,
        });
        return;
    }

    // Admissibility guarantees at least one internal `Explicit` edge:
    // an SCC with none would have kept every edge in the remainder
    // graph and been reported cyclic above.
    let mut min_explicit_quanta: Option<u64> = None;
    for (src, edges) in adjacency {
        if !member.contains(src) {
            continue;
        }
        for (dst, delay) in edges {
            if !member.contains(dst) {
                continue;
            }
            if let EdgeDelay::Explicit(amount) = delay {
                min_explicit_quanta =
                    Some(min_explicit_quanta.map_or(amount.quanta(), |m| m.min(amount.quanta())));
            }
        }
    }
    let min_explicit_quanta =
        min_explicit_quanta.expect("admissible SCC carries at least one Explicit edge");
    feedback_sccs.push(FeedbackScc {
        members: nodes,
        domain,
        min_explicit_quanta,
    });
}

/// Tarjan's SCC algorithm over the node adjacency. Returns each
/// strongly connected component as a `Vec<NodeId>`.
pub(crate) fn tarjan(
    spec: &GraphSpec,
    adjacency: &BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>>,
) -> Vec<Vec<NodeId>> {
    struct State<'a> {
        adjacency: &'a BTreeMap<NodeId, Vec<(NodeId, EdgeDelay)>>,
        next: usize,
        stack: Vec<NodeId>,
        on_stack: BTreeSet<NodeId>,
        index: BTreeMap<NodeId, usize>,
        lowlink: BTreeMap<NodeId, usize>,
        out: Vec<Vec<NodeId>>,
    }

    fn strongconnect(state: &mut State<'_>, v: NodeId) {
        state.index.insert(v, state.next);
        state.lowlink.insert(v, state.next);
        state.next += 1;
        state.stack.push(v);
        state.on_stack.insert(v);

        if let Some(edges) = state.adjacency.get(&v) {
            for &(w, _) in edges {
                if !state.index.contains_key(&w) {
                    strongconnect(state, w);
                    let lw = state.lowlink[&w];
                    let lv = state.lowlink[&v];
                    state.lowlink.insert(v, lv.min(lw));
                } else if state.on_stack.contains(&w) {
                    let iw = state.index[&w];
                    let lv = state.lowlink[&v];
                    state.lowlink.insert(v, lv.min(iw));
                }
            }
        }

        if state.lowlink[&v] == state.index[&v] {
            let mut component = Vec::new();
            while let Some(w) = state.stack.pop() {
                state.on_stack.remove(&w);
                component.push(w);
                if w == v {
                    break;
                }
            }
            state.out.push(component);
        }
    }

    let mut state = State {
        adjacency,
        next: 0,
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        index: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        out: Vec::new(),
    };
    for node in spec.nodes() {
        if !state.index.contains_key(&node.id()) {
            strongconnect(&mut state, node.id());
        }
    }
    state.out
}

/// Immutable validated snapshot: the spec plus the deterministic
/// stable↔runtime mapping and — for [`FeedbackValidator`] passes —
/// the admissible feedback SCCs that were permitted. Only produced by
/// a validator on a clean pass. [`Validator::validate`] guarantees a
/// DAG; a [`FeedbackValidator`] pass may admit quantified-delay
/// feedback SCCs, in which case [`Self::mapping`]'s node order is the
/// condensation-DAG schedule order — a schedule shape, not an
/// executable plan (see [`FeedbackValidator`]).
#[derive(Clone, Debug)]
pub struct ValidatedGraph {
    spec: GraphSpec,
    mapping: StableHandleMap,
    feedback_sccs: Vec<FeedbackScc>,
}

impl ValidatedGraph {
    fn new(spec: GraphSpec, feedback_sccs: Vec<FeedbackScc>) -> Self {
        let mapping = StableHandleMap::new(&spec);
        Self {
            spec,
            mapping,
            feedback_sccs,
        }
    }

    /// The validated structure.
    #[must_use]
    pub const fn spec(&self) -> &GraphSpec {
        &self.spec
    }

    /// Stable↔runtime mapping.
    #[must_use]
    pub const fn mapping(&self) -> &StableHandleMap {
        &self.mapping
    }

    /// Does the graph remain acyclic when all signal domains are combined?
    ///
    /// For example, an Audio edge A → B and a Control edge B → A
    /// make this false, even though [`Self::feedback_sccs`] is empty.
    /// A delayed self-loop is also cyclic. This is a structural query,
    /// not a test of whether the graph can be compiled or executed.
    ///
    /// Non-RT. Reuses the node-level SCC partition and scans at most
    /// all connections without allocating.
    #[must_use]
    pub fn is_node_dag(&self) -> bool {
        // Each nonempty region must be a singleton. A self-edge is
        // the only cycle that does not reduce the number of regions.
        self.mapping.regions().len() == self.spec.nodes().len()
            && self
                .spec
                .connections()
                .iter()
                .all(|edge| edge.from().node != edge.to().node)
    }

    /// The admissible feedback SCCs a [`FeedbackValidator`] pass
    /// permitted, in deterministic domain-then-discovery order —
    /// empty for the legacy [`Validator`] (always a DAG) and for
    /// acyclic specs. The converse is not true: see [`Self::is_node_dag`].
    /// Each entry names the SCC's member nodes, the
    /// domain projection it was judged in, and the smallest
    /// `Explicit` quantum inside it. These are structural facts
    /// only: admissibility is not executability — contract, gain,
    /// and budget assessment plus bounded scheduling remain the
    /// consumer's separate gates.
    #[must_use]
    pub fn feedback_sccs(&self) -> &[FeedbackScc] {
        &self.feedback_sccs
    }
}
