//! Generation-checked handles into caller-owned voice storage.
//! No stealing policy or DSP state lives here.
use std::num::NonZeroU64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceKey {
    pool: NonZeroU64,
    slot: u16,
    generation: u64,
}
impl VoiceKey {
    /// Validate with [`VoiceSlots::phase`] before indexing external data.
    #[must_use]
    pub const fn slot(self) -> u16 {
        self.slot
    }
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePhase {
    Playing,
    Releasing,
}
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceError {
    InvalidCapacity,
    Full,
    Exhausted,
    Stale,
    WrongPhase,
}

#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    generation: u64,
    phase: Option<VoicePhase>,
}

/// Single-owner voice table. Choose a pool id that cannot collide with
/// outstanding notifications, even after dropping and rebuilding a pool.
/// Prepare and destruction are non-RT. Start/reset scan at most capacity
/// entries; other operations are constant-time and never allocate.
#[derive(Debug)]
pub struct VoiceSlots {
    pool: NonZeroU64,
    slots: Vec<Entry>,
}
impl VoiceSlots {
    pub fn prepare(pool_id: NonZeroU64, capacity: u16) -> Result<Self, VoiceError> {
        if capacity == 0 {
            return Err(VoiceError::InvalidCapacity);
        }
        Ok(Self {
            pool: pool_id,
            slots: vec![Entry::default(); capacity.into()],
        })
    }
    fn get(&self, key: VoiceKey) -> Result<VoicePhase, VoiceError> {
        self.slots
            .get(usize::from(key.slot))
            .filter(|s| key.pool == self.pool && s.generation == key.generation)
            .and_then(|s| s.phase)
            .ok_or(VoiceError::Stale)
    }
    pub fn phase(&self, key: VoiceKey) -> Result<VoicePhase, VoiceError> {
        self.get(key)
    }
    fn issue(&mut self, slot: u16) -> Result<VoiceKey, VoiceError> {
        let e = &mut self.slots[usize::from(slot)];
        let generation = e.generation.checked_add(1).ok_or(VoiceError::Exhausted)?;
        *e = Entry {
            generation,
            phase: Some(VoicePhase::Playing),
        };
        Ok(VoiceKey {
            pool: self.pool,
            slot,
            generation,
        })
    }
    /// First reusable free slot. Saturated counters never wrap.
    pub fn try_start(&mut self) -> Result<VoiceKey, VoiceError> {
        let mut error = VoiceError::Full;
        for (i, s) in (0u16..).zip(&self.slots) {
            if s.phase.is_none() {
                if s.generation < u64::MAX {
                    return self.issue(i);
                }
                error = VoiceError::Exhausted;
            }
        }
        Err(error)
    }
    pub fn replace(&mut self, expected: VoiceKey) -> Result<VoiceKey, VoiceError> {
        self.get(expected)?;
        self.issue(expected.slot)
    }
    pub fn release(&mut self, key: VoiceKey) -> Result<(), VoiceError> {
        if self.get(key)? != VoicePhase::Playing {
            return Err(VoiceError::WrongPhase);
        }
        self.slots[usize::from(key.slot)].phase = Some(VoicePhase::Releasing);
        Ok(())
    }
    pub fn finish(&mut self, key: VoiceKey) -> Result<(), VoiceError> {
        if self.get(key)? != VoicePhase::Releasing {
            return Err(VoiceError::WrongPhase);
        }
        self.slots[usize::from(key.slot)].phase = None;
        Ok(())
    }
    pub fn reset(&mut self) {
        for s in &mut self.slots {
            s.phase = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    #[test]
    fn rt_voice_never_recycles_a_generation() {
        let pool = NonZeroU64::MIN;
        assert!(VoiceSlots::prepare(pool, 0).is_err());
        let mut voices = VoiceSlots::prepare(pool, 2).unwrap();
        let mut other = VoiceSlots::prepare(NonZeroU64::MAX, 1).unwrap();
        let foreign = other.try_start().unwrap();
        assert_no_alloc(|| {
            let a = voices.try_start().unwrap();
            let b = voices.try_start().unwrap();
            assert_eq!((a.slot(), b.slot()), (0, 1));
            assert_eq!(voices.try_start(), Err(VoiceError::Full));
            assert_eq!(voices.release(foreign), Err(VoiceError::Stale));
            assert_eq!(voices.finish(a), Err(VoiceError::WrongPhase));
            voices.release(a).unwrap();
            let c = voices.replace(a).unwrap();
            voices.release(c).unwrap();
            assert_eq!(voices.release(c), Err(VoiceError::WrongPhase));
            assert_eq!(voices.finish(a), Err(VoiceError::Stale));
            assert_eq!(voices.phase(c), Ok(VoicePhase::Releasing));
            assert_eq!(voices.phase(b), Ok(VoicePhase::Playing));
            voices.finish(c).unwrap();
            let d = voices.try_start().unwrap();
            voices.reset();
            let fresh = voices.try_start().unwrap();
            for stale in [a, b, c, d] {
                assert_eq!(voices.replace(stale), Err(VoiceError::Stale));
            }
            assert_eq!(voices.phase(fresh), Ok(VoicePhase::Playing));
        });
    }
    #[test]
    fn exhausted_slot_is_skipped() {
        let mut table = VoiceSlots::prepare(NonZeroU64::MIN, 2).unwrap();
        table.slots[0].generation = u64::MAX - 1;
        let last = table.try_start().unwrap();
        assert_eq!(table.replace(last), Err(VoiceError::Exhausted));
        assert_eq!(table.phase(last), Ok(VoicePhase::Playing));
        table.release(last).unwrap();
        table.finish(last).unwrap();
        assert_eq!(table.try_start().unwrap().slot(), 1);
        assert_eq!(table.try_start(), Err(VoiceError::Exhausted));
        assert_eq!(
            table.phase(VoiceKey { slot: 2, ..last }),
            Err(VoiceError::Stale)
        );
    }
    #[test]
    fn one_slot_operation_sequences() {
        let mut table = VoiceSlots::prepare(NonZeroU64::MIN, 1).unwrap();
        let mut would_steal = 0;
        for mut code in 0..5usize.pow(6) {
            table.reset();
            let mut active = None;
            let mut stale = None;
            let mut releasing = false;
            for _ in 0..6 {
                match (code % 5, active) {
                    (0, None) => {
                        active = Some(table.try_start().unwrap());
                        releasing = false;
                    }
                    (0, Some(_)) => assert_eq!(table.try_start(), Err(VoiceError::Full)),
                    (1, Some(k)) => {
                        stale = active;
                        active = Some(table.replace(k).unwrap());
                        releasing = false;
                    }
                    (2, Some(k)) if releasing => {
                        assert_eq!(table.release(k), Err(VoiceError::WrongPhase));
                    }
                    (2, Some(k)) => {
                        table.release(k).unwrap();
                        releasing = true;
                    }
                    (3, Some(k)) if releasing => {
                        table.finish(k).unwrap();
                        stale = active;
                        active = None;
                        releasing = false;
                    }
                    (3, Some(k)) => assert_eq!(table.finish(k), Err(VoiceError::WrongPhase)),
                    (4, _) => {
                        if let Some(k) = stale {
                            would_steal += usize::from(releasing);
                            assert_eq!(table.finish(k), Err(VoiceError::Stale));
                        }
                    }
                    _ => {}
                }
                if let Some(k) = active {
                    assert_eq!(
                        table.phase(k),
                        Ok(if releasing {
                            VoicePhase::Releasing
                        } else {
                            VoicePhase::Playing
                        })
                    );
                }
                if let Some(k) = stale {
                    assert_eq!(table.phase(k), Err(VoiceError::Stale));
                }
                code /= 5;
            }
        }
        assert_eq!(would_steal, 242);
    }
}
