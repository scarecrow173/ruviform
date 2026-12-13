---
id: "DESIGN-Rf1200ScheduledControl01"
type: "design"
status: "proposed"
title: "rf#1200 scheduled control contract 設計"
created: "2026-12-05"
updated: "2026-12-06"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1200"
  implements:
    - "docs/specs/rf1200-scheduled-control-contract.md"
  verified-by:
    - "docs/test-specs/rf1200-scheduled-control-contract.md"
metadata:
  issue: 1200
---

# rf#1200 scheduled control contract 設計

## 基本判断

scheduled contract は additive に導入する。既存の head-only/callback-relative API は削除せず、legacy semantic も変えない。新しい scheduled path では `apply_at: EngineFrame` を envelope から scheduler pending まで一貫して保持し、callback head 基準の `due_frames` へ変換しない。

設計の中心は次のデータ形状である。

- core: `ScheduledApply<'_, P>`（command または plan install、absolute due、correlation token）と `TransportScheduler::stage_scheduled_group`。
- bridge: `ScheduledControlItem`（transport/install/stamped install）と fixed inline storage の `ScheduledControlGroup`。
- receipt: `AppliedReceipt::correlation: Option<ScheduleCorrelationToken>`。legacy は `None`、scheduled は `Some(token)`。
- report: RT drain で確定する group rejection を `NodeReport::ScheduledControlRejected` として item ごとに emit する。

## compatibility / migration approach

既存 `PluginNodeControl::request` / `install_plan` / `install_plan_stamped` は callback-relative API として残す。これらは internal mode `legacy` で scheduler へ入り、past pending を callback start で apply する従来 semantic を維持する。scheduled API は internal mode `fail-closed` で入り、past due を typed late rejection にする。この違いを public API ではなく scheduler pending entry の mode bit で区別するため、legacy caller への breaking change は発生しない。

consumer 移行は後続 slice に委ねる。本 slice では `target.rs` など既存 caller を新 API へ移行しない。migration boundary は「新規 Exact scheduling consumer は scheduled API を使い、既存 live compatibility caller は legacy wrapper に残る」である。

## core / bridge 境界

core (`ruviform-media-core`) は次を所有する。

- absolute due の validation と pending ordering。
- same-due stable insertion/FIFO。
- future exact frame apply。
- scheduled pending の fail-closed late rejection。
- epoch mismatch receipt。
- correlation token の receipt への echo。
- atomic scheduler staging（validate-all-then-commit）。

bridge (`ruviform-audio-plugin-bridge`) は次を所有する。

- stamped install を含む public control item envelope。
- fixed inline group の queue transport。
- frame-base 検査（non-RT enqueue boundary）。
- vault/stamp table の validation と commit。
- control drain と `CTRL_DRAIN_MAX` の accounting。
- RT drain で確定する group rejection report。
- report channel への typed report forwarding。

consumer は window-relative prediction を absolute frame + epoch へ確定する。ruviform は現在 cursor や観測 window から consumer intent を推測しない。

## group storage representation

`ScheduledControlGroup` は `[Option<ScheduledControlItem>; SCHEDULED_GROUP_MAX_ITEMS]` と `len` を持つ fixed inline storage とする。初版の bound は 64 とする。64 は既存 control channel capacity・plan vault capacity と同じ桁であり、`CTRL_DRAIN_MAX = 32` を十分に超える group を表現できる。fixed inline storage を選ぶ理由は次のとおり。

- RT pop 後に heap free が発生しない。
- group validation scratchも fixed stack arrayにできる。
- slot pool や atomic free list を導入せず、SPSC ring の ownership transfer に乗せられる。
- allocation は channel construction 時の ring 確保に限定される。

tradeoff は `NodeControl` enum が group 1 件分の inline size を持ち、control channel memory が増えることである。ただし bounded かつ node ごとの固定コストであり、RT allocation/free を避ける本 contract では受け入れる。clippy の `large_enum_variant` が指摘する Box 化は RT pop で heap free を発生させるため採用できず、この意図的なサイズ tradeoff だけを `expect` で明示する。`Box<[...]>` や `Vec` を enqueue する案は、RT pop で heap free/destructor が落ちるため却下する。shared slot pool は RT-safe な free-list synchronization を新設する必要があり、初版の複雑性に見合わないため却下する。

### plan `Arc` の drop 境界

group item が RT drain で validation failure になった場合、その item は vault にも scheduler pending にも入らない。caller が `Arc` を move していると、RT での group drop が最後の参照になり得る。これを防ぐため、non-RT `PluginNodeControl` は scheduled group を enqueue する前に、group 内 install plan の `Arc` を bounded retention store へ clone する。retention は non-RT 側で `Vec::with_capacity` により preallocate する。

retention entry は group sequence と plan参照を持つ。1つの groupに複数 install itemがある場合、同じ sequenceで itemごとの参照を保持する。`drain_reports_with_loss` は `NodeReport::ScheduledControlAccepted { group }` または最初の `NodeReport::ScheduledControlRejected { group, .. }` を観測した時点で、その group sequenceに対応する entryをまとめて解放する。accepted groupは commit済みなら vaultが planを保持し、rejected groupは未commitが確定するため、item receiptごとの解放は不要である。

report loss があると retention entry は残り得る。これは bounded leakであり成功扱いしない。retention capacity 不足は enqueue を typed `Full` で拒否し、RT に drop 責務を移さない。初版容量は `64 * SCHEDULED_GROUP_MAX_ITEMS` とする。report drain を行わない consumer は最終的にこの backpressure を受ける。

## validation / commit ordering

group commit は validate-all-then-commit とする。

### non-RT enqueue validation

`PluginNodeControl::schedule_control_group` は queue へ入れる前に次を検査する。

1. 全 install/stamped install の `plan.frame_base` が attach-time frame base と一致する。1 件でも違えば `FrameBaseMismatch` を返し、retention にも queue にも何も入れない。
2. retention capacity。不足なら typed `Full`。
3. control queue の1 slot。fullなら typed `Full`。

group は 1 つの `NodeControl` messageなので、queue partial enqueue は構造的に発生しない。

### RT drain validation

RT nodeは group を1 messageとして popし、commit前に全 item を enqueue 順に検査する。

1. `apply_at.epoch` が scheduler current epoch と一致する。不一致は `InvalidEpoch`。
2. `apply_at.frame >= callback_start.frame`。未満は `ApplyInPast`。
3. stamped install の capability generation が invalidation epoch より新しい。stale/invalidated は `CapabilityStale`。
4. stamped plan generation が既存 stamp tableまたは group 内先行 itemと競合しない。競合は `ParamStampConflict` とし、`CapabilityStale` に畳み込まない。
5. vault remaining capacity が group 内 install 数を満たす。不足は `VaultExceeded`。
6. stamp table remaining capacity が group 内 stamped install 数を満たす。不足は `ParamStampOverflow`。ただし現行 invariant では stamped installも必ず vault slotを使い、stamp tableと vaultの容量は同じであり、stamped entryは vault entryなしに残らない。したがって scheduled group validationでは vault不足が先に確定し、`ParamStampOverflow` 単独の到達可能な外部経路はない。この語は legacy stamped install pathの typed reportとして残す。
7. core scheduler の atomic staging validation（epoch、command validation、pending budget）。

capability invalidationは atomic counterの1回の snapshotを validation linearization pointとする。snapshot後の invalidationは enqueue順序上この group の後に来たものとして扱う。既存 semanticを弱めず、stale event filterの意味とは区別する。

加えて install item は vault-global な plan generation identity を満たす必要がある。hold-forever vault に残る generation、または group 内先行 install の generationを異なる `Arc` が再利用した場合は `PlanGenerationConflict` とし、scheduler/vault/stamp へ partial effect を残さない。同一 `Arc` の再利用だけを許可する。stamped item が同じ generationで stamp namespace にも衝突するときは、従来のより具体的な `ParamStampConflict` を優先する。

### commit

bridge validationを通過した group は、まず core `stage_scheduled_group` を呼ぶ。core は全 item を再検証し、全て通る場合だけ pendingへ挿入する。coreが失敗を返した場合、bridgeは vault/stamp を一切 commitせず group全体を拒否する。

core staging成功後に限り、bridgeは install itemを vaultへ入れ、stamped itemを stamp tableへ入れる。vault/stamp容量は RT drain validationで確保済みであり、同一 RT thread 以外から変更されないため commit時失敗は設計上発生しない。発生し得ると仮定した二重防御は入れない。

group rejection時は、group 内全 itemに対して enqueue 順の `ScheduledControlRejected` report を emit する。failureを起こした itemは実原因（`InvalidEpoch`、`ApplyInPast`、`VaultExceeded`、`CapabilityStale` 等）、その他の itemは `GroupAborted { failed_item }` を持つ。これにより、consumerは各 tokenについて terminal outcomeを ledger順に並べられる。report channel fullの場合は既存 `report_overflows` が増え、lossを成功に畳み込まない。

## drain accounting

`CTRL_DRAIN_MAX` は control message数の capである。`ScheduledGroup` は 1 message として数える。group内 item数はこの capにカウントしない。したがって、32番目に popされた groupが64 itemを持っていても、その callback で全 itemを scheduler stagingする。一方で、32 messages drainした後の groupは次 callbackまで queueに残り、その間に `apply_at` が過去になれば late rejectionになる。これは fail-closed contractの意図した挙動である。

## core scheduled staging

coreは `ScheduledApply<'_, P>` を受け取る。plan installは `&Arc<TransportPlan<P>>` を持つ borrowed viewで、commit時に scheduler pendingへ `Arc` cloneを格納する。borrowed view自体は `Copy`可能で、bridgeの fixed stack arrayへ allocation無しで並べられる。

`stage_scheduled_group` は次を保証する。

- validate-all-then-commit。validation failureでは pending・receiptの成功側履歴を作らず、failure receiptだけを返す。
- pending capacityを item総数で事前判定する。1件ずつ commitして途中で容量不足にしない。
- same-due insertionは既存の stable insertionを再利用し、group内順序と既存 pendingとのFIFOを維持する。
- command validationは coreの authoritative `validate`を使う。

個別の `request_scheduled` / `install_plan_scheduled` も同じ fail-closed modeを使う。これらは `CommandId` を返すが、correlation ownerは `ScheduleCorrelationToken` であり、consumerは `CommandId` を予測しない。

## late semantics

core pending entryは `fail_closed_late: bool` を持つ。legacy entryは false、scheduled entryは trueである。

`run_callback(start, ..)` の先頭で `due < start.frame` の fail-closed entryを見つけた場合、applyせず `RejectReason::ApplyInPast` の rejected receiptを生成する。`due == start.frame` は lateではない。既存 legacy entryは従来どおり start frameでapplyする。

late rejectionでは `apply` を呼ばないため、transport state・plan generation・live plan・event deliveryは変化しない。rejected receiptには requested `apply_at`、現在 generation/epoch、correlation tokenが入る。

## epoch semantics

scheduled itemの `apply_at.epoch` は stage時に scheduler current epochと照合する。mismatchは `RejectReason::InvalidEpoch` であり、従来の generation staleとは区別する。

device restartは pendingを全て拒否する。scheduled pendingには `InvalidEpoch`、legacy pendingには従来の `StaleGeneration` を使い、互換性とscheduled taxonomyを分ける。receiptの `requested_frame` は restart前の旧epochに属する元の `apply_at` を保持し、`clock_epoch` だけが restart後のepochを示す。いずれにしても旧epoch frameを新epochとしてsilent applyしない。

## receipt/fault correlation propagation

`AppliedReceipt` に `correlation: Option<ScheduleCorrelationToken>` を追加する。`Requested`/`Pending`/`Applied`/`Rejected` の全 receiptで同じ tokenを echoする。legacy entryは `None`である。receipt は RT で Copy/bounded である必要があり、Box や動的確保へ変えられない。`Option` を niche optimization 可能にするため token raw value 0 は reserved とし、`ScheduleCorrelationToken` は非零値だけを保持する。

`ScheduleFault`にも optional correlation fieldを持たせる。`UnrepresentableBoundary` が apply boundaryに由来し、その boundaryに pending itemがちょうど1件だけある場合は、その scheduled itemの tokenを echoする。複数 itemが同じ boundaryを共有する場合、loop/event/budget fault、wrong-epoch callback startなど単一 itemに帰属しない faultでは `None` とし、tokenを捏造しない。scheduled groupの pre-commit failureは core faultではなく bridge typed reportで返す。

## RT / NoAlloc / NoBlock 設計

RT hot pathでは次を行わない。

- `Vec` growth（scheduler pending、vault、stamp table、receipt/fault ledgerは全て事前容量内）。
- heap free（groupは inline storage、planは vaultまたはnon-RT retentionが生存参照を持つ）。
- lock、I/O、blocking。
- last `Arc` drop。
- group長に依存しない unbounded scan（group最大64、pending最大budget、report最大channel capacityでbounded）。

測定窓には control pop、group validation、core staging/apply、receipt production、report pushを含める。test setupの channel/graph/plan生成は窓外とする。

## 却下案

- consumer側で `due_frames` を計算する案: enqueueとcallback drainの間のcursor raceでabsolute frameを保証できないため却下。
- past scheduled itemをcallback headへclampする案: Exact evidenceを装飾し、lateを成功に見せるため却下。
- group itemを既存どおり個別control messageとしてenqueueする案: queue full/drain capでpartial applicationが発生するため却下。
- `Vec<ScheduledControlItem>`をgroup payloadにする案: RT popでheap freeが落ちるため却下。
- object poolを初版で導入する案: slot lifecycleとfree-list synchronizationの新設が必要で、fixed inline storageより複雑なため却下。
- `CapabilityStale`にstamp generation conflict/table fullを畳み込む案: 既存 `ParamStampConflict` / `ParamStampOverflow` / `StaleParamEvents` の語義を壊すため却下。
- reportが欠損した場合でもgroup成功扱いにする案: bounded lossを隠すため却下。overflow counterによるFail/NotRun判定を残す。
