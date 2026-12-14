//! FB-D: one handoff for disjoint audio and scalar control feedback SCCs.
//! No intra-block control→audio modulation, processor reuse or live edits of
//! an individual domain. A replacement always starts with both histories cold.
//! Stop the callback and drop both endpoints off RT (RT endpoint first).
use super::control::{ControlError, ControlLimits, ControlPort, ControlSchedule};
use super::{
    ActivationError, AudioFeedbackOptions, CompileError, Compiler, CompilerConfig, GraphRuntime,
    NodeFactory, ProcessError, RtRuntime, Slot,
};
use core::cell::{Ref, RefMut};
use ruviform_graph::{FeedbackClass, FeedbackValidator, GraphSpec, NodeId, PortId, SignalDomain};
use ruviform_media_core::{EngineFrame, PlanGeneration};
use ruviform_rt::{Consumer, Producer, RtContext, channel};

#[derive(Debug)]
#[non_exhaustive]
pub enum MixedError {
    Busy,
    NoActivePlan,
    Capability,
    Shape,
    GenerationOverflow,
    Control(ControlError),
    Audio(CompileError),
    Install(ActivationError),
    Process(ProcessError),
}

struct Bank {
    generation: PlanGeneration,
    audio: RtRuntime,
    control: ControlSchedule,
    needs_reset: bool,
}

/// Non-RT endpoint. At most one replacement waits in the inbound queue.
pub struct MixedOwner {
    config: CompilerConfig,
    generation: u64,
    submit: Producer<Box<Bank>>,
    retired: Consumer<Box<Bank>>,
}

/// RT endpoint. Call activate before feeding inputs, never mid-block.
/// Both free-standing processors and user hooks must obey the RT contract.
pub struct MixedRt {
    incoming: Consumer<Box<Bank>>,
    retire: Producer<Box<Bank>>,
    active: Option<Box<Bank>>,
    deferred: Option<Box<Bank>>,
}

impl MixedOwner {
    #[must_use]
    pub fn new(config: CompilerConfig) -> (Self, MixedRt) {
        let (submit, incoming) = channel(1);
        let (retire, retired) = channel(1);
        (
            Self {
                config,
                generation: 0,
                submit,
                retired,
            },
            MixedRt {
                incoming,
                retire,
                active: None,
                deferred: None,
            },
        )
    }

    /// Non-RT. Drop a retired bank (including all processors and rings).
    pub fn collect(&mut self) -> bool {
        self.retired.try_pop().is_ok()
    }

    /// The same capability set, epoch and maximum block size govern both
    /// domains. Reject before handoff on any error. A factory is consulted
    /// only for fresh audio nodes, never for control or existing instances.
    /// Each outstanding bank has its own full capacity, not shared scratch.
    pub fn publish(
        &mut self,
        spec: &GraphSpec,
        factory: &mut dyn NodeFactory,
        options: &AudioFeedbackOptions,
        ports: &[ControlPort],
        limits: ControlLimits,
    ) -> Result<PlanGeneration, MixedError> {
        if self.submit.is_full() {
            return Err(MixedError::Busy);
        }
        let caps = &options.capabilities;
        if !caps.is_permitted(SignalDomain::Audio, FeedbackClass::DspFeedback)
            || !caps.is_permitted(SignalDomain::Control, FeedbackClass::ControlModulation)
        {
            return Err(MixedError::Capability);
        }
        if usize::try_from(limits.max_frames) != Ok(self.config.max_frames)
            || ports
                .iter()
                .any(|p| p.origin.epoch() != options.epoch || p.clock != options.clock)
        {
            return Err(MixedError::Control(ControlError::Clock));
        }
        let validator = FeedbackValidator::new(caps.clone());
        let validated = validator.validate(spec).map_err(|_| MixedError::Shape)?;
        if !validated
            .feedback_sccs()
            .iter()
            .any(|s| s.domain == SignalDomain::Control)
        {
            return Err(MixedError::Shape);
        }
        let (audio_spec, control_spec) = spec
            .split_disjoint(SignalDomain::Audio, SignalDomain::Control)
            .ok_or(MixedError::Shape)?;
        let graph = validator
            .validate(&audio_spec)
            .map_err(|_| MixedError::Shape)?;
        let generation = PlanGeneration::new(
            self.generation
                .checked_add(1)
                .ok_or(MixedError::GenerationOverflow)?,
        );
        let control = ControlSchedule::prepare(&control_spec, caps, ports, generation, limits)
            .map_err(MixedError::Control)?;
        let (mut owner, mut audio) = GraphRuntime::new(&self.config, self.config.max_processors, 1);
        owner.last_attempt = self.generation;
        let compiled = Compiler::new(self.config.clone())
            .compile_feedback(&graph, factory, &owner, options)
            .map_err(MixedError::Audio)?;
        owner.publish(compiled).map_err(MixedError::Install)?;
        audio.freeze(owner);
        self.submit
            .try_push(Box::new(Bank {
                generation,
                audio,
                control,
                needs_reset: false,
            }))
            .map_err(|_| MixedError::Busy)?;
        self.generation = generation.get();
        Ok(generation)
    }
}

impl MixedRt {
    /// Bounded block-boundary swap. If the owner has not drained a displaced
    /// bank, hold it without dropping it and defer further swaps until drained.
    pub fn activate(&mut self) -> Option<PlanGeneration> {
        if let Some(old) = self.deferred.take()
            && let Err(full) = self.retire.try_push(old)
        {
            self.deferred = Some(full.into_inner());
            return self.generation();
        }
        if let Ok(next) = self.incoming.try_pop()
            && let Some(old) = self.active.replace(next)
            && let Err(full) = self.retire.try_push(old)
        {
            self.deferred = Some(full.into_inner());
        }
        self.generation()
    }

    #[must_use]
    pub fn generation(&self) -> Option<PlanGeneration> {
        self.active.as_ref().map(|bank| bank.generation)
    }

    /// Order of values presented to the sample hook.
    #[must_use]
    pub fn control_nodes(&self) -> Option<&[NodeId]> {
        Some(self.active.as_ref()?.control.nodes())
    }

    #[must_use]
    pub fn input_writer(&self, port: PortId, frames: usize) -> Option<RefMut<'_, Slot>> {
        self.active.as_ref()?.audio.input_writer(port, frames)
    }

    #[must_use]
    pub fn output_reader(&self, port: PortId) -> Option<Ref<'_, Slot>> {
        self.active.as_ref()?.audio.output_reader(port)
    }

    /// Restart both histories on seek, loop or epoch change, including when
    /// seeking to the previously expected frame. Reset external DSP state too.
    pub fn reset(&mut self, origin: EngineFrame) -> Result<(), MixedError> {
        let bank = self.active.as_mut().ok_or(MixedError::NoActivePlan)?;
        bank.audio.invalidate_position();
        bank.control.reset(origin, bank.generation);
        bank.needs_reset = false;
        Ok(())
    }

    /// Like reset, but retain the declared grid phase instead of rebasing
    /// tick zero at the callback boundary.
    pub fn restart_at(&mut self, start: EngineFrame) -> Result<(), MixedError> {
        let bank = self.active.as_mut().ok_or(MixedError::NoActivePlan)?;
        bank.audio.invalidate_position();
        bank.control.restart_at(start);
        bank.needs_reset = false;
        Ok(())
    }

    /// Evaluate control ticks and one audio block. Returns the tick count.
    /// A discontinuity must be acknowledged with reset. A nonfinite hook can
    /// already have emitted a prefix: discard that block and reset before retry.
    pub fn process_at(
        &mut self,
        start: EngineFrame,
        frames: u32,
        ctx: &RtContext,
        processor: impl FnMut(NodeId, u64, f32) -> f32,
        sample: impl FnMut(EngineFrame, &[f32]),
    ) -> Result<u32, MixedError> {
        let bank = self.active.as_mut().ok_or(MixedError::NoActivePlan)?;
        if bank.needs_reset {
            return Err(MixedError::Control(ControlError::Discontinuity));
        }
        let count =
            usize::try_from(frames).map_err(|_| MixedError::Control(ControlError::Budget))?;
        let ticks = bank
            .control
            .process(start, bank.generation, frames, processor, sample)
            .map_err(|error| {
                bank.needs_reset = error == ControlError::Nonfinite;
                MixedError::Control(error)
            })?;
        // The control preflight already checked the identical frame budget.
        bank.audio
            .process_at(start, count, ctx)
            .map_err(MixedError::Process)?;
        Ok(ticks)
    }
}
