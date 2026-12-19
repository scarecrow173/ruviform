# ruviform-plugin-test-input

**Test-only crate.** This package centralizes the Windows input-measurement
FFI used by the plugin-dock harness and the VST3/CLAP editor fixtures. It is
not a production runtime crate, no production crate depends on it, and nothing
here ships to consumers.

## What it provides

- thread-affined TSF queries that measure whether a focused window has a real
  focus document/context and whether a synchronous edit session can start a
  probe composition;
- an empty-context control that distinguishes a TSF object shell from an
  application-backed text store;
- read-only IMM32 observability queries for composition/candidate geometry,
  candidate-list state, and thread caret facts at a measured point in the
  fixture drive sequence.

The crate performs measurement only. It does not create or associate a TSF
document for a target application, because doing so would measure harness-
fabricated state rather than the application's own text-input path.
