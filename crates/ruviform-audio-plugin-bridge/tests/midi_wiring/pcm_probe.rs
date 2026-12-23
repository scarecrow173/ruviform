//! Shared test-only host/PCM wiring; the musical oracle is owned by each instrument.
use super::*;
use std::marker::PhantomData;

pub(super) trait ProbeVoice: Default + Send + 'static {
    fn midi(&mut self, event: MidiEvent);
    fn pcm(&mut self) -> [f32; 2];
}

struct Trace {
    frames: usize,
    received: Vec<(usize, MidiEvent)>,
}
struct Instrument<V> {
    voice: V,
    trace: Arc<Mutex<Trace>>,
}
impl<V: ProbeVoice> PluginProcessor for Instrument<V> {
    fn prepare(&mut self, _: &ProcessConfig, _: &mut ProcessContext) -> Result<(), PrepareError> {
        Ok(())
    }
    fn process<I: BufferView, O: BufferViewMut>(
        &mut self,
        _: &[I],
        outputs: &mut [O],
        events: EventList<'_>,
        _: Option<TransportInfo>,
        _: &mut ProcessContext,
    ) -> ProcessResult {
        let mut trace = self.trace.lock().unwrap();
        let start = trace.frames;
        let out = &mut outputs[0];
        let mut pending = events.iter().peekable();
        for frame in 0..out.frames() {
            while let Some(e) = pending.next_if(|e| usize::try_from(e.frame_offset()) == Ok(frame))
            {
                if let EventKind::Midi(midi) = e.kind() {
                    trace.received.push((start + frame, midi));
                    self.voice.midi(midi);
                }
            }
            for (ch, value) in self.voice.pcm().into_iter().enumerate() {
                out.channel_mut(ch).unwrap()[frame] = value;
            }
        }
        trace.frames += out.frames();
        ProcessResult::CONTINUE
    }
}
impl<V: ProbeVoice> Plugin for Instrument<V> {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn params(&self) -> &[ParamInfo] {
        &[]
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        Some(&BUSES)
    }
}
struct Factory<V> {
    trace: Arc<Mutex<Trace>>,
    marker: PhantomData<fn() -> V>,
}
impl<V: ProbeVoice> Factory<V> {
    fn instrument(&self) -> Instrument<V> {
        Instrument {
            voice: V::default(),
            trace: self.trace.clone(),
        }
    }
}
impl<V: ProbeVoice> PluginFactory for Factory<V> {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn create(&self) -> Box<dyn ErasedPlugin> {
        ruviform_plugin_core::erase(self.instrument())
    }
    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(self.instrument()))
    }
}
pub(super) struct PcmPlayer<V> {
    rig: Rig,
    sink: PortId,
    trace: Arc<Mutex<Trace>>,
    marker: PhantomData<fn() -> V>,
}
impl<V: ProbeVoice> PcmPlayer<V> {
    pub(super) fn new(entries: &[(u64, u64, EventKind)]) -> Self {
        let trace = Arc::new(Mutex::new(Trace {
            frames: 0,
            received: Vec::with_capacity(512),
        }));
        let factory = Box::new(Factory::<V> {
            trace: trace.clone(),
            marker: PhantomData,
        });
        let (mut rig, sink) =
            build_rig_with_factory(128, false, Arc::new(Mutex::new(Recording::new())), factory);
        rig.control.install_plan(plan_with(entries), 0).unwrap();
        rig.control.request(TransportCommand::Play, 0).unwrap();
        Self {
            rig,
            sink,
            trace,
            marker: PhantomData,
        }
    }
    pub(super) fn replace(&mut self, entries: &[(u64, u64, EventKind)]) {
        self.rig
            .control
            .install_plan(plan_with_generation(entries, 2), 0)
            .unwrap();
    }
    pub(super) fn request(&mut self, cmd: TransportCommand) {
        self.rig.control.request(cmd, 0).unwrap();
    }
    pub(super) fn seek(&mut self, frame: i64) {
        self.request(TransportCommand::Seek(MediaTime::new(frame, base())));
    }
    pub(super) fn at(&self, frame: usize) -> Vec<MidiEvent> {
        self.trace
            .lock()
            .unwrap()
            .received
            .iter()
            .filter(|(f, _)| *f == frame)
            .map(|(_, e)| *e)
            .collect()
    }
    pub(super) fn block(&mut self, frames: usize, warm: bool) -> [Vec<f32>; 2] {
        {
            let mut t = self.trace.lock().unwrap();
            t.frames = 0;
            t.received.clear();
        }
        feed(&mut self.rig.rt, self.rig.src_out, frames);
        let ctx = RtContext::mint();
        let mut process = || self.rig.rt.process(frames, &ctx).unwrap();
        #[cfg(debug_assertions)]
        if warm {
            assert_no_alloc::assert_no_alloc(process);
        } else {
            process();
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = warm;
            process();
        }
        let slot = self.rig.rt.output_reader(self.sink).unwrap();
        std::array::from_fn(|i| slot.data.channel(i).unwrap()[..frames].to_vec())
    }
}
