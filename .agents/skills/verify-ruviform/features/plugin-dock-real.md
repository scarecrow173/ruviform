# Run the real plugin-dock scenario

Use the VST3 [`REAL_CATALOG`](../../../../crates/ruviform-plugin-dock-test/src/real_catalog.rs)
on an interactive desktop. Listing cases is not evidence of execution.
Keep the CLAP catalog and results separate.

## Sub-features

- `dock-real-run` — `plugin-dock-real-scenario` runs the full
  real-window catalog and writes
  `evidence/rf631/plugin-dock-real-scenario.jsonl`.
- `dock-real-editor` — `real-editor-attach` redeems the
  `test_editor` descriptor: a real `IPlugView` creates a child HWND
  under the container lease (OS-observed attach → detach).
- `dock-real-capture` — `real-capture` reads window/slot-region
  pixels; `real-dcomp-*` cases observe the docked editor child's
  compositor pixels as occlusion-bisect evidence.
- `dock-real-remainder` — 2-window focus transfer, real OS input,
  command receipt, live-geometry DPI verdict, armed-lifecycle
  close, resize/re-dock oracles, and honest `unsupported` for IME.
- `dock-real-headless` — `--blocked-probe` regenerates the
  session-start-failure reports on any host, proving every catalog
  row maps to `not_run` + `environment_blocked` (fail-closed).

## How to get to it (user POV)

- Interactive desktop: `mise run test-ui-plugin-dock-real`.
- Session-start failure mapping only: `mise run test-ui-plugin-dock-real-headless`
  (`--blocked-probe`, no real session attempted).
- Direct:
  `cargo run -p ruviform-plugin-dock-test --features real-dock --bin
  plugin-dock-real-scenario -- [--blocked-probe] --out <path>`.

## Driving it with the mise lane

Preconditions:

- An interactive desktop session — a session that cannot start
  fails closed: every case records `not_run` +
  `observed.environment_blocked`, exit `0`.
- `ruviform-plugin-test-vst3` builds (the lane builds it —
  `test_gain` for probe cases, `test_editor` for the real-editor
  rows).
- Run unattended: the lane owns real OS windows and real input for
  its duration.

- **Check the JSONL.** Match the `case` identities against the selected
  catalog, not a fixed count. Inspect each observed verdict. In particular
  record `real-dcomp-pixel` as measured, never as a predetermined outcome.
- **Confirm fail-closed.** `mise run
  test-ui-plugin-dock-real-headless` on the same host — exit `0`;
  the probe JSONL shows the exact `not_run` +
  `environment_blocked` mapping the lane would emit without a
  session.
- **Cleanup.** The lane's teardown closes its windows; confirm no
  `plugin-dock-real-scenario`/AUT processes remain and the JSONL
  output file survived.

## Gotchas

- A pixel failure is a failure (#532), not `not_run`. Do not gate it out.
- Headless hosts produce all `not_run` + `environment_blocked`,
  exit `0` — an environment verdict, never execution evidence.
- `environment_kind:"real-window"` may be claimed only by rows that
  actually ran — projection or skipped rows must not claim it.
- Editor-pixel dock acceptance stays deferred: `real-dcomp-*` rows
  are occlusion-bisect evidence, not a dock PASS.
- `test-ui-real-os-scenario` is a different lane (real cursor/
  keyboard occupation) and is not part of this feature's drive.
