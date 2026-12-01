---
id: "TSPEC-rf1090postattachparam"
type: "test-spec"
status: "proposed"
title: "rf#1090 post-attach parameter re-enumeration/removal host contract test spec"
created: "2026-11-30"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  verifies:
    - "docs/specs/rf1090-postattach-param-contract.md"
    - "docs/designs/rf1090-postattach-param-contract.md"
  related:
    - "docs/test-specs/rf1072-coordinated-state-capture.md"
metadata:
  issue: 1090
---

# rf#1090 — post-attach parameter re-enumeration/removal host contract test spec

## Purpose

本書は、post-attach parameter re-enumeration/removal host contract の後続実装 slice が満たすべきテスト仕様を定義する。docs-only slice では実行しない。ここに書かれた lane を実行した場合だけ Pass とし、skip、missing artifact、NotRun を Pass に混同しない。

## Verification levels

- **OS-L1**: Windows ローカル lane。実装 slice の正規入口は `mise run ...` とする。cargo/npm 直接実行は補助証拠と明記する。
- **GUI-L2**: GUI editor との統合は deferred。本 test-spec の必須対象ではない。
- **EXT-L3**: 市販 plugin、商用 plugin、external host は対象外。real ABI lane は ruviform test fixture の ABI binding を通る OS-L1 real-ABI evidence とする。

docs-only slice の正規検証は `mise run fmt-check` とする。以下の build/test/evidence lane は後続実装 slice では Required、本 slice では NotApplicable である。

## Required lanes in implementation slices

実装 slice は変更範囲に応じて次を実行する。

| lane | 目的 | 実行条件 |
| --- | --- | --- |
| `mise run fmt-check` | formatting | 全 slice |
| `mise run check ruviform-plugin-core` | vocabulary/type compile | plugin-core 変更時 |
| `mise run check ruviform-plugin-host` | host command compile | host 変更時 |
| `mise run check ruviform-plugin-test-vst3` | VST3 fixture compile | fixture/VST3 変更時 |
| `mise run check ruviform-plugin-test-clap` | CLAP fixture compile | fixture/CLAP 変更時 |
| `mise run lint <package>` | clippy gate | 対象 package 変更時 |
| `mise run test ruviform-plugin-host` | L0/L1 host behavior | host/wire/bridge 実装時 |
| `mise run test ruviform-plugin-test-vst3` | VST3 fixture unit | fixture 実装時 |
| `mise run test ruviform-plugin-test-clap` | CLAP fixture unit | fixture 実装時 |
| `mise run test-rt <対象>` | RT safety | RT/binding/bridge 実装時 |
| `mise run check-l1-real-plugin` 系 lane | real ABI L1 evidence | ABI fixture lane 実装時 |

正確なタスク名と引数は実装時点の `mise.toml` を正本とする。存在しない lane を実行済みと書かない。新しい evidence lane を `mise.toml` へ追加するのは後続 sliceであり、本 docs-only sliceでは追加しない。

## Test objects

### Unit vocabulary tests

`ruviform-plugin-core` で次を検証する。

1. generation 1 が initial publication に割り当てられる。
2. capability-relevant fingerprint が変化した publication で generation が 1 増える。
3. query、invalidation、failed scan、display-only refresh で generation が増えない。
4. structural invalidation後の fingerprint-identical publicationでも generation が増える。
5. display-only refreshでは enumeration revision が増えても capability generation が変わらない。
6. duplicate id、invalid/reserved id、non-finite range/default、`min > max`、table bound超過で publish しない。
7. `UnknownParam`、`ParamRemoved`、`CapabilityGenerationMismatch` が独立 variantとして表現できる。
8. `ParamRemoved` と `CapabilityGenerationMismatch` が wire encode/decodeで lossless round-trip する。

### Host and wire tests

`ruviform-plugin-host` で次を検証する。

1. `GetParameterSnapshot` が plugin hookを呼ばず、現在 statusと generationを返す。
2. `ReenumerateParameters` が non-RT command threadで plugin hookを呼ぶ。
3. scan成功時だけ snapshotが atomically置き換わる。
4. scan失敗時に prior generationを publish済み成功世代として維持し、statusを quarantine/invalidated にできる。
5. unsupported adapter/plugin が `Unsupported` を返し、成功へ昇格しない。
6. L1 child経由で generation、snapshot row、typed rejectionが losslessに往復する。
7. unknown command/reply discriminant、unknown capability bit、trailing bytes、duplicate parameter idが decode時に fail-closed になる。
8. `ParamNotice::RescanRequested` だけでは snapshotが自動更新されない。

wire tag/ capability bitの具体的番号は実装時の `wire.rs` に合わせる。testは固定値ではなく、現在 wire versionにおいて additiveに割り当てた tagを対象にする。

### Bridge/binding tests

`ruviform-audio-plugin-bridge` または実装配置先の crateで次を検証する。

1. `BindingGeneration` と `CapabilityGeneration` が別々に進む。
2. re-enumeration後に旧 capability generationの bindingが `Defunct` になる。
3. 同じ targetを新しい parameter generationへ明示 rebindすると binding generationが進む。
4. rebindしない限り raw idが再追加されても旧 bindingが復活しない。
5. plan install時に generation照合され、stale planが `Dropped`/typed rejectとして観測される。
6. control-plane invalidation以後に stale planが RT applyへ入らない。
7. `ParamDispatchLedger` が silent dropを作らず、stale/invalidated delivery未遂を defined outcomeとして記録する。

### RT safety tests

RT laneで次を検証する。

1. audio callback内で ABI parameter enumeration APIを呼ばない。
2. callback内で blocking lock、IPC round-trip、condition wait、allocation、string internを行わない。
3. invalidationは bounded control messageまたは atomic epochで伝搬する。
4. callback中に re-enumeration operationを起動しても、callbackが scan完了を待たない。
5. overflow時は queueingではなく defined drop/reportになる。

RT計装が使えない laneでは、allocation/blocking detectionの代替として mock instrumentまたは static call-path inspectionを使ってよいが、その場合は証拠の種類を「direct runtime proof」ではなく「instrumented/proxy proof」と明記する。

## Dynamic fixture specification

fixture名は `test_dynamic_params` とする。VST3/CLAP それぞれ独立実装とし、production adapter internalsを fixtureから参照しない。fixture logicは `dynamic.rs` 等の独立ファイルへ閉じ、既存 `gain.rs` や `stateful.rs` の同時変更を避ける。factory registrationなど共有面が必要なら、rf#1089との lease調整後に最小限だけ変更する。

### Parameter layouts

| layout | id 0 | id 1 | id 2 | 意味 |
| --- | --- | --- | --- | --- |
| A | `Gain` | `Removable` | なし | baseline |
| B | `Gain` | なし | `Removable` | removal + same-name trap |
| C | `Gain` | `Removable` | `Removable` | same-id re-add + same-name別 id |

各 parameterは deterministic で independent な DSP係数を持つ。id 1とid 2は同じ表示名でも別係数経路とし、誤配送を PCMで識別できるようにする。id 0は positive controlと baseline renderに使う。

### Trigger

layout遷移は state restore blobで行う。blobは少なくとも次を持つ。

- magic `RFDP`。
- schema version `1`。
- layout id `A=1, B=2, C=3`。
- malformed/failure injection mode。

wall clock、randomness、sleep、manual GUI操作、OS scheduler timingを triggerに使わない。state restoreは host-mediated non-RT operationなので、mutation timingを hostが制御できる。

### CLAP sequence

CLAP fixtureは公式 parameter lifecycleに従う。

1. baseline Aで attach/enumerateする。
2. deactivated/非 active境界で B stateを restoreする。
3. removal/reused idに対応する `clear` を発行する。
4. `CLAP_PARAM_RESCAN_ALL` で structural rescanを通知する。
5. hostが non-RTで re-enumerateし、B snapshotを publishする。
6. Cでも同じ手順を繰り返す。

activated中に structural mutation要求を受けた場合は `request_restart` を記録するが、test本体は compliant sequenceとして hostがdeactivateしてから restoreを適用する。`CLAP_PARAM_RESCAN_VALUES` と `CLAP_PARAM_RESCAN_INFO` だけでは capability generationを進めないことを別 caseで確認する。

### VST3 sequence

VST3 fixtureは同じ layout遷移を restoreで行い、`restartComponent(kParamTitlesChanged)` を通知する。ただし、この fixtureは VST3が許可しない post-attach parameter removalを意図的に起こす fault-injection fixture である。positive dynamic capability evidenceではない。

testは次を確認する。

- hostが `kParamTitlesChanged` を value/title refresh以上の structural mutation証拠として過剰解釈しない設計でも、fixture-private restore契約により mutationを deterministicに再現できる。
- hostは removal後の stale writeを typed rejectする。
- capability matrixでは `dynamic_parameter_reenumeration` を VST3 `Unsupported` のままにする。
- `stale_parameter_rejection` だけを fixture-scoped robustness evidenceとして記録する。

## Negative matrix

両 ABIで同じ logical matrixを実行する。各 rowは typed rejectionと未到達証拠の両方を要求する。

| id | setup | operation | expected typed result | expected delivery |
| --- | --- | --- | --- | --- |
| N1 | Aで id 1 token/binding作成後 Bへ遷移 | 旧 tokenで id 1 write | `ParamRemoved` | id 1/id 2とも未到達 |
| N2 | Bで同名 id 2存在 | 旧 id 1 write | `ParamRemoved` | id 2係数不変、PCM変化なし |
| N3 | A→B→C後 | A generationの id 1 tokenで write | `CapabilityGenerationMismatch` | id 1未到達 |
| N4 | Cの current generation token | id 1 write | 受理 | id 1係数に応じた PCM変化 |
| N5 | 任意 current generation | never-enumerated id 99 write | `UnknownParam` | 未到達 |
| N6 | failed scan injection | re-enumerate | publish失敗、generation不変 | write quarantine継続 |
| N7 | metadata-only refresh | value/display-only title変更後 current token write | 受理 | structural stale判定なし、capability generation不変 |
| N8 | lifecycle violation injection | active/processing中に structural mutation | positive supportなし/fail-closed | stale write未到達 |
| N9 | re-enumeration pending | 旧 token write | `CapabilityGenerationMismatch`。成功にならない | 未到達 |
| N10 | consumerがnameだけでtarget探索 | `Removable`名検索で旧 binding復活 | 自動復活しない | 誤配送なし |

「受理」の positive control N4/N7がないと、negative laneが全 writeを常時 rejectする欠陥実装でも通ってしまう。したがって negative matrixには positive controlを必須とする。

N5 の `UnknownParam` は capability token を取得する段階で返る。token を発行しなかった
raw ID の plan を強行した場合は、別の routing error `NoTokenForParam` として拒否する。

実 ABI の N1–N5 は、同一 instance に attach して A の token を発行した後、
ABI を非 active に戻して構成を変更する。先に実 ABI を変更してから A の snapshot を
bridge に反映する手順は、token 発行と mutation の因果順が逆なので受入証拠にしない。
両 ABI の `l1_dynamic_params_e2e` は、既存 endpoint を保持したまま Stop → Deactivate →
RFDP restore → notice drain → re-enumerate → Activate → Start を行う。実行結果と
保証範囲は [deactivate hook の実装記録](../impl/ir/rf1090-deactivate-hook.md) を参照。

誤配送未到達の証拠は次の少なくとも1つを使う。

- PCM oracleで id 2/id 1の係数変化がないことを確認する。
- fixture内部の parameter apply counterを test-only observabilityで読む。
- host/bridgeの dispatch ledgerが stale writeを apply前に rejectしたことを記録する。

PCM oracleは production ABI経路に近いため preferredとする。fixture counterは補助観測とする。

## L0/L1 coverage

| level | coverage |
| --- | --- |
| L0 in-process | generation publish、typed reject、binding defunct、positive/negative delivery。 |
| L1 out-of-process | wire serialization、capability negotiation、child crash/unsupported fail-closed、same negative matrix。 |
| VST3 real ABI fixture | nonconforming dynamic mutationに対する fail-closed robustness。positive dynamic supportではない。 |
| CLAP real ABI fixture | compliant deactivated re-enumeration sequence。real lane成功後に限り CLAP capabilityを Verified候補にする。 |

L0/L1で成功しても ABI backendを Verifiedにしない。CLAP成功をVST3へ転用しない。fixture-private seamを production plugin全般の証拠へ一般化しない。

## Evidence schema

後続 sliceで `evidence/rf1090/` に machine-readable artifactを残す場合は、少なくとも次を記録する。

- lane name、mise command、OS、exit code。
- git SHA、fixture layout sequence。
- ABI backend、lifecycle state遷移。
- generation before/afterと enumeration revision。
- token generation、current generation。
- typed rejection variant。
- expected delivery target id、actual applied id。
- PCM hashまたは oracle summary。
- `Pass`/`Fail`/`NotRun`/`Unsupported`/`NotApplicable` と理由。

artifactがない laneは Passにしない。skipした testを成功数に入れない。VST3 artifactには `fault_injection=true` または同等の標識を付け、standard capability proofでないことを機械可読にする。

## Acceptance mapping

| acceptance criterion | test coverage | docs-only slice status |
| --- | --- | --- |
| AC1 contract defined | spec/design review | 本 sliceで実施 |
| AC2 deterministic fixture | fixture unit + real ABI layout sequence | 後続 slice、ここでは定義のみ |
| AC3 stale write typed reject/no misdelivery | N1-N5、PCM oracle、両 ABI lane | 後続 slice |
| AC4 old/new generation distinction | unit vocabulary、N3/N4、L1 round-trip | 後続 slice |
| AC5 no RT blocking re-enumeration | RT safety tests | 設計は本 slice、実装検証は後続 slice |
| AC6 mise lane evidence | Required lanes + evidence artifact | 後続 slice |

## docs-only slice verification

本 sliceの変更は文書だけである。実行する正規検証は次だけとする。

- `mise run fmt-check` — Required。

次は NotApplicable とする。

- workspace build/test。
- VST3/CLAP fixture lane。
- L1 real-plugin lane。
- evidence artifact generation。

Markdownの目視確認や軽量な link/path確認は補助として行ってよいが、正規検証と混同しない。
