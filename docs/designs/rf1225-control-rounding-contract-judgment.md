---
id: "DESIGN-Rf1225ControlRounding01"
type: "design"
status: "proposed"
title: "rf#1225 control rounding contract judgment and rf#318 handoff"
created: "2026-12-09"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1225"
  implements:
    - "docs/specs/rf1225-control-event-time-rounding.md"
  verified-by:
    - "docs/test-specs/rf1225-control-event-time-rounding.md"
  references:
    - "docs/discovery/rf1225-control-rounding-inventory.md"
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/designs/issue-190-transport-span-scheduler.md"
metadata:
  issue: 1225
---

# rf#1225 control rounding contract judgment and rf#318 handoff

## 基本判断

現行契約は変更しない。`BeatPosition` 起点では `TempoMap::beat_to_media` の single `NearestEven` が rounding owner であり、direct `MediaTime` 起点では `TransportPlanBuilder` が exact-only rejection owner である。この二層は矛盾ではなく、入力表現ごとの boundary が異なる設計である。rounding は RT delivery path に散在せず、plan に入る前の非 RT conversion に閉じている。Issue #186 R7 は `BeatPosition`/`MediaTime` を併記しているが、`MediaTime` は `beat_to_media` の入力型ではない。したがって R7 を direct `MediaTime` への rounding 許可と読むのではなく、詳細設計と実装が示す二層契約として解釈する。

ただし、現行契約が保持するのは frame grid 上の deterministic identity であって、authored rational position そのものではない。利用者が「offline/live identical」を exact musical phase の保存と読むと、rounding collision や tie-to-even を実装不具合と誤認する。docs/specs/rf1225-control-event-time-rounding.md はこの読み分けを固定する。

## owner 境界の判定

`TempoMap` は musical position から media position への変換 owner であり、rounding mode もここに属する。consumer はこの関数を自分で再実装してはならない。builder は変換済み `MediaTime` が plan frame base に正確に載るかだけを検査する。builder が rounding すれば direct `MediaTime` の exact-only 契約が壊れ、consumer が先に rounding した値と二重 rounding の区別が付かなくなる。

RT path は owner ではない。`event_engine_frame` は span 内位置を整数で対応づけ、`build_call_event_list` は engine frame と call start の差分を取る。ここで rounding を足すと、offline render、live render、ledger projection が別々の丸め方を持つ。現行の配置はその意味で正しい。

## offline/live identity の解釈

offline/live identity は「同じ rounded plan を同じ transport geometry で評価すれば同じ wire event になる」という再生性である。rounding をなくす約束ではない。offline render が live より高精度になる契約でもない。Exact delivery policy は discontinuity boundary を遅らせないという contract であり、control event position の sub-frame exactness を保証する contract ではない。

この解釈により、tempo change の扱いも決まる。tempo segment conversion は plan 構築前の conversion input に属する。plan install後に tempo map を差し替えても、既存 plan の `position_ticks` は変わらない。musical transport info の tempo map revision と、event scheduling に使った conversion provenance は現行では別物である。

## failure vocabulary の使い分け

`PositionUnrepresentable` は scheduler command の exact conversion failure を示す rejection である。`Degraded` は caller が選んだ transport delivery policy であり、実際に遅延した frame を receipt に残す。`Unsupported` は feature または precision が提供されないことを示す capability 分類である。rounding はこれらのどれでもなく、BeatPosition 起点の defined conversion である。

現行には語彙の隙間が一つある。`TransportPlanBuilder::event` は exact conversion failure を `Error::TimeOverflow` で返すが、rustdoc は `PositionUnrepresentable` を連想させる。builder event は scheduler command ではないため `RejectReason` を直接返さない設計自体は妥当だが、利用者が rejection taxonomy を追えるよう、正式な写像を文書または型で明確にする必要がある。

## rounding provenance の設計判断

rounding provenance を現行 wire に追加しない。`Event::reserved` を consumer が独自解釈すると wire contract が崩れる。`ParamDispatchLedger` は rounded position と `source_sequence` を持つため配送結果の説明には使えるが、元の musical phase の証拠にはならない。provenance が必要なら、plan event 側に additive metadata を持たせるか、consumer が authored position から plan event への写像を自分の ledger に保存する必要がある。

rounding collision の順序は `source_sequence` を owner としなければならない。sub-frame phase は conversion 後に失われるため、後段が exact ordering を復元することはできない。同一 parameter の same-offset application は last-wins であり、consumer は rounding collision を避けたい場合に限り、自分で量子化または rejection を行う。

## rf#318 への前提知見

rf#318 の activation は、現行 delivery が sample-accurate でないことを理由にできない。現行 delivery は frame grid に quantized された sample-accurate event を持つ。足りないのは sub-frame exactness、rounding provenance、audio-rate continuous control の表現である。したがって activation evidence は、少なくとも次を含む必要がある。

1. 対象 plugin または automation scenario が sub-frame/audio-rate accuracy を必要とすること。
2. 必要な accuracy、budget、更新頻度、同時 event 数、RT cost の上限。
3. exact rational scheduling と audio-rate continuous control のどちらが必要かの区別。
4. rounding collision を exact phase で順序づける必要があるか、定義済み量子化で十分かの区別。
5. offline render と live render に同じ accuracy が必要かどうか。

activation 後の設計は additive にする。少なくとも wire 表現、capability、rounding provenance、tempo revision binding、same-position ordering、offline/live identity、RT memory/CPU budget を一つの設計単位で扱う。`reserved` field を暗黙利用せず、capability negotiation のない高精度配送を Verified と宣言しない。

## 後続 implementation issue 案

題名案: `TransportPlanBuilder exact conversion failure vocabulary を PositionUnrepresentable taxonomy と整合させる`。

本文に含める内容:

- 現行: exact conversion failure は `Error::TimeOverflow`、rustdoc は `PositionUnrepresentable` を連想させる。
- 選択肢: public error を細分化する、または `TimeOverflow` の意味を spec で固定し scheduler rejection との写像を明記する。
- 受入: fine-base `MediaTime` rejection test が公開語彙を直接 assert し、docs と rustdoc が一致する。
- 非目標: builder が rounding するよう製品意味を変えること。

## 後続 design issue 案

題名案: `control event position provenance and exact rational scheduling boundary`。

本文に含める内容:

- authored `BeatPosition`、tempo map revision、rounding mode、rounding error、pre-rounding rational ordering をどの layer に保存するか。
- rf#318 activation evidence と、exact rational scheduling / audio-rate continuous delivery の境界。
- additive wire/API、capability negotiation、offline/live identity、RT budget。
- rounding collision ordering の新契約が必要かどうか。
- 現行 `NearestEven` contract との互換移行。

## 却下案

- builder で常に rounding する案: direct `MediaTime` の exact-only rejection を壊し、fine-base rejection を隠すため却下する。
- RT delivery path で丸める案: offline/live/ledger が別々の丸め点を持つため却下する。
- `Degraded` を event rounding fallback として使う案: discontinuity boundary deferral と時間変換精度を混同するため却下する。
- `Event::reserved` を現行契約のまま provenance に使う案: opaque extension field の意味を consumer ごとに分岐させるため却下する。
- rf#318 を先に実装する案: 需要と budget が示されないまま高精度配送の抽象化を増やすため却下する。
