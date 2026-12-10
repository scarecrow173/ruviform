# rf1248 painted-bounds evidence verification

- Date: 2026-12-10 (UTC)
- Repo: ruviform `74ea504640c683d1ced3a68b30264da97fa552f5` (code under test) — evidence-only commit is its git child; see `manifest.json`
- Branch: `wip/1248-painted-realos`
- OS: Microsoft Windows 11 Pro / x86_64, interactive console session, scale_factor 1.0 (96 DPI)
- Toolchain: rustc 1.99.1 (58cf8f9c3 2026-10-13), mise 2026.11.2 windows-x64

## Lane results

| lane | result | notes |
| --- | --- | --- |
| `mise run fmt-check` | Pass | |
| `mise run check ruviform-ui` | Pass | |
| `mise run lint ruviform-ui` | Pass | |
| `mise run test ruviform-ui` | Pass | |
| `mise run check-ui-gpui` | Pass | |
| `mise run lint-ui-gpui` | Pass | |
| `mise run test-ui-gpui` | Pass | 137 passed, 3 ignored real-window golden tests |
| `cargo clippy -p ruviform-ui-gpui --all-targets --features real-scenario -- -D warnings` | Pass | feature was never lint-gated; file is now clean under it |
| `mise run test-ui-real-os-scenario` | Pass | all 3 `real_os_input*` tests pass on the interactive session |
| real-OS Button/Table aim (`real_os_input_button_table`) | Pass | new lane — 4 legs, verdict `pass` |
| real-OS `real_os_input_scenario` (gain/seek) | Pass | regenerated on code-under-test SHA |
| real-OS `real_os_input_widget` | Pass | foreground fix from merged PR #1253 holds |
| real-OS non-1.0 scale input aim | NotRun | measured `scale_factor=1.0`; repro steps in `manifest.json` |
| real-OS `capture_physical` conversion | NotRun | real-OS aim path uses `window_logical` + `window_geometry`; `capture_physical` stays a headless-lane oracle |

## Button/Table lane detail (`rf1248-real-os-button-table-aim/v1`)

Mounted spec: `crates/ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json`
(canonical Fake/GPUI-simulated parity view — selectable `jobs` table with 3 data
rows, `run` button, selectable tabs; tabs mounted but unexercised).

| leg | aim frac | painted bounds (window-logical) | commanded px | cursor read-back | effect | verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `button-run` | (0.5, 0.5) | x0 y108 w1280 h35 | (960, 278) | (959, 277) | Action `run.start`/`start` params `{"dataset":"ds-1"}` | pass |
| `table-header` | (0.5, 0.125) | x0 y0 w1280 h108 | (960, 166) | (959, 165) | zero intents — negative control | pass |
| `table-row0` | (0.5, 0.375) | same table rect | (960, 193) | (959, 192) | Action `jobs.select`/`select` `{"row":0}`; `selected=0` | pass |
| `table-row2` | (0.5, 0.875) | same table rect | (960, 247) | (959, 246) | Action `jobs.select`/`select` `{"row":2}`; `selected=2` | pass |

- Window geometry: origin (320, 152), scale_factor 1.0 — every commanded point
  recomputes from recorded painted bounds + geometry within <=1 px (`aim_recompute.consistent`).
- Table row model confirmed empirically: header + 3 equal-height rows put band
  centers at frac y = 0.125/0.375/0.625/0.875; `params.row` in the minted intent is
  the component's own hit-test oracle, independent of the computed aim point.
- Transport honesty: `os_pointer_move_to` retries up to 3 absolute moves until the
  cursor read-back lands within 2 px of commanded; post-click cursor divergence
  downgrades intent mismatches to `not_run` (never a fabricated `fail`). The first
  lane run exposed a dropped first SendInput move (read-back stayed at the
  pre-test cursor); the verify-and-retry path plus honest classification fixed the
  lane without touching product code.

## Evidence artifacts

- `evidence/rf1248/verdict-real-os-input-button-table-windows.json` (sha256 `5f55b470…`, see `manifest.json`)
  - schema `rf1248-real-os-button-table-aim/v1`, verdict `pass`
  - binds code-under-test commit `74ea5046`, `worktree_dirty_at_generation=false`,
    OS/arch, scale_factor, foreground initial/acquired/final, per-leg painted
    bounds + geometry + move attempts + intents + selection
  - `target_oracle_provenance` names the aim API, observation API, coordinate
    path, independent effect oracles, and the transport-oracle caveat
- `evidence/rf1248/manifest.json` — machine-readable binding of artifact SHA-256s,
  code-under-test SHA, environment, oracles, and remaining NotRun items
- `evidence/rf313-os-capability-matrix/verdict-real-os-input-windows.json` and
  `verdict-real-os-input-widget-windows.json` — regenerated pass verdicts on the
  same lane run (sha256 in `manifest.json`)
- `evidence/issue-314-real-scenario/driver-lab-evidence.jsonl` — lane JSONL (sha256 in `manifest.json`)

## Remaining NotRun

- Non-1.0 scale factor: this host measures `scale_factor=1.0`. Repro: set display
  scaling to 125%/150%, sign into the interactive session, run
  `mise run test-ui-real-os-scenario`; `scale_factor_non_1.verdict` flips to `pass`
  only when `window_geometry` actually measures a non-1.0 factor.
- `capture_physical` conversion stays covered by the headless `painted_bounds`
  lane (`evidence/rf1245/painted-bounds-oracle.json`), not claimed here.

## Provenance rebind addendum (2026-12-10, `wip/1248-scale-provenance`)

Issue #1248 follow-up: the rf1245 headless oracle artifact's coverage note
still claimed Button/Table real-OS aim was `NotRun` — stale after the
`real_os_input_button_table` lane landed above.
`tests/painted_bounds.rs` (`write_positive_evidence`) now binds the note to
`verdict-real-os-input-button-table-windows.json` (pass at measured
`scale_factor` 1.0) and lists only the genuine remaining gaps under
`coverage_limitations`: `real_os_non_1_scale_input_aim` and
`real_os_capture_physical_conversion`, both `not_run`. The rf313 test-spec
(`docs/test-specs/issue-313-real-os-input-driver.md`) now points at the
rf1248 artifact so its `button_table_aim` `not_run` is not misread as
missing coverage.

`evidence/rf1245/painted-bounds-oracle.json` was regenerated at code commit
`4f625e23` (`worktree_dirty_at_generation=false`); its measured records are
unchanged — only provenance fields differ. The real-OS artifacts above are
unchanged: this rebind touches only the headless evidence generator and
docs, so the `real_window.rs`/`src/` code under test is identical to
`74ea5046` and the real-OS lane was not re-run for it.

Re-verified on this head: `mise run fmt-check`, `check`/`lint`/`test
ruviform-ui`, `check-ui-gpui`/`lint-ui-gpui`/`test-ui-gpui` — all Pass;
`painted_bounds` 7/7 including the evidence-writing test.
