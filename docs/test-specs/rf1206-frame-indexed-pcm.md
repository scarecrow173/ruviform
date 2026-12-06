---
id: "TSPEC-RqP6mKiHI5UyCsGe2ERMAA"
type: "test-spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM v1 impl-s0/impl-s1/impl-s2 テスト仕様"
created: "2026-12-06"
updated: "2026-12-06"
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

# rf#1206 frame-indexed PCM v1 impl-s0/impl-s1/impl-s2 テスト仕様

> 本書は `impl-s0` の fail-closed/negative/non-regression test、`impl-s1` の host-internal metadata plane test、`impl-s2` の wire/shm/runner migration decision（経路A）test、および後続 slice へ渡す positive/RT/formal/real ABI verification requirement を分離する。実行していない検証を Pass と書かない。

## Purpose

`docs/specs/rf1206-frame-indexed-pcm.md` の contract freeze が、legacy default を変えず、positive delivery を誤って有効化せず、capability/attestation が `Verified` を発行しないことを検証する。`impl-s1` では crate-internal metadata plane の stream cursor、seq demotion、submit/completion state、generation/cutoff、budget exhaustion、RT no-allocation boundary、output-copy 非切替を deterministic test で固定する。`impl-s2` では経路A（host-owned metadata 十分）の根拠として、wire v13/shm layout 非変更、reader/registry retrieval path、bounded retention、strict validation 非回帰を固定する。positive frame-indexed output/copy data plane、real ABI oracle は本 slice の Pass 対象ではない。

## impl-s0 で必須の scaffold/negative/non-regression tests

### plugin-core

- `frame_indexed_pcm_contract_identity_and_default_are_explicit`
  - `l1.frame_indexed_pcm.v1` の exact identity、legacy default、identity 非同一を固定する。
- `frame_indexed_pcm_budget_algebra_is_bounded`
  - `D=B+1`、`L=B×M`、`C=L+M=D×M`、`max_inflight_blocks=D`、sample/tag/metadata/worst-case bytes を代表値で検証する。
- `frame_indexed_pcm_budget_rejects_invalid_inputs`
  - `min_frames=0`、zero lookahead、zero channels、wire channel cap 超過を fail-closed rejection とする。

### plugin-host

- `prepare_endpoint_with_options_fail_closes_frame_indexed_pcm_v1`
  - `EndpointAttachOptions::frame_indexed_pcm_v1()` が `Err(HostError::Unsupported)` を返す。
  - rejection 後に legacy/default attach が成功し、endpoint leg を poisoned/checked-out のまま残さない。
  - `EndpointAttachOptions::default()` と explicit legacy が既存 latency/bounds semantics を維持する。
- 既存 endpoint/proxy contract tests は変更しない。特に `l1_proxy_e2e.rs`、delivery budget tests、RT leg tests の oracle を弱めない。

### audio-plugin-bridge

- `frame_indexed_attach_is_fail_closed_and_never_offline_verified`
  - `attach_with_options(..., AttachOptions::frame_indexed_pcm_v1())` が `AttachError::Host(HostError::Unsupported)` を返す。
  - その後 legacy attach が成功し、rf#1071 baseline の no-attestation projection が `OfflineRenderSupport::Unknown` のままである。
- `frame_indexed_attestation_scaffold_cannot_construct_verified`
  - `FrameIndexedPcmAttestation` が `L1FrameIndexedPcmV1` scope identity を返し、`Declared`/`Unsupported`/`NotRun` 以外に positive projection を持たない。
  - 空 detail を fail-closed に拒否する。
- `frame_indexed_pcm_v1_is_declared_but_never_positive_in_impl_s0`
  - L1 capability row は `contract=Declared`、`positive_delivery=Unsupported`、`attestation=Unavailable`。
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
  - metadata mode は crate-internal explicit seam からのみ有効化でき、production attach は `Disabled` のままである。public latency value は変わらない。
- `prepare_endpoint_with_options_fail_closes_frame_indexed_pcm_v1`
  - impl-s0 の public fail-closed test を維持し、legacy/default attach では metadata mode が accidental activation されないことも固定する。
- `frame_indexed_metadata_mode_does_not_switch_output_copy_path`
  - metadata mode active でも current-window copy、output bytes、pass-through history、ProcessOutcome provenance が legacy path と一致する。これは positive success test ではなく未切替 boundary test である。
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

- `frame_indexed_metadata_mode_does_not_switch_output_copy_path`
  - metadata table propagation後も current-window copy、output bytes、pass-through history、latency_frames、ProcessOutcome provenance を positive output data plane へ切り替えていないことを固定する。
- `prepare_endpoint_with_options_fail_closes_frame_indexed_pcm_v1`
  - public opt-in が引き続き `Err(HostError::Unsupported)` であり、legacy/default attach が成功することを既存 test の非回帰で示す。lease 外の `endpoint.rs`/`composite.rs` は変更しない。
- `rt_frame_indexed_metadata_process_no_alloc`
  - shared table backing の RT process が heap allocation を追加しないことを固定する。blocking lock、shm access、unbounded scan を RT path に導入しない。

## Non-regression lanes required for this slice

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

### impl-s4 bridge/render/PDC/attestation integration

- PluginNode/endpoint attach への opt-in 伝搬、consumer-visible support matrix、resource budget、fallback provenance。
- live graph latency publication と offline render fixed `total_latency` subtract の一致 gate。
- positive runtime pass がない間は `Verified` を発行しない。

### impl-s5 deterministic hardening

- RT/negative/property/model verification。
- sustained tiny blocks、alternating `1/(M-1)`、budget exhaustion、child stall、late completion、ring wraparound、submit channel full、reader lag。
- completion ordering/ring reuse/generation/cutoff/sequence monotonicity。

### impl-s6 real ABI oracle

- 正規 VST3/CLAP ABI test plugin で live/scheduled transport independent click law を検証する。
- case matrix: `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255`, positive control `W128/B100`。
- warmup `Substituted(LatencyWarmup)` を除外し、`Observed` production `ProcessOutcomeReport` のみを split evidence に使う。
- `SubmitDropped`、fallback、pass-through、result failure、outcome loss、receipt loss zero を必須とする。
- click oracle は host/runner の自己申告ではなく independent click law に基づく外部 oracle とする。
- offline render oracle も検証し、VST3/CLAP 両 ABI で個別に Pass を記録する。一方の ABI の Pass を他方へ転用しない。

## Pass laundering prohibition

fake/headless/test-worker/mock success、fallback/pass-through/late completion/budget exhaustion、host/runner 自己申告、capability declaration を positive runtime Pass や `Verified` attestation に昇格してはならない。実行していない lane/test/oracle は `NotRun`、環境原因は `InfrastructureFailure`、契約上対象外は `Unsupported`/`NotApplicable` として区別する。
