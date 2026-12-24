//! Independent requested-allocation high-water oracle for Luau's
//! VM + host boundary. This binary has one test, so other runtime
//! scenarios cannot pollute the measurements.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use ruviform_script::{
    ArtifactKind, BudgetKind, ExecutionBudget, HostApiSurface, ScriptBackend, ScriptError,
    ScriptErrorKind, ScriptResult, ScriptSource, SessionConfig, SessionError, SourceRevision,
    canonical_value,
};
use ruviform_script_luau::{LuauBackend, luau_language};

struct CountingAllocator;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn add(bytes: usize) {
    let previous = LIVE.fetch_add(bytes, Ordering::Relaxed);
    PEAK.fetch_max(previous + bytes, Ordering::Relaxed);
}

fn subtract(bytes: usize) {
    LIVE.fetch_sub(bytes, Ordering::Relaxed);
}

#[expect(
    unsafe_code,
    reason = "test-only allocation oracle forwards the exact allocator contract to System"
)]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegated caller preconditions and unchanged layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            add(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegated caller preconditions and unchanged layout.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            add(layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: delegated caller preconditions, original pointer/layout.
        let next = unsafe { System.realloc(ptr, layout, size) };
        if !next.is_null() {
            if size >= layout.size() {
                add(size - layout.size());
            } else {
                subtract(layout.size() - size);
            }
        }
        next
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        subtract(layout.size());
        // SAFETY: delegated caller preconditions, original pointer/layout.
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const LIMIT: usize = 4 * 1024 * 1024;

fn config(text: &str, memory: Option<u64>, output: Option<u64>) -> SessionConfig {
    SessionConfig {
        budget: ExecutionBudget {
            max_memory_bytes: memory,
            max_output_bytes: output,
            ..ExecutionBudget::unlimited()
        },
        host_bindings: HostApiSurface::empty(),
        artifact_kinds: BTreeSet::from([ArtifactKind::ActionRecipe]),
        source: ScriptSource::new(text, luau_language(), None, SourceRevision::new(1)),
        placement_hint: None,
        resume: None,
    }
}

fn measured(cfg: SessionConfig) -> (Result<ScriptResult, ScriptError>, usize) {
    let backend = LuauBackend::new();
    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let mut session = backend
        .open_session(cfg)
        .expect("memory-capped session opens");
    let result = session.evaluate(None);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(baseline);
    drop(session);
    (result, peak)
}

fn dag(depth: u32) -> String {
    format!(
        "local t = {{value = 'leaf'}}; for _ = 1, {depth} do t = {{a = t, b = t}} end; return t"
    )
}

#[test]
fn boundary_budget_caps_requested_native_peak_and_output_before_copy() {
    // Positive instrumentation control: a known allocation produces
    // an independent exact requested-byte peak, not a product counter.
    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let bytes = Vec::<u8>::with_capacity(8 * 1024 * 1024);
    std::hint::black_box(&bytes);
    assert_eq!(PEAK.load(Ordering::Relaxed) - baseline, bytes.capacity());
    drop(bytes);
    assert_eq!(LIVE.load(Ordering::Relaxed), baseline);

    // A one-MiB session still supports small results; a limit below
    // the fixed native reservation is rejected before opening a VM.
    let (tiny, peak) = measured(config("return {name = 'ok'}", Some(1 << 20), None));
    assert!(tiny.is_ok());
    eprintln!("1 MiB small control native peak = {peak}");
    assert!(peak <= 1 << 20);
    drop(tiny);
    assert!(matches!(
        LuauBackend::new().open_session(config("return {}", Some(128 * 1024), None)),
        Err(SessionError::UnsupportedBudget {
            kind: BudgetKind::MemoryBytes
        })
    ));

    let memory = Some(u64::try_from(LIMIT).unwrap());
    let (small, peak) = measured(config("return {name = 'ok'}", memory, None));
    assert_eq!(
        canonical_value(small.as_ref().unwrap().return_value.as_ref().unwrap()).unwrap(),
        "{\"name\":\"ok\"}"
    );
    eprintln!("small control native peak = {peak}");
    assert!(peak <= LIMIT);
    drop(small);

    let (small_dag, peak) = measured(config(&dag(8), memory, None));
    let small_dag = small_dag.expect("bounded DAG still succeeds");
    assert!(small_dag.artifact.is_some());
    assert!(small_dag.return_value.is_some());
    eprintln!("depth 8 native peak = {peak}");
    assert!(peak <= LIMIT);
    drop(small_dag);

    for (label, text, memory, output) in [
        (
            "VM rejection",
            "return string.rep('x', 100 * 1024 * 1024)".to_owned(),
            memory,
            None,
        ),
        ("depth 12", dag(12), memory, None),
        ("depth 16", dag(16), memory, None),
        ("depth 16 output cap", dag(16), None, Some(1024)),
        (
            "2 MiB string",
            "return {payload = string.rep('x', 2 * 1024 * 1024)}".to_owned(),
            memory,
            None,
        ),
    ] {
        let (result, peak) = measured(config(&text, memory, output));
        eprintln!("{label} native peak = {peak}");
        assert_eq!(
            result.expect_err(label).kind,
            ScriptErrorKind::BudgetExceeded
        );
        assert!(
            peak <= LIMIT,
            "{label} allocated {peak} bytes for a rejected result"
        );
    }

    // Exact output byte limits retain the old canonical semantics:
    // escaped controls, UTF-8, numeric tags, string keys and arrays.
    let source = r#"return {s = "\n\t\"\\\001é", a = {0/0, 1, 4.5}}"#;
    let (result, _) = measured(config(source, memory, None));
    let canonical = canonical_value(result.unwrap().return_value.as_ref().unwrap()).unwrap();
    let exact = u64::try_from(canonical.len()).unwrap();
    let (result, _) = measured(config(source, memory, Some(exact)));
    assert_eq!(
        canonical_value(result.unwrap().return_value.as_ref().unwrap()).unwrap(),
        canonical
    );
    let (result, _) = measured(config(source, memory, Some(exact - 1)));
    assert_eq!(result.unwrap_err().kind, ScriptErrorKind::BudgetExceeded);
}
