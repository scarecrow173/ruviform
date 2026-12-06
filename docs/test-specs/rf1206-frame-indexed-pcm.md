---
id: "TSPEC-RqP6mKiHI5UyCsGe2ERMAA"
type: "test-spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM v1 impl-s0 fail-closed scaffold テスト仕様"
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

# rf#1206 frame-indexed PCM v1 impl-s0 fail-closed scaffold テスト仕様

> 本書は `impl-s0` で実行する fail-closed/negative/non-regression test と、後続 slice へ渡す positive/RT/formal/real ABI verification requirement を分離する。実行していない検証を Pass と書かない。

## Purpose

`docs/specs/rf1206-frame-indexed-pcm.md` の contract freeze が、legacy default を変えず、positive delivery を誤って有効化せず、capability/attestation が `Verified` を発行しないことを検証する。positive frame-indexed data plane、wire/shm migration、real ABI oracle は本 slice の Pass 対象ではない。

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

以下は後続 slice の requirement であり、impl-s0 では NotRun と明記する。

### impl-s1 metadata plane

- contiguous valid production call から absolute stream start frame と length が構成される。
- block seq は ordering/correlation metadata であり、時間座標の正本ではない。
- reactivation generation、cutoff、max_inflight_blocks、budget exhaustion が strict に分離される。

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
