//! Generates the RF#1726 B0 L1 runner implementation.
//!
//! The experiment originally patched a copied production runner because
//! `OpenGuiMode::Docked` was not production behavior. rf#1735 promoted
//! that verified mechanism into `ruviform-plugin-export`; the copy now
//! intentionally tracks production so the historical B0 lanes remain a
//! structural regression control instead of drifting into a parallel
//! implementation. Every input is still read from the production crate at
//! build time, and the only omission is the production crate's
//! dev-dependency-only `WebView2` probe module.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let source = manifest.join("../ruviform-plugin-export/src");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("b0_export");
    fs::create_dir_all(out.join("gui")).expect("create b0_export GUI module directory");

    for file in [
        "lib.rs",
        "gui.rs",
        "gui/apartment.rs",
        "shm.rs",
        "vshm.rs",
        "retire_tests.rs",
        "scan_only.rs",
    ] {
        let path = source.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let copied =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        // The production files are compiled as a crate root; here they are
        // one module inside the explicit test runner. Rewriting the copied
        // `crate::` qualifications keeps the implementation byte-identical
        // apart from that module-root migration.
        let mut copied = copied.replace("crate::", "crate::b0_export::");
        if file == "gui.rs" {
            let probe = "#[cfg(test)]\nmod webview2_probe_tests;\n\n";
            assert!(
                copied.contains(probe),
                "production gui.rs no longer contains the WebView2 probe module marker"
            );
            copied = copied.replacen(probe, "", 1);
        }
        fs::write(out.join(file), copied)
            .unwrap_or_else(|e| panic!("copy {}: {e}", path.display()));
    }

    let wrapper = out.join("wrapper.rs");
    let lib = out.join("lib.rs");
    fs::write(
        &wrapper,
        format!(
            "#[path = {:?}]\npub mod b0_export;\n",
            lib.display().to_string().replace('\\', "/")
        ),
    )
    .expect("write b0 wrapper");
}
