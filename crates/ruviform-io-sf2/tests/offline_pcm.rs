//! Test only public APIs against first-party authoring records and known sample values.
#[path = "support/pcm_bank.rs"]
mod fixture;
use ruviform_io_sf2::{
    BankIdentity, Error,
    offline::{At, Event, Phase, RenderError, Session, prepare},
};
use sha2::{Digest, Sha256};
fn identity(b: &[u8]) -> BankIdentity {
    BankIdentity {
        byte_len: b.len() as u64,
        sha256: Sha256::digest(b).into(),
    }
}
fn on(key: u8) -> Event {
    Event::NoteOn { key, velocity: 127 }
}
fn off(key: u8) -> Event {
    Event::NoteOff { key }
}
fn cc(number: u8, value: u8) -> Event {
    Event::Control { number, value }
}
fn at(frame: u64, event: Event) -> At {
    At { frame, event }
}
fn sample(point: i16, gain: f64) -> f64 {
    f64::from(point) / 32768.0 * std::f64::consts::FRAC_1_SQRT_2 * gain
}
fn near(observed: [f32; 2], expected: f64) {
    for x in observed {
        assert!((f64::from(x) - expected).abs() < 1e-6, "{x} != {expected}");
    }
}
fn frame_bits(stereo: &[[f32; 2]]) -> Vec<[u32; 2]> {
    stereo.iter().map(|s| s.map(f32::to_bits)).collect()
}

#[test]
fn actual_selected_samples_and_stereo_recipe() {
    let bytes = fixture::bank();
    let id = identity(&bytes);
    for (bank, wave, ordinal) in [(0, fixture::B, 0), (42, fixture::A, 1)] {
        let p = prepare(&bytes, id, bank, 0).unwrap();
        let mut s = p.new_session();
        let b = s.render(128, &[at(0, on(60))]).unwrap();
        assert_eq!(b.recipe, p.recipe());
        assert_eq!(b.recipe.identity, id);
        assert_eq!(
            (
                b.recipe.bank,
                b.recipe.program,
                b.recipe.ordinal,
                b.recipe.sample_rate,
                b.recipe.channels
            ),
            (bank, 0, ordinal, 48_000, 2)
        );
        for (i, out) in b.stereo.iter().enumerate() {
            near(*out, sample(wave[i % 4], 1.0));
        }
        assert_eq!(s.voices().len(), usize::from(bank == 42));
    }
    let p = prepare(&bytes, id, 42, 0).unwrap();
    let mut s = p.new_session();
    near(
        s.render(1, &[at(0, on(61))]).unwrap().stereo[0],
        sample(fixture::A[0] + fixture::B[0], 1.0),
    );
    assert_eq!(s.voices().map(|v| v.sample).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn exact_frames_stable_ties_partition_independence_and_reset() {
    let bytes = fixture::bank();
    let p = prepare(&bytes, identity(&bytes), 42, 0).unwrap();
    let schedule = [
        at(0, on(60)),
        at(31, cc(7, 0)),
        at(128, cc(7, 127)),
        at(255, off(60)),
        at(256, cc(7, 64)),
        at(256, on(60)),
        at(384, Event::Reset),
        at(400, on(60)),
    ];
    let mut continuous = p.new_session();
    let a = continuous.render(501, &schedule).unwrap();
    for (i, out) in a.stereo.iter().enumerate() {
        let signal = if i < 255 {
            sample(
                fixture::A[i % 4],
                f64::from(u8::from(!(31..128).contains(&i))),
            )
        } else if i == 255 {
            sample(fixture::A[3], 1.0)
        } else if i < 384 {
            let r = i - 255;
            let tail = if r < 47 {
                sample(
                    fixture::A[i % 4],
                    10_f64.powf(-5.0 * f64::from(u32::try_from(r).unwrap()) / 47.0),
                )
            } else {
                0.0
            };
            (tail + sample(fixture::A[(i - 256) % 4], 1.0)) * (64.0_f64 / 127.0).powi(2)
        } else if i < 400 {
            0.0
        } else {
            sample(fixture::A[(i - 400) % 4], 1.0)
        };
        near(*out, signal);
    }
    for stride in [1, 31, 128, 255, 256] {
        let mut split = p.new_session();
        let mut out = Vec::new();
        while split.frame() < 501 {
            let start = split.frame();
            let end = (start + stride).min(501);
            let events: Vec<_> = schedule
                .iter()
                .copied()
                .filter(|e| (start..end).contains(&e.frame))
                .collect();
            out.extend(
                split
                    .render(usize::try_from(end - start).unwrap(), &events)
                    .unwrap()
                    .stereo,
            );
        }
        assert_eq!(frame_bits(&out), frame_bits(&a.stereo));
        assert_eq!(
            split.voices().collect::<Vec<_>>(),
            continuous.voices().collect::<Vec<_>>()
        );
    }
    for (first, second, onset) in [(cc(7, 0), on(60), 0), (on(60), cc(7, 0), 127)] {
        let mut s = p.new_session();
        near(
            s.render(1, &[at(0, first), at(0, second)]).unwrap().stereo[0],
            0.0,
        );
        assert_eq!(s.voices().next().unwrap().onset_volume, onset);
    }
}

fn add(s: &mut Session<'_, '_>, key: u8, count: usize) {
    s.render(1, &vec![at(s.frame(), on(key)); count]).unwrap();
}

fn unchanged_after_capacity_error(s: &mut Session<'_, '_>, key: u8, requested: usize) {
    let voices = s.voices().collect::<Vec<_>>();
    let mut control = s.clone();
    let frame = s.frame();
    assert_eq!(
        s.render(3, &[at(frame + 1, cc(7, 0)), at(frame + 1, on(key))])
            .unwrap_err(),
        RenderError::CapacityExceeded {
            active: voices.len(),
            requested
        }
    );
    assert_eq!(s.frame(), frame);
    assert_eq!(s.voices().collect::<Vec<_>>(), voices);
    assert_eq!(
        frame_bits(&s.render(3, &[]).unwrap().stereo),
        frame_bits(&control.render(3, &[]).unwrap().stereo)
    );
}

#[test]
fn capacity_counts_real_sustained_and_released_layers_atomically() {
    let bytes = fixture::bank();
    let p = prepare(&bytes, identity(&bytes), 42, 0).unwrap();
    let mut s = p.new_session();
    add(&mut s, 60, 63);
    assert_eq!(
        s.voices().map(|v| v.id).collect::<Vec<_>>(),
        (0..63).collect::<Vec<_>>()
    );
    unchanged_after_capacity_error(&mut s, 61, 2);
    add(&mut s, 60, 1);
    assert_eq!(s.voices().len(), 64);
    // First 63 were born at 0; the 64th at frame 4, one whole authored period later.
    let phase = usize::try_from(s.frame() % 4).unwrap();
    near(
        s.clone().render(1, &[]).unwrap().stereo[0],
        sample(fixture::A[phase], 64.0),
    );
    unchanged_after_capacity_error(&mut s, 60, 1);
    let f = s.frame();
    s.render(
        1,
        &[
            at(f, cc(64, 127)),
            at(
                f,
                Event::NoteOn {
                    key: 60,
                    velocity: 0,
                },
            ),
        ],
    )
    .unwrap();
    assert_eq!(s.voices().len(), 64);
    assert!(s.voices().all(|v| v.phase == Phase::Sustained));
    unchanged_after_capacity_error(&mut s, 60, 1);
    let f = s.frame();
    s.render(1, &[at(f, cc(64, 0))]).unwrap();
    assert_eq!(s.voices().len(), 64);
    assert!(s.voices().all(|v| v.phase == Phase::Release));
    unchanged_after_capacity_error(&mut s, 60, 1);
    s.render(43, &[]).unwrap();
    assert_eq!(s.voices().len(), 0);
    add(&mut s, 61, 1);
    assert_eq!(s.voices().map(|v| v.id).collect::<Vec<_>>(), [64, 65]);
    let p = prepare(&bytes, identity(&bytes), 0, 0).unwrap();
    let mut s = p.new_session();
    add(&mut s, 60, 64);
    s.render(127, &[]).unwrap();
    assert_eq!(s.voices().len(), 0);
    add(&mut s, 60, 1);
}

#[test]
fn reset_cut_is_silent_replay_is_fresh_and_invalid_blocks_never_publish() {
    let bytes = fixture::bank();
    let p = prepare(&bytes, identity(&bytes), 42, 0).unwrap();
    let mut s = p.new_session();
    s.render(
        8,
        &[
            at(0, on(61)),
            at(1, cc(64, 127)),
            at(2, off(61)),
            at(7, cc(7, 0)),
        ],
    )
    .unwrap();
    for (events, error) in [
        (vec![at(7, on(60))], RenderError::InvalidTimestamp),
        (vec![at(12, on(60))], RenderError::InvalidTimestamp),
        (
            vec![at(11, Event::Reset), at(10, on(61))],
            RenderError::InvalidTimestamp,
        ),
        (vec![at(8, cc(8, 0))], RenderError::UnsupportedController(8)),
        (
            vec![at(8, Event::ProgramChange { program: 0 })],
            RenderError::UnsupportedProgramChange,
        ),
        (vec![at(8, on(128))], RenderError::InvalidMidi),
    ] {
        assert_eq!(s.render(4, &events).unwrap_err(), error);
        assert_eq!(s.frame(), 8);
        assert_eq!(s.voices().len(), 2);
    }
    s.reset_to(55);
    assert_eq!(s.voices().len(), 0);
    assert!(
        s.render(10, &[])
            .unwrap()
            .stereo
            .iter()
            .all(|v| v.map(f32::to_bits) == [0, 0])
    );
    let mut fresh = p.new_session();
    assert_eq!(
        frame_bits(&s.render(150, &[at(65, on(60))]).unwrap().stereo),
        frame_bits(&fresh.render(150, &[at(0, on(60))]).unwrap().stereo)
    );
    s.reset_to(u64::MAX);
    assert_eq!(s.render(1, &[]).unwrap_err(), RenderError::FrameOverflow);
}

#[test]
fn no_fallback_for_mutated_bytes_ambiguous_missing_or_unsupported_selected_zone() {
    let mut bytes = fixture::bank();
    let id = identity(&bytes);
    assert_eq!(prepare(&bytes, id, 1, 0).unwrap_err(), Error::MissingPreset);
    let at = fixture::at(&bytes, *b"phdr") + 38 + 22;
    bytes[at..at + 2].fill(0);
    assert_eq!(
        prepare(&bytes, id, 42, 0).unwrap_err(),
        Error::DigestMismatch
    );
    assert_eq!(
        prepare(&bytes, identity(&bytes), 0, 0).unwrap_err(),
        Error::AmbiguousPreset
    );
    let mut bytes = fixture::bank();
    let at = fixture::at(&bytes, *b"igen") + 5 * 4 + 3 * 4;
    bytes[at..at + 2].copy_from_slice(&17u16.to_le_bytes()); // explicit pan on selected first layer
    assert_eq!(
        prepare(&bytes, identity(&bytes), 42, 0).unwrap_err(),
        Error::Unsupported
    );
    assert!(prepare(&bytes, identity(&bytes), 0, 0).is_ok());
}

#[test]
fn pcm_rate_pitch_envelope_and_velocity_do_not_fall_back_to_unity() {
    let mut bytes = fixture::bank();
    let sh = fixture::at(&bytes, *b"shdr");
    // Sample A is now 24 kHz with native root key 72; playing key 60 gives
    // 0.25 sample point per output frame. Use authored delay/attack 47 frames.
    bytes[sh + 36..sh + 40].copy_from_slice(&24_000u32.to_le_bytes());
    bytes[sh + 40] = 72;
    let igen = fixture::at(&bytes, *b"igen") + 20;
    for idx in [1, 2] {
        bytes[igen + 4 * idx + 2..igen + 4 * idx + 4].copy_from_slice(&(-12000i16).to_le_bytes());
    }
    let p = prepare(&bytes, identity(&bytes), 42, 0).unwrap();
    let mut s = p.new_session();
    let block = s
        .render(
            65,
            &[
                at(
                    0,
                    Event::NoteOn {
                        key: 60,
                        velocity: 64,
                    },
                ),
                at(61, off(60)),
            ],
        )
        .unwrap();
    for (i, out) in block.stereo.iter().enumerate() {
        let idx = (i / 4) % 4;
        let frac = f64::from(u32::try_from(i % 4).unwrap()) / 4.0;
        let velocity = (64.0_f64 / 127.0).powi(2);
        let gain = if i < 47 {
            0.0
        } else if i < 61 {
            f64::from(u32::try_from(i - 47).unwrap()) / 47.0
        } else {
            14.0 / 47.0 * 10_f64.powf(-5.0 * f64::from(u32::try_from(i - 61).unwrap()) / 47.0)
        };
        near(
            *out,
            (sample(fixture::A[idx], 1.0) * (1.0 - frac)
                + sample(fixture::A[(idx + 1) % 4], 1.0) * frac)
                * velocity
                * gain,
        );
    }
    // Release from 14/47 reaches -100 dB at ceil(47*(1+log10(14/47)/5))=43 frames.
    s.render(38, &[]).unwrap();
    assert_eq!(s.voices().len(), 1);
    s.render(1, &[]).unwrap();
    assert_eq!(s.voices().len(), 0);
}

#[test]
fn same_frame_pedal_and_release_order_changes_real_pcm_and_voice_lifetime() {
    let bytes = fixture::bank();
    let preset = prepare(&bytes, identity(&bytes), 42, 0).unwrap();
    for (first, second, sustained) in [(cc(64, 127), off(60), true), (off(60), cc(64, 127), false)]
    {
        let mut session = preset.new_session();
        let events = [at(0, on(60)), at(255, first), at(255, second)];
        let block = session.render(320, &events).unwrap();
        near(block.stereo[254], sample(fixture::A[2], 1.0));
        near(block.stereo[255], sample(fixture::A[3], 1.0));
        let gain = if sustained {
            1.0
        } else {
            10_f64.powf(-5.0 / 47.0)
        };
        near(block.stereo[256], sample(fixture::A[0], gain));
        near(
            block.stereo[302],
            if sustained {
                sample(fixture::A[2], 1.0)
            } else {
                0.0
            },
        );
        assert_eq!(session.voices().len(), usize::from(sustained));
        let mut split = preset.new_session();
        split.render(255, &events[..1]).unwrap();
        assert_eq!(split.voices().next().unwrap().phase, Phase::Held);
        split.render(1, &events[1..]).unwrap();
        assert_eq!(
            split.voices().next().unwrap().phase,
            if sustained {
                Phase::Sustained
            } else {
                Phase::Release
            }
        );
        assert_eq!(
            frame_bits(&split.render(64, &[]).unwrap().stereo),
            frame_bits(&block.stereo[256..])
        );
        assert_eq!(
            split.voices().collect::<Vec<_>>(),
            session.voices().collect::<Vec<_>>()
        );
    }
}
