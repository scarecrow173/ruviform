---
id: "SPEC-mCFvdoXhkWkD95ESwRuuu1"
type: "spec"
status: "proposed"
title: "rf#1206 frame-indexed PCM delivery contract v1（impl-s5 production real ABI oracle）"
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

# rf#1206 frame-indexed PCM delivery contract v1（impl-s5 production real ABI oracle）

> 本書は rf#1206 の authoritative contract/API である。`impl-s0` は contract freeze、`impl-s1` は host 内部 metadata plane、`impl-s2` は経路A（host-owned metadata 十分・wire v13/shm layout 非変更）、`impl-s3` は crate-internal positive output/copy core、`impl-s4` は public opt-in propagation・consumer-visible budget/capability・attestation seam・render/PDC latency consistency・fallback provenance integration を実装した。impl-s5 の production real ABI tiny-edge oracle は VST3/CLAP で実施済みだが、deterministic hardening 全量、formal verification、offline render oracle、consumer migration は実装済みとして扱わない。実行していない Runtime/Formal/offline 検証を Pass とみなしてはならない。

## Purpose

out-of-process L1 PCM delivery に、opt-in/versioned な frame-indexed contract `l1.frame_indexed_pcm.v1` を定義する。目的は、sub-`max_frames` positive split（例: `W128/B1`, `W128/B127`）を、physical process-call ordinal ではなく audio stream frame の座標で表現し、fixed frame latency と output placement を consumer-visible に一致させることである。

impl-s0 では authoritative contract、resource algebra、Rust API 形状、fail-closed validation を固定した。impl-s4 では explicit public opt-in を L1 audio endpoint の positive path へ接続した。impl-s5 の real ABI oracle Pass は重要な runtime evidence input であるが、RuntimeVerified attestation issuance、consumer migration readiness、`Verified` capability を意味しない。

## Implementation status

- `impl-s0`: contract identity、budget algebra、Rust scaffold、public fail-closed boundary を freeze 済み。
- `impl-s1`: `ruviform-plugin-host` 内部に crate-internal explicit gate 付きの metadata plane を実装済み。host/L1 endpoint は activation/reactivation generation ごとの stream frame cursor、bounded submit/completion metadata、generation/cutoff state、slot busy/submit channel full の submit-drop disposition を所有する。wire seq は ordering/correlation key に限定し、stream start frame の導出には使わない。
- `impl-s1` の metadata storage は direct-indexed fixed-depth (`D`) entry であり、RT path で heap allocation、HashMap/BTreeMap、unbounded scan、shm access、blocking lock を追加しない。entry サイズは impl-s0 budget `40 bytes/entry` を超えないことを compile-time assertion で固定する。ring reuse で上書きされた直前 occupant の completion classification だけは entry 内の bounded state として保持し、late completion と未観測を区別できるようにする。
- `impl-s2`: 経路Aを確定し、RT leg が書く per-submit metadata と non-RT reader/registry が seq で retrieval する host-owned shared atomic table を単一の authoritative copy として接続した。table allocation は leg mint 時の non-RT setup、RT path は bounded indexed atomic write/read に限定する。submit metadata は doorbell seq が submit channel へ入る前に publish され、slot overwrite は旧 seq tag を先に withdraw して fail-closed にする。`Submit`/`BlockIn`/`BlockDone` payload、shm slot layout、runner read/write は変更しない。
- `impl-s4`: public production opt-in は coherent な L1 audio endpoint で positive mode を選択できる。capability matrix、bridge surface、attestation は implementation/scope を区別し、どれも自動 `Verified` ではない。
- `impl-s5`: production real cdylib、`l1-runner`、bridge attach、typed graph を通る VST3/CLAP tiny-edge oracle matrix を実装し、canonical lane `mise run test-l1-real-plugin` で 7+7 case を検証する。machine-readable row schema は `rf1206.real-abi-row.v1`、証跡 root は `evidence/rf1206/real-abi-oracle/2026-12-07/` とする。この oracle Pass は production defect absence の evidence input であり、attestation mint、capability `Verified`、offline render oracle、deterministic/formal hardening ではない。
- `impl-s3`: crate-internal explicit gate が有効な場合に限り、host-owned frame-addressable output ring、reader-side staging/transpose、RT output copy `[t-L,t-L+n)` を接続した。legacy/disabled mode の output bytes、current-window copy、latency publication、ProcessOutcome provenance、wire v13 payload、shm layout、runner/child protocol は未切替である。crate-internal deterministic positive testは runtime Pass、real ABI Pass、`Verified` attestation ではない。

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

## Opt-in surface and implementation boundary

- opt-in surface は endpoint attach options と bridge attach options の additive pair とする。
  - host: `EndpointAttachOptions::{legacy,frame_indexed_pcm_v1,new}` と `PluginHost::prepare_endpoint_with_options`
  - bridge: `AttachOptions::{legacy,frame_indexed_pcm_v1}`、`attach_with_options`、`attach_with_offline_attestation_and_options`
- `EndpointAttachOptions::default()` は legacy であり、既存 `prepare_endpoint`、`attach`、`attach_with_offline_attestation` は legacy と bit-compatible でなければならない。
- impl-s4 では frame-indexed opt-inを、activated geometry が finite budget を構成する L1 out-of-process audio endpoint に限り positive path へ接続する。L0、video、未知の将来 contract、`min_frames=0` や host latency/budget invariantに矛盾する activation geometry は defined rejection とする。
- route/contract 不適合の rejection は endpoint leg checkout や host/bridge state mutation の前に行う。黙って legacy へ降格しない、部分的に有効化しない、support/capability を positive verified と報告しない。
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

impl-s2 で接続した host-internal mechanism は、wire/shm payloadへ出ない sequence/placement metadata propagation に限定する。`seq` は引き続き ordering/correlation keyであり、absolute stream frameの正本ではない。impl-s3 の reader staging/transpose はこの retrieval path を使うが、child/runner から placement を読まない。

この決定は layout migration が永久に不要という意味ではない。後続 slice で host-owned staging/reader transposeでは contract invariantを満たせない具体的 evidence が確認された場合は、single-latest-version policyに従って wire version bumpと fail-closed decode を別途設計する。旧 revision 共存 decode、translation、fallback、version negotiation は新設しない。


## impl-s3 crate-internal positive data plane core

impl-s3 の有効化境界は crate-internal explicit gate のみである。production/default attach は `FrameMetadataMode::Disabled` のままで、public `EndpointAttachOptions::frame_indexed_pcm_v1()`、bridge attach、capability matrix、attestation は positive support を示さない。internal positive mode を持たない endpoint では legacy current-window copy と同一の output bytes、pass-through history、provenance、drop/fallback 条件を維持する。

positive mode の full-duplex stream では、valid production input span `[S,S+n)` に対応する output span も host-owned stream cursor 上の `[S,S+n)` とする。RT output copy は block ordinal ではなく source span `[S-L,S-L+n)` を読む。`S` は activation/reactivation generation ごとの audio stream frame であり、transport musical position や consumer-provided position ではない。

host-owned output ring の logical capacity は `C = D × M` であり、absolute source frame modulo `C` で direct-indexed される。reader thread が単一 writer として、validated contiguous child output block を host-authored `(stream_start_frame, frame_length, generation)` に従って transpose する。writer は bounded overwrite scan、sample plane write、その後の per-frame provisional `Release` tag publication の順に行う。ring tag は absolute frame identityと completion-validation bit を encode し、RT ordering horizon が contributor completion を `Completed` に分類した span だけを validated tag へ promote する。RT reader は exact `Acquire` tag match と validated state の両方を要求する。partial transpose、absent/stale/mixed/provisional tag は positive outputにせず、span 全体を defined fallback へ落とす。ring の sample storage は conservative に `WIRE_MAX_CHANNELS` stride で non-RT allocate する。これは freeze algebra の logical capacity `C` と channel budget `H` を緩めるものではなく、activation channel countを wire config が直接保持しないための finite implementation upper bound `C × WIRE_MAX_CHANNELS × 4` bytes である。RT lazy allocation は行わない。

reused/stale generation、cutoff、production violation、submit drop、slot seq mismatch、child-reported frame/channel shape mismatch、reader lag、overwrite conflict は transpose/publish しない。reader は completion ordering classification より先に contiguous output を transpose し得るため、後に late と分類される block が provisional occupant として残ることはある。しかし pending/held/late completion の tag は validated へ promote せず、late/result failure は strict ordering drain が exact frame span を invalidate する。したがってこれらの contributor data はどの output source windowでも positive copy を満たさない。ring tag は wraparound後の newer occupant が存在する位置への stale/duplicate write を拒否する。natural wraparound replacement だけが上書きであり、`C = L + M` の代数により現行 output source window の frame を新規 writer が上書きしない。reactivationでは staging/ring lifetimeを新 generationへ結び付け、旧 generationの内容を引き継がない。

RT positive copy は output frame/channel 数と activated bounds に bounded な direct indexed copyであり、heap allocation、blocking lock、shm access、pipe access、unbounded scanを行わない。warmup source span は `Substituted(LatencyWarmup)`、submit drop は `Substituted(SubmitDropped)`、missing/stale/invalid/tag mismatch/reader lag は既存の `Unobservable(Missing)` または `Unobservable(Mismatch)` に deterministic に写像する。fallback bytes は pass-through履歴または無音であり、部分的に validな frameを positive outputへ混ぜない。public outcome schema は変更しない。

## impl-s4 public bridge/attestation integration

impl-s4 の public opt-in は production `PluginHost::prepare_endpoint_with_options` から crate-internal metadata gate へ到達する。host は activation geometry、spawn-fixed lookahead、armed staging capacity、endpoint channel bound から `FrameIndexedPcmBudget` を単独で計算し、budget latencyと endpoint publication latencyの一致、および endpoint bounds `max_frames` が armed activation `max_frames` を下回らないことを read-only preflight で検査する。`min_frames=0` などの invalid activation geometry、endpoint-bound geometry mismatch、budget inconsistency、route/contract 不適合は receipt harvest、endpoint channel drain、endpoint leg checkout、host/bridge bookkeeping mutation の前に defined rejection とする。budget は endpoint accessorに乗り、bridgeは latency除算や再計算で lookahead を推論しない。checkout 直前の再検査は defense-in-depth として残す。

attestation付き bridge attach の invariant は bridge 側の呼出し順で担保する。`QueryProvenance` は L1 drain-on-execute を通じて endpoint-channel drain や per-attach bookkeeping を進め得るため、bridge は endpoint validation/attach rejection 境界を通過した後に限り provenance を query する。L1 側で command kind ごとに drain timing を変える代替案は、全 lifecycle/control command に共通する drain-on-execute 契約を分岐させ影響範囲が大きいため採用しない。host preflight を bridge へ複製する代替案も、armed staging/latency の authoritative owner を host から漏らすため採用しない。

bridge integration evidence は次の範囲に限定する: positive L1 attach surface、budget accessor、scoped attestation projectionの fail-closed matching、render compile planの `total_latency` が node/publication latencyと一致すること、 warmup `Substituted(LatencyWarmup)` および deterministic missing `Unobservable(Missing)` fallbackが `Observed` に昇格しないこと。impl-s4 の L1 test worker は load provenance を返さないため、well-formed な synthetic `RuntimeVerified` scope でも attach projection は positive にならない。これは implementation/integration evidence であり、tiny-edge独立 click law、real ABI oracle、formal proof、consumer migration readinessではない。

## impl-s5 production real ABI tiny-edge oracle

impl-s5 は real ABI verification の最初の evidence slice である。VST3 と CLAP でそれぞれ fresh real plugin instance、real cdylib scan/load/instantiate/activate/start、`AttachOptions::frame_indexed_pcm_v1()`、production bridge `PluginNode`、typed graph source/sink、`l1-runner` child process を使う。matrix は `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255` と positive control `W128/B100` であり、activation/endpoint/compiler `max_frames` を同じ `W` に揃え、測定区間の physical split を `B` frames + `W-B` frames とする。

click expectation は fixture/adapter/runner implementation を呼ばず、3000 BPM、PPQN 960、48 kHz、exact beat-boundary seek から独立に計算する。3000 BPM/PPQN 960/48 kHz では 1 projected tick が 1 frame なので、boundary 上の seek は対象 physical call の frame 0 に click を置く。observed click は sink PCM の stereo一致 0.5 impulse だけであり、pass-through replay、last output、silence substitution を click evidence にしない。

positive row は warmup `Substituted(LatencyWarmup)` を除外し、measurement split rows が `Observed` production `ProcessOutcomeReport`、連結した `start`/`frames`、independent click frame に fixed frame latency を加えた expected output frame と observed click output frame の一致、pass-through/submit drop/result failure/outcome loss/report overflow/endpoint error/receipt loss zero を同時に満たす場合だけ Pass とする。positive control `W128/B100` が Fail の ABI では tiny-edge row を Pass にせず `Invalid` とする。

impl-s5 evidence は RuntimeVerified attestation の actual issuance、capability row `Verified`、offline render positive oracle、deterministic negative/RT hardening、formal/model verification、consumer migration readinessへ昇格しない。それらは後続 slice の gate として残る。

## rf#1217 dynamic interior scheduled transport oracle（別 evidence slice）

impl-s5 の static oracle は、manual alternating lengths と separate control request を使う tiny-edge positive copy oracle である。rf#1217 `rf1217-s1-dynamic-transport-oracle` はこれを weakning せず、fixed outer `W` frame callback 内で atomic `Stop+Seek+Play` scheduled control group を arbitrary interior boundary `B` へ適用する dynamic reproduction shape を別途観測する。対象 matrixは `W100/B1`、`W100/B99`、`W128/B1`、`W128/B127`、`W256/B1`、`W256/B255` と positive control `W128/B100` であり、VST3/CLAP を独立に判定する。test-spec と row schema は `docs/test-specs/rf1217-dynamic-transport-oracle.md`、証跡 root は `evidence/rf1217/` とする。

2026-12-07 measurement head `656de013` の oracle verdict は `upstream_not_reproduced` である。これは upstream invariant が観測範囲で保たれたことを示すが、consumer 側欠陥の確定、RuntimeVerified attestation issuance、capability `Verified`、offline render oracle、consumer migration readiness を意味しない。atomic receipt exactness、physical split exactness、Observed outcome、zero fallback/loss、click一致の証拠範囲と consumer-side hypothesis の残りは rf#1217 evidence が正本である。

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

- consumer-visible capability matrix は `contract = Declared`、`positive_delivery = Declared`、`attestation = Declared` を区別する。impl-s4 の implementation availability は runtime verification evidence ではなく、どの row も `Verified` ではない。
- 新規 attestation scope identity は `L1FrameIndexedPcmV1` とする。rf#1071 baseline `OfflineRenderSupport` scope を silent expansion しない。
- `FrameIndexedPcmAttestation::RuntimeVerified` は、plugin identity/version/artifact、ABI、host mode、adapter revision、host-local instance identity、bus/port format/bounds/process config/frame base/policy/schedule budget/live-input presence、contract version、activation min/max frames、lookahead、fixed latency、ring/inflight/byte budget、canonical transport program digest、canonical initial-state digest/capture scope、offline render range/chunk/tail geometry、evidence artifact/oracle lane、fallback-zero 条件を scope に持つ。positive projection には endpoint PCM contract、host-published latency、host-authoritative budget、attach geometry、host provenance、instance identityの exact一致が必要であり、same-geometry の別 plugin/instance へ replay できない。宣言、offline `Verified`、capability row、implementation availability、attach success、test-worker successから昇格しない。constructor は missing scope/evidence field、 malformed digest、latency/budget inconsistency、fallback-zero 非充足を fail-closed rejection とするが、evidence artifact の実在・内容・oracle pass を検査しない。
- host endpointは selected PCM contractと `Option<FrameIndexedPcmBudget>` を公開し、bridgeは endpointを nodeへ移す前に `FrameIndexedPcmSurface` として contract/latency/budget/attestation/projection結果を consumer-visible に保存する。`budget=None` は unlimited ではなく positive frame-indexed endpointではないことを意味する。
- positive runtime Pass、real ABI oracle、offline render oracle が揃うまで capability `Verified` や ABI/general support claim を発行しない。

## Positive scope exclusions and non-regression invariants

- legacy default contract、negative split/head-clamp legacy 経路、rf#1071 baseline Verified scope、`callback_chunk_128_probe` negative assertion、既存 outcome schema は変更しない。
- negative split/head-clamp、unrepresentable block、fallback outcome、non-contiguous stream、contract violation は positive scope 外である。
- 既存 consumer に workaround を要求しない。consumer 側で click をずらす、split を再量子化する、Unsupported cell を positive 化する、 invariant を再計算することを契約にしない。
- ruviform#318 の sample-accurate control delivery 本体は対象外。frame-indexed PCM coordinate ownership は audio stream frame cursor に閉じ、将来の sample-accurate control coordinate が同じ所有権を暗黙共有しないよう、control delivery は別 contract/version で定義する。

## Runtime acceptance requirements and remaining verification gates

positive runtime 受入では少なくとも `W128/B1`, `W128/B127`, `W100/B1`, `W100/B99`, `W256/B1`, `W256/B255`, `W128/B100` を independent click law で検証する。impl-s5 はこの matrix を production real ABI lane で実行し、warmup `Substituted(LatencyWarmup)` を除外し、`Observed` production `ProcessOutcomeReport` のみを evidence に使う。`SubmitDropped`、fallback、pass-through、result failure、outcome loss、receipt loss は zero を必須とし、VST3/CLAP 両 ABI で個別に Pass を記録する。ただし sustained/adversarial deterministic hardening、formal/model verification、offline render positive oracle、RuntimeVerified attestation issuance、capability `Verified`、consumer migration は引き続き後続 slice である。
