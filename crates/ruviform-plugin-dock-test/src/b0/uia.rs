//! Client-side UI Automation observation for the production native
//! dock lane (RF#1794). Every call here is a read-only query: no
//! provider registration, no focus or input mutation, no production
//! contract. The module answers one question — what an assistive-
//! technology client attached to the orchestrator process can see of
//! the cross-process plugin editor window — and leaves the verdict
//! mapping to the caller.

use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement};

/// `WM_GETOBJECT` — whether the window itself carries a custom accessible
/// object. `0` from `DefWindowProc` means none.
const WM_GETOBJECT_MSG: u32 = 0x003D;
/// `OBJID_CLIENT` — the client-area accessible object id.
const OBJID_CLIENT_ID: u32 = 0xFFFF_FFFC;

/// Balanced COM apartment init for the calling thread. `Drop`
/// uninitializes exactly once per successful `CoInitializeEx`.
struct ComApartment;

impl ComApartment {
    fn init() -> Result<Self, String> {
        // SAFETY: thread-local initialization, balanced by `Drop`.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_err() {
            return Err(format!("CoInitializeEx(APARTMENTTHREADED) failed: {hr}"));
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` in `init`.
        unsafe { CoUninitialize() };
    }
}

fn hwnd_value(hwnd: HWND) -> u64 {
    hwnd.0 as usize as u64
}

/// Display names for the control types this lane plausibly meets;
/// unknown ids stay numeric in the evidence.
fn control_type_name(id: i32) -> &'static str {
    match id {
        50032 => "window",
        50033 => "pane",
        50026 => "group",
        50037 => "titlebar",
        50017 => "statusbar",
        50000 => "button",
        50004 => "edit",
        50020 => "text",
        50030 => "document",
        50025 => "custom",
        _ => "other",
    }
}

/// One UIA element's current properties, captured field-by-field so a
/// single failed property does not erase the rest. Cross-process
/// elements can legitimately refuse individual properties.
fn element_facts(element: &IUIAutomationElement) -> Value {
    // SAFETY: `element` is a live UIA proxy; every getter is a
    // read-only query with out-params owned by the callee.
    unsafe {
        let native_hwnd = element.CurrentNativeWindowHandle().map_or(0, hwnd_value);
        let control = element.CurrentControlType().map_or(-1, |ct| ct.0);
        let rect = element.CurrentBoundingRectangle().ok();
        json!({
            "native_hwnd": native_hwnd,
            "control_type": control,
            "control_type_name": control_type_name(control),
            "name": element.CurrentName().map_or_default(|s| s.to_string()),
            "automation_id": element.CurrentAutomationId().map_or_default(|s| s.to_string()),
            "class_name": element.CurrentClassName().map_or_default(|s| s.to_string()),
            "process_id": element.CurrentProcessId().unwrap_or(0),
            "is_enabled": element.CurrentIsEnabled().is_ok_and(windows::core::BOOL::as_bool),
            "is_offscreen": element.CurrentIsOffscreen().is_ok_and(windows::core::BOOL::as_bool),
            "bounding_rect": rect.map(|r| json!({
                "left": r.left, "top": r.top, "right": r.right, "bottom": r.bottom,
            })),
        })
    }
}

/// Sends `WM_GETOBJECT(OBJID_CLIENT)` with a bounded timeout and
/// reports the raw lresult. The query is read-only: it asks the window
/// whether a custom accessible object exists, it never mutates one.
fn wm_getobject_probe(hwnd: u64) -> Value {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW};
    let mut result = 0usize;
    // SAFETY: `result` is a valid out-param; the message carries no
    // payload beyond the object id and a dead HWND is a defined 0.
    let ret = unsafe {
        SendMessageTimeoutW(
            hwnd as usize as *mut core::ffi::c_void,
            WM_GETOBJECT_MSG,
            OBJID_CLIENT_ID as usize,
            0,
            SMTO_ABORTIFHUNG,
            1_000,
            &raw mut result,
        )
    };
    json!({
        "dispatched": ret != 0,
        "lresult": format!("0x{result:x}"),
        "custom_accessible_object": ret != 0 && result != 0,
    })
}

/// Walks the control-view parent chain from the editor element,
/// bounded at 8 hops. Each hop records the native HWND so the caller
/// can decide whether the chain reaches the host-owned container —
/// that reachability is the host↔plugin a11y boundary measurement.
fn parent_chain(
    automation: &IUIAutomation,
    editor_element: &IUIAutomationElement,
    stop_hwnds: &[u64],
) -> Value {
    // SAFETY: all objects are live UIA proxies owned by this scope.
    unsafe {
        let walker = match automation.ControlViewWalker() {
            Ok(walker) => walker,
            Err(error) => return json!({"error": format!("ControlViewWalker: {error}")}),
        };
        let mut hops = Vec::new();
        let mut current = match walker.GetParentElement(editor_element) {
            Ok(parent) => parent,
            Err(error) => {
                return json!({
                    "hops": hops,
                    "terminated": "no_parent",
                    "detail": format!("first GetParentElement: {error}"),
                });
            }
        };
        let mut reaches_host = false;
        let mut terminated = "hop_limit";
        for _ in 0..8 {
            let facts = element_facts(&current);
            let hwnd = facts["native_hwnd"].as_u64().unwrap_or(0);
            hops.push(facts);
            if stop_hwnds.contains(&hwnd) {
                reaches_host = true;
                terminated = "reached_host";
                break;
            }
            if let Ok(parent) = walker.GetParentElement(&current) {
                current = parent;
            } else {
                terminated = "no_parent";
                break;
            }
        }
        json!({
            "hops": hops,
            "hop_count": hops.len(),
            "reaches_host": reaches_host,
            "terminated": terminated,
        })
    }
}

/// Inspects the cross-process UIA view of the plugin editor HWND, its
/// host-side container, and the host root window. Returns structured
/// evidence; `environment_error` is set when UIA itself cannot run in
/// this process, which the caller must map to `NotRun` rather than `Fail`.
pub(super) fn inspect(editor: u64, container: u64, host_root: u64) -> Value {
    let Ok(_apartment) = ComApartment::init() else {
        return json!({
            "environment_error": "CoInitializeEx failed on the orchestrator thread; UIA observation cannot run here",
        });
    };
    // SAFETY: CUIAutomation is an in-proc system class; the instance
    // stays inside this synchronous inspection.
    let automation: IUIAutomation =
        match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
            Ok(automation) => automation,
            Err(error) => {
                return json!({
                    "environment_error": format!("CoCreateInstance(CUIAutomation) failed: {error}"),
                });
            }
        };
    // SAFETY: HWND values are live window handles borrowed from the
    // lane; ElementFromHandle is a pure query.
    let editor_element = unsafe { automation.ElementFromHandle(HWND(editor as usize as _)) };
    let editor_facts = match &editor_element {
        Ok(element) => element_facts(element),
        Err(error) => json!({"error": format!("ElementFromHandle(editor): {error}")}),
    };
    let chain = match &editor_element {
        Ok(element) => parent_chain(&automation, element, &[container, host_root]),
        Err(_) => json!({"error": "skipped: editor element unavailable"}),
    };
    let container_facts = unsafe {
        automation
            .ElementFromHandle(HWND(container as usize as _))
            .map_or_else(
                |error| json!({"error": format!("ElementFromHandle(container): {error}")}),
                |element| element_facts(&element),
            )
    };
    let host_root_facts = unsafe {
        automation
            .ElementFromHandle(HWND(host_root as usize as _))
            .map_or_else(
                |error| json!({"error": format!("ElementFromHandle(host_root): {error}")}),
                |element| element_facts(&element),
            )
    };
    json!({
        "editor_element": editor_facts,
        "editor_element_present": editor_element.is_ok(),
        "parent_chain": chain,
        "container_element": container_facts,
        "host_root_element": host_root_facts,
        "wm_getobject_editor": wm_getobject_probe(editor),
    })
}
