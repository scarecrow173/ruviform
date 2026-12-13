---
id: "DESIGN-rf1319-midi-state-reconstruction"
type: "design"
status: "approved"
title: "rf#1319 transport discontinuity MIDI state reconstruction 設計"
created: "2026-12-13"
updated: "2026-12-13"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1319"
  depends-on:
    - "docs/designs/issue-253-midi-event-contract.md"
    - "docs/designs/issue-190-transport-span-scheduler.md"
metadata:
  issue: 1319
---

# rf#1319 transport discontinuity MIDI state reconstruction 設計

## 決定

transport discontinuity の先頭 physical call では、旧コンテキストで配送済みの note をまず解体し、新位置での MIDI 1.0 channel state を deterministic に再構成する。再構成するのは Control Change、Pitch Bend、および still-sounding note のみである。生成列の意味論は `crates/ruviform-plugin-core/src/transport_bridge.rs` の `chase_span_events` API 文書と同じであり、本メモはその採用理由と bridge 側の配送順を固定する。

## duplicate-pitch 契約

採用契約は **defined-loss normalization** である。

- identity `(group, channel, key)` ごとに、plan prefix 中の effective Note On 数から Note Off 数を引いた active count が 1 以上なら、その identity は sounding とみなす。
- chase で再発火するのは最新 Note On 1 件だけである。velocity や channel 状態の代表値はこの最新 Note On から取る。
- active count が 2 以上でも multiplicity を再現しない。超過した active Note On 数を `ChaseStats::duplicate_pitch_collapsed` に計上する。
- discontinuity 解体時の `release_all` も identity ごとに 1 件の synthetic Note Off を生成する。merge の same-key note-off priority により、この Note Off は同 offset の再発火 Note On より先に配送される。

multiplicity re-fire は採用しない。MIDI 1.0 の Note Off は overlapping Note On のどれを終了させたかを識別できず、bridge が複数の Note On を再発火しても後続の Note Off 列を同じ voice multiplicity へ一意に対応づけられない。保持できる wire 表現は identity あたり 1 つの論理 note なので、再発火時にだけ multiplicity を復元すると解体不能な状態を作る。

silent boolean collapse も採用しない。1 件だけ再発火して超過分を何も記録しなければ、入力 plan が重複 attack を含んでいた事実と、再構成で失われた attack 数が観測できない。defined-loss normalization は wire 表現に合わせて 1 件へ正規化しつつ、失った multiplicity を `duplicate_pitch_collapsed` と bridge の `NodeReport::ChaseDuplicatePitchCollapsed` で観測可能にする。

## controller state 契約

再構成対象は MIDI 1.0 channel message のうち次の 2 種類である。

- Control Change: `(group, channel, controller)` を key に最新値を保持する。
- Pitch Bend: `(group, channel)` を key に最新値を保持する。

plan prefix を新位置から backward に走査し、各 key について最初に見つかったイベントだけを最新状態として採用する。position ちょうどにある最新状態は chase しない。そのイベントは通常の span event window が offset 0 で配送するため、chase で重複させない。older value も newer value に置き換えられているので chase しない。

Channel Pressure、Program Change、Poly Pressure は本 slice では再構成しない。Program Change には bank 選択との組合せ、Poly Pressure には note identity との結合、Channel Pressure には利用側の reset semantics があり、CC/Pitch Bend と同じ「最新値をそのまま再送する」契約へ安全に畳めないためである。これらは未対応として無視する。MIDI 2.0 per-note controller、registered controller、banked program change も対象外である。

## 配送順

1 回の discontinuity span の先頭 physical call での source 順は次で固定する。

1. ledger eviction による owed synthetic Note Off
2. 旧コンテキストの `release_all` synthetic Note Off
3. chase による controller state（chase source 内では CC/Pitch Bend が note より先）
4. chase による still-sounding note の再発火（同じ chase source 内で controller の後）
5. scheduled plan window の通常イベント
6. control chunk の held-value priming
7. control chunk の in-window chunk
8. live input

controller と note は 1 つの chase source に入るため source 間 tie-break ではなく、`chase_span_events` が返す category 順で並ぶ。category 内は backward-scan discovery order であり、同じ plan と position に対して deterministic である。`merge_call_events` の stable k-way merge と cross-source note-off priority はこの順序を崩さず、same-key collision では owed Note Off が再 attack に先行する。

## bounded loss と観測

走査は `CHASE_SCAN_BUDGET = 2048` events で打ち切る。note identity table は `NOTE_LEDGER_CAPACITY = 128`、controller state table は `CHASE_CONTROL_CAPACITY = 128`、chase 出力の最大数は `CHASE_EVENT_CAPACITY = 256` である。

loss は silent truncation にしない。

- `ChaseStats::untracked`: note table full で追跡できなかった note event 数
- `ChaseStats::controller_untracked`: controller table full で追跡できなかった CC/Pitch Bend event 数
- `ChaseStats::truncated`: caller scratch に入らず配送されなかった確定 chase event 数
- `ChaseStats::incomplete`: scan budget 未到達の可能性を示す incident flag
- `ChaseStats::duplicate_pitch_collapsed`: defined-loss normalization で再発火しなかった excess active Note On 数

bridge は capacity/budget 系の loss を `NodeReport::ChaseOverflow` に集約する。`incomplete` は失われた event 数ではなく incident なので 1 として数える。duplicate-pitch normalization は capacity/budget overflow ではないため `NodeReport::ChaseDuplicatePitchCollapsed` に分離し、両者を混同しない。

## generation と RT 契約

chase は `event_generation_matches` を通過した plan event だけを使う。bridge は callback head で active plan を snapshot し、snapshot generation が span context の live plan generation と一致しないときは chase しない。mid-callback install で retired plan の stale snapshot から note/controller state を復元することを防ぐためである。

`chase_span_events` は fixed-size table と caller-provided scratch だけを使い、allocation しない。走査 cost は `O(min(prefix, CHASE_SCAN_BUDGET) * (NOTE_LEDGER_CAPACITY + CHASE_CONTROL_CAPACITY))` で bounded である。scan は discontinuity span ごとに最大 1 回で、生成された release/chase は先頭 physical call にだけ乗る。bridge の merge scratch は `ChaseStats::EVENT_CAPACITY` を含む worst-case union で確保し、well-formed な chase が construction 上 truncate しないようにする。
