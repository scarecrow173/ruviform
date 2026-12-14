//! Absolute 48 kHz / 512-frame endpoint probe. This measures a paced
//! host worker, not WASAPI scheduling or device underruns.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
use ruviform_plugin_core::{EventList, HostInput, HostOutput, ProcessStatus};
use ruviform_plugin_host::{
    PluginEndpoint, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability,
};
use serde_json::{Value, json};

const FRAMES: u32 = 512;
const RATE: u64 = 48_000;
const WARMUP: u64 = 8;

fn offset(block: u64) -> Duration {
    Duration::from_nanos(block * u64::from(FRAMES) * 1_000_000_000 / RATE)
}

pub(crate) fn warmup() -> Duration {
    offset(WARMUP)
}

pub(crate) fn count(seconds: u32) -> Result<u64, String> {
    if !matches!(seconds, 60 | 1800) {
        return Err("use exactly 60 or 1800 seconds".to_owned());
    }
    Ok(u64::from(seconds) * RATE / u64::from(FRAMES))
}

pub(crate) fn quantiles(sample: &mut [u64]) -> Value {
    if sample.is_empty() {
        return Value::Null;
    }
    sample.sort_unstable();
    let p = |q: usize| sample[(sample.len() * q).div_ceil(100) - 1];
    json!({"n":sample.len(),"p5":p(5),"p50":p(50),"p95":p(95),"p99":p(99),"max":p(100)})
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Budget {
    pub(crate) late: u64,
    pub(crate) missing: u64,
    pub(crate) dropped: u64,
}

impl Budget {
    pub(crate) fn stricter(self, other: Self) -> Self {
        Self {
            late: self.late.min(other.late),
            missing: self.missing.min(other.missing),
            dropped: self.dropped.min(other.dropped),
        }
    }

    fn exceeds(self, limit: Self) -> bool {
        self.late > limit.late || self.missing > limit.missing || self.dropped > limit.dropped
    }
}

pub(crate) struct Report {
    pub(crate) metrics: Value,
    pub(crate) budget: Budget,
    pub(crate) p99: u64,
    pub(crate) complete: bool,
}

/// Caller owns a separate non-RT measurement thread. Allocate exactly
/// once before entering the loop; the same stereo stimulus in each arm.
pub(crate) fn measure(
    mut endpoint: PluginEndpoint,
    start: Instant,
    seconds: u32,
    stop: &AtomicBool,
    limit: Option<Budget>,
) -> Result<Report, String> {
    let total = count(seconds)?;
    let mut times = Vec::with_capacity(usize::try_from(total).map_err(|_| "sample bound")?);
    let left = [0.5_f32; 512];
    let right = [-0.25_f32; 512];
    let views = [&left[..], &right[..]];
    let input = PlanarBufferView::new(&views).map_err(|_| "input")?;
    let mut out_left = [0.0; 512];
    let mut out_right = [0.0; 512];
    let mut out = [&mut out_left[..], &mut out_right[..]];
    let mut output = PlanarBufferViewMut::new(&mut out).map_err(|_| "output")?;
    let mut budget = Budget::default();
    let mut observed = 0u64;
    let mut error = None;
    for block in 0..total + WARMUP {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let scheduled = start + offset(block);
        std::thread::sleep(scheduled.saturating_duration_since(Instant::now()));
        let begin = Instant::now();
        let reply = endpoint.process_with_provenance(
            &[HostInput(&input)],
            &mut [HostOutput(&mut output)],
            EventList::empty(FRAMES),
            None,
        );
        let end = Instant::now();
        let Ok(result) = reply else {
            error = Some("endpoint error");
            break;
        };
        if result.result.status != ProcessStatus::Continue {
            error = Some("processing stopped");
            break;
        }
        if block < WARMUP {
            continue;
        }
        times.push(u64::try_from((end - begin).as_nanos()).unwrap_or(u64::MAX));
        budget.late += u64::from(end > start + offset(block + 1));
        match result.provenance {
            ProcessOutcomeProvenance::Observed => observed += 1,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped) => {
                budget.dropped += 1;
            }
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing) => {
                budget.missing += 1;
            }
            _ => {
                error = Some("unexpected provenance");
                break;
            }
        }
        if limit.is_some_and(|threshold| budget.exceeds(threshold)) {
            error = Some("additional deadline, submit or completion miss");
            break;
        }
    }
    let end = start + offset(total + WARMUP);
    if error.is_none() && !stop.load(Ordering::Acquire) {
        std::thread::sleep(end.saturating_duration_since(Instant::now()));
    }
    let duration_ns = quantiles(&mut times);
    let p99 = duration_ns["p99"].as_u64().unwrap_or(0);
    let complete =
        error.is_none() && observed >= total.div_ceil(4) && u64::try_from(times.len()) == Ok(total);
    let metrics = json!({"scheduled":total,"warmup":WARMUP,"rate":RATE,"frames":FRAMES,
        "callback_ns":duration_ns,"observed":observed,"late":budget.late,"missing":budget.missing,"dropped":budget.dropped,
        "complete":complete,"reason":error,"device_xruns":null});
    Ok(Report {
        metrics,
        budget,
        p99,
        complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_virtual_thirty_minute_schedule_is_bounded_and_does_not_drift() {
        assert_eq!(count(60), Ok(5625));
        assert_eq!(count(1800), Ok(168_750));
        assert!(count(0).is_err() && count(1799).is_err() && count(u32::MAX).is_err());
        let total = count(1800).unwrap();
        assert_eq!(offset(total), Duration::from_secs(1800));
        assert_eq!(offset(total + WARMUP), warmup() + Duration::from_secs(1800));
        let mut ns: Vec<_> = (0..total)
            .map(|i| {
                u64::try_from(offset(i + 1).checked_sub(offset(i)).unwrap().as_nanos()).unwrap()
            })
            .collect();
        let q = quantiles(&mut ns);
        assert_eq!(q["n"], total);
        assert_eq!(q["p5"], 10_666_666);
        assert_eq!(q["max"], 10_666_667);
        assert!(quantiles(&mut []).is_null());
    }

    #[test]
    fn one_additional_miss_aborts_even_if_only_one_reference_is_clean() {
        let a = Budget {
            late: 3,
            missing: 1,
            dropped: 0,
        };
        let b = Budget {
            late: 0,
            missing: 2,
            dropped: 2,
        };
        let bound = a.stricter(b);
        assert!(!bound.exceeds(bound));
        assert!(a.exceeds(bound) && b.exceeds(bound));
        assert!(
            Budget {
                missing: 2,
                ..bound
            }
            .exceeds(bound)
        );
    }

    #[test]
    #[ignore = "60 s wall-clock non-RT control; build the dedicated test VST3 L1 runner and cdylib first"]
    fn real_closed_endpoint_control() {
        use ruviform_audio_core::SampleRate;
        use ruviform_plugin_core::ProcessConfig;
        use ruviform_plugin_host::{
            EndpointBounds, EndpointDetachStatus, HostCommand, HostReply, OutOfProcessIsolation,
            OutOfProcessSpec, PluginHost,
        };
        use ruviform_plugin_vst3::host::Vst3Library;
        let bin = std::env::current_exe().unwrap();
        let dir = bin.parent().unwrap().parent().unwrap();
        let dll = dir.join(format!(
            "{}ruviform_plugin_test_vst3{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ));
        let library = Vst3Library::load(&dll).unwrap();
        let descriptor = *library
            .descriptors()
            .iter()
            .find(|d| d.name == "test_editor")
            .unwrap();
        let mut host = PluginHost::new();
        let mut spec = OutOfProcessSpec::new(
            descriptor,
            dir.join(format!(
                "ruviform-plugin-test-vst3-l1-runner{}",
                std::env::consts::EXE_SUFFIX
            ))
            .into_os_string(),
        );
        spec.isolation = OutOfProcessIsolation::Dedicated;
        host.register_out_of_process(spec).unwrap();
        let HostReply::Instantiated { handle } = host
            .execute(HostCommand::Instantiate {
                plugin_id: descriptor.id.to_owned(),
            })
            .unwrap()
        else {
            panic!("instance")
        };
        let config = ProcessConfig::new(SampleRate::new(48000).unwrap(), 1, FRAMES).unwrap();
        for cmd in [
            HostCommand::Initialize { handle },
            HostCommand::Activate { handle, config },
            HostCommand::StartProcessing { handle },
        ] {
            host.execute(cmd).unwrap();
        }
        let endpoint = host
            .prepare_endpoint(
                handle,
                EndpointBounds {
                    max_frames: FRAMES,
                    channels: 2,
                },
            )
            .unwrap();
        let token = endpoint.detach_token().unwrap();
        let r = measure(endpoint, Instant::now(), 60, &AtomicBool::new(false), None).unwrap();
        eprintln!("closed-control={}", r.metrics);
        assert!(r.complete && r.p99 > 0 && r.budget.late <= 5625);
        assert_eq!(
            host.finalize_endpoint_detach_receipt(token).status,
            EndpointDetachStatus::Success
        );
        for cmd in [
            HostCommand::StopProcessing { handle },
            HostCommand::Deactivate { handle },
            HostCommand::Destroy { handle },
        ] {
            host.execute(cmd).unwrap();
        }
        assert_eq!(host.lifecycle_state(handle), None);
    }
}
