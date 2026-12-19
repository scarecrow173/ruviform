//! Resolve only the chosen preset. The complete validated hydra is immutable:
//! no selector may point to a terminal, and each local selector is last.
use super::{Error, Table, dword, hydra, word};
use crate::offline::Zone;

struct Local {
    key: [u8; 2],
    velocity: [u8; 2],
    target: usize,
    looping: bool,
    delay: i16,
    attack: i16,
    release: i16,
}

impl Local {
    fn read(
        bag: &Table<'_>,
        gen_table: &Table<'_>,
        i: usize,
        instrument: bool,
    ) -> Result<Self, Error> {
        if bag.index(i, 2) != bag.index(i + 1, 2) {
            return Err(Error::Unsupported); // explicit modulators
        }
        let mut zone = Self {
            key: [0, 127],
            velocity: [0, 127],
            target: usize::MAX,
            looping: false,
            delay: -12000,
            attack: -12000,
            release: -12000,
        };
        for g in bag.index(i, 0)..bag.index(i + 1, 0) {
            let entry = gen_table.record(g);
            let amount = word(entry, 2);
            let signed = i16::from_le_bytes([entry[2], entry[3]]);
            match (word(entry, 0), instrument) {
                (43 | 44, _) => {
                    let range = amount.to_le_bytes();
                    if range[0] > range[1] || range[1] > 127 {
                        return Err(Error::Malformed);
                    }
                    if word(entry, 0) == 43 {
                        zone.key = range;
                    } else {
                        zone.velocity = range;
                    }
                }
                (41, false) | (53, true) => zone.target = usize::from(amount),
                (54, true) if amount <= 1 => zone.looping = amount == 1,
                (33 | 34 | 38, true) if signed == i16::MIN || (-12000..=5000).contains(&signed) => {
                    match word(entry, 0) {
                        33 => zone.delay = signed,
                        34 => zone.attack = signed,
                        _ => zone.release = signed,
                    }
                }
                _ => return Err(Error::Unsupported),
            }
        }
        if zone.target == usize::MAX {
            return Err(Error::Unsupported);
        } // global zone
        Ok(zone)
    }
}

fn intersect(a: [u8; 2], b: [u8; 2]) -> [u8; 2] {
    [a[0].max(b[0]), a[1].min(b[1])]
}

// SF2 timecents; zero-duration sentinel, otherwise nearest sample at the fixed rate.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn frames(tc: i16) -> u32 {
    if tc == i16::MIN {
        0
    } else {
        (48_000.0 * 2_f64.powf(f64::from(tc) / 1200.0)).round() as u32
    }
}

pub(crate) fn sample_zones(bytes: &[u8], ordinal: usize) -> Result<(&[u8], Vec<Zone>), Error> {
    let h = hydra(bytes)?;
    let pcm = h.sample_data;
    let mut zones = Vec::new();
    // Reused instruments can otherwise induce quadratic expansion from a small bank.
    let mut pairs = 0usize;
    for p in h.ph.index(ordinal, 24)..h.ph.index(ordinal + 1, 24) {
        let preset = Local::read(&h.pb, &h.pg, p, false)?;
        for i in h.ih.index(preset.target, 20)..h.ih.index(preset.target + 1, 20) {
            pairs += 1;
            if pairs > 4096 {
                return Err(Error::RecordLimit);
            }
            let inst = Local::read(&h.ib, &h.ig, i, true)?;
            let sh = h.sh.record(inst.target);
            if word(sh, 44) != 1
                || sh[40] > 127
                || sh[41] != 0
                || !(400..=192_000).contains(&dword(sh, 36))
            {
                return Err(Error::Unsupported);
            }
            let key = intersect(preset.key, inst.key);
            let vel = intersect(preset.velocity, inst.velocity);
            if key[0] > key[1] || vel[0] > vel[1] {
                continue;
            }
            zones.push(Zone {
                key,
                vel,
                sample: inst.target,
                start: dword(sh, 20),
                end: dword(sh, 24),
                loop_start: dword(sh, 28),
                loop_end: dword(sh, 32),
                looping: inst.looping,
                rate: dword(sh, 36),
                root: sh[40],
                delay: frames(inst.delay),
                attack: frames(inst.attack),
                release: frames(inst.release),
            });
        }
    }
    if zones.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok((pcm, zones))
}
