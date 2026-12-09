//! Host-side launcher contract for production generic L1 artifact runners.
//!
//! [`L1ArtifactLauncher`] binds the four launch-time identities the host owns:
//! the runner program, the explicit artifact launch measured by
//! [`L1ArtifactLaunch`], the registered plugin descriptor and the fixed
//! [`L1RunnerProtocolContract`]. It then lowers that typed binding into the
//! process-spawn vocabulary [`OutOfProcessSpec`] already understands. The
//! lowering is one-way convenience, not a second contract: the artifact path,
//! digest and adapter identity remain the canonical argv payload produced by
//! [`L1ArtifactLaunch::runner_args`].

use std::ffi::OsString;
use std::path::Path;

use ruviform_plugin_core::{
    AdapterIdentity, L1ArtifactLaunch, L1RunnerProtocolContract, PluginDescriptor,
};

use crate::OutOfProcessSpec;

/// Typed host-side binding for serving one explicit artifact through a generic
/// L1 artifact runner.
///
/// The descriptor remains registration-supplied and is verified against the
/// child's own `Scan` reply during the existing L1 handshake. The artifact
/// digest and adapter identity are verified inside the child before `Hello`.
/// GUI capability is not copied into this value: the child `Hello` bitfield is
/// authoritative, so absence of a GUI bit can never be upgraded by the launch.
#[derive(Clone, Debug)]
pub struct L1ArtifactLauncher {
    descriptor: PluginDescriptor,
    runner_program: OsString,
    artifact: L1ArtifactLaunch,
}

impl L1ArtifactLauncher {
    /// Measures `artifact_path` and binds it to `descriptor` and
    /// `runner_program` for `adapter_identity`.
    ///
    /// # Errors
    ///
    /// Returns the artifact read error. A missing/unreadable artifact is not
    /// resolved through the runner directory or any other fallback.
    pub fn measure(
        descriptor: PluginDescriptor,
        runner_program: impl Into<OsString>,
        artifact_path: impl AsRef<Path>,
        adapter_identity: AdapterIdentity,
    ) -> std::io::Result<Self> {
        let artifact = L1ArtifactLaunch::measure(artifact_path, adapter_identity)?;
        Ok(Self::new(descriptor, runner_program, artifact))
    }

    /// Binds an already measured artifact launch.
    #[must_use]
    pub fn new(
        descriptor: PluginDescriptor,
        runner_program: impl Into<OsString>,
        artifact: L1ArtifactLaunch,
    ) -> Self {
        Self {
            descriptor,
            runner_program: runner_program.into(),
            artifact,
        }
    }

    /// The registered descriptor used by `Scan`/`Instantiate` and the child
    /// scan handshake.
    #[must_use]
    pub const fn descriptor(&self) -> PluginDescriptor {
        self.descriptor
    }

    /// The adapter-specific generic artifact runner executable.
    #[must_use]
    pub fn runner_program(&self) -> &OsString {
        &self.runner_program
    }

    /// The measured artifact launch.
    #[must_use]
    pub const fn artifact(&self) -> &L1ArtifactLaunch {
        &self.artifact
    }

    /// The fixed protocol contract implemented by the current host/runner
    /// pair.
    #[must_use]
    pub const fn protocol(&self) -> L1RunnerProtocolContract {
        L1RunnerProtocolContract::CURRENT
    }

    /// Lowers this typed launch into the existing out-of-process registration
    /// vocabulary.
    ///
    /// The returned spec uses default isolation/timeouts/lookahead. Callers may
    /// adjust those operational fields, but must not rewrite `program` or
    /// `args`; doing so steps outside this launch contract.
    #[must_use]
    pub fn out_of_process_spec(&self) -> OutOfProcessSpec {
        let mut spec = OutOfProcessSpec::new(self.descriptor, self.runner_program.clone());
        spec.args = self.artifact.runner_args();
        spec
    }
}

#[cfg(test)]
mod tests {
    use ruviform_plugin_core::{ArtifactSha256, L1PcmDeliveryContract, wire};

    use super::*;

    const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: "org.example.gain",
        name: "Gain",
        vendor: "Example",
        version: "1.0.0",
        features: &[],
    };

    fn artifact() -> L1ArtifactLaunch {
        L1ArtifactLaunch::new(
            "artifact.bin",
            ArtifactSha256::new("b".repeat(64)).unwrap(),
            AdapterIdentity::new("clap").unwrap(),
        )
    }

    #[test]
    fn lowering_carries_the_exact_runner_program_and_launch_args() {
        let artifact = artifact();
        let launcher = L1ArtifactLauncher::new(DESCRIPTOR, "runner.exe", artifact.clone());
        let spec = launcher.out_of_process_spec();
        assert_eq!(spec.descriptor, DESCRIPTOR);
        assert_eq!(spec.program, OsString::from("runner.exe"));
        assert_eq!(spec.args, artifact.runner_args());
    }

    #[test]
    fn protocol_is_the_current_exact_l1_contract() {
        let launcher = L1ArtifactLauncher::new(DESCRIPTOR, "runner.exe", artifact());
        let protocol = launcher.protocol();
        assert_eq!(protocol.wire_version(), wire::WIRE_VERSION);
        assert_eq!(
            protocol.frame_indexed_pcm_contract(),
            L1PcmDeliveryContract::FrameIndexedPcmV1
        );
    }
}
