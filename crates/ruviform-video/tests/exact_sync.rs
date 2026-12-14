use ruviform_media_core::{MediaDuration, MediaTime, TimeBase};
use ruviform_media_io::ErrorKind;
use ruviform_rt::MasterClock;
use ruviform_video::{ExactSyncThresholds, FrameScheduler, SyncDecision};

#[test]
fn exact_42_boundaries_include_payload() {
    let scheduler = FrameScheduler::new(ruviform_video::SyncThresholds::default());
    let t = |n| MediaTime::new(n, TimeBase::COMMON_90K);
    for master in [0, 1, 1000, 90000, 1 << 53, 1 << 60, i64::MAX - 3601] {
        for d in [-3601, -3600, -3599, 3599, 3600, 3601] {
            let pts = t(master + d);
            let expected = match d {
                -3601 => SyncDecision::Drop,
                3601 => SyncDecision::Wait(pts),
                _ => SyncDecision::Present,
            };
            assert_eq!(
                scheduler.decide_exact(pts, t(master), ExactSyncThresholds::default()),
                expected
            );
        }
    }
}

#[test]
fn mixed_grid_directional_limits_seek_and_clock() {
    let mut scheduler = FrameScheduler::new(ruviform_video::SyncThresholds::default());
    let t = |n| MediaTime::new(n, TimeBase::COMMON_90K);
    let clock = MasterClock::new(1, 48000).unwrap();
    clock.publish_tick(48000);
    let now = FrameScheduler::master_time_checked(&clock).unwrap();
    let limits = ExactSyncThresholds::new(
        MediaDuration::ZERO,
        MediaDuration::new(1, TimeBase::new(1001, 30000).unwrap()),
    )
    .unwrap();
    assert!(
        ExactSyncThresholds::new(
            MediaDuration::new(-1, TimeBase::COMMON_90K),
            MediaDuration::ZERO
        )
        .is_err()
    );
    assert_eq!(
        scheduler.decide_exact(t(90001), now, limits),
        SyncDecision::Wait(t(90001))
    );
    assert_eq!(
        scheduler.decide_exact(t(90000 - 3003), now, limits),
        SyncDecision::Present
    );
    assert_eq!(
        scheduler.decide_exact(t(90000 - 3004), now, limits),
        SyncDecision::Drop
    );
    scheduler.resync_at(now);
    assert_eq!(
        scheduler.decide_exact(t(89999), now, limits),
        SyncDecision::Drop
    );
    assert_eq!(
        scheduler.decide_exact(t(90000), now, limits),
        SyncDecision::Present
    );
    scheduler.reset();
    assert_eq!(
        scheduler.decide_exact(t(89999), now, limits),
        SyncDecision::Present
    );
    clock.publish_tick(u64::MAX);
    assert_eq!(
        FrameScheduler::master_time_checked(&clock)
            .unwrap_err()
            .kind(),
        ErrorKind::TimeOverflow
    );
}
