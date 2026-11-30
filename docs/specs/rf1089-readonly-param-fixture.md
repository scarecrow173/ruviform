---
id: "SPEC-rf1089readonlyparam"
type: "spec"
status: "proposed"
title: "rf#1089 read-only parameter fixture spec"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1089"
  implemented-by:
    - "docs/designs/rf1089-readonly-param-fixture.md"
    - "docs/impl/ir/rf1089-readonly-param-fixture.md"
  verified-by:
    - "docs/test-specs/rf1089-readonly-param-fixture.md"
---

# rf#1089 — read-only parameter fixture spec

## 要求

1. VST3 test plugin と CLAP test plugin の `test_gain` が、production ABI 経路で列挙される read-only parameter capability（`ReadOnlyMeter`、id 1、plain range `[0.0, 1.0]`、default `1.0`、`ParamFlags::READONLY`、`AUTOMATABLE` なし）を公開する。writable `Gain`（id 0、range `[0.0, 2.0]`、default `1.0`、`AUTOMATABLE`）の surface は不変。
2. read-only parameter への write が L0/L1 production host 経路で typed reject（`ParamWriteRejection::ReadOnly`）となり、値が変わらないことが両 ABI で検証される。判定は real fixture binary から production ABI 経路で列挙した `ParamInfo` に対して行い、fake plugin/mock catalog/in-process double で代替しない。
3. writable parameter への write regression が維持され、readonly reject が他 target・他 instance へ誤配送しない negative matrix がある。
4. capability generation / `ParameterTargetId` / descriptor identity が write reject 後も不正に進まないことが検証される。
5. fixture capability、wire/adapter での伝播、Unsupported と typed reject の境界が docs または rustdoc に記録される。
6. 正規 mise lane で両 ABI の実行証拠があり、skip や missing artifact を Pass にしない。

## 受入 oracle

- **列挙**: adapter の host bridge が報告する parameter table が 2 件で、index/id・name・range・default・flags が上表に一致する。VST3 は `kIsReadOnly`、CLAP は `IS_READONLY` を fixture が ABI 上で立て、adapter の既存逆写像が `ParamFlags::READONLY` を返す。
- **typed reject**: `check_param_write_for(params, ParamId(1), TimedEvent)` と `(_, BlockBoundary)` が `Err(ReadOnly)`、`(_, Immediate)` が `Err(UnsupportedMeans)`、`(params, ParamId(0), TimedEvent)` が `Ok(())`。
- **plan/dispatch 非搭乗**: reject された write は transport plan に入らず、`ParamDispatchLedger::record_plan` が writable target の 1 件だけを記録し、readonly target の `query` は `None`。
- **PCM positive control**: normalized 0.75 の gain write が plain 1.5 として sample-accurate に PCM へ反映される（frame offset 8 以降 ×1.5）。
- **fixture 固定 oracle**: read-only id の rogue direct event を注入しても PCM は gain law にだけ従い、×1.5 が bit-exact に持続する。
- **instance isolation**: write を受けていない第2 instance は unity gain law を描く。
- **不変性**: reject 後も `resolve_pin` が元の generation で解決し、descriptor/parameter enumeration が bit-identical。
- **L1**: 上記 typed reject・plan/ledger oracle に加え、out-of-process child への write path で positive control が PCM に届き、rogue read-only event が wire を通っても gain law を乱さない。L1 wire に metadata query はなく、typed reject 判定は同一 binary の production ABI 列挙（in-process probe）に対して行う — design の non-goal 記述どおり。

## 境界

- production adapter/host/export/runner、bridge、wire は変更しない。flag mapping は既存のものを利用する。
- 既存 `test_gain` の state save/restore、coordinated capture 契約は変更しない。
- dynamic re-enumeration/removal、`ParamRemoved`、capability generation を進める fixture は rf#1090。
