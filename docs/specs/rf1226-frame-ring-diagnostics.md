---
id: "SPEC-rf1226-frame-ring-diagnostics"
type: "spec"
status: "implemented"
title: "rf#1226 frame ring diagnostics contract v1"
created: "2026-12-09"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1226"
    - "docs/specs/rf1206-frame-indexed-pcm.md"
    - "docs/specs/rf1220-ppqn-musical-transport-precision.md"
metadata:
  issue: 1226
---

# rf#1226 frame ring diagnostics contract v1

## スコープ

本仕様は frame-indexed PCM v1 の host-owned output ring に対する consumer-visible diagnostics seam の正本である。rf#1220 の per-call musical transport seam とは別 surface であり、stream cursor、production input span、fixed-latency output source span、ring coverage、completion/ordering 状態、promotion/invalidation/submit-drop/fallback counter を観測する。

本仕様は frame-indexed PCM の placement/copy/ring の製品意味、wire/shm layout、legacy default contract、capability/attestation 昇格条件を変更しない。diagnostics record は補助観測であり、positive output、capability `Verified`、attestation、real ABI exactness の根拠へ直接昇格しない。

## owner と lifecycle

- public record contract owner は `ruviform-plugin-core` の `frame_ring_diagnostics` module である。
- host-owned ring observation owner は `ruviform-plugin-host` の L1 RT leg である。RT leg は activation/reactivation generation、host audio-stream frame cursor、completion metadata、ring tag をもとに固定長 observation を作る。
- consumer-facing queue owner は `ruviform-audio-plugin-bridge` の `PluginNode` / `PluginNodeControl` である。bridge は endpoint identity に graph node identityを付し、RT callback から bounded queue へ record を handoff する。
- observer session owner は endpoint attach 境界である。L1 RT leg は reattach で再利用されるが、endpoint checkout ごとに fresh な disabled control を受け取る。前の endpoint/consumer が保持する control clone は reused leg に対して永久に inert であり、後続 attach/node identity を有効化できない。consumer は reattach 後に新しい `PluginNodeControl` / endpoint control を取得し直し、必要なら再度 enable する。
- observer は default disabled の opt-in である。`set_frame_ring_diagnostics_enabled` は attach/prepare/session 境界などの非 RT control plane から設定する。環境変数、global subscriber、ログ設定による暗黙有効化はない。
- observer disable 後は新しい observation を構築しない。RT leg 内部の latest observation は次の endpoint dispatch 開始時にクリアされ、already queued record は disable によって取り消されない。再度 enable すると以後の physical call から record が再開する。過去分の補填はしない。
- attach 境界では latest observation、drained completion state、diagnostics cumulative counter を reset する。したがって v1 record の counter は同一 endpoint attach identity 内の累计であり、reattach 前後で加算を続けない。already queued record は旧 identity のまま drain できる。
- activation/reactivation では ring lifetime が新 generation に結び付く。`activation_generation` が変わった record を旧 generation の evidence と混ぜてはならない。

## record version と互換方針

`FrameRingDiagnosticsRecord::version` は `FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1 = 1` である。v1 の変更は additive に限る。既存 field の意味変更、field の削除、enum variant の意味変更、queue loss の成功扱いはしない。将来 version は field または variant を追加できるが、consumer は未知 version/variant を positive evidence と解釈せず、理解できる field だけを diagnostics として扱う。

additive policy を Rust type system 上で成立させるため、`FrameRingCoverage`、`FrameRingCallObservation`、`FrameRingEndpointIdentity`、`FrameRingDiagnosticsRecord`、`FrameRingDiagnosticsBatch` は `#[non_exhaustive]` public struct である。downstream consumer は struct literal や exhaustive pattern に依存できず、field append は consumer の compile を壊さない。consumer は通常 producer が返す record を read-only に使う。test double が必要な場合は `Default::default()` から必要 field へ明示代入し、未知 future field は default に委ねる。

`FrameRingCompletionObservation`、`FrameRingTransposeObservation`、`FrameRingOutputObservation` は `#[non_exhaustive]` である。consumer は wildcard arm を持ち、未知 variant を fail-closed に扱う。

## record fields v1

`FrameRingDiagnosticsRecord` は fixed-size `Copy` record で、PCM sample 本体を含まない。

| field group | fields | 意味 |
| --- | --- | --- |
| contract | `version` | record contract version。現在は 1。 |
| identity | `identity.{present,host_run,endpoint_slot,instance_generation,attach_sequence,node_id}` | host endpoint/instance identity と bridge graph node identity。`node_id = 0` は未 bind。 |
| physical call | `physical_epoch`, `physical_start`, `physical_frames` | consumer engine frame coordinate の callback geometry。 |
| queue loss | `diagnostics_dropped_total` | この record enqueue 時点までに bounded handoff が drop した累计数。 |
| activation/call | `observation.{activation_generation,physical_block_index}` | ring generation と host physical block index。 |
| stream cursor | `stream_cursor_before`, `stream_cursor_after` | production submit decision 前後の host audio-stream cursor。musical transport position ではない。 |
| production span | `production_input_start`, `production_input_frames` | valid production input span `[S,S+n)`。production violation を含む call では authoritative positive placement として使わない。 |
| output source span | `output_source_start`, `output_source_frames` | fixed-latency copy が読む source span `[S-L,S-L+n)`。warmup では start は saturating form の 0 に留まる。 |
| geometry | `fixed_latency_frames`, `ring_capacity_frames`, `expected_sequence` | `L = lookahead_blocks × max_frames`、`C = D × max_frames`、physical output horizon の wire seq。warmup では `expected_sequence = 0`。 |
| coverage | `coverage.*` | output source span 内 frame 数の状態分類。後述。 |
| horizon completion | `completion` | physical output horizon の completion metadata 状態。 |
| drained completion | `drained_completion_sequence`, `drained_completion` | この physical call の bounded result drain で最後に分類した completion。horizon とは限らない。future completion が strict ordering により `Held` となる状態を観測するための field であり、positive output 判定根拠ではない。 |
| transpose | `transpose` | physical horizon に対応する reader transpose publication 状態。 |
| output | `output` | source span 全体の diagnostics 分類。 |
| cumulative counters | `promotions_total`, `invalidations_total`, `submit_drops_total`, `fallbacks_total` | 同一 endpoint attach session で host RT leg が観測した累计。saturating。reattach で 0 に戻る。 |

## coverage semantics

coverage は bit pattern の露出ではなく、独立に計算した output source span `[start,start+frames)` に対する frame 状態分類である。`FrameRingCoverage` の category は排他で、合計は `classified_frames()` として得られる。

| category | 意味 |
| --- | --- |
| `validated_frames` | exact absolute frame tag が存在し、strict ordering で `Completed` に promote 済み。positive copy の必要条件だが、diagnostics record 自体は positive output proof ではない。 |
| `provisional_frames` | reader transpose 済みだが completion が pending/held/late 等で validated へ promote されていない。positive copy を満たさない。 |
| `missing_frames` | ring occupant がなく、対応する invalidation tombstone もない。 |
| `stale_frames` | occupant は存在するが、その absolute frame は queried frame より古い。natural wraparound 後に残った旧 occupantを示す。 |
| `mismatched_frames` | occupant は存在するが、newer/wrapped など queried frame と異なる absolute frame を名乗る。 |
| `invalidated_frames` | late または failed completion classification により exact span が invalidate された。 |
| `warmup_frames` | fixed latency source span が negative stream time にある。variable frame split で source span が negative time と実在 frame にまたがる場合は、negative portion だけを warmup とし、実在 portion は absolute frame 0 から scan する。 |

`output` は whole-span 分類である。`Provisional`、`Invalidated`、`Missing`、`StaleOrMismatched`、`Warmup`、`SubmitDropped`、`ProductionRejected`、`Mixed` は fallback 側の診断であり、positive output や capability を意味しない。v1 の exact precedence は次のとおりであり、先に現れた行が後の行より優先する。

| priority | `output` | 成立条件 |
| --- | --- | --- |
| 1 | `Warmup` | source span が空でなく、全 frame が negative stream time の warmup portion。部分 straddle では real portion の coverage を残すため、この行は適用しない。 |
| 2 | `ProductionRejected` | production input violation により authoritative placement が拒否された。 |
| 3 | `SubmitDropped` | physical horizon の submit が child queue に入らなかった。 |
| 4 | `Validated` | source span が空でなく、全 frame が validated で、host outcome が `Observed`。 |
| 5 | `Invalidated` | span 内に 1 frame 以上の invalidated evidence がある。 |
| 6 | `Provisional` | invalidated がなく、span 内に 1 frame 以上の provisional evidence がある。 |
| 7 | `StaleOrMismatched` | invalidated/provisional がなく、span 内に 1 frame 以上の stale または mismatched/newer occupant がある。 |
| 8 | `Missing` | span が空でなく、全 frame が missing。 |
| 9 | `NotApplicable` | source span が空、または分類対象 frame を持たない。 |
| 10 | `Mixed` | 上記以外。representative case は validated と missing の混合である。 |

したがって invalidated は provisional より優先し、provisional は stale/mismatched より優先し、stale/mismatched は missing との混合でも `StaleOrMismatched` を返す。partial warmup straddle では `warmup_frames` と real coverage を併記し、validated/missing/warmup のように dominant hazard のない混合は `Mixed` とする。`Mixed` は単一 dominant hazard がない混合状態を示し、詳細な内訳は必ず `coverage` の frame count から読む。全 frame validated でも host outcome が `Observed` でない場合は `Validated` にならず、v1 では最終 fallback として `Mixed` に分類される。`completion` は physical horizon の状態、`drained_completion` は drain で実際に観測した ordering event の状態である。future completion が `Held` の間は `drained_completion = Held` で ordering evidence を観測する。その contributor の ring frame は ordering promotion まで provisional である。ただし fixed latency `L = B × M` の代数では、future block の frame はその block の ordering horizon より前の output source span に入らないため、held frame 自体が現在 record の output-source coverage に現れるとは限らない。consumer は same-record coverage と `drained_completion` を独立 evidence として読み、held frame を無理に現在 span へ対応づけない。horizon に到達して strict extraction が済むと、同じ completion は `Completed` として扱われる。

## RT contract と handoff loss

- RT path は observation の固定長 `Copy` 構築、bounded indexed atomic read/write、bounded ring scan、bounded queue への `try_push` だけを行う。
- RT path で文字列整形、I/O、allocation、blocking lock、shm/pipe access、unbounded scan、global subscriber 初期化を行わない。
- observer off の測定窓でも allocation-free fast path を維持する。disabled 時の追加処理は relaxed atomic load と latest observation clear に限定する。
- observer on でも allocation-free/no-block を維持する。coverage scan は `output_source_frames <= activated max_frames` に bounded である。
- queue capacity は `FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY = 256`、1 drain batch は `FRAME_RING_DIAGNOSTICS_BATCH_CAPACITY = 32` に固定する。
- queue full では record を drop し、shared status の frame-ring diagnostics overflow counter を増やす。blocking、RT allocation、record の partial write はしない。
- `FrameRingDiagnosticsBatch::{dropped_before,dropped_after}` と各 record の `diagnostics_dropped_total` は loss accounting の公開面である。`had_loss()` が true の batch または counter gap のある系列を complete evidence として扱ってはならない。
- drain は非 RT で行う。`drain_frame_ring_diagnostics` は convenience API で `Vec` を返すため allocation する。completeness-sensitive consumer は `drain_frame_ring_diagnostics_with_loss` を使い、batch loss counter を保存する。

## non-promotion rule

diagnostics record は ring internals を consumer から観測するための補助 surface であって、次を意味しない。

- output bytes が plugin positive result と bit-exact であること。
- capability `Verified` または positive delivery `Verified`。
- RuntimeVerified attestation。
- real ABI VST3/CLAP lane の Pass。
- PCM sample 本体の capture や upload。
- rf#1206/rf#1217 oracle、click law、transport exactness の独立検証の代替。

consumer は diagnostics coverage を root cause analysis と fallback attribution に使い、positive evidence は既存の独立 oracle、attestation scope、real ABI lane から取得する。

## consumer の最小利用手順（synvelis#127 向け）

1. synvelis 側の ruviform git 依存を、本 contract を含む merge commit または immutable commit SHA に pin する。branch 追従や未 pin lockfile のまま migration evidence を取らない。lockfile 内の ruviform source fragment が単一 SHA に一致することを確認する。
2. frame-indexed PCM v1 endpoint/node を通常どおり attach し、返された `PluginNodeControl` を consumer の非 RT control plane に保持する。reattach 後は旧 control が inert になるため、新しい node/control を取得し直す。
3. 観測 session 開始前に `control.set_frame_ring_diagnostics_enabled(true)` を呼ぶ。RT callback 中や offline analysis 内で毎回 toggle しない。観測しない通常運用では default disabled のままにする。reattach ごとに disabled へ戻るため、観測継続が必要なら新しい control で再度 opt-in する。
4. 非 RT diagnostics pump から定期的に `control.drain_frame_ring_diagnostics_with_loss()` を呼ぶ。batch ごとに `len`、`dropped_before`、`dropped_after`、`had_loss()` を記録する。`len == 32` の場合は queue に残りがある可能性があるため、空になるか consumer の bounded budget に達するまで drain を続ける。
5. record ごとに `version == FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1`、endpoint/node identity、`activation_generation`、physical call geometry を確認する。consumer 側で production input span `[S,S+n)` から独立に `source = [S-L,S-L+n)` を計算し、record の `output_source_start/output_source_frames` と照合する。
6. fallback attribution では `output` を第一分類、`coverage` を frame 数 oracle、`completion`/`drained_completion` を ordering evidence、`transpose` を reader publication evidence として読む。validated coverage が見えても positive output proof として扱わない。
7. `dropped_after != dropped_before`、連続 record の `diagnostics_dropped_total` 増分、または `had_loss()` を検出した場合は、その区間を欠損 diagnostics として evidence に明記する。record 列が連続しているだけで complete とみなさない。
8. session 終了時に残りを drain し、必要なら `set_frame_ring_diagnostics_enabled(false)` で無効化する。無効化後の record 欠損は drop ではなく observer lifecycle である。

## verification matrix

代表状態の canonical test matrix は次のとおりである。host unit test は ring/ordering adversarial state を deterministic に構成し、bridge integration test は production control plane drain、identity、queue loss を確認する。host unit test の observation と bridge drain record は同じ `FrameRingCallObservation` を通るが、adversarial internal state 自体を実 child timing で再現する必要はない。

| 状態 | canonical test |
| --- | --- |
| observer off silent/no observation | `frame_ring_diagnostics_disabled_produces_no_observation`, `frame_ring_diagnostics_stay_silent_until_opted_in` |
| warmup geometry/coverage | `frame_ring_diagnostics_warmup_records_stream_geometry`, `frame_ring_diagnostics_expose_cursor_spans_coverage_and_identity` |
| warmup straddle splits negative/real coverage | `frame_ring_diagnostics_warmup_straddle_scans_real_portion`, `frame_ring_diagnostics_live_drain_splits_warmup_straddle_coverage` |
| normal positive validated span | `frame_ring_diagnostics_positive_span_reports_validated_coverage`, `frame_ring_diagnostics_live_drain_reports_validated_positive_span` |
| missing completion/occupant | `frame_ring_diagnostics_missing_completion_reports_missing_coverage`, `frame_ring_diagnostics_live_drain_reports_missing_completion_coverage` |
| pending completion/provisional exact span | `frame_ring_diagnostics_pending_contributor_reports_provisional_span` |
| held completion ordering/provisional span | `frame_ring_diagnostics_held_completion_tracks_ordering_promotion` |
| late invalidation exact span | `frame_ring_diagnostics_late_invalidation_reports_exact_invalidated_span` |
| stale wrapped occupant | `frame_ring_diagnostics_stale_wrapped_occupant_reports_exact_stale_span` |
| output precedence truth table | `frame_ring_diagnostics_output_priority_truth_table` |
| production scan mismatched/newer occupant | `frame_ring_diagnostics_production_scan_reports_mismatched_newer_occupant` |
| production scan mixed validated/missing span | `frame_ring_diagnostics_production_scan_reports_mixed_validated_missing_span` |
| bridge drain projection of adversarial coverage/output | `frame_ring_drain_records_preserve_mismatched_and_mixed_coverage`, `frame_ring_drain_records_preserve_every_output_observation` |
| live bridge drain mixed validated/missing span | `frame_ring_diagnostics_live_drain_reports_mixed_validated_missing_span` |
| public `process_audio` rejection clears observation | `process_audio_config_rejection_clears_frame_ring_observation` |
| newer wrapped occupant/rejected overwrite | `frame_ring_diagnostics_overwrite_conflict_reports_rejected_transpose`, `frame_ring_diagnostics_newer_wrapped_occupant_and_overwrite_conflict_are_distinct` |
| shape mismatch transpose rejection | `frame_ring_diagnostics_shape_rejection_is_distinct_from_coverage` |
| submit drop and cumulative drop counter | `frame_ring_diagnostics_submit_drop_reports_horizon_and_counter` |
| queue-full drop counter/resume accounting | `frame_ring_diagnostics_queue_full_reports_loss_and_resumes_with_total` |
| observer on RT no-alloc | `rt_frame_ring_diagnostics_enabled_process_no_alloc` |
| observer off RT no-alloc | `rt_frame_indexed_metadata_process_no_alloc` |
| reattach lifecycle / stale control non-leak | `frame_ring_diagnostics_session_is_attach_scoped_across_leg_reuse` |
| non-promotion/capability boundary | `frame_indexed_pcm_v1_is_declared_but_never_positive_in_impl_s4`, `frame_ring_diagnostics_live_drain_reports_validated_positive_span`（drained validated record が surface を昇格させないことも同 test が確認） |

OS-L1 3OS、GUI-L2、EXT-L3 のうち local lane で実行できないものは、実行した SHA・理由・人手確認手順を PR Verification と `evidence/rf1226/verification.md` に記録する。未実施を Pass と書かない。
