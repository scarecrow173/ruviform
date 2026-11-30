---
id: "DESIGN-rf1089readonlyparam"
type: "design"
status: "proposed"
title: "rf#1089 read-only parameter fixture design"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1089"
  implemented-by:
    - "docs/impl/ir/rf1089-readonly-param-fixture.md"
  verified-by:
    - "docs/test-specs/rf1089-readonly-param-fixture.md"
  related:
    - "docs/designs/issue-630-test-plugin-suite.md"
---

# rf#1089 — read-only parameter fixture design

## 目的

VST3/CLAP の両 test plugin binary に、production ABI 経路で列挙される read-only parameter capability を追加し、host 側の中立 typed reject 契約（`ruviform-plugin-core::check_param_write` / `check_param_write_for`）を real fixture 由来の `ParamInfo` に対して検証可能にする。本書は fixture 形状、wire/adapter 伝播、Unsupported と typed reject の境界、値不変 oracle の定義を確定する。

## fixture 形状の決定

`test_gain` を拡張する。独立した readonly 専用 fixture class を追加しない。

- 理由1: positive control（writable gain）と negative control（readonly）が同一 instance・同一 descriptor に共存し、target isolation と instance isolation を1つの oracle で直接観測できる。
- 理由2: descriptor / factory / CID / L1 runner wiring の増殖を避け、既存の lifecycle・state save/restore・coordinated capture 契約に触れずに済む。
- 理由3: `test_fault`・`test_stateful`・`test_instrument`・`test_editor` の parameter surface は不変で、regression ripple は `test_gain` の param count を pin していた test の更新に限定される。

追加する parameter は両 ABI で同一の意味に揃える。

| 項目 | 値 |
| --- | --- |
| `ParamId` | `1`（writable `Gain` は従来どおり `0`） |
| name | `"ReadOnlyMeter"` |
| range | plain `[0.0, 1.0]` |
| default | `1.0` |
| neutral flags | `ParamFlags::READONLY`（`AUTOMATABLE` なし） |
| 性質 | 出力系メーター相当の静的 capability。instance 生存期間中、値は default に固定 |

## ABI 上の表現

### VST3

- `test_gain` の distributed controller（`GAIN_CONTROLLER_CID`）が `IEditController::getParameterCount == 2` を返し、index 0 = `Gain`（`kCanAutomate`）、index 1 = `ReadOnlyMeter`（`kIsReadOnly`、`kCanAutomate` なし）を報告する。
- neutral `ParamFlags` から VST3 `ParameterInfo::flags` への写像は fixture 側に `vst3_param_flags` として実装し、production adapter の逆写像（`kIsReadOnly → ParamFlags::READONLY`、`ruviform-plugin-vst3/src/host.rs` の `map_param_flags`）と対称であることを test で検証する。adapter 側は既存のまま変更しない。
- controller の `setParamNormalized` は read-only id に対して defined rejection（`kResultFalse`）を返し、値を保持しない。`getParamNormalized` は default を返す。
- processor（`IComponent`）は従来どおり `GAIN_PARAM.id` の event のみを消費する。read-only id の event が `IEventList` 経由で届いても無視する — これが fixture ABI 上の固定 oracle であり、新たな分岐を追加しない（従来の単一 id フィルタがそのまま拒否 oracle になる）。
- `test_instrument` の controller は gain 単 parameter のまま（本 slice の対象外）。

### CLAP

- `test_gain` の `clap_plugin_params` extension が `count == 2` を返し、index 0 = `Gain`（`IS_AUTOMATABLE | REQUIRES_PROCESS`）、index 1 = `ReadOnlyMeter`（`IS_READONLY`）を報告する。
- `get_value` は read-only id に対して常に default `1.0` を返す。`flush` / process の event 畳み込みは従来どおり gain id のみを対象とし、read-only id の event は `translate_param_event` の id フィルタで自然に無視される。
- production adapter の既存写像（`IS_READONLY → ParamFlags::READONLY`、`ruviform-plugin-clap/src/host.rs`）がそのまま効く。adapter 側は変更しない。

## typed reject と Unsupported の境界

- **typed reject**（`ParamWriteRejection::ReadOnly`）は、capability が存在し列挙されるが write が許可されない場合の defined rejection である。`check_param_write_for(params, id, means)` は `TimedEvent` と `BlockBoundary` の両方に対して `Err(ReadOnly)` を返す。
- **`Unsupported`** は capability や動詞そのものが存在しない場合の答えである。例: `ParamWriteMeans::Immediate` / `PerNote` は中立契約に語彙がなく、read-only parameter に対しても `UnsupportedMeans` が返る（means の方がより根本的な拒否）。state 動詞を持たない fixture への `SaveState` が `HostError::Unsupported` となるのと同じ構造である。
- この境界により、consumer は「その parameter があるが書けない」と「その操作系が存在しない」を型で区別できる。fake plugin や mock catalog でこの判断を代替してはならない — 判定は real fixture binary から production ABI 経路で列挙した `ParamInfo` に対して行う。

## readonly 値不変 oracle の定義

audio `HostCommand` には現在値照会動詞がなく、L1 wire にも parameter metadata/current-value query は存在しない。本 slice では照会 API を追加しない（明示的 non-goal — rf#1071 の lease と設計境界に触れるため）。値不変は次の組み合わせで観測する。

1. **typed reject により plan/dispatch に乗らない**: reject された write は transport plan に入らず、`ParamDispatchLedger` に read-only target の entry が現れない。
2. **fixture ABI 上の固定/拒否 oracle**: read-only id の event を直接 process に注入しても（typed gate を bypass する悪質 consumer の模倣）、fixture はそれを消費せず PCM は gain law にだけ従う。VST3 controller の `setParamNormalized` は defined rejection、CLAP の `get_value` は常に default を返す。
3. **writable positive control だけが PCM/ledger に現れる**: gain write だけが plan/ledger に記録され、PCM に sample-accurate に反映される。rogue write が gain target に誤配送されていれば（normalized 0.0 → plain 0.0）出力は無音に落ちるため、bit-exact の ×1.5 出力の持続が negative isolation の証拠になる。

## capability generation / target identity の不変性

write reject は validation failure であり、rebind ではない。`ParamTargetTable` の `BindingGeneration`、`TargetId` の resolution、descriptor identity、parameter enumeration は reject 前後で不変でなければならない。動的 re-enumeration/removal や generation を進める fixture は rf#1090 の範囲であり、本 slice では静的 fixture に対して「不正に進まないこと」だけを検証する。

## non-goals

- audio L1 metadata query / current-value query API の追加。
- post-attach parameter re-enumeration/removal、dynamic `ParamRemoved` typed reject（rf#1090）。
- consumer repository 側の parameter authority/projection 実装、市販 plugin への readonly 互換宣言。
- GUI/Native Editor、AU、物理機材、RT callback 内への allocation/blocking 追加。
