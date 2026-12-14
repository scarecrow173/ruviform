//! Strict MSB-first CC14 / RPN / NRPN side observations, not MIDI filtering.
//! Keep one observer per input and group. On a loss of unknown position,
//! forward only raw messages for that batch, then reset before resuming.
//! Operations are fixed-space, allocation-free and RT-suitable.
use crate::{
    MidiChannel, MidiController, MidiController14, MidiControllerSpace as Space, MidiValue,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControllerError {
    DataEntryConflict,
    InvalidData,
    NotSevenBit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControllerAddress {
    Pair(MidiController),
    Parameter(Space, MidiController14),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControllerObservationValue {
    Coarse7(u8),
    Combined14(u16),
    /// Payload is retained, not a step size.
    Increment {
        raw: u8,
    },
    /// Payload is retained, not a step size.
    Decrement {
        raw: u8,
    },
}

/// Attach this to the completing source CC's timestamp and ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControllerObservation {
    pub channel: MidiChannel,
    pub address: ControllerAddress,
    pub value: ControllerObservationValue,
}

#[derive(Debug, Clone, Copy, Default)]
enum Selection {
    #[default]
    None,
    Waiting(Space, u8),
    Selected(Space, MidiController14),
}
#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    selection: Selection,
    data: Option<u8>,
    pairs: [Option<u8>; 32],
}

/// Observe a side channel of derived values, at most one per input CC.
/// Only configured pairs are grouped. Data Entry is reserved for parameters.
#[derive(Debug, Clone)]
pub struct Midi1ControllerObserver {
    mask: u32,
    channels: [Channel; 16],
}

fn combine(high: u8, low: u8) -> u16 {
    u16::from(high) * 128 + u16::from(low)
}

impl Midi1ControllerObserver {
    /// Bit n selects controllers n and n+32, except Data Entry (6 and 38).
    pub fn new(pair_mask: u32) -> Result<Self, ControllerError> {
        if pair_mask & (1 << 6) != 0 {
            return Err(ControllerError::DataEntryConflict);
        }
        Ok(Self {
            mask: pair_mask,
            channels: [Channel::default(); 16],
        })
    }
    /// Forget all observations, retaining the configured pair mask.
    pub fn reset_all(&mut self) {
        self.channels.fill(Channel::default());
    }

    /// Call only for a CC from a known MIDI 1.0 source. An exact round-trip
    /// alone does not prove provenance. Lossy narrowing leaves state intact.
    pub fn observe_midi1_value(
        &mut self,
        channel: MidiChannel,
        controller: MidiController,
        value: u32,
    ) -> Result<Option<ControllerObservation>, ControllerError> {
        let data = MidiValue::as_u7(value);
        if MidiValue::from_u7(data) != value {
            return Err(ControllerError::NotSevenBit);
        }
        self.observe_cc(channel, controller, data)
    }

    /// Process an unmodified 7-bit data byte. No stale fine value is reused.
    pub fn observe_cc(
        &mut self,
        channel: MidiChannel,
        controller: MidiController,
        data: u8,
    ) -> Result<Option<ControllerObservation>, ControllerError> {
        if data > 127 {
            return Err(ControllerError::InvalidData);
        }
        let state = &mut self.channels[usize::from(channel.get())];
        Ok(state
            .observe(self.mask, controller, data)
            .map(|(address, value)| ControllerObservation {
                channel,
                address,
                value,
            }))
    }
}
impl Channel {
    fn observe(
        &mut self,
        mask: u32,
        controller: MidiController,
        b: u8,
    ) -> Option<(ControllerAddress, ControllerObservationValue)> {
        use ControllerObservationValue::{Coarse7, Combined14, Decrement, Increment};
        let cc = controller.get();
        match cc {
            101 | 99 => {
                self.selection = Selection::Waiting(
                    if cc == 101 {
                        Space::Registered
                    } else {
                        Space::Assignable
                    },
                    b,
                );
                self.data = None;
            }
            100 | 98 => {
                self.data = None;
                self.selection = match self.selection {
                    Selection::Waiting(space, hi)
                        if (space == Space::Registered) == (cc == 100) =>
                    {
                        let address = combine(hi, b);
                        if space == Space::Registered && address == 16383 {
                            Selection::None
                        } else {
                            Selection::Selected(
                                space,
                                MidiController14::new(address).expect("two 7-bit bytes"),
                            )
                        }
                    }
                    _ => Selection::None,
                };
            }
            6 | 38 | 96 | 97 => {
                let Selection::Selected(space, n) = self.selection else {
                    return None;
                };
                let value = match cc {
                    6 => {
                        self.data = Some(b);
                        Coarse7(b)
                    }
                    38 => Combined14(combine(self.data?, b)),
                    96 => {
                        self.data = None;
                        Increment { raw: b }
                    }
                    _ => {
                        self.data = None;
                        Decrement { raw: b }
                    }
                };
                return Some((ControllerAddress::Parameter(space, n), value));
            }
            121 => *self = Self::default(),
            0..=63 if mask & (1 << (cc % 32)) != 0 => {
                let base = cc % 32;
                let high = &mut self.pairs[usize::from(base)];
                let value = if cc < 32 {
                    *high = Some(b);
                    Coarse7(b)
                } else {
                    Combined14(combine((*high)?, b))
                };
                return Some((
                    ControllerAddress::Pair(MidiController::new(base).expect("CC base")),
                    value,
                ));
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ControllerObservationValue::{Coarse7, Combined14, Decrement, Increment};
    fn cc(obs: &mut Midi1ControllerObserver, c: u8, x: u8, b: u8) -> Option<ControllerObservation> {
        obs.observe_cc(
            MidiChannel::new(c).unwrap(),
            MidiController::new(x).unwrap(),
            b,
        )
        .unwrap()
    }
    #[test]
    fn strict_selection_is_invariant_to_every_partition() {
        let input = [
            (2, 101, 0),
            (2, 100, 7),
            (3, 6, 42),
            (2, 6, 42),
            (2, 38, 5),
            (2, 38, 127),
            (2, 99, 2),
            (2, 38, 127),
            (2, 98, 3),
            (2, 96, 99),
            (2, 6, 127),
            (2, 38, 127),
            (2, 101, 127),
            (2, 100, 127),
            (2, 6, 1),
            (2, 121, 0),
            (2, 38, 1),
        ];
        let r = Space::Registered;
        let nr = Space::Assignable;
        let expected = [
            (4, r, 7, Coarse7(42)),
            (5, r, 7, Combined14(5381)),
            (6, r, 7, Combined14(5503)),
            (10, nr, 259, Increment { raw: 99 }),
            (11, nr, 259, Coarse7(127)),
            (12, nr, 259, Combined14(16383)),
        ];
        for split in 0..=input.len() {
            let mut obs = Midi1ControllerObserver::new(0).unwrap();
            let mut cursor = 0;
            let mut count = 0;
            for block in [&input[..split], &input[split..]] {
                for &(ch, n, b) in block {
                    cursor += 1;
                    if let Some(o) = assert_no_alloc::assert_no_alloc(|| cc(&mut obs, ch, n, b)) {
                        let (position, space, addr, val) = expected[count];
                        assert_eq!(
                            (cursor, o.channel.get(), o.address, o.value),
                            (
                                position,
                                2,
                                ControllerAddress::Parameter(
                                    space,
                                    MidiController14::new(addr).unwrap()
                                ),
                                val
                            )
                        );
                        count += 1;
                    }
                }
            }
            assert_eq!(count, expected.len());
        }
    }

    #[test]
    fn ordinary_pair_boundaries_loss_and_selector_invalidation() {
        assert!(Midi1ControllerObserver::new(1 << 6).is_err());
        let mut a = Midi1ControllerObserver::new((1 << 1) | (1 << 31)).unwrap();
        let mut other = a.clone();
        assert_eq!(cc(&mut a, 0, 33, 7), None);
        assert_eq!(cc(&mut a, 0, 1, 2).unwrap().value, Coarse7(2));
        assert_eq!(cc(&mut other, 0, 33, 7), None);
        let ch = MidiChannel::new(0).unwrap();
        let id = MidiController::new(1).unwrap();
        assert_eq!(a.observe_cc(ch, id, 128), Err(ControllerError::InvalidData));
        assert_eq!(
            a.observe_midi1_value(ch, id, 1),
            Err(ControllerError::NotSevenBit)
        );
        assert_eq!(cc(&mut a, 0, 33, 7).unwrap().value, Combined14(263));
        assert_eq!(cc(&mut a, 0, 121, 0), None);
        assert_eq!(cc(&mut a, 0, 33, 7), None);
        for b in 0..128 {
            assert_eq!(
                a.observe_midi1_value(ch, id, MidiValue::from_u7(b))
                    .unwrap()
                    .unwrap()
                    .value,
                Coarse7(b)
            );
            for lo in 0..128 {
                assert_eq!(
                    cc(&mut a, 0, 33, lo).unwrap().value,
                    Combined14(u16::from(b) * 128 + u16::from(lo))
                );
            }
        }
        cc(&mut a, 15, 31, 127);
        assert_eq!(cc(&mut a, 15, 63, 127).unwrap().value, Combined14(16383));
        a.reset_all();
        assert_eq!(cc(&mut a, 15, 63, 127), None);
        for (n, b) in [
            (98, 4),
            (6, 5),
            (99, 127),
            (100, 127),
            (38, 5),
            (99, 127),
            (98, 127),
        ] {
            assert!(cc(&mut a, 0, n, b).is_none());
        }
        assert_eq!(cc(&mut a, 0, 97, 3).unwrap().value, Decrement { raw: 3 });
        cc(&mut a, 0, 6, 1);
        cc(&mut a, 0, 99, 127);
        cc(&mut a, 0, 98, 127);
        assert_eq!(cc(&mut a, 0, 38, 1), None);
    }
}
