# rf#1089 — read-only parameter fixture 検証記録

対象: `feature/1089-readonly-param-fixture`（main `d8b0d334` 取り込み済み）
OS: Windows（OS-L1 real ABI evidence — ポリシー必須 lane）
canonical = mise lane。`lanes-final.log` に全 lane の生出力と exit code を残す。cargo 直接実行は補助証拠（canonical ではない）。

## canonical lane 結果

| lane | exit | 結果 |
| --- | --- | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-plugin-test-vst3` | 0 | Pass |
| `mise run lint ruviform-plugin-test-vst3` | 0 | Pass |
| `mise run test ruviform-plugin-test-vst3` | 0 | Pass |
| `mise run check ruviform-plugin-test-clap` | 0 | Pass |
| `mise run lint ruviform-plugin-test-clap` | 0 | Pass |
| `mise run test ruviform-plugin-test-clap` | 0 | Pass |
| `mise run check ruviform-plugin-host` | 0 | Pass |
| `mise run lint ruviform-plugin-host` | 0 | Pass |
| `mise run test ruviform-plugin-host` | 0 | Pass |
| `mise run check-l1-real-plugin` | 0 | Pass |
| `mise run lint-l1-real-plugin` | 0 | Pass |
| `mise run test-l1-real-plugin` | 0 | Pass |

注: VST3 controller の index 変換 boundary hardening（host 非到達の防御的修正、挙動不変）は chain 完了後に入れたため、`fmt-check`/`check`/`lint`/`test ruviform-plugin-test-vst3` の 4 lane を最終 tree で再実行し全件 exit 0（`lanes-final.log` 末尾の `rerun post-hardening` 節）。それ以外の lane は hardening 適用後の tree で実行されている。

注: `test ruviform-plugin-host` の `editor_session_l1` は `ruviform-plugin-l1-runner` binary を事前 build 済みの target に要求する構造で、初回の smoke run では missing artifact で Fail となった（本 slice 無関係・main でも同じ構造）。`cargo build -p ruviform-plugin-export`（補助）で正規 artifact を生成したうえで同 lane を再実行し Pass。skip や missing artifact を Pass にカウントしていない。

## 受入条件ごとの追跡

| 受入条件 | 検証 | 結果 |
| --- | --- | --- |
| 両 ABI test plugin に production ABI 列挙される read-only capability がある | `reports_gain_param_in_plain_domain`（両 ABI host_path、2 件列挙: id 0 `Gain` `[0,2]` automatable、id 1 `ReadOnlyMeter` `[0,1]` default 1.0 READONLY）+ `assert_gain_readonly_surface` / `enumerate_test_gain_params` | Pass |
| read-only write が L0/L1 production host 経路で typed reject・値不変（両 ABI） | L0: `readonly_param_typed_reject_positive_control_and_isolation`（`TimedEvent`/`BlockBoundary` → `Err(ReadOnly)`、`Immediate` → `Err(UnsupportedMeans)`、rogue direct event 注入でも ×1.5 PCM 持続 = fixture は id 1 を消費しない）。L1: `real_test_plugin_l1_readonly_typed_reject_and_positive_control`（real binary の production ABI 列挙に対する同一 matrix + out-of-process write path で rogue event が wire を通っても gain law 不変） | Pass |
| writable regression + negative matrix（他 target/他 instance 誤配送なし） | writable: `processes_audio_with_sample_accurate_gain_events` 既存 test が両 ABI で無変更 Pass。negative matrix: ledger に readonly target の entry なし（`query == None`）、writable target のみ `Scheduled`、rogue write が gain target に誤配送されていれば無音化する bit-exact oracle、第2 instance は unity gain law | Pass |
| capability generation / ParameterTargetId / descriptor identity が不正に進まない | `resolve_pin` が reject 後も元 generation で解決、descriptor/`ParamInfo` 列挙が bit-identical（L0）、L1 session 後の fresh 列挙が同一 | Pass |
| fixture capability・wire/adapter 伝播・Unsupported/typed reject 境界の記録 | `docs/designs/rf1089-readonly-param-fixture.md`（境界と oracle 定義）、`docs/specs/`、`docs/test-specs/`、`docs/impl/ir/`、両 crate lib.rs rustdoc、controller.rs module doc | Pass |
| 正規 mise lane の両 ABI 実行証拠、skip/missing artifact を Pass にしない | 上表の 13 lane 全て exit 0。`test-l1-real-plugin` は fixture cdylib + runner binary を build し `#[ignore]` test を明示選択。両 ABI の `real_test_plugin_l1_readonly_typed_reject_and_positive_control ... ok` を log に確認 | Pass |

## 主要 test 実行行（`lanes-final.log` より）

- `test readonly_param_typed_reject_positive_control_and_isolation ... ok`（VST3 host_path / CLAP host_path）
- `test real_test_plugin_l1_readonly_typed_reject_and_positive_control ... ok`（VST3 L1 / CLAP L1）
- `test processes_audio_with_sample_accurate_gain_events ... ok`（writable regression、両 ABI）

## 補助証拠（canonical ではない）

- 実装途中の `cargo test -p ruviform-plugin-test-{vst3,clap}` 直接実行: unit/host_path 全件 Pass（iteration 用。最終判定は mise lane）。
