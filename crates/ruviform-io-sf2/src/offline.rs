//! Dry PCM16 preview profile. See the crate README for the accepted zone
//! generators, envelope, controller and mixing laws; this is not a GM synth.
use crate::{BankIdentity, Error, inspect, preflight};

pub const RENDERER: &str = "ruviform/sf2-dry-pcm16-v1";
pub const SAMPLE_RATE: u32 = 48_000;
pub const MAX_VOICES: usize = 64;
pub const MAX_BLOCK_FRAMES: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Recipe {
    pub renderer: &'static str,
    pub identity: BankIdentity,
    pub bank: u16,
    pub program: u16,
    pub ordinal: usize,
    pub sample_rate: u32,
    pub channels: u8,
}

#[derive(Debug)]
pub(crate) struct Zone {
    pub key: [u8; 2],
    pub vel: [u8; 2],
    pub sample: usize,
    pub start: u32,
    pub end: u32,
    pub loop_start: u32,
    pub loop_end: u32,
    pub looping: bool,
    pub rate: u32,
    pub root: u8,
    pub delay: u32,
    pub attack: u32,
    pub release: u32,
}
#[derive(Debug)]
pub struct Prepared<'a> {
    recipe: Recipe,
    pcm: &'a [u8],
    zones: Vec<Zone>,
}

/// Verify the immutable byte slice and select one physical preset; never reopen or substitute.
pub fn prepare(
    bytes: &[u8],
    identity: BankIdentity,
    bank: u16,
    program: u16,
) -> Result<Prepared<'_>, Error> {
    let catalog = inspect(bytes, identity)?;
    let ordinal = catalog.select(bank, program)?.preset().ordinal;
    let (pcm, zones) = preflight::sample_zones(bytes, ordinal)?;
    Ok(Prepared {
        recipe: Recipe {
            renderer: RENDERER,
            identity,
            bank,
            program,
            ordinal,
            sample_rate: SAMPLE_RATE,
            channels: 2,
        },
        pcm,
        zones,
    })
}

impl<'a> Prepared<'a> {
    #[must_use]
    pub fn new_session(&self) -> Session<'_, 'a> {
        Session {
            preset: self,
            frame: 0,
            voices: Vec::new(),
            next_id: 0,
            volume: 127,
            sustain: false,
        }
    }
    #[must_use]
    pub const fn recipe(&self) -> Recipe {
        self.recipe
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Event {
    NoteOn { key: u8, velocity: u8 },
    NoteOff { key: u8 },
    Control { number: u8, value: u8 },
    ProgramChange { program: u8 },
    Reset,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct At {
    pub frame: u64,
    pub event: Event,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RenderError {
    InvalidMidi,
    UnsupportedController(u8),
    UnsupportedProgramChange,
    InvalidTimestamp,
    FrameOverflow,
    BlockLimit,
    CapacityExceeded { active: usize, requested: usize },
    VoiceIdOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Phase {
    Held,
    Sustained,
    Release,
}
/// Physical sample voice identity, stable for its lifetime even on repeated keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceInfo {
    pub id: u64,
    pub key: u8,
    pub zone: usize,
    pub sample: usize,
    pub phase: Phase,
    pub onset_volume: u8,
}
#[derive(Clone, Debug)]
struct Voice {
    info: VoiceInfo,
    velocity: u8,
    pos: f64,
    step: f64,
    age: u32,
    release_age: u32,
    release_frames: u32,
    release_start: f64,
}

#[derive(Debug)]
pub struct Rendered {
    pub recipe: Recipe,
    pub start: u64,
    pub stereo: Vec<[f32; 2]>,
}

#[derive(Debug, Clone)]
pub struct Session<'s, 'a> {
    preset: &'s Prepared<'a>,
    frame: u64,
    voices: Vec<Voice>,
    next_id: u64,
    volume: u8,
    sustain: bool,
}

impl Session<'_, '_> {
    #[must_use]
    pub const fn frame(&self) -> u64 {
        self.frame
    }
    pub fn voices(&self) -> impl ExactSizeIterator<Item = VoiceInfo> + '_ {
        self.voices.iter().map(|v| v.info)
    }
    /// Clear voices, envelopes and controllers; there is no queued event or look-ahead audio.
    pub fn reset_to(&mut self, frame: u64) {
        self.frame = frame;
        self.voices.clear();
        self.volume = 127;
        self.sustain = false;
    }

    /// Absolute events must belong to this half-open block; submit end-boundary events
    /// only with the next block. A failed block publishes neither audio nor state.
    pub fn render(&mut self, frames: usize, events: &[At]) -> Result<Rendered, RenderError> {
        if frames > MAX_BLOCK_FRAMES {
            return Err(RenderError::BlockLimit);
        }
        let end = self
            .frame
            .checked_add(frames as u64)
            .ok_or(RenderError::FrameOverflow)?;
        let mut previous = self.frame;
        for ev in events {
            if ev.frame < previous || ev.frame >= end {
                return Err(RenderError::InvalidTimestamp);
            }
            previous = ev.frame;
            match ev.event {
                Event::NoteOn { key, velocity } if key > 127 || velocity > 127 => {
                    return Err(RenderError::InvalidMidi);
                }
                Event::NoteOff { key } if key > 127 => return Err(RenderError::InvalidMidi),
                Event::Control { number, value } if number > 127 || value > 127 => {
                    return Err(RenderError::InvalidMidi);
                }
                Event::Control { number, .. } if !matches!(number, 7 | 64) => {
                    return Err(RenderError::UnsupportedController(number));
                }
                Event::ProgramChange { program } if program > 127 => {
                    return Err(RenderError::InvalidMidi);
                }
                Event::ProgramChange { .. } => return Err(RenderError::UnsupportedProgramChange),
                _ => (),
            }
        }
        let start = self.frame;
        let mut next = self.clone();
        let mut stereo = Vec::with_capacity(frames);
        for ev in events {
            next.draw_until(ev.frame, &mut stereo);
            next.apply(ev.event)?;
        }
        next.draw_until(end, &mut stereo);
        *self = next;
        Ok(Rendered {
            recipe: self.preset.recipe,
            start,
            stereo,
        })
    }

    fn apply(&mut self, e: Event) -> Result<(), RenderError> {
        match e {
            Event::NoteOn { key, velocity: 0 } | Event::NoteOff { key } => {
                for v in &mut self.voices {
                    if v.info.key == key && v.info.phase == Phase::Held {
                        if self.sustain {
                            v.info.phase = Phase::Sustained;
                        } else {
                            v.release(&self.preset.zones[v.info.zone]);
                        }
                    }
                }
            }
            Event::NoteOn { key, velocity } => {
                let matching = |z: &Zone| {
                    (z.key[0]..=z.key[1]).contains(&key)
                        && (z.vel[0]..=z.vel[1]).contains(&velocity)
                };
                let requested = self.preset.zones.iter().filter(|z| matching(z)).count();
                if requested > MAX_VOICES - self.voices.len() {
                    return Err(RenderError::CapacityExceeded {
                        active: self.voices.len(),
                        requested,
                    });
                }
                self.next_id
                    .checked_add(requested as u64)
                    .ok_or(RenderError::VoiceIdOverflow)?;
                for (zone, z) in self
                    .preset
                    .zones
                    .iter()
                    .enumerate()
                    .filter(|(_, z)| matching(z))
                {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.voices.push(Voice {
                        info: VoiceInfo {
                            id,
                            key,
                            zone,
                            sample: z.sample,
                            phase: Phase::Held,
                            onset_volume: self.volume,
                        },
                        velocity,
                        pos: f64::from(z.start),
                        step: f64::from(z.rate) / f64::from(SAMPLE_RATE)
                            * 2_f64.powf((f64::from(key) - f64::from(z.root)) / 12.0),
                        age: 0,
                        release_age: 0,
                        release_frames: 0,
                        release_start: 0.0,
                    });
                }
            }
            Event::Control { number: 7, value } => self.volume = value,
            Event::Control { number: 64, value } => {
                self.sustain = value >= 64;
                if !self.sustain {
                    for v in &mut self.voices {
                        if v.info.phase == Phase::Sustained {
                            v.release(&self.preset.zones[v.info.zone]);
                        }
                    }
                }
            }
            Event::Control { number, .. } => {
                return Err(RenderError::UnsupportedController(number));
            }
            Event::ProgramChange { .. } => return Err(RenderError::UnsupportedProgramChange),
            Event::Reset => self.reset_to(self.frame),
        }
        self.voices
            .retain(|v| v.live(&self.preset.zones[v.info.zone]));
        Ok(())
    }

    #[allow(clippy::cast_possible_truncation)] // bounded sum of at most 64 normalized samples
    fn draw_until(&mut self, end: u64, pcm: &mut Vec<[f32; 2]>) {
        let volume = (f64::from(self.volume) / 127.0).powi(2);
        while self.frame < end {
            let mut sum = 0.0;
            self.voices.retain_mut(|v| {
                let z = &self.preset.zones[v.info.zone];
                sum += v.sample(z, self.preset.pcm);
                v.live(z)
            });
            let mono = (sum * volume * std::f64::consts::FRAC_1_SQRT_2) as f32;
            pcm.push([mono, mono]);
            self.frame += 1;
        }
    }
}

impl Voice {
    fn live(&self, z: &Zone) -> bool {
        self.pos < f64::from(z.end)
            && (self.info.phase != Phase::Release || self.release_age < self.release_frames)
    }

    fn held_gain(&self, z: &Zone) -> f64 {
        if self.age < z.delay {
            0.0
        } else if z.attack == 0 {
            1.0
        } else {
            (f64::from(self.age - z.delay) / f64::from(z.attack)).min(1.0)
        }
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn release(&mut self, z: &Zone) {
        self.release_start = self.held_gain(z);
        // The SF2 volume release has a constant dB slope (100 dB over the
        // specified time from full scale), not a fixed lifetime from any level.
        self.release_frames = if self.release_start <= 1.0e-5 {
            0
        } else {
            (f64::from(z.release) * (1.0 + self.release_start.log10() / 5.0)).ceil() as u32
        };
        self.info.phase = Phase::Release;
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn sample(&mut self, z: &Zone, pcm: &[u8]) -> f64 {
        // Preflight bounds each sample in the shared smpl slice; pos is kept in [start,end).
        let i = self.pos.floor() as u32;
        let next = if z.looping && i + 1 == z.loop_end {
            z.loop_start
        } else {
            (i + 1).min(z.end - 1)
        };
        let point = |idx: u32| {
            let j = idx as usize * 2;
            f64::from(i16::from_le_bytes([pcm[j], pcm[j + 1]])) / 32768.0
        };
        let a = point(i);
        let signal = a + self.pos.fract() * (point(next) - a);
        let gain = if self.info.phase == Phase::Release {
            let g = self.release_start
                * 10_f64.powf(-5.0 * f64::from(self.release_age) / f64::from(z.release));
            self.release_age += 1;
            g
        } else {
            self.held_gain(z)
        };
        self.age = self.age.saturating_add(1);
        self.pos += self.step;
        if z.looping && self.pos >= f64::from(z.loop_end) {
            self.pos = f64::from(z.loop_start)
                + (self.pos - f64::from(z.loop_end)) % f64::from(z.loop_end - z.loop_start);
        }
        gain * signal * (f64::from(self.velocity) / 127.0).powi(2)
    }
}
