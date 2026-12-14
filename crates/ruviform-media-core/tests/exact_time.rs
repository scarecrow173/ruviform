use core::cmp::Ordering;
use ruviform_media_core::{
    DayTimecode, Error, FrameRate, MediaDuration, MediaTime, TimeBase, Timecode,
};

#[test]
fn difference_is_reduced_and_signed_at_full_width() {
    let t = |value| MediaTime::new(value, TimeBase::COMMON_90K);
    let a = t(1 << 53);
    let b = t((1 << 53) + 1);
    let pos = b.delta_since(a);
    assert_eq!(
        (pos.sign(), pos.numerator(), pos.denominator()),
        (Ordering::Greater, 1, 90000)
    );
    assert_eq!(a.delta_since(b).sign(), Ordering::Less);
    let neg = t(-1).delta_since(t(0));
    assert_eq!(a.delta_since(b), neg);
    let zero = t(90000).delta_since(MediaTime::new(48000, TimeBase::new(1, 48000).unwrap()));
    assert_eq!(
        (zero.sign(), zero.numerator(), zero.denominator()),
        (Ordering::Equal, 0, 1)
    );
    let limit = MediaDuration::new(1, TimeBase::new(1, 25).unwrap());
    for (ticks, cmp) in [
        (3599, Ordering::Less),
        (3600, Ordering::Equal),
        (3601, Ordering::Greater),
    ] {
        for f in [-ticks, ticks] {
            assert_eq!(t(f).delta_since(t(0)).cmp_abs_duration(limit), Ok(cmp));
        }
    }
    let wide = TimeBase::new(u32::MAX, 1).unwrap();
    let extremes = MediaTime::new(i64::MAX, wide).delta_since(MediaTime::new(i64::MIN, wide));
    assert_eq!(
        extremes.numerator(),
        u128::from(u64::MAX) * u128::from(u32::MAX)
    );
    assert_eq!(
        extremes.cmp_abs_duration(MediaDuration::new(i64::MAX, wide)),
        Ok(Ordering::Greater)
    );
    assert!(matches!(
        neg.cmp_abs_duration(MediaDuration::new(-1, wide)),
        Err(Error::InvalidValue(_))
    ));
}

#[test]
fn every_minute_rolls_forward_at_the_correct_label() {
    for (fps, skip, day) in [(30_000, 2, 2_589_408), (60_000, 4, 5_178_816)] {
        let rate = FrameRate::new(fps, 1001).unwrap();
        let mut seen = 0;
        for minute in 0..1440 {
            for label in 0..=skip {
                let tc = DayTimecode::parse(
                    &format!("{:02}:{:02}:00;{label:02}", minute / 60, minute % 60),
                    rate,
                    true,
                );
                if minute % 10 != 0 && label < skip {
                    assert!(tc.is_err());
                    continue;
                }
                let tc = tc.unwrap();
                assert_eq!(tc.frames_in_day(), day);
                assert_eq!(tc.frame_of_day(), seen);
                let check =
                    Timecode::from_media_time_drop(tc.to_media_time(0).unwrap(), rate).unwrap();
                assert_eq!(
                    (
                        check.hours(),
                        check.minutes(),
                        check.seconds(),
                        check.frames()
                    ),
                    (minute / 60, minute % 60, 0, label)
                );
                seen += 1;
            }
            seen += rate.nominal_fps() * 60 - (skip + 1);
        }
        assert_eq!(seen, day);
    }
}

#[test]
fn day_offsets_label_validation_and_exact_audio_mapping() {
    let rate = FrameRate::new(30_000, 1001).unwrap();
    let df = |s| DayTimecode::parse(s, rate, true);
    let midnight = df("00:00:00;00").unwrap();
    assert_eq!(df("00:01:00;02").unwrap().frame_of_day(), 1800);
    assert_eq!(df("00:10:00;00").unwrap().frame_of_day(), 17982);
    assert_eq!(midnight.to_media_time(-1).unwrap().value(), -2_589_408);
    let last = df("23:59:59;29").unwrap().to_media_time(0).unwrap();
    assert_eq!(midnight.to_media_time(1).unwrap().value() - last.value(), 1);
    assert!(midnight.to_media_time(0).unwrap() < last);
    for d in [i64::MIN, i64::MAX] {
        assert_eq!(midnight.to_media_time(d), Err(Error::TimeOverflow));
    }
    let pcm = TimeBase::new(1, 48_000).unwrap();
    assert_eq!(
        df("00:00:00;05")
            .unwrap()
            .to_media_time(0)
            .unwrap()
            .convert_exact(pcm)
            .unwrap()
            .value(),
        8008
    );
    assert!(
        df("00:00:00;01")
            .unwrap()
            .to_media_time(0)
            .unwrap()
            .convert_exact(pcm)
            .is_none()
    );
    for bad in [
        "００:00:00;00",
        "0é:00:00;0",
        "00:00:00:00",
        "24:00:00;00",
        "23:60:00;00",
        "00:00:60;00",
        "00:00:00;30",
        "+0:00:00;00",
        " 00:00:00;00",
    ] {
        assert!(df(bad).is_err());
    }
    assert!(DayTimecode::parse("00:01:00:00", rate, false).is_ok());
    assert_eq!(
        DayTimecode::parse("00:00:00;00", FrameRate::from_fps(25).unwrap(), true),
        Err(Error::UnsupportedDropFrameRate)
    );
    assert!(DayTimecode::parse("00:00:00:00", FrameRate::from_fps(27).unwrap(), false).is_err());
}
