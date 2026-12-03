---
id: "EVID-Rf1118InputCallbackTimestampFix01"
type: "evidence"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix evidence"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  references:
    - "docs/specs/rf1118-input-callback-timestamp-fix.md"
    - "docs/designs/rf1118-input-callback-timestamp-fix.md"
    - "docs/test-specs/rf1118-input-callback-timestamp-fix.md"
    - "docs/impl/ir/rf1118-input-callback-timestamp-fix.md"
    - "docs/impl/exp/rf1118-input-callback-timestamp-fix.md"
    - "evidence/rf1118/input-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix evidence

## evidence の意味境界

本書は production input timestamp 契約修正 slice のローカル evidence index である。CPAL no-position integration impact、live input backend、provisioned audio path、Windows EXT-L3、upstream SysVAD 比較、Issue close の証拠ではない。核心は、backend raw monotonic input に対して adapter chunk 分割後の consumer-visible `callback` series が逆行せず、かつその結果が clamp/smoothing ではなく invocation instant 共有によって得られることである。Refs #1118。

## deterministic regression evidence

対象: `crates/ruviform-audio-device/src/stream.rs::tests::input_callback_state_split_chunks_share_backend_invocation_instant`

固定条件: channels 2、capacity 480 frames、48 kHz、clock domain `MONOTONIC`、capture provenance `Carried`。backend raw `callback`/`capture`/`frame_position` は単調増加する。

| backend input | consumer frames | consumer callback ns | consumer capture ns | frame position |
| --- | ---: | ---: | ---: | ---: |
| 1056 frames, callback 764,730,593,000 / capture 764,708,593,000 / position 1000 | 480 | 764,730,593,000 | 764,708,593,000 | 1000 |
| 同上 | 480 | 764,730,593,000 | 764,718,593,000 | 1480 |
| 同上 | 96 | 764,730,593,000 | 764,728,593,000 | 1960 |
| 480 frames, callback 764,740,812,800 / capture 764,730,593,000 / position 2056 | 480 | 764,740,812,800 | 764,730,593,000 | 2056 |

観測 series:

- frames: `[480, 480, 96, 480]`
- callback: `[764730593000, 764730593000, 764730593000, 764740812800]` ns
- capture: `[764708593000, 764718593000, 764728593000, 764730593000]` ns
- frame position: `[1000, 1480, 1960, 2056]`
- callback delta: `0, 0, +10,219,800` ns — backward jump なし
- capture delta: `+10,000,000, +10,000,000, +2,000,000` ns
- provenance: 4 件とも `Carried`

旧 attribution test の series `[764730593000, 764740593000, 764750593000, 764740812800]` ns と `-9,780,200` ns delta は、修正後 production semantics では発生しない。新しい series は clamp で作られたものではなく、chunk 0/1/2 が同じ backend invocation instant を共有する構造の結果である。

## TDD red evidence

production 修正前に新契約の deterministic oracle を先へ更新し、次を実行した。

```text
mise run test ruviform-audio-device input_callback_state_split_chunks_share_backend_invocation_instant --lib
```

exit 101 で、現行実装の左側 series `[764730593000, 764740593000, 764750593000, 764740812800]` が新契約の右側 series `[764730593000, 764730593000, 764730593000, 764740812800]` と一致しなかった。この red は、旧契約が backend invocation instant を保存しないことを示す。修正後の同じ test は pass した。

## boundary evidence

| boundary | oracle | result |
| --- | --- | --- |
| capture 非報告 | `chunk_input_timestamp_info_preserves_unreported_capture_and_position` | Pass。frame offset 4 の split 後も `capture: None` |
| frame position 非報告 | 同上 | Pass。split 後も `frame_position: None` |
| capture overflow | `chunk_input_timestamp_info_overflow_keeps_original` | Pass。`checked_add` 失敗時に元 capture instant を保持 |
| frame position upper bound | 同上 | Pass。`u64::MAX` に saturate し wrap しない |
| capture provenance | deterministic regression test | Pass。入力 `Carried` を 4 件とも維持 |

CPAL path では `frame_position` が backend 非報告のため `None` であり、この slice はその境界を変えない。`capture` を backend が報告しない場合も `None` のままであり、`callback` や別時刻で代替しない。

## canonical verification

OS は Windows x64 である。

| command | exit | result |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 91、mock integration 16、doctest 6。対象 regression test pass |

vendored CPAL の既存 dead-code / unused warning は残るが、本 slice の変更ではない。修正も抑制もしていない。lint は `-D warnings` lane として exit 0 であり、これら vendored warning で失敗しない現行 repo 契約に従う。

`real_input_e2e` と `virtual_endpoint` の test binary は 0 件で、live input endpoint や provisioned audio path を実行していない。したがって、この evidence は live input attribution や EXT-L3 acceptance として使えない。

## output/input semantics evidence

修正後の意味対応は次のとおりである。

| direction | invocation / delivery ordering | media timing / position |
| --- | --- | --- |
| output | `OutputTimestamp.callback` | `OutputTimestamp.playback` |
| input | `InputTimestamp.callback` | `InputTimestamp.capture` と `InputCallbackInfo.frame_position` |

consumer は media position を必要とするとき `callback` を使わない。output では `playback`、input では利用可能な `capture`/`frame_position` を使う。input の `capture`/`frame_position` は optional/backend dependent であり、非報告 backend では代替合成しない。

## consumer impact evidence

consumer repository は変更していない。既存の静的調査では、Synvelis input production は `frame_position` を優先し、position がない場合だけ capture stamp を placement seed / continuity validation に使う。本 slice の `callback` 修正は、その公開契約に従う sample placement の主経路を変えない。CPAL no-position path での integration impact は未実施であり、consumer Pass/Fail を主張しない。

nonzero offset chunk の `capture` は packet 先頭の backend 報告値と sample rate から adapter が計算する。本 slice は公開 provenance model を変更せず、入力された provenance labelを維持する。したがって、この evidence は backend が consumer chunk ごとに capture instant を直接測定したことを意味しない。provenance model の再分類が必要かは公開契約と consumer compatibility の後続判断である。

## fact / inference / unresolved

### Fact

- 修正後の input adapter は nonzero offset chunk の `callback` を元の backend invocation instant のまま返す。
- `capture` は frame-time offset 分進み、provenance を維持する。
- `frame_position` は frame offset 分進み、`None` は `None` のままである。
- monotonic raw backend input に対し、consumer-visible `callback` series は逆行しなかった。
- 上記 canonical verification は exit 0 だった。

### Inference

- callback regression の原因だった invocation instant と media timing の混同は、input split chunk synthesis では除去された。
- `capture`/`frame_position` の progression を維持したまま、`callback` だけを invocation ordering の値へ限定できる。

### Unresolved

- CPAL no-position path の integration impact: NotRun。
- live input backend / provisioned audio path / Windows EXT-L3 evidence: NotRun。
- upstream SysVAD comparison / R05-R07: NotRun。
- capture provenance model の再分類: Deferred。
- consumer repository における最終受入: NotRun。consumer 影響は調査・記録のみ。

## 後続に必要な evidence

- position 非報告 backend を模した integration fixture。capture stamp fallback が派生 capture をどう扱うかを確認する。
- live input backend または provisioned EXT-L3 lane での capture timestamp jitter/margin 測定。
- consumer 側で `callback` を media position として扱う残存箇所がないかの確認。
