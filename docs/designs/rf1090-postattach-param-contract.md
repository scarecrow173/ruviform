---
id: "DESIGN-rf1090postattachparam"
type: "design"
status: "proposed"
title: "rf#1090 post-attach parameter re-enumeration/removal host contract design"
created: "2026-11-30"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implements:
    - "docs/specs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
  depends-on:
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/designs/issue-912-param-value-report.md"
  related:
    - "docs/designs/rf1072-coordinated-state-capture.md"
  defers:
    - "wire v12 implementation"
    - "VST3/CLAP adapter implementation"
    - "dynamic parameter fixture implementation"
    - "negative matrix runtime evidence"
metadata:
  issue: 1090
---

# rf#1090 — post-attach parameter re-enumeration/removal host contract design

## Context

現行の audio parameter 経路は、plugin の parameter set が attach 後に変わらない前提に近い。`Plugin::params()` は load-time または static な table を返し、generation を持たない。`ParamNotice::RescanRequested` は通知を届けるだけで、bridge/host が fulfillment として再列挙する契約ではない。`BindingGeneration` も target rebind の世代であって、parameter enumeration の世代ではない。

この gap のままでは、removal 後の Raw `ParamId` が残り、同名再追加 parameter や別 target へ誤配送されうる。本設計は、host-owned generation、typed reject、quiescent mutation boundary、RT safety、ABI ごとの Unsupported/Unknown 境界を定義する。実装は後続 slice であり、本書は実装 slice が従う authoritative な設計である。

## Scope

### In Scope

- post-attach parameter snapshot と capability generation の host contract。
- stale token/Raw `ParamId` の typed reject 規則。
- removal tombstone と同名再追加の非同一性。
- structural mutation と RT delivery の分離。
- L0/L1 wire、plugin-core、plugin-host、bridge、VST3/CLAP adapter の責務分解。
- dynamic fixture と negative matrix の設計。

### Out of Scope

- production code、fixture code、wire implementation、CI lane、evidence artifact。
- consumer 側 control authority、automation 評価、Undo、UI。
- 市販 plugin 一般や商用 plugin に対する互換性宣言。
- `docs/**/README.md` index の更新。

## Current-state constraints

- `ParamInfo` の `name`/`unit` は `'static` 参照であり、dynamic name を繰り返し再列挙する table を memory leak なしで表現できない。実装では owned または lifetime-correct な snapshot row を導入し、`infos.leak()` を refresh 経路へ使わない。
- `Plugin::params()` は互換のため残す。static discovery と pre-attach UI のための legacy view であり、post-attach authoritative re-enumeration API ではない。
- `PluginEndpoint::process` の `EventKind::ParamValue` は raw id と値だけを運ぶ。これを変えずに済ますため、generation は plugin-facing event payload へ入れない。
- `ParamTargetTable` は target 解決と defunct 化の責務をすでに持つ。ここへ capability generation 照合を追加するのが自然だが、既存 `BindingGeneration` の意味は変えない。
- 2026-11-30 時点の最新 main では wire は version 12 で、rf#1071 の `QueryProvenance` が command tag 34、reply tag 13、capability bit 2 を使う。audio parameter verb は未割り当てである。他の並行 sliceと衝突しないよう、本書は verb 意味だけを確定し、tag/ capability bit の具体番号は実装時に最新 main の `wire.rs` を再確認して additive に割り当てる。

## Key decisions

### 1. Host が generation を所有する

`CapabilityGeneration` は instance 単位の host-owned epoch とする。plugin は generation を mint しない。consumer も mint しない。最初に host が publish した post-attach snapshot を generation 1 とする。

generation を進める条件は次だけである。

- validate 済み table の capability-relevant fingerprint が、現行 generation の fingerprint と違う。
- structural invalidation に応じた re-enumeration が完了した。たとえ capability-relevant fingerprint が同じでも進める。

capability-relevant fingerprint には少なくとも parameter id集合、range、default、`AUTOMATABLE`/`READONLY` など write capability に関係する flags を含める。name/unitなど display-only metadata は含めない。将来 step count や中立 identity metadata を表現できるようになった場合は fingerprintへ追加する。

generation を進めない条件は次である。

- 現在 snapshot の query。
- scan の開始、notification の受信、generation invalidation。
- scan failure、partial scan、decode error、duplicate id、range/default invalid、table bound 超過。
- display-only metadata だけが変わった refresh。

structural invalidation に応じた publish で fingerprint が同じでも generation を進めるのは安全側の近似である。host は removal→再追加の全履歴を外部から完全には観測できないことがあるため、「同じ capability table に見える」ことを「同じ capability identity」として扱わない。display-only refresh で generation を進めないのは、write routing identity が変わっていないのに automation/control tokenを不必要に stale化させないためである。

`u64` overflow は実用上到達しないが、wrap を silent に許してはいけない。increment が表現できない場合、その instance の dynamic parameter capability を fail-closed にし、新しい publish を Unsupported として扱う。

### 2. Snapshot は immutable で atomically publish する

概念型は次のように表す。

```rust
pub struct CapabilityGeneration(u64);

pub struct ParameterSnapshot {
    pub generation: CapabilityGeneration,
    pub enumeration_revision: u64,
    pub params: Vec<ParamInfoOwned>,
}

#[non_exhaustive]
pub enum ParameterEnumerationStatus {
    Current(ParameterSnapshot),
    Invalidated {
        last_generation: CapabilityGeneration,
        reason: ParameterInvalidationReason,
    },
    Unsupported,
    Unknown,
}
```

`enumeration_revision` は successful publication ごとに進める revision であり、display-only refresh を含む snapshot 全体の観測順序を示す。write token が pin するのは `CapabilityGeneration` だけである。`ParamInfoOwned` は `ParamId`、name、unit、range、default、flags を owned data で保持する。実装時に名前は調整してよいが、`&'static` 前提を refresh table に持ち込んではいけない。wire encode にはこの owned row を使う。

`Invalidated` は prior generation が存在したことを保持する。これにより pending 中の stale write を `Unknown` ではなく typed reject できる。`Unsupported` は ABI または host layer に仕組みがない確定状態、`Unknown` は capability/evidence 未確立または初期 scan 未完了である。`Unsupported` を成功、`Unknown` を成功に潰さない。

snapshot validation は少なくとも次を要求する。

- parameter 数が host-defined bound 以下。
- duplicate `ParamId` がない。
- ABI 上 reserved/invalid id を使わない。
- `min_value <= max_value`。
- finite range/default。
- write capability に関係する flags が decode 可能。

invalid table は publish しない。plugin hook が invalid table を返した場合は plugin-side failure として扱い、直前 snapshot の publish generation を進めない。pending/quarantine は維持する。

### 3. Re-enumeration は notification fulfillment として explicit に行う

`ParamNotice::RescanRequested` は delivery-only を維持する。host/bridge はその通知を RT thread で処理しない。consumer または host controller は non-RT command thread で explicit re-enumeration operation を呼ぶ。

plugin-core/host API の設計方向は次である。

```rust
// Plugin 側。default は Unsupported。adapter だけが実装する。
fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError>;

// Host 側。query は plugin を呼ばず、refresh だけが plugin hook を呼ぶ。
HostCommand::GetParameterSnapshot { handle }
HostCommand::ReenumerateParameters { handle }
```

`GetParameterSnapshot` は host registry の immutable snapshot/status を返す。`ReenumerateParameters` は non-RT command thread で plugin hook を呼び、validate 後に新しい generation を publish する。L1 wire はこれらを additive verb として送る。verb tag、reply tag、capability bit は wire version bump slice で最新 main に合わせて割り当てる。unknown discriminant は fail-closed、unknown capability bits reject、unknown fields reject の既存 wire 方針を維持する。

initial snapshot は instance に結び付く post-attach view として作る。library load-time cache をそのまま authoritative generation 1 へ昇格しない。load-time cache は static discovery hint として使ってよいが、live instance scan を行える ABI では instance scan を優先する。live scan を行えない static-only plugin では、host が `Plugin::params()` から generation 1 の immutable snapshotを構成し、refresh は `Unsupported` でよい。

### 4. Structural mutation は quiescent boundary で行う

production guarantee の対象は、host-controlled write path と host-mediated mutation boundary である。mutation を伴う操作の順序は次である。

1. structural invalidation を受信する、または host-mediated restore/control が structural mutation を起こすことを判断する。
2. non-RT で現在 generation を `Invalidated` にする。以後の新規 write validation は旧 generation tokenを受理しない。
3. RT stream との競合を止める。CLAP では ABI が要求する deactivate 境界を使う。host-mediated fixture でも mutation を `Initialized`/deactivated 相当で行う。
4. control-plane の generation invalidation を audio node 側へ配送する。RT thread は scan せず、bounded control message と atomic epoch だけを見る。
5. non-RT command thread で re-enumeration を実行し、成功時だけ immutable snapshot を publish する。
6. consumer は新しい snapshot から target を明示的に再 bind する。旧 target は自動復活しない。

mutation 前にすでに物理 callback へ入った event を遡って取り消すことはできない。そのため、deactivate/quiescence を完了する前に mutation を適用してはいけない。CLAP の compliant flow はこの前提を満たす。VST3 の非準拠 dynamic fixture では、host が restore を制御する境界でのみ mutation を発生させ、race を検証対象から除く。plugin が境界外で勝手に structural mutation した場合は、その instance の positive dynamic capability を認めず、write を fail-closed にする。

audio の `Deactivate` は `StopProcessing` と別の non-RT 操作である。L0/L1 host は `Activated` を確認し、`Plugin::deactivate` が成功した場合に限り、activation のフレーム上限を破棄して `Initialized` へ遷移する。CLAP は停止済み processor を ABI の `deactivate` に渡し、VST3 は `setActive(false)` を呼ぶ。同じ instance を再 activate できるが、既存 endpoint の上限は変わらない。deactivate 自体は parameter generation を変更しない。

value change は structural change ではない。display-only な title/name/unit refresh も write capability generation を進めない。default、step、flags、range など capability-relevant metadata が変わる refresh は structural invalidation として quarantine しなければならない。VST3 `kParamTitlesChanged` は flags/step/default を含みうるため conservative に capability-relevant invalidationとして扱う。CLAP `CLAP_PARAM_RESCAN_VALUES` は value cache のみであり structural re-enumeration ではない。CLAP `CLAP_PARAM_RESCAN_INFO` は公式仕様上 noncritical info に限定されるため、単独では generation invalidation に使わない。

### 5. Stale write は host/bridge の control plane で reject する

中立 write 語彙に `ParamRemoved` と `CapabilityGenerationMismatch` を追加する。判定は target/binding 解決時、write plan install 前、host write validation のいずれかで必ず行う。少なくとも bridge の production write path では plan install 前に行う。

概念型は次である。

```rust
pub struct ParamWriteToken {
    pub target: TargetId,
    pub param: ParamId,
    pub generation: CapabilityGeneration,
}

#[non_exhaustive]
pub enum ParamWriteRejection {
    // 既存 variants は維持
    ParamRemoved,
    CapabilityGenerationMismatch,
    // ...
}
```

tokenは host/bridge が target binding 確立時に発行または導出する。consumerは tokenを保持・再利用できるが、authoritativeな generationを mintしない。low-level `PluginEndpoint` や ABI objectへ直接 raw idを注入する経路まで防ぐことはできない。保証対象は production host/bridge write pathであり、test matrixもその pathを使う。

判定順序は次とする。

1. token が別 instance/別 target generation に属するなら、routing error として処理する。Raw id だけで他 target を探さない。
2. id が一度も enumerate されていないなら `UnknownParam`。
3. token の `CapabilityGeneration` と現在 generation が一致し、id が現在 snapshot にあるなら、従来の flags/means/value 検証へ進む。
4. structural invalidation後の再列挙が未完で `Invalidated` なら、旧 generation tokenを `CapabilityGenerationMismatch` とする。removal未確認の時点で `ParamRemoved` を断定しない。
5. generation が一致せず、id が現在 snapshot にないなら `ParamRemoved`。
6. generation が一致せず、id が現在 snapshot にあるなら `CapabilityGenerationMismatch`。
7. 上記より先に `ReadOnly`、`NotAutomatable` などの static metadata 判定で潰さない。stale identity の分類を優先する。

`ParamRemoved` を正しく返すため、host は instance 内で観測した `ParamId` の lineage/tombstone を保持する。保持件数は bounded でなければならない。上限を超える dynamic table は publish せず fail-closed とする。tombstone を黙って捨てて `UnknownParam` に退化させない。fixture規模では全 tombstone を instance 寿命まで保持する。

同じ id が後の generationで再追加されても、旧 tokenの generation は一致しないため `CapabilityGenerationMismatch` になる。同名別 id が存在しても `ParamRemoved` のままで、その別 id へ writeしない。name は display/search hint であり identity ではない。

### 6. `BindingGeneration` と `CapabilityGeneration` を分ける

`BindingGeneration` は consumer target の rebind epoch であり、parameter capability epoch ではない。実装では `ParamBinding` またはそれを包む write tokenに capability generation を追加し、既存 binding generation の意味を変えない。

`ParamTargetTable::revalidate` は、parameter が消えた場合に加え、capability generation が現在 generationと一致しない bindingを `Defunct` にする。re-add された raw idへ自動再bind しない。consumerが新しい generationを確認して明示的に rebind した場合だけ、新しい binding generationの `Resolved` を作る。

この層分けにより、consumer target の世代切断と plugin capability の世代切断を独立に観測できる。両者を1つの counterへ合成すると、「targetがbindし直されたが parameter は不変」と「parameter set が変わったが target は同じ」を区別できない。

### 7. RT callback は immutable artifact だけを見る

RT callback では次を禁止する。

- ABI の parameter enumeration API呼出し。
- snapshot table scanや差分計算。
- blocking lock、condition wait、IPC round-trip。
- allocation、string intern、OS I/O。

RT側が必要とするのは、generation invalidation を表す bounded/atomic epoch と、install 済み plan の capability generation だけである。plan install 時に generation を検証して stamp し、invalidation control が先行した planを audio callback へ適用しない。raw `ParamEvent` の payloadには generationを入れない。

この方式を選ぶ理由は、plugin ABI が渡すべき情報と host の trust decision を分けるためである。CLAP/VST3 の event は raw idで送る必要があり、中立 ABI payload に host-only generation を残すと adapter が意味を誤用しやすい。generation は boundary validation metadataであり、plugin-facing eventではない。

### 8. ABI capability を独立次元で正直に扱う

capability matrix に dynamic parameter re-enumeration の独立次元を設ける。少なくとも `dynamic_parameter_reenumeration` と `stale_parameter_rejection` を分ける。

- `dynamic_parameter_reenumeration`: ABI/plugin が標準に沿って structural mutation を通知し、hostが安全に再列挙できること。
- `stale_parameter_rejection`: 非準拠 mutationや host-mediated fixture mutation に対して、hostが stale writeを typed rejectし誤配送しないこと。

両者は同じではない。VST3 では前者が `Unsupported` でも、後者は fail-closed robustness として検証できる。CLAP では前者の実装余地があるが、real ABI evidence 完了までは `Verified` にしない。L0/L1 は transport/host mechanism の capabilityであり、ABI evidenceの代替にしない。

capability level は既存の honesty 規則に従う。`Declared` は API/標準上の可能性を表し、実行証拠ではない。`Unknown` は照会不能・未確立、`Unsupported` は仕様または実装が明示的に拒否した状態、`Verified` は実走した laneだけに使う。

## ABI evidence boundary

確認した一次情報は次である。リンク先は 2026-11-30 に確認した公開文書であり、再確認できない場合は unknown として扱う。

- VST3 Parameters and Automation（<https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical+Documentation/Parameters+Automation/Index.html>）: parameter id assignment はプラグイン実行中に変更しないこと、hostへ `restartComponent` で通知する手順でも実行中に変えてはいけないことが示されている。automatable parameter setを変える再構成は許可されず、追加/削除は将来 plugin versionでのみ許可される variation と説明されている。
- VST3 `RestartFlags`（<https://steinbergmedia.github.io/vst3_doc/vstinterfaces/namespaceSteinberg_1_1Vst.html>）: `kParamTitlesChanged` は title/shortTitle/units/default/stepCount/flags の cache invalidationである。`kParamIDMappingChanged` は旧 state/代替 plugin の id mappingを `IRemapParamID` へ解決する通知であって、実行中 parameter removal の一般契約ではない。
- CLAP `params.h`（<https://github.com/free-audio/clap/blob/main/include/clap/ext/params.h>）: stable id、main-thread parameter query、`CLAP_PARAM_RESCAN_ALL`、flag semantics、rescan/clear の順序が定義されている。追加/削除は activated なら `request_restart`、非 active 化後に state適用、必要に応じた clear/rescanという手順である。

この差分は capability matrix で潰さない。VST3 fixtureの挙動は standard violation を含む fault-injection evidence と明記し、VST3 の compliant dynamic supportとして販売しない。

## Fixture design

fixture名は `test_dynamic_params` とする。VST3/CLAP test crateの独立した dynamic fixture fileに実装し、既存 `test_gain`/`test_stateful` の内部実装を再利用しない。rf#1089 が fixture 面を変更している間は、dynamic fixtureロジックを独立ファイルへ閉じ、factory登録など不可避の共有面だけを実装 sliceで直列化する。

deterministic parameter layoutは次とする。

| layout | id 0 | id 1 | id 2 |
| --- | --- | --- | --- |
| A baseline | `Gain` | `Removable` | なし |
| B removal | `Gain` | なし | `Removable`（同名別 id） |
| C re-add | `Gain` | `Removable`（同 id 再追加） | `Removable`（同名別 id） |

triggerは state restore blobとする。blobは fixture-private magic `RFDP`、version、layout idを持つ。wall clock、randomness、GUI操作、thread timingへ依存しない。restore自体は既存の host-mediated state pathで行えるため、dynamic mutation trigger専用の public ABI拡張は要らない。

CLAP fixtureは deactivated/非 active 境界で layoutを適用し、removal/reused idについて `clear`、続いて `CLAP_PARAM_RESCAN_ALL` で通知する。activated中に要求が来た場合は `request_restart` を呼ぶが、testは compliant sequenceとして host側でdeactivateしてから mutationを完了する。

VST3 fixtureは同じ layoutを restoreで切り替え、`kParamTitlesChanged` を通知する。これは VST3標準の dynamic parameter support ではなく、host robustnessを検査するための意図的な非準拠 fixture である。test-specではこの性質を明記し、positive capabilityへ転用しない。

DSPは単純な gain構造でよい。id 1とid 2は異なる係数経路へ作用させ、stale id 1 writeがid 2へ届いた場合に PCM oracleで検出できるようにする。positive controlでは新 generation id 1 writeが実際に音へ反映されることを確認する。

## Negative matrix design

両 ABIの production pathで次を観測する。各 rowは typed rejectionだけでなく、PCMまたは fixture-private observable outputで誤配送がないことを確認する。

| case | 操作 | 期待 |
| --- | --- | --- |
| stale removed id | Aで tokenを作り Bへ遷移後に write | `ParamRemoved`、id 2へ未到達 |
| same-name trap | Bで同名 id 2が存在する状態で旧 id 1 write | `ParamRemoved`、id 2の係数不変 |
| same-id re-add | Bを経て Cへ遷移後、A generation tokenで id 1 write | `CapabilityGenerationMismatch` |
| positive new generation | C generation tokenで id 1 write | 受理、PCMが変化 |
| never enumerated | id 99の tokenを偽造/構成 | `UnknownParam`、`ParamRemoved`ではない |
| failed scan | fixtureが duplicate id/invalid tableを返す | generation不変、publishなし、write quarantine継続 |
| metadata-only | value/titleだけ変化 | generation不変、stale判定なし |
| lifecycle violation | active/processing境界で structural mutationを試行 | positive supportに昇格しない、write fail-closed |
| RT boundary | re-enumeration要求中に audio callback継続 | callbackがscan/lock/allocしない。計装または deterministic mockで確認 |

L1 lane では、同じ操作を out-of-process child経由で実行し、typed rejectionと generationがwire round-tripで失われないことを確認する。L0はin-process control、L1はwire transport proofである。L1の成功をCLAP/VST3の ABI successへ転用しない。

## Implementation boundaries

後続実装 sliceの責務は次の順で分割できる。

1. plugin-core vocabulary: owned snapshot row、generation、status、typed reject。
2. host/wire: snapshot query/refresh verb、strict decode、capability negotiation。
3. bridge: token/binding validation、plan stamping、control-plane invalidation。
4. adapter: static initial snapshot、CLAP scan、VST3 fail-closed handling。
5. fixtures/test: dynamic fixture、negative matrix、RT/evidence lane。

依存方向は plugin-core → plugin-host/bridge → adapter/test fixture ではなく、plugin-core の中立語彙を下位に置き、adapterは ABI写像だけを行う。bridgeは consumer bindingの責務を持ち、plugin-coreは consumer targetを知らない。

実装時に `Plugin::params()` を破壊的に変更しない。既存 static plugins、video parameter surface、descriptor discoveryの互換を保つ。必要なら新しい refresh hookを additiveに追加し、static-only pluginは default `Unsupported` のままでよい。

## Risks and trade-offs

- structural invalidation後の fingerprint-identical re-enumerationでも generationを進めるため、稀に有効そうに見える writeを拒否する。誤配送ゼロを優先する。
- tombstone保持は memory bound が必要になる。上限超過時に一部だけ忘れると typed rejectが退化するため、publish自体を拒否する。
- VST3 negative fixtureは standard violationを含む。読み手が capability supportと混同するリスクがあるため、test artifactと docの両方で fault-injection と明記する。
- existing load-time cacheは static discoveryに便利だが、post-attach truthではない。実装者が cache更新だけで満たしたつもりになるリスクがあるため、initial instance scanと refresh semanticsを分ける。
- active pluginが境界外 mutationした場合、hostは完全に時系列を復元できない。positive supportへ昇格せず fail-closedに留めるのが唯一の安全側である。

## Deferred design concerns

- GUI editorが parameter structural mutationを起こした場合の host coordination。trigger: editor hostingと dynamic parameter fixtureの統合需要。
- `IRemapParamID` を使う migration support。trigger: plugin version migrationの consumer需要。post-attach removal supportとは別。
- per-parameter capability差分や automation metadata の差分通知最適化。trigger: 大規模 parameter count pluginの実測。
- dynamic parameter enumerationを必要とする AU等の追加 backend。trigger: backend追加時。

## Verification notes

本 sliceは docs-onlyであり、runtime verificationは行わない。正規検証は `mise run fmt-check` とする。後続 sliceでは `docs/test-specs/rf1090-postattach-param-contract.md` の matrixに従い、unit、L0/L1、VST3/CLAP real ABI lane、RT laneを実行し、実行した laneだけを証拠として記録する。
