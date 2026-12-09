---
id: "DISC-Rf1225ControlRounding01"
type: "discovery"
status: "resolved"
title: "rf#1225 control event time conversion and rounding inventory"
created: "2026-12-09"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1225"
  depends-on:
    - "docs/specs/issue-186-param-control-events.md"
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/designs/issue-190-transport-span-scheduler.md"
  references:
    - "docs/discovery/issue-186-param-control-events-inventory.md"
    - "docs/specs/rf1220-ppqn-musical-transport-precision.md"
metadata:
  issue: 1225
---

# rf#1225 control event time conversion and rounding inventory

## Summary

`BeatPosition` 起点の control event は、plan 構築前の `TempoMap::beat_to_media` で一度だけ `NearestEven` に丸められる。direct `MediaTime` 起点の event は `TransportPlanBuilder::event` で frame base へ exact conversion できる場合だけ受け付けられる。plan tick から call-relative `frame_offset` までの RT 経路は純粋な整数演算であり、そこでは丸めも fallback も発生しない。したがって現行契約は一貫した exact rational scheduling ではなく、「BeatPosition 入力は defined rounding、direct MediaTime 入力は exact-only rejection」という二層の契約である。Issue #186 R7 は二種類の入力を併記しているが、`MediaTime` は `beat_to_media` の入力型ではないため、字句どおりの単一経路としては解釈できない。信頼度: 高（対象コードと oracle 実走で確認）。

## Inventory of conversion points and owners

| stage | owner | input → output | rounding / rejection / fallback |
| --- | --- | --- | --- |
| authored musical position | consumer | `BeatPosition` / `MediaTime` の保持 | consumer が意味と単位を決める。ruviform はここで補正しない |
| musical → media position | `ruviform-media-core::TempoMap::beat_to_media` | beat rational → `MediaTime` | tempo segment ごとの exact rational 秒を求め、frame base への最終変換で single `Rounding::NearestEven`。誤差は最大 0.5 frame。ここが BeatPosition 起点の唯一の defined rounding point |
| media position → plan tick | `TransportPlanBuilder::event` / `bound_event` | `MediaTime` → `position_ticks: i64` | `media_time_ticks` が `MediaTime::convert_exact(frame_base)` を使う。exact conversion できない入力は拒否され、builder では丸めない。現行 error value は `Error::TimeOverflow` |
| plan ordering | `TransportPlanBuilder::build` | event list → immutable plan | `(position_ticks, source_sequence)` で sort する。rounding collision の ordering owner は `source_sequence` |
| transport command position → scheduler tick | `TransportScheduler` validation | `Seek` / `SetLoop` position → tick | exact conversion できない command position は `RejectReason::PositionUnrepresentable`。event 用 builder error と語彙が一致していない |
| plan tick → engine frame | `span_event_window` / `event_engine_frame` | span position window → `EngineFrame` | half-open window `[pos_start, pos_start + frames)` を整数比較する。丸めなし。loop occurrence ごとに同じ position window を再評価する |
| engine frame → physical call offset | `ruviform-plugin-core::build_call_event_list` | `EngineFrame` → process-start-relative `frame_offset` | `event_frame - call_start` の整数減算のみ。丸めなし。scratch 不足は `None` を返し、bridge が defined report へ写像する |
| same-offset merge | `merge_call_events` / `EventList` | release/chase/plan/live sources → one wire list | source index と source 内順序を stable に保つ。plan 内では build 時の `source_sequence` 順が残る。rounding 後の exact phase は復元できない |
| observability | `ParamDispatchLedger` | plan event → scheduled/dispatched projection | `position` には rounded `MediaTime` を保持し、`source_sequence` も保持する。元の `BeatPosition`、rounding mode、rounding error、sub-frame phase は保持しない |

## Rejection and fallback boundaries

rounding そのものへの fallback は存在しない。`TempoMap::beat_to_media` は `NearestEven` を仕様として適用し、builder は already-converted `MediaTime` が frame base で exact かだけを検査する。builder の exactness check は consumer が先に丸めた値を再び丸め直すものではなく、二重丸めを防ぐ境界である。

一方、容量と実行境界には別の defined fallback がある。event scratch が足りなければ `EventScratchOverflow` として観測され、budget 超過は fault になる。`DeliveryPolicy::Degraded` は seek、loop wrap、plan install などの transport discontinuity を合法な physical-call boundary へ遅らせる契約であり、event position の丸め方を変える契約ではない。legacy control channel の callback-head 適用も、plan event の position conversion とは別経路である。

## PositionUnrepresentable / Degraded / Unsupported の使い分け

- `PositionUnrepresentable` は、scheduler command の position が frame base に exact conversion できないことを示す rejection である。時間精度の不足を capability へ広げた語ではない。
- `Degraded` は、caller が明示的に選んだ delivery policy の下で discontinuity boundary の適用時刻を遅らせ、その実際の frame を receipt に残す contract である。sub-frame control event を暗黙に frame へ寄せる意味ではない。
- `Unsupported` は capability または exact transport そのものが提供されないことを示す分類である。`NearestEven` rounding は現行仕様の defined behavior であり、unsupported precision の fallback として扱わない。
- `TransportPlanBuilder::event` の rustdoc は `PositionUnrepresentable` を連想させるが、公開される実値は `Error::TimeOverflow` である。意味は exact conversion failure で正しいものの、語彙の対応づけが利用者から見えにくい。

## Offline/live identity の実際の意味

offline/live identity は、「同じ `TransportPlan`、同じ cursor、同じ block contract、同じ delivery policy を与えれば、span と event projection が決定的に一致する」という意味である。`BeatPosition` の exact rational phase が plugin delivery まで保存されるという意味ではない。rounding は immutable plan へ入る前に一度だけ発生し、offline render と live render は同じ rounded frame grid を再現する。

この区別は tempo change にも表れる。`TempoMap` 内部の tempo segment は conversion 時点で正しく使われるが、すでに `MediaTime` へ変換された event は後の tempo map 差し替えに追従しない。plan に添えられる tempo map と `TempoMapRevision` は musical transport info の identity であり、各 event の scheduling conversion provenance を検査する仕組みではない。

## Rounding provenance の欠落

`ScheduledEvent` は canonical `position: MediaTime` と stamped `position_ticks` を持つが、元の `BeatPosition`、使用した tempo map revision、rounding mode、rounding error、half-frame phase は持たない。wire `Event::reserved` は opaque であり、現行契約で provenance を載せる場所として使えない。`ParamDispatchLedger` は rounded `position` と `source_sequence` を観測できるため ordering の説明はできるが、「なぜその frame になったか」を再構成することはできない。

## Oracle evidence shape

独立 oracle は rf#1220 の fixture を避け、3000 BPM / 48 kHz を使う。この条件では 1 beat = 960 frame であり、`BeatPosition::new(n, 1920)` は ideal `n/2` frame になる。偶数 `n` は frame-exact、奇数 `n` は exact half-frame tie である。`n=127` と `n=129` はどちらも frame 64 へ丸められるため、rounding collision と `source_sequence` ordering を小さい fixture で観測できる。oracle は insertion order を seq1, seq0 にして期待順 seq0, seq1 と逆にし、plan sort の owner と wire delivery の関係を分けて検査する。

## rf#318 へ引き継ぐ前提

rf#318 が扱うべき未解決領域は sample-accurate delivery の有無ではない。現行経路は already sample-frame accurate だが、sub-frame exact rational scheduling ではない。rf#318 を activation するには、sub-frame automation または audio-rate control の具体的な plugin/scenario、budget、required accuracy を先に示す必要がある。activation 後は、rounding provenance、collision ordering、tempo revision binding、wire 表現を現行契約と additive に分ける必要がある。

## 後続 Issue 案

### Implementation issue 案: builder rejection vocabulary の整合

`TransportPlanBuilder::event` の rustdoc が示す `PositionUnrepresentable` と、実際に返る `Error::TimeOverflow` の対応を明確にする。公開 error を変えるか、builder 面では `TimeOverflow` が exact conversion failure を含む正式語であると仕様化するかを決める。製品意味の変更は別途承認とする。

### Design issue 案: control event time provenance

rounding mode、元の musical position、tempo map revision、rounding error、collision 前の rational ordering を保存するかどうかを設計する。rf#318 の activation 条件が満たされない限り implement しない。保存する場合も RT hot path に allocation-free で載せられる表現と、offline/live identity の定義を先に決める。

## Sources

- `crates/ruviform-media-core/src/music.rs`
- `crates/ruviform-media-core/src/time.rs`
- `crates/ruviform-media-core/src/transport_schedule.rs`
- `crates/ruviform-plugin-core/src/event.rs`
- `crates/ruviform-plugin-core/src/transport_bridge.rs`
- `crates/ruviform-audio-plugin-bridge/src/dispatch.rs`
- `crates/ruviform-audio-plugin-bridge/tests/param_delivery.rs`
