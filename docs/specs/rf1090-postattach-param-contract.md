---
id: "SPEC-rf1090postattachparam"
type: "spec"
status: "proposed"
title: "rf#1090 post-attach parameter re-enumeration/removal host contract spec"
created: "2026-11-30"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implemented-by:
    - "docs/designs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
  related:
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/designs/issue-912-param-value-report.md"
---

# rf#1090 — post-attach parameter re-enumeration/removal host contract spec

## 目的

post-attach で plugin の parameter set が変化した場合でも、hostとconsumerが古い Raw `ParamId` や stale token を別 target へ誤配送しないようにする。本書は、re-enumeration、capability generation、typed reject、ABI 差異、RT 境界の要求を定める。

本 slice は docs-only である。実装、wire bump、fixture 実装、実走 evidence は後続 slice とし、本書はその実装着手に必要な契約だけを確定する。

## 利用者と受益者

第一利用者は Synvelis の automation/control 経路である。`scarecrow173/synvelis#101` の PLUG-C4-02/PLUG-C4-04 と `scarecrow173/synvelis#122` の CTL-02 は、dynamic parameter removal と stale Raw `ParamId` 誤配送ゼロを要求する。Ruviform は consumer 固有の control authority を実装せず、host/plugin 境界で検証可能な中立契約を提供する。

## 現行欠損

2026-11-30 の main `d8b0d334` でも、8fcaa773 で観測された次の状態は変わっていない。

- `Plugin::params()` は generation も re-enumeration 契約も持たない。
- `ParamWriteRejection` は `ReadOnly`、`NotAutomatable`、`UnsupportedMeans`、`UnsupportedPrecision`、`UnknownParam`、`NonFiniteValue` だけであり、`ParamRemoved` や generation mismatch を表せない。
- `HostCommand` と L1 wire に audio parameter enumeration/re-enumeration/capability query verb がない。
- `ParamNotice::RescanRequested` は plugin 要求を consumer へ届けるが、bridge/host が再列挙を果たす契約ではない。
- VST3/CLAP adapter は load-time に interned した parameter table を instance へ配る。post-attach mutation を instance 単位の世代付き snapshot として表現できない。
- `BindingGeneration` は target rebind の世代であり、parameter enumeration の capability generation ではない。この語を流用してはいけない。

## 用語

- **parameter snapshot**: ある instance のある時点で host が公開した、順序付き parameter metadata table。値そのものではなく、id、name、unit、range、default、flags を含む。
- **capability generation**: 1 つの plugin instance 内で write capability に関係する parameter identity/state を一意に指す host-owned epoch。consumerやpluginは mint しない。display-only metadata revision とは分離する。
- **enumeration revision**: successful publication ごとに進む観測順序。write tokenはこれではなく capability generationへ pin する。
- **stale token**: 過去の capability generation に結び付いた write token、target binding、または pinned write参照。
- **Raw `ParamId`**: generation 情報を持たない plugin-local の裸の id。これだけでは write の宛先を安全に確定できない。
- **removal tombstone**: かつて enumerate された id が現在の snapshot に存在しないことを示す host-side 記録。同名再追加との区別に使う。
- **structural change**: parameter の追加、削除、id の再利用、range、flags、step 性、cookie 相当情報など、write routing または write capability を変える変更。name だけの変更とは区別する。

## 要求

### R1. host-owned snapshot と generation

hostは instance ごとに parameter snapshot の authoritative owner でなければならない。最初に公開された snapshot は generation 1 とする。generation を進めるのは次のときだけである。

- capability-relevant fingerprint が変化した snapshot を publish した。
- structural invalidation に応じた再列挙が完了し、たとえ fingerprint が同じでも publish した。

capability-relevant fingerprint には少なくとも id集合、range、default、write/Automation capability flagsを含める。name/unitなど display-only metadata は含めない。display-only refresh では enumeration revision を進めてよいが、capability generation は進めない。snapshot query、failed scan、partial scan、decode invalid、重複 id、範囲不正では generation を進めず、新しい capability generationを publish しない。

structural invalidation に応じた再列挙で fingerprint が同じでも generation を進めるのは、removal と再追加が同じ table に戻ったように見える場合でも、旧 generation に結び付いた write tokenを継続使用できないようにするためである。

### R2. post-attach re-enumeration contract

hostは post-attach に少なくとも次を提供しなければならない。

1. 現在の snapshot と generation を返す非 RT query。
2. plugin の現在の parameter table を非 RT で再列挙し、成功時だけ新しい snapshot を publish する explicit re-enumeration operation。
3. re-enumeration pending、unsupported、unknown、current を区別する型付き status。
4. snapshot publish 後の新旧 table 差分に基づく removal tombstone の更新。

定期ポーリングや固定間隔 scan を要求しない。再列挙は plugin 通知、host-mediated state restore、consumer の明示操作、または host が安全と判断した non-RT boundary で行う。

### R3. structural mutation は quiescent boundary で行う

parameter set の追加・削除を capability として扱うには、mutation と再列挙が RT process stream と競合しないことが必要である。CLAP が定める deactivated 境界に対応する中立 lifecycle では、少なくとも `Processing` ではないことに加え、adapter が ABI 固有の deactivate/reactivate 順序を満たすことを要求する。

hostは structural change を検知した時点で、現在 generation に対する新規 write を quarantine しなければならない。再列挙が完了するまで、旧 snapshot に基づく新しい write plan を作らない。mutation が host-mediated な場合は、mutation 前に control-plane の generation invalidation と必要な lifecycle 停止を完了する。これにより、production write path で removal 後の event が Raw `ParamId` だけを頼りに RT path へ入ることを防ぐ。

pluginがこの境界を守らずに structural mutation した場合、その instance の dynamic re-enumeration capability を positive support へ昇格しない。hostは fail-closed に stale write を拒否するが、その robustness evidence を ABI 標準能力の Verified と混同しない。

### R4. typed reject

`ParamWriteRejection` 系の中立語彙は、少なくとも次を区別しなければならない。

- `UnknownParam`: その instance で一度も enumerate されていない id。
- `ParamRemoved`: 過去の generation では存在したが、現在 generation では存在しない id。
- `CapabilityGenerationMismatch`: id は現在存在するが、token の generation が現在 generation と違う。
- 既存の `ReadOnly`、`NotAutomatable`、`UnsupportedMeans`、`UnsupportedPrecision`、`NonFiniteValue`。

同名の parameter が別 id で存在しても `ParamRemoved` を `UnknownParam` や成功へ潰さない。削除後に同じ id が再追加されても、旧 generation の token は `CapabilityGenerationMismatch` とする。name、index、range、default、state restore の類似性で token を自動再bind しない。

### R5. generation を write routing 境界へ持ち込む

Raw `ParamId` は plugin-facing transport表現にとどめる。capability generation は ABI event へ混入せず、host/bridge の control-plane validation metadata とする。consumer が write を計画するときは generation付き tokenまたは binding を使い、plan install 前に現在 generation と照合する。RT に渡す `ParamEvent` 自体は従来どおり raw id と値でよいが、そこへ到達するまでに generation 検証を済ませなければならない。

この保証の対象は production host/bridge write pathである。callerが low-level endpointや ABI objectへ直接 raw idを注入する経路は、type systemだけでは防止できない。tokenは host/bridgeが発行または導出し、consumerは保持・再利用できるが authoritative generationを mintしない。

すでに install 済みの plan は、mutation 前の lifecycle quiescence と control-plane invalidation によって delivery 対象から外す。RT callback 内で table scan、generation 再計算、blocking wait、allocation、OS I/O を行わない。

### R6. VST3/CLAP の能力境界

一次情報で確認できる範囲では、VST3 と CLAP の dynamic parameter 契約は同じではない。

- VST3: parameter id assignment を実行中に変えないこと、automatable parameter set を変える再構成を行わないことが公式文書に書かれている。`kParamTitlesChanged` は title、shortTitle、units、default、stepCount、flags の cache invalidation であり、parameter addition/removal の汎用通知ではない。`kParamIDMappingChanged` は旧バージョンや代替 plugin からの id migration を `IRemapParamID` で処理する通知であり、post-attach removal の肯定的な根拠ではない。したがって VST3 における compliant dynamic parameter addition/removal capability は `Unsupported` とする。
- CLAP: parameter id は stable とされ、追加・削除は activated なら `request_restart`、非 active 化後に state を適用し、必要に応じて `clear`、`CLAP_PARAM_RESCAN_ALL` で通知する手順が公式 header に書かれている。`CLAP_PARAM_RESCAN_ALL` は deactivated の間だけ使える。したがって CLAP では capability 実装の余地があるが、real ABI evidence がない段階で `Verified` にしない。

片方の ABI の成功を他方へ転用しない。VST3 fixture が非準拠の dynamic mutation を発生させて host の fail-closed を証明しても、それは VST3 の dynamic capability support ではない。CLAP fixture の成功も VST3 の成功へ転用しない。

### R7. fixture

VST3/CLAP の test fixture は deterministic に次の状態遷移を発生させられなければならない。

1. baseline: removable parameter が存在する。
2. removal: その id が消え、同名の別 id parameter が存在する。
3. re-add: 削除された id が同じ raw id で戻る。

この順序により、removed id、同名別 id、同 id 再追加の 3 種類を区別する。trigger は wall clock、race、manual GUI 操作に依存せず、host-mediated state restore または fixture-private deterministic control で行う。fixture は independent な dynamic fixture ファイルへ実装を閉じ、rf#1089 が占有する既存 `gain.rs`、controller、factory 変更と衝突しないようにする。factory registration など共有面が必要な場合は、実装 slice で lease を直列化する。

### R8. negative matrix

production ABI 経路の negative matrix は、少なくとも次を両 ABI で検証しなければならない。

- removal 後の stale id write が `ParamRemoved`。
- 同名別 id parameter が存在しても stale id write がその target へ配送されない。
- re-add 後の旧 generation write が `CapabilityGenerationMismatch`。
- 新 generation の writeは positive control として受理される。
- never-enumerated id は `UnknownParam` であり、`ParamRemoved` と区別される。
- re-enumeration 失敗で新しい generation が publish されない。
- value/display-only refresh が write capability generation を進めない。
- RT callback 内で blocking な再列挙や table scan を行わない。

## スコープ外

- wire bump、production/fixture code、evidence artifact の実装。
- consumer 側の control authority、automation projection、UI。
- GUI/Native Editor、AU、物理機材、市販 plugin 一般への dynamic parameter 互換宣言。
- 既存 static read-only parameter fixture そのもの。
- `docs/**/README.md` の index 更新。

## 受入条件との対応

- AC1: 本書と `docs/designs/rf1090-postattach-param-contract.md` が contract、generation、stale token/Raw `ParamId`、Unsupported 境界を定義する。
- AC2: fixture 設計を R7 と design/test-spec に定義する。実装は後続 slice。
- AC3: negative matrix の要求を R8 と test-spec に定義する。実装・実走は後続 slice。
- AC4: R1/R4 が新旧 generation の区別を定義する。実装検証は後続 slice。
- AC5: R3/R5 と design が RT callback 内 blocking re-enumeration を禁止する。実装検証は後続 slice。
- AC6: 正規 mise lane と evidence 規則を test-spec に定義する。実走は後続 slice。

## 検証

この docs-only slice の正規検証は `mise run fmt-check` とする。`mise run check/lint/test ruviform-plugin-test-vst3`、`ruviform-plugin-test-clap`、`ruviform-plugin-host`、`check-l1-real-plugin` 系 lane は fixture/host/adapter 実装 slice の検証であり、本 slice では NotApplicable とする。
