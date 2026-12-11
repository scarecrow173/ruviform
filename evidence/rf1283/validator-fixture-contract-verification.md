# Issue #1283 fixture 側契約衝突の修正 — 検証記録

opt-in 外部 ABI validator lane（clap-validator pin `0.4.1-5-g47e2424`、
VST3 SDK validator）が `crates/ruviform-plugin-test-clap` fixture の
契約衝突で verdict Failed になっていた問題を、pin・production 契約を
変更せず fixture 側だけで修正し、lane を再実走して verdict 改善を
記録する。

## 根本原因（Issue 仮説との差分）

| leg | Issue 仮説 | 実際の根本原因 |
| --- | --- | --- |
| `test_gain` `param-conversions` | — | #1095 で追加された read-only `ReadOnlyMeter`（id 1）が `value_to_text`/`text_to_value` 未対応で Err/None を返し、validator の「変換は全 param で all-or-nothing」契約に違反（100/200 call 失敗） |
| `test_fault` `state-reproducibility-{basic,binary,buffered}` | #1073 denial band `(8.0,9.0]` が validator の全範囲 save/restore 期待と衝突 | 実際は `PluginStateImpl::load` が復元値を `fault_mirror` に書き込む際 `CLAP_PARAM_RESCAN_VALUES` の rescan を要求していなかった。validator は load 後に param 値が変わったのに rescan request が無いと bail する（`test_stateful` は同じ法則を実装済みで合格していた）。denial band・permission 機能自体は維持 |

## 変更内容（`crates/ruviform-plugin-test-clap/` のみ）

- `src/plugin.rs` — `PluginMainThreadParams::value_to_text`/`text_to_value`
  を `ReadOnlyMeter` にも拡張。gain は従来通り `{value:.4}x`、read-only
  meter は `{value:.4}`（unit 無し）で整形し、`text_to_value` は
  param 別の min/max で clamp・非有限を拒否。これで 2 param 全てが
  変換をサポートし all-or-nothing 契約を満たす。
- `src/fault.rs` — `TestFaultMainThread` が `HostMainThreadHandle` を保持し、
  `PluginStateImpl::load` の復元経路を `apply_restored_fault` に集約。
  復元値が現 mirror と変化した場合のみ `HostParams::rescan(VALUES)` +
  `HostState::mark_dirty` を要求（`test_stateful` の
  `apply_restored_gain` と同一の restore-announcement 法則）。
  permission armed 時・blob 不正時は従来通り decode 前に Err を返すため
  rescan は発火しない。#1073 の denial band `(8.0,9.0]` と save/load
  拒否診断は無変更。
- `src/fault.rs` テスト — `state_load_requests_params_values_rescan` を
  追加。clack-host + recording host（`RescanProbeHost`）で実 ABI 経路の
  `state.load` を駆動し、値変化時に VALUES rescan + mark_dirty が
  1 回だけ発火し、同一値の再 load では発火しないことを検証
  （`test_stateful` の同名テストと同構成）。

validator pin・他の外部ツール pin・production plugin-core/bridge 契約・
#1073/#1095 の機能面は一切変更していない。

## 検証

| 検証 | 結果 |
| --- | --- |
| `mise run fmt-check` | Pass |
| `mise run check ruviform-plugin-test-clap` | Pass |
| `mise run lint ruviform-plugin-test-clap` | Pass |
| `mise run test ruviform-plugin-test-clap` | Pass（lib 98 passed / 0 failed、新規 rescan テスト含む） |
| `mise run check ruviform-plugin-dock-test`（唯一の依存 downstream） | Pass |

## validator lane before / after

実行コマンド（pin 不変）:

```sh
CLAP_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/pin-47e2424/clap-validator.exe" \
VST3_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/vst3sdk-build/bin/Release/validator.exe" \
mise run test-plugin-abi-validator
```

| leg | before（run.json @ `a34cd65f`） | after（run.json @ `3ad20b08` + 本修正の working tree） |
| --- | --- | --- |
| overall verdict | **Failed**（exit 1） | **Passed**（exit 0） |
| clap-validator `test_gain` | Failed — `param-conversions` | **Passed**（29 passed, 14 skipped, 1 warning, 0 failed） |
| clap-validator `test_fault` | Failed — `state-reproducibility-{basic,binary,buffered}` | **Passed**（27 passed, 9 skipped, 1 warning, 0 failed） |
| clap-validator `test_fault` unfiltered（informational・verdict 対象外） | Failed（4 failed, 4 crashed） | Failed（1 failed, 4 crashed）— param 変異 case が fatal fault mode を arm する設計通り。state-reproducibility 3 件は unfiltered でも解消 |
| clap-validator 他 fixture（stateful/instrument/editor/spawn_fail） | Passed | Passed（不変） |
| vst3-sdk-validator | Passed（329 passed, 0 failed） | Passed（329 passed, 0 failed、不変） |

構造化結果: `evidence/rf630/abi-validator/run.json`
（schema `rf630-abi-validator-run/2`）。clap-validator binary sha256
`b4bd645877bba3d5abe4300a84c5785312ce16f7d1179a2fd3177eedc45afe26`
（pin `0.4.1-5-g47e2424`、before/after 同一）。

注意: run.json の `repo.head` は lane 実行時点の HEAD
`3ad20b0854caa5ac28525be5a0bd61cf6efe0225` を記録する（修正は
working tree 上の未コミット変更として検証された）。leg 別生ログは
`evidence/rf630/abi-validator/clap-*.txt` / `vst3-validator.txt`。

## スコープ外・既知の残件

- `test_fault` unfiltered informational leg の Failed は verdict 対象外
  の設計通り（fatal fault mode の意図的クラッシュ面）。canonical leg は
  `param-(set|fuzz)` 除外で Passed。
- L1 fault e2e（`#[ignore]` + `l1-runner` feature、`mise run
  test-l1-real-plugin` でのみ実行）の state 経路を確認済み: 唯一の
  成功 restore は同一値（0.0→0.0）のため rescan/mark_dirty は発火せず、
  permission denied・malformed 経路は decode 前に Err を返すため無影響。
  今回の正規検証範囲（check/lint/test + validator lane）では未実走。
