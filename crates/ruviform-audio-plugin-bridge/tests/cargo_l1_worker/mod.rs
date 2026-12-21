//! Spawn the host crate's fixture through Cargo: Cargo's binary env
//! variable is unavailable across package boundaries.

use std::{ffi::OsString, time::Duration};

use ruviform_plugin_core::PluginDescriptor;
use ruviform_plugin_host::OutOfProcessSpec;

pub(super) const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

pub(super) fn cargo_worker_spec(extra_args: Option<&[&str]>) -> OutOfProcessSpec {
    let mut spec = OutOfProcessSpec::new(WORKER_DESCRIPTOR, OsString::from("cargo"));
    spec.args = [
        "run",
        "--quiet",
        "--locked",
        "-p",
        "ruviform-plugin-host",
        "--bin",
        "l1-test-worker",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if let Some(args) = extra_args {
        // Preserve the caller's Cargo argument boundary even for an empty slice.
        spec.args.push("--".into());
        spec.args.extend(args.iter().map(OsString::from));
    }
    // Admit the initial cross-package build without changing the IPC protocol.
    spec.spawn_timeout = Duration::from_secs(120);
    spec
}
