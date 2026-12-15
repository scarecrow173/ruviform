//! Separate WASAPI clients for A and A', preserving the original B stream.
//! These submit checked PCM; physical output/loopback and xrun are not measured.
use super::{
    BLOCK_FRAMES_U32, DeviceArm, EndpointBounds, PluginHost, Side, functional, json, require,
    settle,
};
use ruviform_plugin_host::EndpointDetachStatus;
use std::{fs::File, io::Write, path::Path};

pub(super) struct Evidence<'a> {
    dir: &'a Path,
    file: File,
}

impl<'a> Evidence<'a> {
    pub(super) fn open(dir: &'a Path) -> Result<Self, String> {
        Ok(Self {
            dir,
            file: File::create_new(dir.join("pair-device.jsonl")).map_err(|e| e.to_string())?,
        })
    }

    pub(super) fn play(
        &mut self,
        host: &mut PluginHost,
        side: &Side,
        replacement: bool,
    ) -> Result<(), String> {
        let handle = side.live.handle;
        let endpoint = host
            .prepare_endpoint(
                handle,
                EndpointBounds {
                    max_frames: BLOCK_FRAMES_U32,
                    channels: 2,
                },
            )
            .map_err(|e| format!("isolated endpoint preparation: {e:?}"))?;
        let token = endpoint
            .detach_token()
            .ok_or("isolated endpoint has no detach token")?;
        let source = if replacement {
            "A-replacement"
        } else {
            "A-original"
        };
        let start = functional::qpc()?;
        let result = (|| {
            let arm = DeviceArm::start_isolation(
                endpoint,
                replacement,
                self.dir.join(format!("{source}.jsonl")),
            )?;
            // Sufficient for many engine periods and an independent B trace;
            // no operator input, sleeps on the control thread only.
            settle(1100);
            let active = !arm.is_finished();
            arm.cancel();
            let (endpoint, sibling, report) = arm.stop()?;
            drop(endpoint);
            require(active && sibling.is_none(), "isolated stream ended early")?;
            Ok::<_, String>(report)
        })();
        let detached =
            host.finalize_endpoint_detach_receipt(token).status == EndpointDetachStatus::Success;
        let report = result?;
        let row = json!({"role":source,"owner_pid":side.live.pid,
            "owner_handle":[handle.slot(),handle.generation()],"start":start,
            "end":functional::qpc()?,"endpoint_returned":detached,"wasapi":report,
            "hardware_output":"NotRun","device_xrun":"NotRun","native_dock_pass":false});
        writeln!(self.file, "{row}").map_err(|e| e.to_string())?;
        self.file.flush().map_err(|e| e.to_string())?;
        require(detached, "isolated endpoint could not return to its owner")
    }
}
