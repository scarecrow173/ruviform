use super::*;

fn bend_at(group: u8, channel: u8, value: i32) -> MidiEvent {
    MidiEvent {
        group: MidiGroup::new(group).unwrap(),
        channel: MidiChannel::new(channel).unwrap(),
        ..bend(value)
    }
}

fn process(rig: &mut Rig, frames: usize) {
    feed(&mut rig.rt, rig.src_out, frames);
    rig.rt.process(frames, &RtContext::mint()).expect("process");
}

fn process_warmed_seek(rig: &mut Rig, frames: usize) {
    #[cfg(debug_assertions)]
    {
        feed(&mut rig.rt, rig.src_out, frames);
        let ctx = RtContext::mint();
        assert_no_alloc::assert_no_alloc(|| {
            rig.rt.process(frames, &ctx).expect("warmed seek");
        });
    }
    #[cfg(not(debug_assertions))]
    process(rig, frames);
}

fn seek(rig: &mut Rig, frame: i64) {
    rig.control
        .request(TransportCommand::Seek(MediaTime::new(frame, base())), 0)
        .unwrap();
}

fn attacks_on(rig: &Rig, call: usize) -> Vec<(u8, u8, u8, Option<i32>)> {
    rig.rec
        .lock()
        .unwrap()
        .attacks
        .iter()
        .filter(|attack| attack.call == call && attack.offset == 0)
        .map(|attack| {
            (
                attack.group,
                attack.channel,
                attack.key,
                attack.bend_at_attack,
            )
        })
        .collect()
}

#[test]
fn exact_bends_reach_synthetic_attack_without_reordering_authored_events() {
    let mut rig = build_rig(128, false);
    rig.control
        .install_plan(
            plan_with(&[
                (0, 0, me(bend(-900))),
                (0, 1, me(bend_at(1, 0, 444))),
                (4, 2, me(note_on(60))),
                (4, 3, me(note_on_at(1, 0, 61))),
                (64, 4, me(bend(100))),
                (64, 5, me(note_on(65))),
                (64, 6, me(bend_at(1, 1, -123))),
                (64, 7, me(bend(200))),
                (96, 8, me(bend(-800))),
            ]),
            0,
        )
        .unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    process(&mut rig, 128);
    seek(&mut rig, 64);
    process_warmed_seek(&mut rig, 128);

    // The warm callback leaves -800 on ch0, not the desired 200.
    // The ordinary note between its two bends keeps the authored 100,
    // while a generated attack waits for 200. Unrelated group/channel
    // state cannot delay or bend the separate group-1/channel-0 note.
    assert_eq!(
        attacks_on(&rig, 1),
        [
            (1, 0, 61, Some(444)),
            (0, 0, 65, Some(100)),
            (0, 0, 60, Some(200))
        ]
    );
    assert_eq!(
        events_of(&rig.rec)[1],
        [
            (0, Ev::Off(60)),
            (0, Ev::OffAt(1, 0, 61)),
            (0, Ev::Off(65)),
            (0, Ev::BendAt(1, 0, 444)),
            (0, Ev::OnAt(1, 0, 61)),
            (0, Ev::Bend(100)),
            (0, Ev::On(65)),
            (0, Ev::BendAt(1, 1, -123)),
            (0, Ev::Bend(200)),
            (0, Ev::On(60)),
            (32, Ev::Bend(-800))
        ]
    );
}

#[test]
fn loop_reentry_applies_exact_bend_and_stop_does_not_reset_it() {
    let mut rig = build_rig(128, false);
    rig.control
        .install_plan(
            plan_with(&[
                (0, 0, me(bend(11))),
                (16, 1, me(note_on(60))),
                (64, 2, me(bend(400))),
                (128, 3, me(bend(-900))),
            ]),
            0,
        )
        .unwrap();
    rig.control
        .request(
            TransportCommand::SetLoop(MediaRange::new(
                MediaTime::new(64, base()),
                MediaDuration::new(128, base()),
            )),
            0,
        )
        .unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    process(&mut rig, 128);
    process(&mut rig, 384);

    let calls = events_of(&rig.rec);
    let mut wraps = 0;
    for (i, call) in calls.iter().enumerate().skip(1) {
        if call.contains(&(0, Ev::Off(60))) {
            wraps += 1;
            assert_eq!(
                &call[..3],
                &[(0, Ev::Off(60)), (0, Ev::Bend(400)), (0, Ev::On(60))]
            );
            assert_eq!(attacks_on(&rig, i), [(0, 0, 60, Some(400))]);
            assert_eq!(
                call.iter()
                    .filter(|&&event| event == (0, Ev::Bend(400)))
                    .count(),
                1
            );
        }
    }
    assert!(wraps >= 2, "{calls:?}");
    rig.control.request(TransportCommand::Stop, 0).unwrap();
    process(&mut rig, 64);
    assert_eq!(events_of(&rig.rec)[calls.len()], [(0, Ev::Off(60))]);
}

#[test]
fn seeking_before_automation_uses_only_the_current_plan_explicit_initial_bend() {
    for initial in [Some(-300), None] {
        let mut rig = build_rig(128, false);
        let mut program = vec![(10, 1, me(note_on(60))), (64, 2, me(bend(700)))];
        if let Some(value) = initial {
            // The plan owner places an explicit initial event at the
            // start with an earlier source sequence; no host default.
            program.push((0, 0, me(bend(value))));
        }
        rig.control.install_plan(plan_with(&program), 0).unwrap();
        rig.control.request(TransportCommand::Play, 0).unwrap();
        process(&mut rig, 128);
        seek(&mut rig, 32);
        process(&mut rig, 64);
        // With no plan history the physical instrument retains 700;
        // there's no claim that this sticky endpoint state is known
        // or portable. A plan that declares -300 restores -300.
        assert_eq!(
            attacks_on(&rig, 1),
            [(0, 0, 60, Some(initial.unwrap_or(700)))]
        );
        let mut expected = vec![(0, Ev::Off(60))];
        if let Some(value) = initial {
            expected.push((0, Ev::Bend(value)));
        }
        expected.extend([(0, Ev::On(60)), (32, Ev::Bend(700))]);
        assert_eq!(events_of(&rig.rec)[1], expected);

        // The replacement plan doesn't declare a baseline. No value
        // from the retired generation may be replayed at the seek.
        rig.control
            .install_plan(plan_with_generation(&[(10, 0, me(note_on(62)))], 2), 0)
            .unwrap();
        seek(&mut rig, 32);
        process(&mut rig, 64);
        assert_eq!(events_of(&rig.rec)[2], [(0, Ev::Off(60)), (0, Ev::On(62))]);
        assert_eq!(attacks_on(&rig, 2), [(0, 0, 62, Some(700))]);
    }
}
