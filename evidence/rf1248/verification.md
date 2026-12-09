# rf1248 painted-bounds evidence verification

- Date: 2026-12-09 (UTC)
- Repo: ruviform `2cd871a5e17f0728cd93f59050b5d004e91231bf` + この変更の未コミット diff（検証時）
- Branch: `wip/1248-painted-bounds-evidence`
- OS: Microsoft Windows 11 Pro / x86_64
- Toolchain: rustc 1.99.1 (58cf8f9c3 2026-10-13), mise 2026.11.2 windows-x64

## Lane results

| lane | result | notes |
| --- | --- | --- |
| `mise run fmt-check` | Pass | |
| `mise run check ruviform-ui` | Pass | |
| `mise run lint ruviform-ui` | Pass | |
| `mise run test ruviform-ui` | Pass | 177 passed |
| `mise run check-ui-gpui` | Pass | |
| `mise run lint-ui-gpui` | Pass | |
| `mise run test-ui-gpui` | Pass | 137 passed, 3 ignored real-window golden tests |
| headless `painted_bounds` evidence generation | Pass | `evidence/rf1245/painted-bounds-oracle.json`、gpui-test fixed scale factor 2.0 |
| `mise run test-ui-real-os-scenario` | Fail | lane 集計は fail。`real_os_input_scenario` は pass で verdict artifact を生成したが、`real_os_input_widget` が `NotRun { reason: "window w1 is not the focused window" }` で fail |
| `real_os_input_widget` isolated rerun | Fail | 単独実行でも同じ focus NotRun。本 PR の evidence 対象外の既存 lane 問題として残す |
| real-OS Button/Table aim | NotRun | 現行 fixture は `gain`/`seek` のみで Button/Table を mount しない。artifact でも `button_table_aim.verdict=not_run` |
| real-OS non-1.0 scale input aim | NotRun | 実測 `scale_factor=1.0`。artifact の `scale_factor_non_1.verdict=not_run` |
| real-OS `capture_physical` conversion | NotRun | real-OS aim path は `window_logical` + `window_geometry` を使い、`capture_physical` を使わない |

## Evidence artifacts

- `evidence/rf1245/painted-bounds-oracle.json`
  - schema `rf1245-painted-bounds/v2`
  - `GpuiDriver::painted_input_target`、生成 commit、worktree dirty、OS/arch、lane を記録
  - gpui-test の非 1.0 scale factor 2.0 に対する direct API-output evidence
  - `capture_physical` conversion は independent scale oracle を使う derived check と明記し、`PaintedComponent.scale_factor` の再計算は evidence に使わないと明記
  - gpui-test には OS pixel readback がないことも明記
- `evidence/rf313-os-capability-matrix/verdict-real-os-input-windows.json`
  - schema `rf313-real-os-input-scenario/v2`
  - `real_os_input_scenario` に scope を限定し、lane filter が拾う他 test の集計ではないことを明記
  - 現行 `painted_input_target` aim path、gain/seek 限定、Button/Table `not_run`、非 1.0 scale `not_run` を機械可読に記録
  - cursor read-back は transport oracle であり component geometry の independent oracle ではないと明記

## Manual confirmation needed

- 非 1.0 real-OS scale coverage: 125%/150% などの非 100% DPI monitor で `mise run test-ui-real-os-scenario` を実行し、`target_oracle_provenance.scale_factor_non_1.verdict` が `pass` になることを確認する。
- Button/Table real-OS aim coverage: Button/Table を mount する real-OS fixture を追加し、`painted_input_target` 経由の aim と semantic effect を記録する。現行 fixture で pass と見なしてはいけない。
- `real_os_input_widget`: focus を失う既存 fail を別 Issue/PR で調査する。最小再現: `cargo test -p ruviform-ui-gpui --features real-scenario --test real_window real_os_input_widget -- --exact --nocapture`。
