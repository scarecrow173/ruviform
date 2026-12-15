//! Test child only: exercise the real `OpenFX` ABI behind the video L1 adapter.
#![expect(unsafe_code)]

use std::{path::Path, process::ExitCode};

use ruviform_plugin_core::{ErasedVideoPlugin, PluginDescriptor, VideoPluginFactory, erase_video};
use ruviform_plugin_ofx::{OfxHost, OfxLibrary};

// The parent deliberately pins its own expectation. This descriptor is used
// in the child only after comparing it with the actual C fixture admission.
const FIXTURE: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.gain",
    name: "Fixture Gain",
    vendor: "",
    version: "0.1",
    features: &[],
};

struct Factory(OfxLibrary);

impl VideoPluginFactory for Factory {
    fn descriptor(&self) -> PluginDescriptor {
        FIXTURE
    }

    fn create(&self) -> Box<dyn ErasedVideoPlugin> {
        // The test-only factory has an infallible trait signature. Unexpected
        // fixture creation failure is translated by run_video into PluginFailed.
        erase_video(self.0.create_instance(0).expect("create admitted fixture"))
    }
}

fn run() -> Result<ExitCode, String> {
    let mut host = OfxHost::new().map_err(|e| format!("OFX fixture host: {e:?}"))?;
    let path = Path::new(env!("OFX_FIXTURE_DLL"));
    // SAFETY: only the C fixture compiled from this crate by build.rs is loaded.
    // No argument, environment setting or scanned path selects foreign code.
    let library = unsafe { host.load_library(path) }
        .map_err(|e| format!("load the repository-built OFX fixture: {e:?}"))?;
    let descriptor = library.plugin(0).ok_or("missing real OFX fixture")?;
    if library.plugin_count() != 1
        || descriptor.id != FIXTURE.id
        || descriptor.name != FIXTURE.name
        || descriptor.vendor != FIXTURE.vendor
        || descriptor.version != FIXTURE.version
        || descriptor.features != FIXTURE.features
    {
        return Err("OFX fixture descriptor does not match native admission".to_owned());
    }
    Ok(ruviform_plugin_export::run_video(vec![Box::new(Factory(
        library,
    ))]))
}

fn main() -> ExitCode {
    match run() {
        Ok(exit) => exit,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
