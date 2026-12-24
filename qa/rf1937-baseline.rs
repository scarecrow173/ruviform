//! Independent requested-allocation high-water oracle for Luau's
//! VM + host boundary. This binary has one test, so other runtime
//! scenarios cannot pollute the measurements.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use ruviform_script::{
    ArtifactKind, ExecutionBudget, HostApiSurface, ScriptBackend, ScriptError, ScriptErrorKind,
    ScriptResult, ScriptSource, SessionConfig, SourceRevision, canonical_value,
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
fn baseline_boundary_measurement() {
    let memory = Some(u64::try_from(LIMIT).unwrap());
    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let bytes = Vec::<u8>::with_capacity(8 * 1024 * 1024);
    std::hint::black_box(&bytes);
    assert_eq!(PEAK.load(Ordering::Relaxed) - baseline, bytes.capacity());
    drop(bytes);
    assert_eq!(LIVE.load(Ordering::Relaxed), baseline);
    for (label, text, cap, expect_accept) in [
        ("small", "return {name = 'ok'}".to_owned(), None, true),
        ("depth 8", dag(8), None, true),
        ("depth 12", dag(12), None, true),
        ("depth 16", dag(16), None, true),
        ("depth 16 output cap", dag(16), Some(1024), false),
        ("2 MiB string", "return {payload = string.rep('x', 2 * 1024 * 1024)}".to_owned(), None, true),
    ] {
        let (result, peak) = measured(config(&text, memory, cap));
        let size = result.as_ref().ok().and_then(|r| r.return_value.as_ref()).map(|v| canonical_value(v).unwrap().len());
        eprintln!("baseline {label}: accepted={} native peak={peak} canonical bytes={size:?}", result.is_ok());
        assert_eq!(result.is_ok(), expect_accept);
        if matches!(label, "depth 12" | "depth 16" | "depth 16 output cap" | "2 MiB string") {
            assert!(peak > LIMIT, "the reported boundary overshoot must be independently reproduced");
        }
        if !expect_accept {
            assert_eq!(result.unwrap_err().kind, ScriptErrorKind::BudgetExceeded);
        }
    }
}
