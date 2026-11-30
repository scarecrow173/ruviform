# rf1090 bridge generation/binding validation 実装記録

## 目的と範囲

本記録は `rf1090-postattach-param-contract` の implementation boundary 3として、bridge側の capability-aware binding/token validation、plan install前検査、plan stamping、control-plane invalidation、ledger outcomeを記録する。

本sliceでは adapter scan、dynamic VST3/CLAP fixture、production ABI negative matrix、RT runtime evidence lane、`evidence/rf1090/`、consumer migrationを実装しない。wire schema/version/tag/bit、host command、`EventKind::ParamValue` payload、shm data planeも変更しない。

## 採用した設計

### generation ownership

- `CapabilityGeneration` は host-owned epochであり、bridgeは host snapshot/statusで観測した値を保持・比較するだけである。bridge/consumerがgenerationを mintまたはforgeするAPIは追加しなかった。
- `BindingGeneration` は従来どおり target rebind epochである。capability epochと合成せず、rebind時だけ進む。
- transport schedulerの `PlanGeneration`、clock epoch、graph generation、loop occurrenceとも混同しない。

### write token

`ParamWriteToken` を追加した。tokenは `ParamTargetTable::bind_with_capability` だけが発行し、次を private fieldとして束ねる。

- `ParamBinding`（target/node/param/`BindingGeneration`）
- token発行時の `CapabilityGeneration`

fieldを公開しないため、consumerはtokenを保持・比較・再利用できるが、bindingとcapability generationを個別に組み替えて forgeできない。

`bind`/`revalidate` の `&[ParamInfo]` APIは残した。これは static/pre-attach discoveryまたは移行用で、dynamic removal safetyの証拠に使わないことをrustdocへ明記した。Synvelis等の既存callerを壊さない additive migrationである。

### snapshot/status接続

`ParamTargetTable` は nodeごとに次を non-RT control sideで保持する。

- host public `ParameterEnumerationStatus`
- production snapshot列から親側で観測した parameter id集合
- lineage bounded faultフラグ

`Current`/`Invalidated`/`Unsupported`/`Unknown` を潰さない。`Unsupported` は dynamic capability positiveではなく、`Unknown` は未確立 fail-closed状態として扱う。

### parent-side observed lineage

wire v13は tombstone集合を運ばないため、bridgeは観測済みsnapshotの id集合を boundedに保持するparent-side observed lineageを採用した。

- 現在rowsにあるid: `Current`
- 過去のproduction snapshotで観測したが現在rowsにないid: `Removed`
- 一度も観測していないid: `NeverEnumerated`

これにより never-enumeratedを `UnknownParam`、観測済みだが消失したidを `ParamRemoved`、同id re-addの旧tokenを `CapabilityGenerationMismatch` へ分類できる。上限超過時はtombstoneを silent truncationせず、そのnodeを fail-closedにする。これはhost authoritative tombstoneの代替仕様ではなく、wire schema変更なしで親側 routingをfail-closedにする最小限の観測記録である。

## typed reject判定順

routingを先に判定し、その後plugin-coreの authoritative helperへ委譲する。

1. unresolved/defunct/binding generation mismatch/foreign bindingはrouting errorとし、`ParamWriteRejection`へ潰さない。
2. never-enumerated idは `UnknownParam`。
3. `Invalidated`/`Unsupported`/`Unknown` statusは fail-closedで `CapabilityGenerationMismatch`。
4. current generation一致かつid存在なら従来の flags/means検証。
5. 観測済みだが現在rowsにないidは `ParamRemoved`。
6. 現在rowsにあるがtoken generationが違うidは `CapabilityGenerationMismatch`。

stale identity判定より先に `ReadOnly`/`NotAutomatable`/rangeで潰さない。同名別idや同id re-addへ自動再bindしない。name/index/range/default類似はidentityとして使わない。

## validation helper

plugin-coreに `check_param_write_capability` を追加し、bridge独自コピーを避けた。helperは status、lineage、raw id、token generation、meansから `ParamWriteRejection` を返す。`TargetId`、routing、binding generationはbridge側の責務として分離した。

## plan install前 validationとstamping

`ParamTargetTable::validate_plan` は non-RT control sideで `TransportPlan<EventKind>` 内の `EventKind::ParamValue` を検査する。raw parameter idに対応する production tokenが必要で、routing、status、lineage、generation、flags/meansを通らないplanは install前に拒否する。

`install_validated_plan` は validation成功時だけ `PluginNodeControl::install_plan_stamped` を呼ぶ。無印 `install_plan` は既存caller互換のlegacy/unstamped APIとして残し、dynamic parameter writeの証拠には使わない。`EventKind::ParamValue` payloadへgenerationを入れていない。

## control-plane invalidationとRT適用

`PluginNodeControl::invalidate_parameter_capability` は観測したinvalidated generationのraw値を shared atomic epochへ `fetch_max` でpublishする。bridgeはgenerationを mintしない。queue overflowでinvalidation自体を落とさないため、control messageではなくatomic epochを使う。

RT node側は install時に `(PlanGeneration, CapabilityGeneration)` をbounded tableへ保持し、callback中は次だけを行う。

- atomic load
- 整数比較
- bounded copy/filter
- counter更新とbest-effort report push

snapshot table scan、差分計算、blocking lock、condition wait、IPC round-trip、allocation、string intern、OS I/Oは行わない。invalidation済みstamped planからは `ParamValue` eventだけを取り除き、MIDI等の非parameter eventは従来どおり通す。legacy/unstamped planは互換のため無検査で通すが、dynamic parameter safetyの証拠には使わない。

stamp tableは `PlanVault` と同じくnode寿命でboundedである。generation競合または容量不足はinstallせず、defined counter/reportへ記録する。generationの再利用はidentityを壊すためfail-closedに拒否する。

## RT安全な失敗とledger outcome

- control/report/vault overflowは既存のdefined outcomeを維持する。
- invalidation済みstampのevent適用は `Counter::StaleParamEvent` と `NodeReport::StaleParamEvents` で観測できる。
- stamp table競合/overflowは `Counter::ParamStampConflict`/`Counter::ParamStampOverflow` と対応する `NodeReport`で観測できる。
- `DropReason::StaleCapabilityGeneration` を追加し、attributionが単一eventへ確定できない場合でも成功や別原因へ誤分類しないconservativeなledger outcomeにした。

RT側でundo、再scan、blocking再列挙は行わない。

## 検証

実装中の補助検証（canonical=miseではない）として、Windows上で次を実行し、すべて exit 0を確認した。

- `cargo test -p ruviform-audio-plugin-bridge target::tests --lib`
- `cargo test -p ruviform-audio-plugin-bridge --test param_delivery`
- `cargo clippy --locked --all-targets -p ruviform-plugin-core -- -D warnings`
- `cargo clippy --locked --all-targets -p ruviform-audio-plugin-bridge -- -D warnings`

canonical 12 laneの最終結果はPR本文に記録する。

## pstack Verification

- Runtime Verification: Pass（instrumented/regression）。canonical 12 laneの結果はPR本文どおり全てexit 0。`rt_stale_capability_plan_is_filtered_and_reported` と既存 `rt_param_dispatch_no_alloc` が実行されたことを確認した。ただし direct runtime proof/evidence laneではない。
- Formal Verification: NotRun。本sliceはwire codec/archive/structured document/PCM WAV等の既存formal verification対象を変更せず、bridge dynamic binding向けの形式仕様・model checking targetも未整備である。型システムと実行testによる検証をformal proofと混同しない。
- pstack session subagent review: NotRun。タスクの direct-worker prohibition が session subagent/swarm/poteto-agent/cheaper worker/`run_subagent` を禁止していたためである。代替として親sessionで差分レビューを実施し、generation ownership、routing/reject順、RT payload非変更、atomic invalidation、bounded memory/reporting、legacy API互換を確認した。blocking findingはなかったが、独立subagentレビューではない。

## 残件

- dynamic VST3/CLAP fixture、adapter scan/fail-closed handling、production ABI negative matrix、RT direct runtime proof/evidence lane、`evidence/rf1090/` は後続slice。
- wire tombstone transportは今回不要と判断したが、L1分離プロセスでparent-side observed lineageだけでは表現できない事例が見つかった場合はwire schema変更を別途設計する必要がある。
- stamped plan世代の競合はfail-closed拒否であり、長寿命nodeでgenerationを再利用するcallerはinvalidなidentityとして扱う。
- docs indexはCoordinatorが統合時に整備する。
