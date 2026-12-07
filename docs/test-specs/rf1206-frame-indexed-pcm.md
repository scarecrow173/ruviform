---
id: "TSPEC-RqP6mKiHI5UyCsGe2ERMAA"
type: "test-spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM v1 impl-s0/impl-s1/impl-s2/impl-s3/impl-s4/impl-s5 テスト仕様"
created: "2026-12-06"
updated: "2026-12-07"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1206"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on: []
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/test-specs/plugin-l1-proxy-contract-tests.md"
  refines: []
  refined-by: []
  derives-from:
    - "docs/designs/rf1206-sub-max-frames-positive-split.md"
  derived-by: []
  verifies:
    - "docs/specs/rf1206-frame-indexed-pcm.md"
  verified-by: []
  references: []
  defers: []
  deferred-by: []
---

# rf#1206 frame-indexed PCM v1 impl-s0/impl-s1/impl-s2/impl-s3/impl-s4/impl-s5 テスト仕様

> 本書は `impl-s0` の fail-closed/negative/non-regression test、`impl-s1` の host-internal metadata plane test、`impl-s2` の wire/shm/runner migration decision（経路A）test、`impl-s3` の crate-internal positive data plane deterministic test、`impl-s4` の public bridge/attestation integration test、`impl-s5` の production real ABI tiny-edge oracle、および後続 slice へ残る deterministic/formal/offline/consumer verification requirement を分離する。実行していない検証を Pass と書かない。

## Purpose

`docs/specs/rf1206-frame-indexed-pcm.md` の contract freeze が、legacy default を変えず、positive delivery を誤って有効化せず、capability/attestation が `Verified` を発行しないことを検証する。`impl-s1` では crate-internal metadata plane の stream cursor、seq demotion、submit/completion state、generation/cutoff、budget exhaustion、RT no-allocation boundary、output-copy 非切替を deterministic test で固定する。`impl-s2` では経路A（host-owned metadata 十分）の根拠として、wire v13/shm layout 非変更、reader/registry retrieval path、bounded retention、strict validation 非回帰を固定する。impl-s3 の crate-internal positive frame-indexed output/copy deterministic test は実施済み evidence として記録するが、Runtime Verification Pass、real ABI oracle Pass、`Verified` attestation ではない。

## impl-s0/impl-s4 の scaffold/negative/non-regression tests

### plugin-core

- `frame_indexed_pcm_contract_identity_and_default_are_explicit`
  - `l1.frame_indexed_pcm.v1` の exact identity、legacy default、identity 非同一を固定する。
- `frame_indexed_pcm_budget_algebra_is_bounded`
  - `D=B+1`、`L=B×M`、`C=L+M=D×M`、`max_inflight_blocks=D`、sample/tag/metadata/worst-case bytes を代表値で検証する。
- `frame_indexed_pcm_budget_rejects_invalid_inputs`
  - `min_frames=0`、zero lookahead、zero channels、wire channel cap 超過を fail-closed rejection とする。

### plugin-host

- `prepare_endpoint_with_options_opens_frame_indexed_pcm_v1_on_l1`
  - coherent な L1 audio endpoint で explicit opt-in が成功し、contract/budget/fixed latencyを公開する。
- `prepare_endpoint_with_options_rejects_frame_indexed_pcm_v1_on_l0`
  - L0で `Err(HostError::Unsupported)` を返し、legacyへ黙って降格しない。
  - `EndpointAttachOptions::default()` と explicit legacy が既存 latency/bounds semantics を維持する。
- `invalid_frame_indexed_geometry_rejects_before_receipt_harvest`
  - `min_frames=0` の armed activation geometry、および endpoint bounds `max_frames` が armed activation `max_frames` を下回る geometry mismatch を `Err(Prepare(UnsupportedConfig))` で rejection し、endpoint checkout sequence が進まず、関係しない returned leg の receipt が harvest されないことを固定する。
- 既存 endpoint/proxy contract tests は変更しない。特に `l1_proxy_e2e.rs`、delivery budget tests、RT leg tests の oracle を弱めない。

### audio-plugin-bridge

- `frame_indexed_attach_exposes_budget_without_promoting_unbound_provenance`
  - production L1 test-worker attachで contract、host-authoritative budget、fixed latencyが `FrameIndexedPcmSurface` へ公開される。representative algebra `m=1,M=128,B=2,H=2` は `L=256`、`C=384`、`D=3`、sample bytes `3072`、frame-validity bytes `3072`、completion metadata bytes `120`、worst-case bytes `6264` を公開する。
  - L1 test worker は load provenance を返さないため、well-formed synthetic `RuntimeVerified` scope でも `runtime_verified=true` に昇格しない。render compile planの `total_latency` は同じ latencyを使う。
- `runtime_scope_matching_requires_exact_instance_provenance_and_evidence_schema`
  - exact instance/provenance/geometry/evidence scope の synthetic match と、instance/plugin/artifact/adapter revision 変更への replay rejection を固定する。latency/budget inconsistency、missing evidence field、fallback-zero 非充足の constructor rejectionも固定する。
- `mismatched_or_declared_attestation_is_not_promoted`
  - endpoint latency/budget scope mismatch、Declared、NotRun は positive projectionへ昇格しない。
- `min_frames_zero_activation_rejects_frame_indexed_attach`
  - `min_frames=0` activationでは production bridge attachが positive にならず defined rejectionとなる。
- `attestation_rejection_does_not_query_provenance_before_host_preflight`
  - attestation付き `min_frames=0` rejection が host preflight 前に `QueryProvenance` を送らないことを、crash-after message ordering により固定する。`QueryProvenance` は L1 endpoint-channel drain を起こし得るため、rejection 済み入力が drain-on-execute bookkeeping を観測可能に進めてはならない。
- `frame_indexed_node_without_positive_attestation_fails_offline_preflight`
  - positive frame-indexed attestationを持たない node は `PreparedRender::validate_offline_capabilities` で rejection される。
- `warmup_fallback_is_reported_as_substituted_not_observed` / `missing_fallback_is_reported_as_unobservable_not_observed`
  - warmupと deterministic missing が bridge `ProcessOutcomeReport` 上で `Observed` に昇格しない。
- `frame_indexed_pcm_v1_is_declared_but_never_positive_in_impl_s4`
  - L1 capability row は `contract=Declared`、`positive_delivery=Declared`、`attestation=Declared`。
  - L0/CLAP/VST3 rows は contract を `Unavailable` とし、どの row も `Verified` でない。
- 既存 rf#1071 baseline tests と `callback_chunk_128_probe` negative assertion を変更しない。

## impl-s1 metadata plane tests

`impl-s1` で実行する deterministic test。いずれも host-internal metadata/budget plane の検証であり、positive output/copy data plane や runtime Pass の evidence ではない。

### stream cursor / seq demotion / production boundary

- `frame_indexed_cursor_tracks_valid_variable_lengths`
  - variable valid production lengths `1,127,1,100,99` について、absolute stream start frame が cumulative half-open span `[0,1)`, `[1,128)`, `[128,129)`, `[129,229)`, `[229,328)` として構成される。
  - wire seq/block ordinal は monotone correlation key として残り、stream start frame の導出に使われない。
- `frame_indexed_contract_violations_do_not_advance_cursor`
  - `min_frames` 未満、zero-length、`max_frames` 超過が positive span を構成せず、後続 valid call が uncompacted cursor から始まる。
  - legacy error/output semantics は変更しない。
- `frame_production_violation_covers_generation_shape_and_wire_bounds`
  - generation mismatch、channel shape violation、wire event capacity 超過を fail-closed violation として分類する。
- `l1_frame_indexed_pregate_violations_stay_metadata_only`
  - endpoint の over-`max_frames` / channel mismatch が従来どおり `Err(HostError::Prepare(PrepareError::UnsupportedConfig))` であり、metadata violation は span を消費しない。

### submit/completion metadata、budget exhaustion、generation/cutoff

- `frame_indexed_slot_busy_is_submit_drop_and_cursor_still_advances`
  - strict alternation の slot busy は `DroppedSlotBusy` / `SubmitDropped` metadata に写像される。host が受け付けた valid production length 分の stream cursor は進み、巻き戻さない。entry storage は fixed depth `D` に bounded である。
- `frame_indexed_submit_channel_full_is_distinct_submit_drop`
  - defensive submit-channel-full arm は `DroppedSubmitChannelFull` として区別される。public outcome schema や positive success には写像しない。
- `frame_indexed_completion_states_track_held_completed_and_failed`
  - completion seq が host-owned submit metadata に相関し、early completion の `Held`、horizon extraction の `Completed`、`RESULT_FAILED` を分離する。failed/held completion は positive evidence ではない。
- `frame_indexed_late_completion_is_distinct_and_non_positive`
  - horizon を過ぎて観測された completion は ring reuse 後も `Late` として区別され、positive evidence に昇格しない。direct-indexed entry は引き続き depth `D` に bounded である。
- `frame_indexed_reactivation_separates_cursor_generation_and_seq`
  - reactivation で stream cursor は新 generation の 0 へ戻るが、wire seq/block ordinal は monotone を維持する。旧 generation entry は cutoff となり、late/stale completion は新 generation positive evidence に昇格しない。

### gate / output-copy boundary / RT boundary

- `frame_metadata_internal_gate_is_explicit_and_public_attach_stays_disabled`
  - metadata mode は crate-internal explicit seam または validated public frame-indexed opt-in からのみ有効化でき、legacy production attach は `Disabled` のままである。public latency value は変わらない。
- `prepare_endpoint_with_options_opens_frame_indexed_pcm_v1_on_l1` / `prepare_endpoint_with_options_rejects_frame_indexed_pcm_v1_on_l0`
  - legacy/default attach では metadata mode が accidental activation されず、L1 positive opt-inだけが validated positive modeへ到達することを固定する。
- `frame_indexed_metadata_mode_does_not_switch_output_copy_path`（impl-s1/impl-s2 時点の historical boundary）
  - 当時は metadata mode active でも current-window copy、output bytes、pass-through history、ProcessOutcome provenance が legacy path と一致することを固定した。impl-s3 で internal positive mode は output copy を切り替えるため、この oracle は削除・弱化せず `legacy_disabled_mode_keeps_current_window_copy_path`（legacy disabled mode 非切替）と `internal_positive_mode_switches_copy_path_and_fails_closed`（internal positive mode 切替 + fail-closed fallback）へ分解した。
- `rt_frame_indexed_metadata_process_no_alloc`
  - metadata mode active の RT process path が heap allocation を追加しないことを補助的に固定する。RT lane 全体の positive data plane Pass evidence ではない。

## impl-s2 wire/shm migration decision tests（経路A）

`impl-s2` で実行する deterministic/contract test。いずれも migration decision と host-internal retrieval path の検証であり、positive output/copy data plane Pass ではない。

### host-internal propagation / retention / publication

- `frame_metadata_table_reaches_reader_registry`
  - RT leg が所有する `FrameMetadataTable` と reader-side instance registry entry が同一 allocation であること。
  - valid block submit 後に exact wire seq から `(stream_start_frame, frame_length, generation, submit_disposition, completion_state)` を retrieval できること。
  - retrieval は host-internal bounded indexed atomics であり、wire payload、shm slot、runner read/write を経由しないこと。
- `frame_placement_validation_is_fail_closed`
  - active metadata table で exact seq の valid placement は reader-side validation を通り、absent/reused seq は fail-closed rejection となること。
  - inactive/legacy table では contiguous legacy path を変えないこと。これは output transpose ではなく strict validation boundary の test である。
- `frame_indexed_cursor_tracks_valid_variable_lengths`
  - variable lengths `1,127,1,100,99` について、physical block ordinal と stream frame が分離し、seq correlation から `(stream_start_frame, frame_length, generation)` を復元できる既存 oracle を shared table backing で維持する。
- impl-s1 の completion/reactivation tests（`Held`/`Completed`/`ResultFailed`/`Late`/`StaleGeneration`/`SubmitDropped`/cutoff）を shared atomic table backing で非回帰する。旧 generation/cutoff completion が新 generation positive evidence にならない oracle は変更しない。
- metadata publish ordering は実装境界として固定する: slot overwrite は旧 seq tag を withdraw し、placement fields を書いてから新 seq を `Release` publish する。doorbell seq は submit channel へ入る前に metadata が publish される。reader は exact `Acquire` seq match 以外を positive metadata として扱わない。

### wire/shm/runner non-change and strict validation

- 既存 wire codec/layout contract test が固定する事実を経路Aの executable evidence とする:
  - `WIRE_VERSION == 13`
  - `Hello.capabilities` の unassigned/unknown bit は malformed rejection
  - `BlockIn`/`BlockDone` payload field-set は `(seq, instance)` / `(seq, instance, result)` のまま
  - shm header offset、`SLOT_BYTES`、slot field layout、slot-count algebra は非変更
  - single-latest-version policy、旧 revision 共存 decode/translation/fallback 非存在は非変更
- 既存 runner e2e/contract test が固定する事実を経路Aの executable evidence とする: runner は absolute stream frame/ring offset/placement metadata を読まず、contiguous block-local PCM を処理して同じ shape の contiguous output を書く。これは positive frame-indexed output success test ではない。
- 本 slice では `ruviform-plugin-core/src/wire.rs`、`crates/ruviform-plugin-host/src/l1/shm.rs`、`crates/ruviform-plugin-export/src/{shm.rs,lib.rs}` に product code 差分を入れない。wire/export lanes は非回帰 evidence として記録する。

### boundary / fail-closed / output non-switch

- impl-s2 時点の output non-switch boundary は historical oracle として扱い、impl-s3 では `legacy_disabled_mode_keeps_current_window_copy_path` / `internal_positive_mode_switches_copy_path_and_fails_closed` へ分解する。前者は legacy output bytes/copy placement/pass-through history/provenance の非破壊を固定し、後者は internal positive gate で current-window contiguous copyを positive evidenceとしないことを固定する。
- `prepare_endpoint_with_options_opens_frame_indexed_pcm_v1_on_l1` / `prepare_endpoint_with_options_rejects_frame_indexed_pcm_v1_on_l0`
  - coherent な L1 では public opt-in が成功し、L0では `Err(HostError::Unsupported)`、legacy/default attach が成功することを示す。
- `rt_frame_indexed_metadata_process_no_alloc`
  - shared table backing の RT process が heap allocation を追加しないことを固定する。blocking lock、shm access、unbounded scan を RT path に導入しない。


## impl-s3 positive data plane deterministic tests

`impl-s3` で実行する crate-internal deterministic test。これらは positive output/copy core の host-internal evidence であり、Runtime Verification Pass、real ABI oracle Pass、consumer migration readiness、`Verified` attestation ではない。

### positive placement / slice chaining / tiny edge

- `frame_indexed_positive_control_w128_b100_crosses_block_slices`
  - positive control `W128/B100` で warmup後の output source span が複数 input block を跨ぎ、各 sample が absolute source frame 一意の oracle値と一致する。
- `frame_indexed_tiny_edge_w128_b127_chains_127_1_boundary`
  - tiny-edge `W128/B127` で block 境界を跨ぐ output slice が frame座標で連結される。
- `frame_indexed_tiny_edge_w128_b1_preserves_independent_positions`
  - tiny-edge `W128/B1` で独立 1 frame position が順序どおり現れ、block ordinal量子化へ潰れない。
- `frame_indexed_alternating_tiny_edges_have_no_duplicate_or_gap`
  - alternating `1/(M-1)` 相当の stream で `1+127` / `127+1` 境界の重複・欠落がない。
- これらの oracle は warmup `Substituted(LatencyWarmup)` を positive evidenceに混ぜず、`Observed` record のみ absolute frame値で検証する。crate-internal gate testであり real ABI independent click law Pass ではない。

### ring wraparound / overwrite safety / fallback

- `frame_indexed_ring_wraparound_preserves_absolute_frame_identity`
  - small activation ring `C = D × M` を複数周しても physical indexではなく absolute frame tagに対応する sampleだけが positiveになる。
- `frame_indexed_ring_rejects_stale_late_overwrite`
  - newer wrapped frameが占有する positionへの stale/late writerを ring tagが拒否する。metadata table depthだけに依存しない overwrite safetyを固定する。
- `frame_indexed_out_of_order_completion_preserves_strict_ordering`
  - future seq completionが current/missing outputの positive evidenceにならず、strict extraction後は自身の source spanに限って positiveになり得ることを固定する。
- `frame_indexed_late_variable_contributor_never_enters_positive_output`
  - variable sub-max shapeで block-count horizonを過ぎた late contributor が reader transpose済みでも、strict drainが exact frame tagを invalidateし、後続 tiny output windowへ oracle sampleを混入しないことを output bytes/provenanceで固定する。
- `frame_indexed_pending_variable_contributor_never_enters_positive_output`
  - physical-horizon completionが result channelで先に観測され、contributor completionが未分類のまま残る adversarial orderingでも、provisional tagは positive copyを満たさず `Unobservable(Mismatch)` fallbackになることを固定する。
- `frame_indexed_held_variable_contributor_waits_for_ordering_promotion`
  - future completionが `Held` の間は reader-transposed frameが non-positive のままであること、strict extractionによる `Completed` 分類後に限り validated tagへ promoteされることを固定する。
- `frame_indexed_transpose_rejects_channel_shape_mismatch`
  - child-reported frame/channel shapeが host-staged production shapeと一致しない場合、ring publishせず fallbackに倒れる。
- `frame_indexed_missing_ring_occupant_falls_back`
  - valid completionでも ring occupantが無ければ positive化せず `Unobservable(Mismatch)` fallbackになる。reader lag/transpose rejectionを deterministic seamで表す。
- `frame_indexed_missing_completion_falls_back`
  - horizon completionが無ければ ring内容から positiveを推測せず `Unobservable(Missing)` になる。
- `frame_indexed_submit_drop_is_not_positive_output`
  - submit-channel-full/slot-busy系の dropは `Substituted(SubmitDropped)` に写像され positive outputに昇格しない。
- impl-s1/impl-s2 の `Held`/`Completed`/`ResultFailed`/`Late`/`StaleGeneration`/cutoff/reactivation testsは非回帰し、旧 generationや late completionを positive evidenceにせず、reactivation後の新 staging ringに旧 generation occupantを引き継がない境界を維持する。

### gate / RT / legacy non-regression

- `legacy_disabled_mode_keeps_current_window_copy_path`
  - legacy disabled modeで current-window copy bytes、pass-through history、provenanceが維持される。
- `internal_positive_mode_switches_copy_path_and_fails_closed`
  - crate-internal positive modeでは contiguous current-window completionだけを positive outputとせず、ring occupant不在で deterministic fallbackになる。
- `rt_frame_indexed_metadata_process_no_alloc`
  - positive ring copyを実行する RT process が heap allocationなしで完了する。fixture setup/reader transposeは non-RT window外であり、この testは blocking lock/shm access/unbounded scan非導入の設計 evidenceと併せて扱う。RT lane全体や real ABI Passではない。
- `prepare_endpoint_with_options_opens_frame_indexed_pcm_v1_on_l1` / `prepare_endpoint_with_options_rejects_frame_indexed_pcm_v1_on_l0` と `frame_metadata_internal_gate_is_explicit_and_public_attach_stays_disabled`
  - coherent なL1以外の public opt-inは `Err(HostError::Unsupported)`、legacy/default attachは positive modeを accidental activationしない。
- `l1_proxy_e2e` / `l1_delivery_budget_e2e` の既存 oracleは弱めない。package laneがこれらを実行したかを verification記録で区別する。

## Non-regression lanes required for impl-s2（historical）

すべて `mise run` 経由で実行し、失敗・未実行・環境原因を分類する。

- `mise run fmt-check`
- `mise run check ruviform-plugin-core`
- `mise run lint ruviform-plugin-core`
- `mise run test ruviform-plugin-core`
- `mise run test-plugin-core`
- `mise run check ruviform-plugin-host`
- `mise run lint ruviform-plugin-host`
- `mise run test ruviform-plugin-host`
- `mise run check ruviform-plugin-export`
- `mise run lint ruviform-plugin-export`
- `mise run test ruviform-plugin-export`
- `mise run test-rt`

`mise run test ruviform-plugin-host` には `l1_proxy_e2e` 非回帰を含める。`mise run test-rt` は metadata propagation が RT path を悪化させないことの非回帰証拠であり、frame-indexed positive data plane の Pass evidence ではない。経路Aで wire/export product code を変更しなくても、wire/export lanes は strict validation・runner non-change の非回帰 evidence として実行または NotRun+理由を記録する。

## impl-s3 canonical lanes

impl-s3 worker slice の必須 canonical laneは `mise run fmt-check`、`mise run check ruviform-plugin-host`、`mise run lint ruviform-plugin-host`、`mise run test ruviform-plugin-host`、`mise run test-rt` である。`mise run test ruviform-plugin-host` では `l1_proxy_e2e` / `l1_delivery_budget_e2e` 非回帰を確認し、package laneが integration testを実行しない構成なら focused mise runまたは NotRun/構成証拠を記録する。実行していない laneを Passと書かない。

## Deferred positive verification requirements

以下は後続 slice の requirement であり、`impl-s2` では NotRun と明記する。

### impl-s2 wire/shm migration decision implementation（完了済み・経路A）

- host-owned completion/placement metadata 十分性が deterministic test と data-flow evidence で確認され、wire v13/shm layout/runner read/write 非変更が確定した。
- strict validation、malformed/unknown capability rejection、single-latest-version policy は既存 codec/runner contract testで非回帰する。
- positive output/copy data plane、public opt-in、capability/attestation、real ABI oracle は impl-s2 の完了条件に含めない。

### impl-s3 positive data plane

- frame-addressable output ring、reader staging/transpose、RT output copy `[t-L,t-L+n)`。
- 複数 input block の slice 連結、overwrite safety、late completion invalidation、ring wraparound、strict ordering、defined fallback。
- RT no-alloc/no-block/bounded copy/backpressure/drop/pass-through semantics が legacy を弱めない。

### impl-s4 bridge/render/PDC/attestation integration（implemented in this slice）

- production bridge attach への opt-in 伝搬、consumer-visible support matrix、host-authoritative resource budget、fallback provenanceを実装した。
- render compile planの fixed `total_latency` が node/publication latencyと一致することを integration testで固定した。
- exact plugin/instance/provenance/evidence/geometry/budget scopeを持つ `RuntimeVerified` だけが positive projectionになりうる。宣言、offline rf#1071 `Verified`、implementation availability、attach success、test-worker successは昇格しない。impl-s4 の test worker provenance不足は positive projectionではない。
- capability rowは `Declared` に留める。positive runtime pass/tiny-edge independent oracle/real ABI evidenceがない間は `Verified` を発行しない。

### impl-s5 production real ABI tiny-edge oracle（implemented in this slice）

- 正規 VST3/CLAP ABI test plugin、real cdylib、`l1-runner`、production bridge attach、typed graph を通し、live transport independent click law を検証する。
- case matrix: `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255`, positive control `W128/B100`。activation/endpoint/compiler `max_frames` を `W` に揃え、measurement physical split は `B` frames + `W-B` frames とする。
- warmup `Substituted(LatencyWarmup)` を除外し、`Observed` production `ProcessOutcomeReport` のみを split evidence に使う。
- `SubmitDropped`、fallback、pass-through、result failure、outcome loss、report overflow、endpoint error、receipt loss zero を必須とする。
- click oracle は host/runner の自己申告ではなく independent click law に基づく外部 oracle とする。observed click は sink PCM の stereo一致 0.5 impulse だけである。
- positive control が Fail の ABI では tiny-edge row を Pass にしない。VST3/CLAP の verdict、artifact identity、raw log は cross-ABI 転用しない。
- machine-readable row schema `rf1206.real-abi-row.v1` を `--nocapture` canonical logへ出力し、physical rows、provenance、independent/observed click frame、warmup exclusion、counters、fixture/runner hash、base/head SHA、verdict、failure detail を残す。
- rf#1217 dynamic interior scheduled transport oracle は別 evidence slice であり、impl-s5 static oracle の代替・弱体化ではない。fixed outer callback内の atomic `Stop+Seek+Play`、row schema `rf1217.dynamic-transport-row.v1`、reproduction verdict、exit statusと product verdictの分離は `docs/test-specs/rf1217-dynamic-transport-oracle.md` を正本とする。
- offline render oracle は本 slice の完了条件に引き上げず、後続 evidence slice で検証する。

### impl-s5b deterministic hardening（deferred）

- RT/negative/property/model verification。
- sustained tiny blocks、alternating `1/(M-1)`、budget exhaustion、child stall、late completion、ring wraparound、submit channel full、reader lag。
- completion ordering/ring reuse/generation/cutoff/sequence monotonicity。

### impl-s6 consumer migration（deferred）

- Synvelis pin 更新、TIM-03 S1 の Unsupported cells 再判定、consumer evidence 更新は ruviform 側だけで完了させない。real ABI/formal/offline evidence の後に実施する。

## Pass laundering prohibition

fake/headless/test-worker/mock success、fallback/pass-through/late completion/budget exhaustion、host/runner 自己申告、capability declaration を positive runtime Pass や `Verified` attestation に昇格してはならない。実行していない lane/test/oracle は `NotRun`、環境原因は `InfrastructureFailure`、契約上対象外は `Unsupported`/`NotApplicable` として区別する。
