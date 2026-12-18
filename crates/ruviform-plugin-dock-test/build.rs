//! Generates the RF#1726 B0 test-only L1 runner implementation.
//!
//! The experiment must not change `ruviform-plugin-export`'s production
//! runner semantics. The B0 child runner therefore compiles a copied
//! runner implementation with a deliberately narrow patch: in this copy
//! alone, `OpenGuiMode::Docked` is advertised and interpreted as the
//! scoped direct parent attach the issue isolates. Every input is read
//! from the unchanged production crate at build time; if upstream edits
//! the patched regions, the exact markers below fail the build instead
//! of silently producing a drifted experiment.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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
        // apart from the deliberate patches below.
        fs::write(
            out.join(file),
            copied.replace("crate::", "crate::b0_export::"),
        )
        .unwrap_or_else(|e| panic!("copy {}: {e}", path.display()));
    }

    patch_lib(&out.join("lib.rs"));
    patch_gui(&out.join("gui.rs"));
    patch_gui_apartment(&out.join("gui/apartment.rs"));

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

fn patch_lib(path: &Path) {
    let mut text = fs::read_to_string(path).expect("read copied lib.rs");
    replace_once(
        &mut text,
        "const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_GUI_FLOATING\n    | wire::WIRE_CAPABILITY_STATE_CAPTURE",
        "const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_GUI_FLOATING\n    | wire::WIRE_CAPABILITY_GUI_DOCKED\n    | wire::WIRE_CAPABILITY_STATE_CAPTURE",
        "advertise GUI_DOCKED in the copied B0 runner",
    );
    replace_once(
        &mut text,
        "wire::WIRE_CAPABILITY_GUI_FLOATING\n                | wire::WIRE_CAPABILITY_STATE_CAPTURE\n                | wire::WIRE_CAPABILITY_PROVENANCE",
        "wire::WIRE_CAPABILITY_GUI_FLOATING\n                | wire::WIRE_CAPABILITY_GUI_DOCKED\n                | wire::WIRE_CAPABILITY_STATE_CAPTURE\n                | wire::WIRE_CAPABILITY_PROVENANCE",
        "keep the copied capability unit test aligned with the deliberate B0 bit",
    );
    replace_once(
        &mut text,
        r"        // rf#1242: `OpenGui{Docked}` is a defined refusal that needs
        // no UI mechanism — reject it before the lazy UI-thread spawn
        // so a doomed verb never starts the GUI machinery. `run_verb`
        // keeps the identical verdict as its totality backstop.
        if matches!(
            &command,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Docked,
                ..
            }
        ) {
            return DispatchOutcome::Answer(Err(HostError::Unsupported));
        }
",
        r"        // RF#1726 test-only copy: `Docked` is the scoped experiment and
        // must reach the copied UI-thread verb dispatcher. The production
        // runner keeps the refusal removed here; only this generated copy
        // differs.
",
        "let Docked reach the copied B0 UI-thread dispatcher",
    );
    fs::write(path, text).expect("write patched lib.rs");
}

fn patch_gui(path: &Path) {
    let mut text = fs::read_to_string(path).expect("read copied gui.rs");
    patch_gui_dispatch(&mut text);
    patch_gui_resize_visibility(&mut text);
    patch_gui_destroy_paths(&mut text);
    patch_gui_surface_ownership(&mut text);
    patch_gui_capture_delivery(&mut text);
    patch_gui_insert_docked(&mut text);
    fs::write(path, text).expect("write patched gui.rs");
}

fn patch_gui_apartment(path: &Path) {
    let mut text = fs::read_to_string(path).expect("read copied gui/apartment.rs");
    replace_once(
        &mut text,
        "//! process. No OLE drag/drop, clipboard or other OleInitialize contract is\n",
        "//! process. No OLE drag/drop, clipboard or other `OleInitialize` contract is\n",
        "keep the copied B0 runner lint-clean without editing production",
    );
    fs::write(path, text).expect("write patched gui/apartment.rs");
}

fn patch_gui_dispatch(text: &mut String) {
    replace_once(
        text,
        r"    // rf#1242: `OpenGui{Docked}` is refused on the command thread
    // before marshal — keep the identical defined verdict here as a
    // totality backstop if the dispatch order ever changes. The
    // cross-process `WS_CHILD`/`SetParent` topology Issue #115
    // banned is never attempted, and no floating surface is
    // substituted.
    if matches!(
        &command,
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Docked,
            ..
        }
    ) {
        return Err(HostError::Unsupported);
    }
",
        r"    // RF#1726 test-only copy: `Docked` is the scoped direct-attach
    // experiment. This copy intentionally differs from the production
    // runner, whose identical source region keeps returning Unsupported.
",
        "remove the production Docked refusal in the copied B0 runner",
    );

    replace_once(
        text,
        r"        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent,
            size,
        } => open_floating(surfaces, instance, plugin, parent, size),
",
        r"        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent,
            size,
        } => open_floating(surfaces, instance, plugin, parent, size),
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Docked,
            parent,
            size,
        } => open_docked(surfaces, instance, plugin, parent, size),
",
        "dispatch Docked in the copied B0 runner",
    );
}

fn patch_gui_resize_visibility(text: &mut String) {
    replace_once(
        text,
        r"            crate::b0_export::guarded(plugin, |plugin| plugin.set_gui_size(size)).and_then(|inner| inner)?;
            // The container follows the negotiated size — a plugin
            // whose constraint hook adjusted the rect carries the
            // final geometry on its own view, so the runner sizes
            // the container to the requested logical size (the same
            // unit≈pixel deviation the attach path documents).
            if let Some(surface) = surfaces.get(&instance) {
                resize_container(surface.hwnd, size);
            }
",
        r"            crate::b0_export::guarded(plugin, |plugin| plugin.set_gui_size(size)).and_then(|inner| inner)?;
            // A floating container follows the negotiated size. In the
            // B0 direct-attach arm the host owns the parent rectangle;
            // resizing it is the dock surface's job, while the plugin's
            // own hook above resizes its child HWND.
            if let Some(surface) = surfaces.get(&instance)
                && surface.owns_container
            {
                resize_container(surface.hwnd, size);
            }
",
        "avoid resizing the host-owned parent in B0",
    );

    replace_once(
        text,
        r"            let Some(surface) = surfaces.get(&instance) else {
                return Err(HostError::InvalidValue);
            };
            set_container_visible(surface.hwnd, visible != 0);
            Ok(WireReply::Ok)
",
        r"            let Some(surface) = surfaces.get(&instance) else {
                return Err(HostError::InvalidValue);
            };
            if surface.owns_container {
                set_container_visible(surface.hwnd, visible != 0);
                Ok(WireReply::Ok)
            } else {
                // In B0 the host-owned dock container remains under the
                // host's visibility control; the plugin-owned child is
                // hidden/shown through the standard plugin hook.
                crate::b0_export::guarded(plugin, |plugin| plugin.set_gui_visibility(visible != 0))
                    .and_then(|inner| inner)?;
                Ok(WireReply::Ok)
            }
",
        "use the plugin visibility hook for B0 direct attach",
    );
}

fn patch_gui_destroy_paths(text: &mut String) {
    replace_once(
        text,
        r"            if let Some(surface) = surfaces.remove(&instance) {
                destroy_container(surface.hwnd);
            }
",
        r"            if let Some(surface) = surfaces.remove(&instance)
                && surface.owns_container
            {
                destroy_container(surface.hwnd);
            }
",
        "do not destroy the host parent at close in B0",
    );

    replace_once(
        text,
        r"    if surfaces.contains_key(&instance) {
        let _ = crate::b0_export::guarded(&mut *plugin, ErasedControlPlugin::close_gui);
        if let Some(surface) = surfaces.remove(&instance) {
            destroy_container(surface.hwnd);
        }
    }
",
        r"    if surfaces.contains_key(&instance) {
        let _ = crate::b0_export::guarded(&mut *plugin, ErasedControlPlugin::close_gui);
        if let Some(surface) = surfaces.remove(&instance)
            && surface.owns_container
        {
            destroy_container(surface.hwnd);
        }
    }
",
        "do not destroy the host parent at retire in B0",
    );

    replace_once(
        text,
        r"    for (_instance, surface) in surfaces.drain() {
        destroy_container(surface.hwnd);
    }
",
        r"    for (_instance, surface) in surfaces.drain() {
        if surface.owns_container {
            destroy_container(surface.hwnd);
        }
    }
",
        "do not destroy host parents at shutdown in B0",
    );
}

fn patch_gui_surface_ownership(text: &mut String) {
    replace_once(
        text,
        r"struct GuiSurface {
    /// The child-owned container toplevel.
    hwnd: HWND,
",
        r"struct GuiSurface {
    /// The child-owned container toplevel (floating), or the
    /// host-owned direct parent HWND (the B0 test-only arm).
    hwnd: HWND,
    /// `true` only for the runner-owned floating container. B0 never
    /// destroys, resizes, or hides the host-owned parent it borrowed.
    owns_container: bool,
",
        "track host-owned direct parents in the copied B0 runner",
    );

    replace_all(
        text,
        r"                GuiSurface {
                    hwnd,
                    buttons_down: 0,
                },
",
        r"                GuiSurface {
                    hwnd,
                    buttons_down: 0,
                    owns_container: true,
                },
",
        "mark floating containers as runner-owned",
    );
}

fn patch_gui_capture_delivery(text: &mut String) {
    replace_once(
        text,
        "use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};\n",
        "use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};\nuse windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture;\n",
        "import GetCapture only in the copied B0 runner",
    );
    replace_once(
        text,
        "    DispatchMessageW, GetClassInfoW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,\n",
        "    DispatchMessageW, GetClassInfoW, GetMessageW, IsChild, MSG, PM_NOREMOVE, PeekMessageW,\n    PostMessageW,\n",
        "import IsChild only in the copied B0 runner",
    );
    replace_once(
        text,
        r"/// deepest visible descendant under the point and the message lands
/// there carrying that child's client coordinates — exactly where a
/// physical click at the same spot would land were this surface
/// topmost. A point resolving to no descendant — outside the
/// container's client bounds, or over chrome no child covers — is a
/// defined drop: an uncaptured surface receives no out-of-bounds
/// pointer messages, and the reply still reports `Ok`.
",
        r"/// deepest visible descendant under the point. In this RF#1763
/// test-only copy, a capture owner inside this surface supersedes that
/// hit-test answer for mouse delivery, matching Win32 capture routing;
/// foreign capture owners and the no-capture case keep the original
/// hit-test/drop behavior. The message lands on the selected target
/// carrying that child's client coordinates — exactly where a physical
/// click at the same spot would land were this surface topmost. A point
/// resolving to no descendant and no in-surface capture — outside the
/// container's client bounds, or over chrome no child covers — is a
/// defined drop: an uncaptured surface receives no out-of-bounds pointer
/// messages, and the reply still reports `Ok`.
",
        "document capture-aware routing in the copied B0 runner",
    );
    replace_once(
        text,
        r"    // SAFETY: `pt` is a valid POINT on the stack; `RealChildWindowFromPoint`
    // takes the parent's client coordinates and searches only this
    // window's own descendant tree — never the desktop z-order.
    let target = unsafe { RealChildWindowFromPoint(surface.hwnd, POINT { x, y }) };
    if target.is_null() {
        return;
    }
",
        r"    // SAFETY: `pt` is a valid POINT on the stack; `RealChildWindowFromPoint`
    // takes the parent's client coordinates and searches only this
    // window's own descendant tree — never the desktop z-order.
    let hit = unsafe { RealChildWindowFromPoint(surface.hwnd, POINT { x, y }) };
    // SAFETY: `GetCapture` queries only this UI thread's capture state.
    // The editor plugin creates its HWND on this same runner UI thread, so
    // this is the editor-side capture owner rather than the dispatcher's
    // or orchestrator's queue state.
    let capture = unsafe { GetCapture() };
    // SAFETY: `IsChild` is a read-only ancestry query over Win32 handles;
    // both handles are live for this surface delivery or the answer is
    // merely false for a stale/foreign handle.
    let capture_in_surface = !capture.is_null()
        && (capture == surface.hwnd || unsafe { IsChild(surface.hwnd, capture) } != 0);
    let target = if capture_in_surface { capture } else { hit };
    if target.is_null() {
        return;
    }
",
        "route in-surface captured mouse delivery in the copied B0 runner",
    );
}

fn patch_gui_insert_docked(text: &mut String) {
    let docked_fn = r"/// `OpenGui` with `mode = Docked` in the RF#1726 test-only copy:
/// pass the host-redeemed parent lease directly to the plugin's standard
/// embedded attach API. No child-owned container is created, no owner hint
/// rewrite occurs, and the host remains the owner of the parent HWND. This
/// is the scoped cross-process experiment and is intentionally absent from
/// the production runner.
fn open_docked(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    plugin: &mut (dyn ErasedControlPlugin + 'static),
    parent: ParentLease,
    _size: GuiSize,
) -> Result<WireReply, HostError> {
    if parent.payload() == 0 {
        return Err(HostError::InvalidValue);
    }
    // A second open on a live surface receives the plugin's own defined
    // decline, the same policy `open_floating` implements.
    let result = crate::b0_export::guarded(plugin, |plugin| plugin.open_gui(parent)).and_then(|inner| inner);
    result
        .map(|gui| {
            surfaces.insert(
                instance,
                GuiSurface {
                    hwnd: parent.payload() as HWND,
                    buttons_down: 0,
                    owns_container: false,
                },
            );
            WireReply::Opened {
                gui,
                capabilities: OPENED_CAPABILITIES | wire::WIRE_CAPABILITY_GUI_DOCKED,
            }
        })
}

";
    replace_once(
        text,
        "/// `OpenGui` with `mode = Floating`:",
        &(docked_fn.to_owned() + "/// `OpenGui` with `mode = Floating`:"),
        "insert the B0 direct-attach open path",
    );
}

fn replace_once(text: &mut String, needle: &str, replacement: &str, what: &str) {
    let count = text.matches(needle).count();
    assert_eq!(count, 1, "B0 copy patch marker changed: {what}");
    *text = text.replacen(needle, replacement, 1);
}

fn replace_all(text: &mut String, needle: &str, replacement: &str, what: &str) {
    let count = text.matches(needle).count();
    assert!(count >= 1, "B0 copy patch marker missing: {what}");
    *text = text.replace(needle, replacement);
}
