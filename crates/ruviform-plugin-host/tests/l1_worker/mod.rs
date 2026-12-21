//! Shared spawn input for the package-owned L1 IPC fixture. The worker
//! still owns and independently reports its wire descriptor.

use ruviform_plugin_core::PluginDescriptor;
use ruviform_plugin_host::OutOfProcessSpec;

pub(super) const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

pub(super) fn worker_spec() -> OutOfProcessSpec {
    OutOfProcessSpec::new(
        WORKER_DESCRIPTOR,
        env!("CARGO_BIN_EXE_l1-test-worker").into(),
    )
}
