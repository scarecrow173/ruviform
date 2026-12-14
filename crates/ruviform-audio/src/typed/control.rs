//! Single-clock scalar control feedback. Independent of audio PCM and its delay arena.
//! Preparation accepts the complete graph or rejects it; no partial publication.
use ruviform_graph::{
    Direction, EdgeDelay, FeedbackCapabilities, FeedbackClass, FeedbackValidator, GraphSpec,
    NodeId, NodeKind, PortFormat, PortId, SignalDomain,
};
use ruviform_media_core::{ClockDomainId, EngineFrame, PlanGeneration};
use std::collections::BTreeMap;

/// A receiving port is valid only on this exact integer sample grid.
#[derive(Clone, Copy, Debug)]
pub struct ControlPort {
    pub input: PortId,
    pub clock: ClockDomainId,
    pub origin: EngineFrame,
    pub frames_per_tick: u32,
    pub initial: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ControlLimits {
    pub max_frames: u32,
    pub max_nodes: usize,
    pub max_connections: usize,
    pub max_history_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlError {
    Capability,
    Shape,
    Clock,
    ZeroCycle,
    Delay,
    Budget,
    Discontinuity,
    Nonfinite,
}

struct Wire {
    source: usize,
    destination: usize,
    history: Vec<f32>,
    cursor: usize,
    delay_frames: u64,
}

/// One input and one output per scalar processor, summed fan-in.
/// The evaluation order is topological on the zero-delay projection.
/// Delayed values always come from an earlier tick, even on forward edges.
pub struct ControlSchedule {
    ids: Vec<NodeId>,
    initial: Vec<f32>,
    values: Vec<f32>,
    order: Vec<usize>,
    incoming: Vec<Vec<usize>>,
    wires: Vec<Wire>,
    origin: EngineFrame,
    generation: PlanGeneration,
    next: u64,
    quantum: u64,
    max_frames: u32,
    history_bytes: usize,
}

fn order_nodes(size: usize, wires: &[Wire]) -> Result<Vec<usize>, ControlError> {
    let mut emitted = vec![false; size];
    let mut order = Vec::with_capacity(size);
    while order.len() < size {
        let next = (0..size)
            .find(|&i| {
                !emitted[i]
                    && wires
                        .iter()
                        .all(|w| w.destination != i || !w.history.is_empty() || emitted[w.source])
            })
            .ok_or(ControlError::ZeroCycle)?;
        emitted[next] = true;
        order.push(next);
    }
    Ok(order)
}

impl ControlSchedule {
    /// Non-RT. Only scalar control-only graphs on the sample clock are supported;
    /// audio or event nodes are never silently omitted from a mixed graph.
    pub fn prepare(
        spec: &GraphSpec,
        caps: &FeedbackCapabilities,
        ports: &[ControlPort],
        generation: PlanGeneration,
        limits: ControlLimits,
    ) -> Result<Self, ControlError> {
        let (origin, quantum) = grid(caps, ports, limits, spec)?;
        let size = spec.nodes().len();
        let mut initial = Vec::with_capacity(size);
        let mut ids = Vec::with_capacity(size);
        let mut index = BTreeMap::new();
        for (i, node) in spec.nodes().iter().enumerate() {
            let pins = node.ports();
            if node.kind() != NodeKind::Processor
                || pins.len() != 2
                || pins.iter().any(|p| p.format() != PortFormat::Control)
                || pins[0].direction() == pins[1].direction()
            {
                return Err(ControlError::Shape);
            }
            let port = pins
                .iter()
                .find(|p| p.direction() == Direction::Input)
                .ok_or(ControlError::Shape)?;
            let declaration = ports
                .iter()
                .find(|p| p.input == port.id())
                .ok_or(ControlError::Shape)?;
            initial.push(declaration.initial);
            ids.push(node.id());
            index.insert(node.id(), i);
        }
        let validated = FeedbackValidator::new(caps.clone())
            .validate(spec)
            .map_err(|_| ControlError::Shape)?;
        let mut incoming = vec![vec![]; size];
        let mut wires = vec![];
        let mut history_bytes = 0usize;
        for conn in validated.spec().connections() {
            if conn.channel_map().is_some() {
                return Err(ControlError::Shape);
            }
            let source = index[&conn.from().node];
            let destination = index[&conn.to().node];
            let ticks = match conn.delay() {
                EdgeDelay::Zero => 0,
                EdgeDelay::Explicit(amount) => amount.quanta(),
                _ => return Err(ControlError::Delay),
            };
            let frames = ticks.checked_mul(quantum).ok_or(ControlError::Delay)?;
            let count = usize::try_from(ticks).map_err(|_| ControlError::Budget)?;
            let bytes = count
                .checked_mul(size_of::<f32>())
                .ok_or(ControlError::Budget)?;
            history_bytes = history_bytes
                .checked_add(bytes)
                .ok_or(ControlError::Budget)?;
            if history_bytes > limits.max_history_bytes || isize::try_from(bytes).is_err() {
                return Err(ControlError::Budget);
            }
            incoming[destination].push(wires.len());
            wires.push(Wire {
                source,
                destination,
                history: vec![initial[destination]; count],
                cursor: 0,
                delay_frames: frames,
            });
        }
        let order = order_nodes(size, &wires)?;
        let mut position = vec![0; size];
        for (index, &node) in order.iter().enumerate() {
            position[node] = index;
        }
        for wire in &wires {
            if position[wire.source] >= position[wire.destination]
                && wire.delay_frames < u64::from(limits.max_frames)
            {
                return Err(ControlError::Delay);
            }
        }
        Ok(Self {
            ids,
            values: initial.clone(),
            initial,
            order,
            incoming,
            wires,
            origin,
            generation,
            next: origin.frame(),
            quantum,
            max_frames: limits.max_frames,
            history_bytes,
        })
    }

    /// Order of the held outputs passed to the sample callback.
    #[must_use]
    pub fn nodes(&self) -> &[NodeId] {
        &self.ids
    }
    #[must_use]
    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    /// Explicit new grid after seek, loop, epoch or generation change.
    /// Reset any caller-owned processor state at this boundary too.
    pub fn reset(&mut self, origin: EngineFrame, generation: PlanGeneration) {
        self.generation = generation;
        self.origin = origin;
        self.next = origin.frame();
        self.values.copy_from_slice(&self.initial);
        for wire in &mut self.wires {
            wire.history.fill(self.initial[wire.destination]);
            wire.cursor = 0;
        }
    }

    /// Clear history without moving the grid. When transport starts before
    /// tick zero or between ticks, hold the declared initial values until
    /// the first valid tick. Tick numbers stay relative to the original grid.
    pub fn restart_at(&mut self, start: EngineFrame) {
        let grid = EngineFrame::new(start.epoch(), self.origin.frame());
        self.reset(grid, self.generation);
        self.next = start.frame();
    }

    fn evaluate(
        &mut self,
        tick: u64,
        processor: &mut impl FnMut(NodeId, u64, f32) -> f32,
    ) -> Result<(), ControlError> {
        for &node in &self.order {
            let mut sum = 0f32;
            for &index in &self.incoming[node] {
                let wire = &self.wires[index];
                sum += if wire.history.is_empty() {
                    self.values[wire.source]
                } else {
                    wire.history[wire.cursor]
                };
            }
            if !sum.is_finite() {
                return Err(ControlError::Nonfinite);
            }
            let value = processor(self.ids[node], tick, sum);
            if !value.is_finite() {
                return Err(ControlError::Nonfinite);
            }
            self.values[node] = value;
        }
        for wire in &mut self.wires {
            if !wire.history.is_empty() {
                wire.history[wire.cursor] = self.values[wire.source];
                wire.cursor = (wire.cursor + 1) % wire.history.len();
            }
        }
        Ok(())
    }

    /// Evaluate once per tick; report held values once per engine frame.
    /// Returns evaluated tick count. Both caller hooks must be RT-safe.
    /// On nonfinite output the current tick is not committed; reset before retry.
    pub fn process(
        &mut self,
        start: EngineFrame,
        generation: PlanGeneration,
        frames: u32,
        mut processor: impl FnMut(NodeId, u64, f32) -> f32,
        mut sample: impl FnMut(EngineFrame, &[f32]),
    ) -> Result<u32, ControlError> {
        if frames == 0 || frames > self.max_frames {
            return Err(ControlError::Budget);
        }
        if generation != self.generation
            || start.epoch() != self.origin.epoch()
            || start.frame() != self.next
        {
            return Err(ControlError::Discontinuity);
        }
        let end = self
            .next
            .checked_add(u64::from(frames))
            .ok_or(ControlError::Clock)?;
        let mut ticks = 0;
        while self.next < end {
            if let Some(elapsed) = self.next.checked_sub(self.origin.frame())
                && elapsed.is_multiple_of(self.quantum)
            {
                self.evaluate(elapsed / self.quantum, &mut processor)?;
                ticks += 1;
            }
            sample(
                EngineFrame::new(self.origin.epoch(), self.next),
                &self.values,
            );
            self.next += 1;
        }
        Ok(ticks)
    }
}

fn grid(
    caps: &FeedbackCapabilities,
    ports: &[ControlPort],
    limits: ControlLimits,
    spec: &GraphSpec,
) -> Result<(EngineFrame, u64), ControlError> {
    if !caps.is_permitted(SignalDomain::Control, FeedbackClass::ControlModulation) {
        return Err(ControlError::Capability);
    }
    let size = spec.nodes().len();
    if limits.max_frames == 0
        || size > limits.max_nodes
        || spec.connections().len() > limits.max_connections
    {
        return Err(ControlError::Budget);
    }
    if size == 0 || ports.len() != size {
        return Err(ControlError::Shape);
    }
    let origin = ports[0].origin;
    let quantum = u64::from(ports[0].frames_per_tick);
    if quantum == 0
        || ports.iter().any(|p| {
            p.clock != ClockDomainId::SAMPLE_CLOCK
                || p.origin != origin
                || u64::from(p.frames_per_tick) != quantum
        })
    {
        return Err(ControlError::Clock);
    }
    if ports.iter().any(|p| !p.initial.is_finite()) {
        return Err(ControlError::Nonfinite);
    }
    Ok((origin, quantum))
}
