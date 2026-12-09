---
id: "SPEC-Rf1225ControlRounding01"
type: "spec"
status: "proposed"
title: "rf#1225 control event time rounding contract"
created: "2026-12-09"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1225"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1225"
  depends-on:
    - "docs/specs/issue-186-param-control-events.md"
  verified-by:
    - "docs/test-specs/rf1225-control-event-time-rounding.md"
  references:
    - "docs/discovery/rf1225-control-rounding-inventory.md"
    - "docs/designs/rf1225-control-rounding-contract-judgment.md"
metadata:
  issue: 1225
---

# rf#1225 control event time rounding contract

## 位置づけとスコープ

本書は、control event の `BeatPosition` / `MediaTime` が plan tick と plugin へ渡る call-relative `frame_offset` へ変換される際の現行契約を固定する。目的は、rounding、exact-only rejection、fallback、offline/live identity を別々の概念として扱い、監査 oracle が製品意味の暗黙変更を検出できるようにすることである。

対象は `ruviform-media-core` の time/tempo/transport schedule conversion、`ruviform-plugin-core` の event wire projection、`ruviform-audio-plugin-bridge` の delivery と observability である。sub-frame exact rational scheduling、audio-rate control delivery、production implementation の変更は対象外とし、rf#318 の activation 条件が成立した場合に別途設計する。

## 規範契約

1. `BeatPosition` 起点の control event position は、consumer が plan 構築前に `TempoMap::beat_to_media(position, frame_base)` で `MediaTime` へ変換する。この変換は exact rational segment accumulation の後、frame base への最終変換で single `Rounding::NearestEven` を適用する。offline/live で変換規則を変えてはならない。
2. `TransportPlanBuilder::event` / `bound_event` は `MediaTime` を frame base へ exact conversion できる場合だけ受け付ける。builder は rounding しない。exact conversion できない direct `MediaTime` は plan に入れず、rounding済み値への暗黙 fallback を行わない。
3. plan event ordering は `(position_ticks, source_sequence)` を owner とする。異なる rational position が rounding collision を起こした場合、wire 上の ordering は `source_sequence` で決まり、失われた sub-frame phase から再構成しない。同一 parameter の same-offset application は既存の source-order last-wins 規約に従う。
4. plan tick から `EngineFrame`、physical call、call-relative `frame_offset` への変換は pure integer math でなければならない。RT delivery path はここで rounding、clamp、quantize、近似 fallback を行わない。
5. loop boundary では rounded frame grid を occurrence ごとに再評価する。loop wrap は event position を再び丸めず、half-frame phase を復元もしない。
6. tempo map 内部の segment change は conversion 時点の `TempoMap` に従う。一度 `MediaTime` へ変換された event は後の tempo map 差し替えに追従しない。追従が必要なら consumer が新しい plan を構築して install する。
7. offline/live identity は、同一入力 plan・cursor・block contract・delivery policy に対する deterministic projection の同一性を意味する。`BeatPosition` の exact rational phase が plugin へ届くことを意味しない。
8. `PositionUnrepresentable` は scheduler command position の exact conversion failure を示す rejection vocabulary である。`Degraded` は transport discontinuity boundary を明示的に遅延させる delivery policy、`Unsupported` は capability 不存在の分類である。いずれも event position rounding の別名として使わない。
9. rounding provenance は現行 public contract に存在しない。`ScheduledEvent`、wire `Event`、`ParamDispatchLedger` から元の `BeatPosition`、rounding mode、rounding error、sub-frame phase を推定してはならない。
10. delivery scratch、budget、vault、queue の不足は rounding ではなく defined fault/report として観測する。欠損を成功や exact delivery に読み替えない。

## 判定

現行契約は exact-only rejection だけの契約ではない。direct `MediaTime` は exact-only rejection だが、`BeatPosition` 起点では `NearestEven` の defined rounding が正式契約である。同時に、exact rational scheduling を提供する契約でもない。frame grid までの deterministic rounding を持つ sample-accurate control delivery が現行意味である。

この判定は現行製品意味を正当化するものであり、sub-frame exactness が不要であるという意味ではない。rf#318 は、必要な scenario と budget が示された時点で、exact rational scheduling または sub-frame/audio-rate delivery を additive contract として検討する。

## 互換性

本書は現行 implementation の意味を変更しない。`EventList` wire shape、`TransportPlan`、plan builder exactness、same-offset last-wins、loop occurrence、tempo map identity の既存契約を維持する。rounding provenance や exact rational position を追加する場合は additive API として別 issue で設計する。
