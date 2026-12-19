//! Thread-affined TSF measurement primitives for the real-window B0
//! lane. The module deliberately uses hand-written vtable layouts for
//! the small TSF surface it needs: `windows-sys` 0.61 has no
//! `TextServices` bindings, and pulling a second binding generator into
//! the plugin fixtures only for these queries would obscure rather
//! than improve the measurement boundary.

#![expect(unsafe_code)]

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HWND};
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::core::{GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl};

const S_OK: HRESULT = 0;
const TF_ES_SYNC: u32 = 1;
const TF_ES_READWRITE: u32 = 6;
const TF_IAS_QUERYONLY: u32 = 2;
const TF_POPF_ALL: u32 = 1;
const HR_UNSET: u32 = u32::MAX;

static CLSID_TF_THREADMGR: GUID = GUID::from_u128(0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50);
static IID_ITF_THREADMGR: GUID = GUID::from_u128(0xaa80e801_2021_11d2_93e0_0060b067b86e);
static IID_ITF_EDIT_SESSION: GUID = GUID::from_u128(0xaa80e803_2021_11d2_93e0_0060b067b86e);
static IID_ITF_INSERT_AT_SELECTION: GUID = GUID::from_u128(0x55ce16ba_3014_41c1_9ceb_fade1446ac6c);
static IID_ITF_CONTEXT_COMPOSITION: GUID = GUID::from_u128(0xd40c8aae_ac92_4fc7_9a11_0ee0e23aa39b);

#[repr(C)]
struct TfThreadMgrVtbl {
    base: IUnknown_Vtbl,
    activate: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    deactivate: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    create_document_mgr: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    enum_document_mgrs: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    get_focus: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    set_focus: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    associate_focus:
        unsafe extern "system" fn(*mut c_void, HWND, *mut c_void, *mut *mut c_void) -> HRESULT,
    is_thread_focus: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    get_function_provider:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    enum_function_providers: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    get_global_compartment: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct TfDocumentMgrVtbl {
    base: IUnknown_Vtbl,
    create_context: unsafe extern "system" fn(
        *mut c_void,
        u32,
        u32,
        *mut c_void,
        *mut *mut c_void,
        *mut u32,
    ) -> HRESULT,
    push: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    pop: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    get_top: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    get_base: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    enum_contexts: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct TfContextVtbl {
    base: IUnknown_Vtbl,
    request_edit_session:
        unsafe extern "system" fn(*mut c_void, u32, *mut c_void, u32, *mut HRESULT) -> HRESULT,
}

#[repr(C)]
struct TfInsertAtSelectionVtbl {
    base: IUnknown_Vtbl,
    insert_text_at_selection: unsafe extern "system" fn(
        *mut c_void,
        u32,
        u32,
        *const u16,
        i32,
        *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct TfContextCompositionVtbl {
    base: IUnknown_Vtbl,
    start_composition: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *mut c_void,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct TfCompositionVtbl {
    base: IUnknown_Vtbl,
    get_range: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    shift_start: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> HRESULT,
    shift_end: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> HRESULT,
    end_composition: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

#[repr(C)]
struct TfEditSessionVtbl {
    base: IUnknown_Vtbl,
    do_edit_session: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

#[repr(C)]
struct EditSession {
    vtable: *const TfEditSessionVtbl,
    refs: AtomicU32,
    context: *mut c_void,
    called: AtomicU32,
    cookie: AtomicU32,
    insert_qi_hr: AtomicU32,
    insert_query_hr: AtomicU32,
    range_obtained: AtomicU32,
    composition_qi_hr: AtomicU32,
    start_composition_hr: AtomicU32,
    composition_started: AtomicU32,
    end_composition_hr: AtomicU32,
}

fn guid_eq(left: &GUID, right: &GUID) -> bool {
    left.data1 == right.data1
        && left.data2 == right.data2
        && left.data3 == right.data3
        && left.data4 == right.data4
}

unsafe extern "system" fn edit_session_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    interface: *mut *mut c_void,
) -> HRESULT {
    if interface.is_null() {
        return E_POINTER;
    }
    // SAFETY: `interface` was checked non-null and is the caller's
    // single-object out-pointer by the IUnknown contract.
    unsafe { *interface = ptr::null_mut() };
    // SAFETY: `iid` is the caller's GUID in-pointer by the IUnknown
    // contract; the object layout starts with this vtable.
    let matches = unsafe {
        !iid.is_null() && (guid_eq(&*iid, &IID_IUnknown) || guid_eq(&*iid, &IID_ITF_EDIT_SESSION))
    };
    if !matches {
        return E_NOINTERFACE;
    }
    // SAFETY: `this` is the same live edit-session object the COM
    // caller queried; the added reference is returned through `interface`.
    unsafe { edit_session_add_ref(this) };
    // SAFETY: same checked out-pointer as above.
    unsafe { *interface = this };
    S_OK
}

unsafe extern "system" fn edit_session_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is an `EditSession` allocation while its COM
    // refcount is nonzero; the vtable is the object layout's first field.
    unsafe { &*(this as *const EditSession) }
        .refs
        .fetch_add(1, Ordering::Relaxed)
        + 1
}

unsafe extern "system" fn edit_session_release(this: *mut c_void) -> u32 {
    // SAFETY: same object-layout invariant as `edit_session_add_ref`.
    let refs = unsafe { &*(this as *const EditSession) };
    let remaining = refs.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if remaining == 0 {
        // SAFETY: the final reference is gone, so no COM caller can use
        // the allocation after this point; it came from `Box::into_raw`.
        drop(unsafe { Box::from_raw(this.cast::<EditSession>()) });
    }
    remaining
}

unsafe extern "system" fn edit_session_do_edit_session(this: *mut c_void, cookie: u32) -> HRESULT {
    // SAFETY: same object-layout invariant as `edit_session_add_ref`.
    // `context` is borrowed only for this synchronous edit session; the
    // caller keeps the context interface alive until `RequestEditSession`
    // returns, which is the only interval in which TSF may invoke this
    // callback for this object.
    let session = unsafe { &*(this as *const EditSession) };
    session.called.store(1, Ordering::Release);
    session.cookie.store(cookie, Ordering::Release);
    if session.context.is_null() {
        return S_OK;
    }

    // SAFETY: `session.context` is a live TSF context for the duration of
    // this synchronous callback. Every interface acquired here is released
    // before return, and the zero-length query-only insertion cannot mutate
    // the application's text store.
    unsafe {
        let context_vtbl = *(session.context as *const *const IUnknown_Vtbl);
        let mut insert = ptr::null_mut();
        let insert_qi_hr = ((*context_vtbl).QueryInterface)(
            session.context,
            &raw const IID_ITF_INSERT_AT_SELECTION,
            &raw mut insert,
        );
        session
            .insert_qi_hr
            .store(insert_qi_hr.cast_unsigned(), Ordering::Release);
        if insert_qi_hr >= 0 && !insert.is_null() {
            let insert_vtbl = *(insert as *const *const TfInsertAtSelectionVtbl);
            let empty_text = 0u16;
            let mut range = ptr::null_mut();
            let insert_query_hr = ((*insert_vtbl).insert_text_at_selection)(
                insert,
                cookie,
                TF_IAS_QUERYONLY,
                &raw const empty_text,
                0,
                &raw mut range,
            );
            session
                .insert_query_hr
                .store(insert_query_hr.cast_unsigned(), Ordering::Release);
            session
                .range_obtained
                .store(u32::from(!range.is_null()), Ordering::Release);
            if insert_query_hr >= 0 && !range.is_null() {
                let mut context_composition = ptr::null_mut();
                let composition_qi_hr = ((*context_vtbl).QueryInterface)(
                    session.context,
                    &raw const IID_ITF_CONTEXT_COMPOSITION,
                    &raw mut context_composition,
                );
                session
                    .composition_qi_hr
                    .store(composition_qi_hr.cast_unsigned(), Ordering::Release);
                if composition_qi_hr >= 0 && !context_composition.is_null() {
                    let composition_vtbl =
                        *(context_composition as *const *const TfContextCompositionVtbl);
                    let mut composition = ptr::null_mut();
                    let start_hr = ((*composition_vtbl).start_composition)(
                        context_composition,
                        cookie,
                        range,
                        ptr::null_mut(),
                        &raw mut composition,
                    );
                    session
                        .start_composition_hr
                        .store(start_hr.cast_unsigned(), Ordering::Release);
                    session
                        .composition_started
                        .store(u32::from(!composition.is_null()), Ordering::Release);
                    if start_hr >= 0 && !composition.is_null() {
                        let started_vtbl = *(composition as *const *const TfCompositionVtbl);
                        let end_hr = ((*started_vtbl).end_composition)(composition, cookie);
                        session
                            .end_composition_hr
                            .store(end_hr.cast_unsigned(), Ordering::Release);
                    }
                    release_unknown(composition);
                }
                release_unknown(context_composition);
            }
            release_unknown(range);
        }
        release_unknown(insert);
    }
    S_OK
}

static EDIT_SESSION_VTBL: TfEditSessionVtbl = TfEditSessionVtbl {
    base: IUnknown_Vtbl {
        QueryInterface: edit_session_query_interface,
        AddRef: edit_session_add_ref,
        Release: edit_session_release,
    },
    do_edit_session: edit_session_do_edit_session,
};

fn new_edit_session(context: *mut c_void) -> *mut c_void {
    Box::into_raw(Box::new(EditSession {
        vtable: &raw const EDIT_SESSION_VTBL,
        refs: AtomicU32::new(1),
        context,
        called: AtomicU32::new(0),
        cookie: AtomicU32::new(0),
        insert_qi_hr: AtomicU32::new(HR_UNSET),
        insert_query_hr: AtomicU32::new(HR_UNSET),
        range_obtained: AtomicU32::new(0),
        composition_qi_hr: AtomicU32::new(HR_UNSET),
        start_composition_hr: AtomicU32::new(HR_UNSET),
        composition_started: AtomicU32::new(0),
        end_composition_hr: AtomicU32::new(HR_UNSET),
    }))
    .cast()
}

fn release_unknown(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    // SAFETY: every object passed here is a live COM interface pointer
    // whose first word is its IUnknown-compatible vtable pointer.
    unsafe {
        let vtbl = *(object as *const *const IUnknown_Vtbl);
        ((*vtbl).Release)(object);
    }
}

fn hr(hr: Option<HRESULT>) -> Value {
    hr.map_or(Value::Null, |value| {
        json!(format!("0x{:08x}", value.cast_unsigned()))
    })
}

fn stored_hr(value: u32) -> Value {
    if value == HR_UNSET {
        Value::Null
    } else {
        json!(format!("0x{value:08x}"))
    }
}

fn measure_context_edit_session(context: *mut c_void, client_id: u32) -> Value {
    if context.is_null() {
        return Value::Null;
    }
    // SAFETY: `context` is a live TSF context owned by the caller for the
    // whole synchronous request. The edit-session object borrows it only
    // inside that call; all COM references created here are released here.
    unsafe {
        let context_vtbl = *(context as *const *const TfContextVtbl);
        let session = new_edit_session(context);
        let mut session_hr = S_OK;
        let request_hr = ((*context_vtbl).request_edit_session)(
            context,
            client_id,
            session,
            TF_ES_SYNC | TF_ES_READWRITE,
            &raw mut session_hr,
        );
        // SAFETY: `session` remains owned by this thread's initial reference
        // until `release_unknown(session)` below; reading its atomics before
        // that release cannot race final destruction.
        let session_impl = &*(session as *const EditSession);
        let insert_qi_hr = session_impl.insert_qi_hr.load(Ordering::Acquire);
        let insert_query_hr = session_impl.insert_query_hr.load(Ordering::Acquire);
        let composition_qi_hr = session_impl.composition_qi_hr.load(Ordering::Acquire);
        let start_composition_hr = session_impl.start_composition_hr.load(Ordering::Acquire);
        let end_composition_hr = session_impl.end_composition_hr.load(Ordering::Acquire);
        let composition_started = session_impl.composition_started.load(Ordering::Acquire) != 0
            && start_composition_hr != HR_UNSET
            && start_composition_hr.cast_signed() >= 0;
        let out = json!({
            "request_edit_session_hr": format!("0x{:08x}", request_hr.cast_unsigned()),
            "edit_session_hr": format!("0x{:08x}", session_hr.cast_unsigned()),
            "edit_session_called": session_impl.called.load(Ordering::Acquire) != 0,
            "edit_session_cookie": session_impl.cookie.load(Ordering::Acquire),
            "insert_at_selection_qi_hr": stored_hr(insert_qi_hr),
            "query_only_insert_hr": stored_hr(insert_query_hr),
            "query_only_range_obtained": session_impl.range_obtained.load(Ordering::Acquire) != 0,
            "context_composition_qi_hr": stored_hr(composition_qi_hr),
            "start_composition_hr": stored_hr(start_composition_hr),
            "composition_started": composition_started,
            "end_composition_hr": stored_hr(end_composition_hr),
        });
        release_unknown(session);
        out
    }
}

#[expect(clippy::struct_excessive_bools)]
#[derive(Default)]
struct WindowTsfFacts {
    com_init_hr: HRESULT,
    create_thread_mgr_hr: Option<HRESULT>,
    activate_hr: Option<HRESULT>,
    client_id: u32,
    focus_before: bool,
    focus_after: bool,
    focus_restored: bool,
    get_focus_hr: Option<HRESULT>,
    focus_document_mgr: bool,
    get_top_hr: Option<HRESULT>,
    focus_context: bool,
    context_edit: Option<Value>,
    is_thread_focus_hr: Option<HRESULT>,
    is_thread_focus: bool,
    deactivate_hr: Option<HRESULT>,
}

unsafe fn query_focused_tsf(hwnd: HWND, facts: &mut WindowTsfFacts) {
    let mut thread_mgr = ptr::null_mut();
    let create_hr = unsafe {
        CoCreateInstance(
            &raw const CLSID_TF_THREADMGR,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &raw const IID_ITF_THREADMGR,
            &raw mut thread_mgr,
        )
    };
    facts.create_thread_mgr_hr = Some(create_hr);
    if create_hr < 0 || thread_mgr.is_null() {
        release_unknown(thread_mgr);
        return;
    }

    // SAFETY: `thread_mgr` is the ITfThreadMgr object created above;
    // every out-pointer is a valid local and every non-null interface
    // returned by TSF is released exactly once before this scope ends.
    unsafe {
        let vtbl = *(thread_mgr as *const *const TfThreadMgrVtbl);
        let previous_focus = GetFocus();
        facts.focus_before = previous_focus == hwnd;
        SetFocus(hwnd);
        facts.focus_after = GetFocus() == hwnd;

        let mut client_id = 0;
        let activate_hr = ((*vtbl).activate)(thread_mgr, &raw mut client_id);
        facts.activate_hr = Some(activate_hr);
        facts.client_id = client_id;
        if activate_hr >= 0 {
            let mut document_mgr = ptr::null_mut();
            let get_focus_hr = ((*vtbl).get_focus)(thread_mgr, &raw mut document_mgr);
            facts.get_focus_hr = Some(get_focus_hr);
            facts.focus_document_mgr = !document_mgr.is_null();
            let mut thread_focus = 0;
            let is_thread_focus_hr = ((*vtbl).is_thread_focus)(thread_mgr, &raw mut thread_focus);
            facts.is_thread_focus_hr = Some(is_thread_focus_hr);
            facts.is_thread_focus = thread_focus != 0;
            if !document_mgr.is_null() {
                let document_vtbl = *(document_mgr as *const *const TfDocumentMgrVtbl);
                let mut context = ptr::null_mut();
                let get_top_hr = ((*document_vtbl).get_top)(document_mgr, &raw mut context);
                facts.get_top_hr = Some(get_top_hr);
                facts.focus_context = !context.is_null();
                if facts.is_thread_focus && !context.is_null() {
                    facts.context_edit = Some(measure_context_edit_session(context, client_id));
                }
                release_unknown(context);
            }
            release_unknown(document_mgr);
            facts.deactivate_hr = Some(((*vtbl).deactivate)(thread_mgr));
        }
        if facts.focus_after && !facts.focus_before {
            SetFocus(previous_focus);
            facts.focus_restored = GetFocus() == previous_focus;
        } else {
            facts.focus_restored = true;
        }
        release_unknown(thread_mgr);
    }
}

/// Queries whether `hwnd` currently receives a TSF focus document
/// manager and top context. Must run on the thread that owns `hwnd`;
/// the function itself enforces nothing about that affinity because it
/// is used through two different harness seams (fixture journal message
/// and GPUI UI-thread job).
#[must_use]
pub fn probe_window_context(hwnd: u64) -> Value {
    let hwnd = hwnd as HWND;
    let mut facts = WindowTsfFacts::default();
    // SAFETY: COM initialization is balanced exactly once on this
    // thread when the call succeeds. `query_focused_tsf` performs only
    // bounded same-thread focus mutation and restores that focus before
    // returning; all COM interfaces it obtains are released.
    unsafe {
        let com_hr = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED.cast_unsigned());
        facts.com_init_hr = com_hr;
        if com_hr >= 0 {
            query_focused_tsf(hwnd, &mut facts);
            CoUninitialize();
        }
    }
    json!({
        "target_hwnd": hwnd as usize,
        "com_init_hr": format!("0x{:08x}", facts.com_init_hr.cast_unsigned()),
        "create_thread_mgr_hr": hr(facts.create_thread_mgr_hr),
        "activate_hr": hr(facts.activate_hr),
        "client_id": facts.client_id,
        "focus_before": facts.focus_before,
        "focus_after": facts.focus_after,
        "focus_restored": facts.focus_restored,
        "get_focus_hr": hr(facts.get_focus_hr),
        "focus_document_mgr": facts.focus_document_mgr,
        "get_top_hr": hr(facts.get_top_hr),
        "focus_context": facts.focus_context,
        "focus_context_edit": facts.context_edit.unwrap_or(Value::Null),
        "is_thread_focus_hr": hr(facts.is_thread_focus_hr),
        "is_thread_focus": facts.is_thread_focus,
        "deactivate_hr": hr(facts.deactivate_hr),
    })
}

#[expect(clippy::too_many_lines)]
fn measure_empty_context_on_thread() -> Value {
    let mut out = json!({});
    // SAFETY: this dedicated thread owns every COM object created here;
    // interfaces are released in reverse acquisition order and COM is
    // uninitialized exactly once for a successful initialization.
    unsafe {
        let com_hr = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED.cast_unsigned());
        out["com_init_hr"] = json!(format!("0x{:08x}", com_hr.cast_unsigned()));
        if com_hr < 0 {
            out["verdict"] = json!("NotRun");
            out["reason"] = json!(
                "the dedicated control thread could not enter a single-threaded COM apartment"
            );
            return out;
        }

        let mut thread_mgr = ptr::null_mut();
        let create_thread_mgr_hr = CoCreateInstance(
            &raw const CLSID_TF_THREADMGR,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &raw const IID_ITF_THREADMGR,
            &raw mut thread_mgr,
        );
        out["create_thread_mgr_hr"] =
            json!(format!("0x{:08x}", create_thread_mgr_hr.cast_unsigned()));
        if create_thread_mgr_hr >= 0 && !thread_mgr.is_null() {
            let thread_vtbl = *(thread_mgr as *const *const TfThreadMgrVtbl);
            let mut client_id = 0;
            let activate_hr = ((*thread_vtbl).activate)(thread_mgr, &raw mut client_id);
            out["activate_hr"] = json!(format!("0x{:08x}", activate_hr.cast_unsigned()));
            out["client_id"] = json!(client_id);
            if activate_hr >= 0 {
                let mut document_mgr = ptr::null_mut();
                let create_document_mgr_hr =
                    ((*thread_vtbl).create_document_mgr)(thread_mgr, &raw mut document_mgr);
                out["create_document_mgr_hr"] =
                    json!(format!("0x{:08x}", create_document_mgr_hr.cast_unsigned()));
                if create_document_mgr_hr >= 0 && !document_mgr.is_null() {
                    let document_vtbl = *(document_mgr as *const *const TfDocumentMgrVtbl);
                    let mut context = ptr::null_mut();
                    let mut edit_cookie = 0;
                    let create_context_hr = ((*document_vtbl).create_context)(
                        document_mgr,
                        client_id,
                        0,
                        ptr::null_mut(),
                        &raw mut context,
                        &raw mut edit_cookie,
                    );
                    out["create_context_hr"] =
                        json!(format!("0x{:08x}", create_context_hr.cast_unsigned()));
                    out["edit_cookie"] = json!(edit_cookie);
                    if create_context_hr >= 0 && !context.is_null() {
                        // A disconnected context is not a valid edit-session
                        // target on this Windows build: calling
                        // RequestEditSession before Push faults inside msctf.
                        // The control therefore uses the legal document-stack
                        // sequence and never treats the crash-prone call shape
                        // as evidence.
                        let push_hr = ((*document_vtbl).push)(document_mgr, context);
                        out["push_context_hr"] =
                            json!(format!("0x{:08x}", push_hr.cast_unsigned()));
                        if push_hr >= 0 {
                            let edit = measure_context_edit_session(context, client_id);
                            let edit_completed =
                                edit.get("edit_session_called").and_then(Value::as_bool)
                                    == Some(true)
                                    && edit.get("request_edit_session_hr").and_then(Value::as_str)
                                        == Some("0x00000000")
                                    && edit.get("edit_session_hr").and_then(Value::as_str)
                                        == Some("0x00000000");
                            let composition_accepted =
                                edit.get("composition_started").and_then(Value::as_bool)
                                    == Some(true);
                            let range_obtained = edit
                                .get("query_only_range_obtained")
                                .and_then(Value::as_bool)
                                == Some(true);
                            let composition_rejected = edit
                                .get("start_composition_hr")
                                .is_some_and(Value::is_string)
                                && !composition_accepted;
                            if !edit_completed {
                                out["verdict"] = json!("NotRun");
                                out["reason"] = json!(
                                    "the empty-context control did not complete its synchronous edit session, so it cannot validate the no-text-store boundary"
                                );
                            } else if composition_accepted {
                                out["verdict"] = json!("Fail");
                                out["reason"] = json!(
                                    "a TSF context without an application text store accepted composition creation"
                                );
                            } else if !range_obtained || composition_rejected {
                                out["verdict"] = json!("Pass");
                                let mechanism = if range_obtained {
                                    "query-only insertion yielded a range, but composition creation failed"
                                } else {
                                    "query-only insertion did not yield an insertion range"
                                };
                                out["measurement"] = json!(format!(
                                    "a harness-created TSF document manager whose context has no application text store may still invoke the synchronous edit-session callback; {mechanism}; therefore composition cannot be injected into a TSF context unless the target application implements and exposes a real text store"
                                ));
                            } else {
                                out["verdict"] = json!("NotRun");
                                out["reason"] = json!(
                                    "the empty-context edit session completed, but the measurement reached neither an insertion failure nor a composition-start result"
                                );
                            }
                            out["edit_session"] = edit;
                            out["empty_context_composition_blocked"] = if edit_completed {
                                json!(!composition_accepted)
                            } else {
                                Value::Null
                            };
                            out["pop_context_hr"] = json!(format!(
                                "0x{:08x}",
                                ((*document_vtbl).pop)(document_mgr, TF_POPF_ALL).cast_unsigned()
                            ));
                        }
                    }
                    release_unknown(context);
                }
                release_unknown(document_mgr);
                out["deactivate_hr"] = json!(format!(
                    "0x{:08x}",
                    ((*thread_vtbl).deactivate)(thread_mgr).cast_unsigned()
                ));
            }
        }
        release_unknown(thread_mgr);
        CoUninitialize();
    }
    if out.get("verdict").is_none() {
        out["verdict"] = json!("NotRun");
        out["reason"] = json!("the TSF empty-context control did not reach RequestEditSession");
    }
    out
}

/// Measures the automatable TSF ceiling on a dedicated STA control
/// thread: a harness-owned empty document context is legal TSF state,
/// but it has no application text store and therefore must not accept
/// composition creation.
pub fn measure_empty_context_boundary() -> Value {
    std::thread::spawn(measure_empty_context_on_thread)
        .join()
        .unwrap_or_else(|_| {
            json!({
                "verdict": "NotRun",
                "reason": "the dedicated TSF control thread panicked",
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_match_the_published_tsf_interfaces() {
        assert_eq!(CLSID_TF_THREADMGR.data1, 0x529a_9e6b);
        assert_eq!(IID_ITF_THREADMGR.data1, 0xaa80_e801);
        assert_eq!(IID_ITF_EDIT_SESSION.data1, 0xaa80_e803);
    }

    #[test]
    fn edit_session_query_interface_accepts_unknown_and_edit_session() {
        let session = new_edit_session(ptr::null_mut());
        let mut out = ptr::null_mut();
        // SAFETY: `session` is a live COM allocation and `out` is a
        // valid one-object out-pointer; the extra reference is released.
        unsafe {
            assert_eq!(
                edit_session_query_interface(
                    session,
                    &raw const IID_ITF_EDIT_SESSION,
                    &raw mut out
                ),
                S_OK
            );
            assert_eq!(out, session);
            edit_session_release(out);
            edit_session_release(session);
        }
    }
}
