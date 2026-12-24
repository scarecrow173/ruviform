//! Real OS MMCSS qualification, opt-in manual test. The independent
//! oracle uses the OS API directly for both task names before using
//! the public Ruviform guard, and checks every demotion on the same OS
//! thread. Effective priority is OS/service configuration, not a hard
//! coded product constant.

#![cfg(windows)]

use ruviform_exec::{
    ThreadPriorityParams, demote_current_thread_from_realtime, promote_current_thread_to_realtime,
};
use windows_sys::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
    GetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

#[expect(unsafe_code, reason = "independent Win32 priority measurement")]
fn current_priority() -> i32 {
    // SAFETY: the current-thread pseudo-handle is valid for this query.
    let priority = unsafe { GetThreadPriority(GetCurrentThread()) };
    assert_ne!(priority, i32::MAX, "GetThreadPriority failed");
    priority
}

#[expect(
    unsafe_code,
    reason = "direct Win32 MMCSS oracle, independent of product adapter"
)]
fn native_task_priority(task: &str) -> Option<i32> {
    let name: Vec<_> = task.encode_utf16().chain(std::iter::once(0)).collect();
    let mut index = 0;
    // SAFETY: terminated input name, writable index; the calling
    // thread owns the returned task handle until its matching release.
    let handle = unsafe { AvSetMmThreadCharacteristicsW(name.as_ptr(), &raw mut index) };
    if handle.is_null() {
        return None;
    }
    let priority = current_priority();
    // SAFETY: the same thread is consuming its own live task handle.
    assert_ne!(unsafe { AvRevertMmThreadCharacteristics(handle) }, 0);
    Some(priority)
}

#[test]
#[ignore = "manual Windows MMCSS qualification; requires a functioning MMCSS service"]
fn public_pro_audio_matches_native_task_and_restores_priority() {
    std::thread::spawn(|| {
        let baseline = current_priority();
        let audio = native_task_priority("Audio");
        assert_eq!(current_priority(), baseline);
        let pro = native_task_priority("Pro Audio");
        assert_eq!(current_priority(), baseline);
        let Some(pro) = pro else {
            eprintln!("verdict: NotRun — native Pro Audio registration unavailable");
            return;
        };

        let params = ThreadPriorityParams::audio(256, 48_000);
        let guard = promote_current_thread_to_realtime(params).expect("product MMCSS promotion");
        let applied = current_priority();
        demote_current_thread_from_realtime(guard).expect("explicit demotion");
        assert_eq!(current_priority(), baseline);
        assert_eq!(applied, pro, "product must match native Pro Audio");

        let guard = promote_current_thread_to_realtime(params).expect("second promotion");
        let applied_again = current_priority();
        drop(guard);
        assert_eq!(current_priority(), baseline, "Drop must demote");
        assert_eq!(applied_again, pro);
        eprintln!(
            "baseline={baseline} native Audio={audio:?} native Pro Audio={pro} product={applied} product again={applied_again} reverted={}",
            current_priority()
        );
        if pro >= THREAD_PRIORITY_TIME_CRITICAL && audio.is_some_and(|a| a < pro) {
            eprintln!("verdict: Pass — Pro Audio priority distinguished from Audio, both demotions restored baseline");
        } else {
            eprintln!("verdict: NotRun — actual task-specific priority distinction or time-critical-or-higher unavailable under this OS policy; product matched native Pro Audio");
        }
    })
    .join()
    .unwrap();
}
