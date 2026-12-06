---
id: "SPEC-mCFvdoXhkWkD95ESwRuuu1"
type: "spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM delivery contract v1（impl-s0 freeze）"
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
  depends-on:
    - "docs/specs/plugin-l1-out-of-process.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/specs/plugin-l1-out-of-process.md"
    - "docs/test-specs/plugin-l1-proxy-contract-tests.md"
  refines: []
  refined-by: []
  derives-from:
    - "docs/designs/rf1206-sub-max-frames-positive-split.md"
  derived-by: []
  verifies: []
  verified-by:
    - "docs/test-specs/rf1206-frame-indexed-pcm.md"
  references: []
  defers: []
  deferred-by: []
---

# rf#1206 frame-indexed PCM delivery contract v1（impl-s0 freeze）

> 本書は implementation slice `impl-s0` で freeze された authoritative contract/API である。`impl-s1` では host 内部の stream-frame coordinate / metadata / budget plane を crate-internal gate 付きで実装し、`impl-s2` では wire/shm/runner migration decision を経路A（host-owned metadata 十分・wire v13/shm layout 非変更）として確定した。positive output/copy data plane、bridge/attestation integration、real ABI oracle、consumer migration は実装済みとして扱わない。実行していない Runtime/Formal/real ABI 検証を Pass とみなしてはならない。

## Purpose

out-of-process L1 PCM delivery に、opt-in/versioned な frame-indexed contract `l1.frame_indexed_pcm.v1` を定義する。目的は、sub-`max_frames` positive split（例: `W128/B1`, `W128/B127`）を、physical process-call ordinal ではなく audio stream frame の座標で表現し、fixed frame latency と output placement を consumer-visible に一致させることである。

本 slice では authoritative contract、resource algebra、Rust API 形状、fail-closed validation を固定する。positive delivery path は未接続であり、opt-in 要求は defined `Unsupported` rejection でなければならない。

## Implementation status

- `impl-s0`: contract identity、budget algebra、Rust scaffold、public fail-closed boundary を freeze 済み。
- `impl-s1`: `ruviform-plugin-host` 内部に crate-internal explicit gate 付きの metadata plane を実装済み。host/L1 endpoint は activation/reactivation generation ごとの stream frame cursor、bounded submit/completion metadata、generation/cutoff state、slot busy/submit channel full の submit-drop disposition を所有する。wire seq は ordering/correlation key に限定し、stream start frame の導出には使わない。
- `impl-s1` の metadata storage は direct-indexed fixed-depth (`D`) entry であり、RT path で heap allocation、HashMap/BTreeMap、unbounded scan、shm access、blocking lock を追加しない。entry サイズは impl-s0 budget `40 bytes/entry` を超えないことを compile-time assertion で固定する。ring reuse で上書きされた直前 occupant の completion classification だけは entry 内の bounded state として保持し、late completion と未観測を区別できるようにする。
- `impl-s2`: 経路Aを確定し、RT leg が書く per-submit metadata と non-RT reader/registry が seq で retrieval する host-owned shared atomic table を単一の authoritative copy として接続した。table allocation は leg mint 時の non-RT setup、RT path は bounded indexed atomic write/read に限定する。submit metadata は doorbell seq が submit channel へ入る前に publish され、slot overwrite は旧 seq tag を先に withdraw して fail-closed にする。`Submit`/`BlockIn`/`BlockDone` payload、shm slot layout、runner read/write は変更しない。
- public production attach、capability matrix、bridge attach、attestation から frame-indexed positive support は有効化していない。`PluginHost::prepare_endpoint_with_options(..., EndpointAttachOptions::frame_indexed_pcm_v1())` は引き続き `Err(HostError::Unsupported)` であり、`Verified` は存在しない。
- output copy、current-window placement、public latency publication、ProcessOutcome provenance、wire v13 payload、shm layout、runner/child protocol は `impl-s2` でも未切替である。metadata plane と reader retrieval path は後続 output/copy 切替の内部座標・相関・budget 基盤であり、positive runtime evidence ではない。

## Contract identity and compatibility

- contract identity は exact string `l1.frame_indexed_pcm.v1` とする。Rust では `ruviform_plugin_core::L1_FRAME_INDEXED_PCM_V1_CONTRACT` が正本である。
- 既存 default contract は `l1.block_count_pcm.legacy` と呼び、`L1PcmDeliveryContract::LegacyBlockCount` で表す。legacy は block-count completion horizon/current-window copy のまま維持し、意味を拡張しない。
- `L1PcmDeliveryContract::FrameIndexedPcmV1` は明示 opt-in でのみ選択できる。legacy default を暗黙 upgrade してはならない。
- `OfflineRenderSupport` だけの flag ではない。live/scheduled transport を含む PCM delivery contract として、L1 endpoint attach の座標契約を定める。
- impl-s2 確定後も wire/shm payload layout、wire version、runner read/write、current-window copy、block-count horizon は変更しない。`WIRE_VERSION` は v13 のままである。

## Coordinate ownership and stream cursor

- stream-frame coordinate の owner は L1 endpoint/host 側である。consumer、bridge、runner、child plugin が独立に invariant を再計算してはならない。
- 基準は transport musical position ではなく audio stream frame である。stream frame cursor `S` は activation または reactivation generation ごとに 0 から始まる。
- valid production call は、activation 済み `ProcessConfig` に対して `min_frames <= n <= max_frames`、かつ contract が要求する channel/bus shape を満たす正長 call である。
- contiguous valid production call は、前回 valid production call の終端 frame に一致する stream start frame を持つ call である。長さ `n` の valid production call は half-open input span `[S, S+n)` を消費し、cursor を `S+n` へ進める。
- zero-length production call、non-contiguous span、contract violation、activation generation mismatch は positive frame-indexed production ではない。黙って legacy horizon に再量子化せず、defined fallback/violation として扱う。
- reactivation は新しい generation を持つ。旧 generation の completion、ring content、cutoff は新 generation の positive evidence に昇格しない。
- 複数 input block の slice を output call で連結できることは contract 上必要だが、本 slice では実装しない。

## Fixed frame latency and output placement

- fixed frame latency は `L = lookahead_blocks × activated max_frames` とする。variable frame latency へ緩和しない。
- input stream frame `x` の plugin output は output stream frame `x + L` に配置される。half-open input span `[S,S+n)` に対応する plugin output は `[S+L,S+L+n)` から読む。
- output call `[t,t+n)` が要求する source span は `[t-L,t-L+n)` である。この span の frame validity がすべて揃った場合のみ positive `Observed` production output とする。
- 未完了、late completion、cutoff、invalid frame、budget exhaustion、submit failure、child stall、reader lag が混ざる frame は positive output に昇格しない。pass-through、直前 output、無音、または defined fallback outcome として provenance を残す。
- live graph latency publication と offline render fixed `total_latency` subtraction は同じ `L` を使わなければならない。不一致を consumer 側で補正してはならない。

## Opt-in surface and fail-closed implementation boundary

- opt-in surface は endpoint attach options と bridge attach options の additive pair とする。
  - host: `EndpointAttachOptions::{legacy,frame_indexed_pcm_v1,new}` と `PluginHost::prepare_endpoint_with_options`
  - bridge: `AttachOptions::{legacy,frame_indexed_pcm_v1}`、`attach_with_options`、`attach_with_offline_attestation_and_options`
- `EndpointAttachOptions::default()` は legacy であり、既存 `prepare_endpoint`、`attach`、`attach_with_offline_attestation` は legacy と bit-compatible でなければならない。
- impl-s0 では frame-indexed opt-in を positive path に接続しない。host endpoint attach は `Err(HostError::Unsupported)`、bridge attach は `AttachError::Host(HostError::Unsupported)` を返す。
- 上記 rejection は endpoint leg checkout や host/bridge state mutation の前に行う。黙って legacy へ降格しない、部分的に有効化しない、support/capability を positive と報告しない。
- scaffold は RT path に入れない。compile-time/attach-time の metadata 参照に留め、RT allocation、blocking lock、shm access、unbounded scan、追加 copy を導入しない。

## Resource algebra and bounded budget

定義:

- `M = activated max_frames`
- `m = activated min_frames`
- `B = lookahead_blocks`
- `D = B + 1`（既存 L1 shm slot depth）
- `L = B × M`（fixed frame latency）
- `C = L + M = D × M`（frame-addressable output ring capacity）
- `H = activation output channels`（wire 上界 `WIRE_MAX_CHANNELS` 以内）

frame-indexed v1 では `1 <= m <= M <= WIRE_MAX_FRAMES`、`1 <= B < WIRE_MAX_ELEMENTS`、`1 <= H <= WIRE_MAX_CHANNELS` を要求する。`m = 0` は stream cursor を進めないため contract violation として拒否する。

resource budget:

- `max_inflight_blocks = D`。既存 shm slot strict alternation/reuse horizon を超える split density は持たない。
- output ring capacity `C = D × M` frames。これは最大長 output call の source span `[t-L,t-L+M)` と、その output call までに投入済みとなり得る最新 input frame を同時に保持する worst-case span である。
- sample bytes `C × H × 4`。
- frame validity tags は保守的に frame ごと 8 bytes とし、`C × 8` bytes。
- host-owned completion metadata は block ごと 40 bytes（wire seq 8 + absolute stream start 8 + frame length 4 + generation 4 + cutoff/state 4 + alignment/padding 4）とし、`D × 40` bytes。
- worst-case total は `(D × M × H × 4) + (D × M × 8) + (D × 40)` bytes。Rust scaffold は `FrameIndexedPcmBudget::{ring_sample_bytes,frame_validity_bytes,completion_metadata_bytes,worst_case_bytes}` で同じ代数を公開する。

代表値:

| activation | B | H | L frames | C frames | max inflight | worst-case bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `m=1,M=128` | 2 | 2 | 256 | 384 | 3 | 6,264 |
| `m=1,M=8192` | 64 | 2 | 524,288 | 532,480 | 65 | 8,522,280 |

target tiny-edge shapes `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255` と positive control `W128/B100` は positive runtime 受入の対象から外さない。ただし sustained tiny block は無制限に保証せず、`max_inflight_blocks = D` を超える圧力は defined budget exhaustion fallback とする。budget exhaustion を positive success と混同しない。

## Wire/shm policy decision

impl-s2 の確定: **経路A — host-owned completion/placement metadata は target scope の wire/shm 境界要件を満たす。wire v13 payload、wire version、capability assigned mask、shm header/slot layout、runner read/write は変更しない。** frame-addressable output ring `C = D × M` は host-owned memory の設計要件であり、shared-memory segment layout の変更ではない。

evidence matrix:

| 観点 | 確認結果 | 判断 |
| --- | --- | --- |
| coordinate ownership | contract owner は L1 endpoint/host。host は submit 時点で `(seq, generation, stream_start_frame, frame_length, violation, submit state)` を所有できる | child/runner authority は不要 |
| data flow | host `RtLeg` は doorbell submit 前に placement metadata を fixed-depth table へ publish できる。reader/registry は completion/copy 時点で同じ table を exact seq で retrieval できる | wire payload拡張なしで impl-s3 の retrieval path を構成可能 |
| metadata retention | strict alternation は slot `seq % D` の前 occupant completion 観測まで reuse を禁止する。reader が completion を処理する時点では同 slot metadata はまだ overwrite されず、RtLeg-side drain でも completion 観測と同じ horizon で参照できる | in-flight/awaiting transpose retention は depth `D` で十分 |
| resource algebra | `max_inflight_blocks = D`、completion metadata `D × 40` を維持する。shared table entry は compile-time assertionで 40 bytes 以内、direct indexed、preallocated | budget algebra の緩和なし |
| RT/non-RT責務 | table allocation は leg mint/instance setup の non-RT operation。RT process は bounded atomic indexed update/read のみで、heap allocation、blocking lock、shm access、unbounded scanを追加しない | RT 保護と両立 |
| runner/child責務 | runner は従来どおり contiguous block-local PCM を read/process/write するだけで、absolute stream frameやring offsetを解釈しない | runner read/write 変更不要 |
| strict validation | seq echo、activated bounds、slot depth/layout、unknown capability、malformed payload の既存 fail-closed validation は変更しない | validation weakning なし |
| legacy/default | legacy contract は同じ binary/wire revision で default のまま。output bytes、latency、provenance、pass-through、counter semantics を変えない | 非回帰要件と整合 |

経路B（wire v14/frame-addressable shm migration）を排除した根拠:

- child/runner が shm ring へ直接書かなければ RT 保証または overwrite safety を満たせない invariant violation は確認されなかった。overwrite safety は host-side strict alternation と host-owned output ring設計で評価でき、shm slot ring 自体を frame-addressable にする必要はない。
- host が completion seq から placement を復元することは generation/cutoff/reuse/ordering race により原理的に不可能ではない。depth `D` の exact-seq table、slot reuse gate、publication orderingで fail-closed に復元できる。
- frame-indexed contract negotiation は public opt-in fail-closedのままであり、child mechanism capability を positive support として必要としない。unknown/unassigned capability rejectionは既存 wire validationが担う。
- fixed frame latency `L = B × M` と frame-addressable placement は host-owned memory algebraで両立し、shm layout変更を必要としない。

impl-s2 で接続した host-internal mechanism は、wire/shm payloadへ出ない sequence/placement metadata propagation に限定する。`seq` は引き続き ordering/correlation keyであり、absolute stream frameの正本ではない。reader側 retrieval は impl-s3 の staging/transposeが使う内部準備であり、本 slice で output bytes/copy placement を positive frame-indexed delivery へ切り替えない。

この決定は layout migration が永久に不要という意味ではない。後続 slice で host-owned staging/reader transposeでは contract invariantを満たせない具体的 evidence が確認された場合は、single-latest-version policyに従って wire version bumpと fail-closed decode を別途設計する。旧 revision 共存 decode、translation、fallback、version negotiation は新設しない。

## Fallback provenance and positive evidence separation

positive success として扱ってはならないもの:

- `SubmitDropped`、submit channel full
- pass-through、silence substitution、latency warmup substitution
- late completion、cutoff、stale generation
- budget exhaustion、reader lag、child stall
- result failure、outcome loss、receipt loss
- non-contiguous stream、contract violation、unrepresentable block

これらは consumer-visible report/provenance で区別し、`Observed` production output や positive test evidence に昇格しない。fallback 件数ゼロを要求する runtime oracle では、いかなる fallback も Pass evidence に使わない。

## Capability and attestation scope

- consumer-visible capability matrix は `contract = Declared`、`positive_delivery = Unsupported`、`attestation = Unavailable` を区別する。impl-s0 で `Verified` は存在しない。
- 新規 attestation scope identity は `L1FrameIndexedPcmV1` とする。rf#1071 baseline `OfflineRenderSupport` scope を silent expansion しない。
- impl-s0 の `FrameIndexedPcmAttestation` は `Declared`/`NotRun`/`Unsupported`/`Failed` のみを表現し、`Verified` constructor や `OfflineRenderSupport::Verified` への projection を持たない。
- positive runtime Pass、real ABI oracle、offline render oracle が揃うまで `Verified` を発行しない。

## Positive scope exclusions and non-regression invariants

- legacy default contract、negative split/head-clamp legacy 経路、rf#1071 baseline Verified scope、`callback_chunk_128_probe` negative assertion、既存 outcome schema は変更しない。
- negative split/head-clamp、unrepresentable block、fallback outcome、non-contiguous stream、contract violation は positive scope 外である。
- 既存 consumer に workaround を要求しない。consumer 側で click をずらす、split を再量子化する、Unsupported cell を positive 化する、 invariant を再計算することを契約にしない。
- ruviform#318 の sample-accurate control delivery 本体は対象外。frame-indexed PCM coordinate ownership は audio stream frame cursor に閉じ、将来の sample-accurate control coordinate が同じ所有権を暗黙共有しないよう、control delivery は別 contract/version で定義する。

## Runtime/real ABI acceptance requirements deferred to later slices

positive runtime 受入では少なくとも `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255`, `W128/B100` を independent click law で検証する。warmup `Substituted(LatencyWarmup)` を除外し、`Observed` production `ProcessOutcomeReport` のみを evidence に使う。`SubmitDropped`、fallback、pass-through、result failure、outcome loss、receipt loss は zero を必須とする。VST3/CLAP 両 ABI で個別に Pass を記録する。impl-s0 はこれを実行しない。
