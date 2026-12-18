//! `ruviform-plugin-vst3-artifact-runner` — the production generic VST3 L1
//! artifact runner (ruviform#1242 first slice).
//!
//! Unlike the compile-time fixed fixture runner, this binary serves exactly
//! the explicit artifact named by the canonical `L1ArtifactLaunch` argv. The
//! child validates the adapter identity and the loaded artifact SHA-256 before
//! emitting `Hello`; there is no runner-directory lookup, environment override
//! or fallback artifact. On Windows the production runner's child-side GUI
//! mechanism advertises both floating and direct-docked attach; the loaded
//! plugin's own editor hook remains the per-instance docked verdict.

use std::path::Path;
use std::process::ExitCode;

use ruviform_plugin_core::{AdapterIdentity, PluginFactory};
use ruviform_plugin_vst3::host::{ADAPTER_ABI, Vst3HostError, Vst3Library};

fn adapter_identity() -> AdapterIdentity {
    AdapterIdentity::new(ADAPTER_ABI).expect("the VST3 ABI identity is a valid machine token")
}

fn load_artifact(path: &Path) -> Result<Vec<Box<dyn PluginFactory>>, Vst3HostError> {
    let library = Vst3Library::load(path)?;
    Ok(library
        .factories()
        .into_iter()
        .map(|factory| Box::new(factory) as Box<dyn PluginFactory>)
        .collect())
}

fn main() -> ExitCode {
    let adapter_identity = adapter_identity();
    ruviform_plugin_export::run_artifact(&adapter_identity, load_artifact)
}
