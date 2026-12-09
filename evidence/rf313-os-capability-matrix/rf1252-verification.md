# rf1252 real_os_input_widget verification

Code under test: `bc7e2b5bf21008ecb28a7f308e7383e80fcf75ab`. The machine-readable scenario and widget verdicts record that commit in `generator.commit` and `worktree_dirty_at_generation=false`; generated evidence files are excluded from the dirty-worktree input check because regeneration always rewrites them.

## Diagnosis and fix

- The harness treated Win32 thread-local active state as foreground and unconditionally queued `activate_window`. When the window was already foreground, that asynchronous activation path could race the first injected keystroke; `Focused(false)` and external foreground measurements showed input focus returning to explorer/Orca.
- OS-input injection is now gated by an independent `GetForegroundWindow` comparison against the captured top-level HWND. Foreground acquisition issues at most one activation request and only when that oracle is false.
- Real-input tests are serialized on Windows by a same-process mutex plus `--test-threads=1` in the canonical lane. Non-Windows builds use a zero-sized guard because the widget lane is Windows-only; the cross-platform foreground measurement helper remains compilable for the scenario target.
- Initial foreground refusal, foreground loss, preflight ineffectiveness, and unsupported backends are recorded as typed `not_run`/`unsupported` in `verdict-real-os-input-widget-windows.json`; they are not reported as passes. The rf313/rf1248 scenario artifact schema and scope remain separate.

## Exact-head verification

- Linux compile boundary: in WSL, `cargo check -p ruviform-ui-gpui --features real-scenario --test real_window` passed on `x86_64-unknown-linux-gnu` for the same worktree content that became `bc7e2b5b`.
- Windows canonical lanes at `bc7e2b5b`: `mise run fmt-check`, `mise run check-ui-gpui`, `mise run lint-ui-gpui`, `mise run test-ui-gpui`, and `mise run test-ui-real-os-scenario` all exited 0.
- The canonical real-input lane ran `real_os_input_scenario` and `real_os_input_widget` under `--test-threads=1`; both passed.
- Three consecutive isolated `cargo test -p ruviform-ui-gpui --features real-scenario --test real_window real_os_input_widget -- --exact` runs at `bc7e2b5b` all exited 0 and passed. Per-run verdict copies are `verdict-real-os-input-widget-windows-run1.json` through `run3.json`; each records `verdict=pass`, `failure_cause=none`, `cases_completed=3`, `generator.commit=bc7e2b5bf21008ecb28a7f308e7383e80fcf75ab`, and `worktree_dirty_at_generation=false` with foreground `is_target=true` before and after.

## Residual risk

The lane still prints teardown/log noise (`RefCell already borrowed` during the scenario and one invalid-window-handle HRESULT during widget teardown). Those messages are not Pass evidence and remain a residual robustness risk; the Pass verdict rests on the semantic assertions, OS foreground oracle, and machine-readable artifact fields above.
