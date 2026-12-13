---
name: verify-ruviform
description: Verify ruviform UI surfaces (headless `dummy_app` AUT over `rvf.uitest.v1`, `plugin-dock-console` lanes, real-window GPUI/VST3 lanes) with the `rvf-ctl` control CLI and lane evidence. Use when asked to launch the app-under-test, run a health doctor, drive UI test cases, or record `evidence/<issue>/` verification for ruviform.
---

# verify-ruviform

## Doctor

Use [mise tasks](../../../mise.toml) `test-ui-rvf-ctl` then `test-ui-rvf-ctl-drive`. Check the doctor's verdict before driving. For a direct diagnostic use `rvf-ctl --help`; it lists the supported operations and parameters. Pick the [feature recipe](features/README.md) by the state you need to observe.

## Evidence

Apply [POLICIES §3](../../../POLICIES.md). A dry run or a zero exit with `environment_blocked` is not execution. Check both the action and a second observation of the resulting state. Only terminate children you launched; retain test artifacts.

## Bench

`bench-frozen` and `bench-frozen-e2e` are manual. A smoke run is not a performance gate. Write baseline candidates to a fresh path; promotion requires human review. [Pin checks](../../../ci/summary/tests/frozen-baselines.test.mjs) do not establish approval or reproduce performance measurements.

## Formal

Use the [property ledger](../../../evidence/rf1015/property-ledger.md) and [spec](../../../docs/specs/formal-verification.md) to select `test-formal` or the affected `test-formal-kani` selector. A missing solver, timeout or bounded proof does not establish an unbounded result. Kani needs native Rust or WSL2 with `cargo kani setup` complete. Keep previously failing `*.proptest-regressions` seeds.

Recheck affected properties before changing their verified revision. For mutation evidence, capture a passing original, a failing mutation and a passing restoration under the same selector. Do not weaken an oracle or disable unwinding checks to silence a counterexample.
