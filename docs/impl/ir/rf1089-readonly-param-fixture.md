---
id: "IMPL-rf1089readonlyparam"
type: "impl"
status: "completed"
title: "rf#1089 read-only parameter fixture implementation record"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1089"
  implements:
    - "docs/specs/rf1089-readonly-param-fixture.md"
    - "docs/designs/rf1089-readonly-param-fixture.md"
  verified-by:
    - "docs/test-specs/rf1089-readonly-param-fixture.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1089 — read-only parameter fixture implementation record

## Summary

`test_gain` fixture（VST3/CLAP 両 ABI）に read-only parameter capability `ReadOnlyMeter`（id 1、plain `[0.0, 1.0]`、default `1.0`、`READONLY`）を追加し、production adapter の既存 flag mapping を通じて neutral enumeration に伝播させた。typed reject（`check_param_write`/`check_param_write_for`）・plan/ledger 非搭乗・writable positive control・rogue event 不変 oracle・target/instance isolation・generation/descriptor 不変性を L0 host-path test と L1 real-plugin e2e で検証する。production adapter/host/export/runner/wire/bridge は一切変更していない。

## 変更点

### `crates/ruviform-plugin-test-vst3`

- `src/gain.rs`: `READONLY_PARAM_ID = 1`、`READONLY_PARAM` descriptor、`READONLY_EXTRAS` table を追加。processor の DSP law は不変（gain id のみ消費 — read-only id の event は従来の単一 id フィルタで届かない）。
- `src/controller.rs`: `ParamController` に `extras: &'static [NeutralParamInfo]` を追加。`getParameterCount` は `1 + extras.len()`、index 1 以降は extras を報告。neutral `ParamFlags` → VST3 `ParameterInfo::flags` の写像 `vst3_param_flags` を追加（`AUTOMATABLE→kCanAutomate`、`READONLY→kIsReadOnly`、`HIDDEN→kIsHidden`、`BYPASS→kIsBypass`、adapter の `map_param_flags` と対称）。read-only id への `setParamNormalized` は `kResultFalse` の defined rejection、`getParamNormalized` は default を返す。primary parameter（index 0）の挙動と state 動詞は不変。`with_readonly_extras` constructor を追加。
- `src/factory.rs`: `GAIN_CONTROLLER_CID` の生成を `with_readonly_extras(&GAIN_PARAM, 0, &READONLY_EXTRAS)` に変更。`INSTRUMENT_CONTROLLER_CID` は単 parameter のまま分離。
- `tests/host_path.rs`: `reports_gain_param_in_plain_domain` を 2 parameter surface に更新。`readonly_param_typed_reject_positive_control_and_isolation` を追加。
- `tests/l1_real_test_plugin_e2e.rs`: `real_test_plugin_l1_readonly_typed_reject_and_positive_control` を追加。

### `crates/ruviform-plugin-test-clap`

- `src/gain.rs`: VST3 と同一の `READONLY_PARAM` descriptor を追加（table は不要 — params extension が直接 match で分岐）。
- `src/plugin.rs`: params extension `count == 2`、index 1 = `ReadOnlyMeter`（`IS_READONLY`）。`get_value` は read-only id に default を返す。`flush`/process の event 畳み込みは gain id のみ（不変 — read-only event は id フィルタで無視）。
- `tests/host_path.rs` / `tests/l1_real_test_plugin_e2e.rs`: VST3 と同構成の test を追加。

## 設計判断の記録

- **`test_gain` 拡張を採用、独立 fixture class は不採用**: positive/negative control の同一 instance 共存、descriptor/factory 増殖の回避、既存契約への非接触。design doc「fixture 形状の決定」参照。
- **audio L1 metadata query API は追加しない**: L1 wire に値照会動詞がないため、typed reject 判定は同一 binary の production ABI 列挙（in-process probe）で行い、write path 自体は out-of-process host 経路で検証する分離構成。照会 API 追加は rf#1071 lease・設計境界に触れるため non-goal。
- **rogue direct event oracle**: typed gate を bypass した悪質 consumer の模倣として read-only id の event を直接 process に注入し、PCM が gain law にだけ従うことを両 ABI の L0/L1 で確認する。誤配送なら無音（plain 0.0）に落ちるため、bit-exact ×1.5 の持続が negative isolation になる。

## evidence

`evidence/rf1089/` に lane 実行記録を置く。canonical = mise lane。cargo 直接実行は補助証拠。
