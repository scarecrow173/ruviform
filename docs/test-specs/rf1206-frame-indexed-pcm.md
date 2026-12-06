---
id: "TSPEC-RqP6mKiHI5UyCsGe2ERMAA"
type: "test-spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM v1 impl-s0/impl-s1 テスト仕様"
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

# rf#1206 frame-indexed PCM v1 impl-s0/impl-s1 テスト仕様

> 本書は `impl-s0` の fail-closed/negative/non-regression test、`impl-s1` で実行する host-internal metadata plane test、および後続 slice へ渡す positive/RT/formal/real ABI verification requirement を分離する。実行していない検証を Pass と書かない。

## Purpose

`docs/specs/rf1206-frame-indexed-pcm.md` の contract freeze が、legacy default を変えず、positive delivery を誤って有効化せず、capability/attestation が `Verified` を発行しないことを検証する。`impl-s1` では crate-internal metadata plane の stream cursor、seq demotion、submit/completion state、generation/cutoff、budget exhaustion、RT no-allocation boundary、output-copy 非切替を deterministic test で固定する。positive frame-indexed output/copy data plane、wire/shm migration、real ABI oracle は本 slice の Pass 対象ではない。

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
- `mise run check ruviform-audio-plugin-bridge`
- `mise run lint ruviform-audio-plugin-bridge`
- `mise run test ruviform-audio-plugin-bridge`
- `mise run test-rt`
- `mise run test-ci-daily`
- `mise run test-ci-tracker`

`mise run test-rt` は scaffold が RT path を変更しないことの非回帰証拠であり、frame-indexed positive data plane の Pass evidence ではない。`test-ci-daily`/`test-ci-tracker` は workflow/CI contract 面の非回帰として記録する。

## Deferred positive verification requirements

以下は後続 slice の requirement であり、`impl-s1` では NotRun と明記する。

### impl-s2 wire/shm migration decision implementation

- host metadata 十分性が実装で確認されるか、必要な wire v14/capability/payload version/frame-addressable shm layout が実装される。
- strict validation、malformed/unknown capability rejection、single-latest-version policy が維持される。
- wire payload 非変更を選ぶ場合は、その根拠が実行可能検証で確認される。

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
