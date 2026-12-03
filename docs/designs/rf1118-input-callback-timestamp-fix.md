---
id: "DESIGN-Rf1118InputCallbackTimestampFix01"
type: "design"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-callback-timestamp-fix.md"
  references:
    - "docs/designs/rf1118-input-chunk-attribution.md"
    - "docs/specs/rf1118-input-chunk-attribution.md"
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix 設計

## 採択

backend invocation instant と capture-side media timing を分離する。同一 backend input packet から分割された consumer chunk は `callback` を共有し、`capture` と `frame_position` だけを chunk 先頭の capture position に合わせて進める。

この設計は、`InputTimestamp.callback` の公開意味を保つ最小の整合的変更である。`callback` は host-observed delivery instant であり、recorded sample の ADC capture instant ではない。同一 packet から複数の consumer chunkを作っても、backend invocation が複数回発生するわけではない。したがって、chunk ごとに異なる invocation instant を合成する根拠はない。

## データ形状と責務

対象データは `InputCallbackInfo` である。

```text
InputCallbackInfo
├─ timestamp.callback       backend invocation / host-observed delivery instant
├─ timestamp.capture        frame 0 相当の capture media timing + provenance (optional)
├─ clock_domain             timestamp の clock domain
└─ frame_position           frame 0 の capture-clock position (optional)
```

chunk 分割は sample delivery の adaptation であり、backend invocation の複製ではない。このため `callback` は input packet 単位の値、`capture` と `frame_position` は sample range 単位の値として扱う。`clock_domain` は全 chunk で不変である。

## 写像

`frame_offset` から始まる chunk には次の写像を適用する。

```text
callback'       = callback
capture'        = capture + floor(frame_offset * 1e9 / sample_rate) ns
frame_position' = frame_position + frame_offset
```

`sample_rate == 0` または `frame_offset == 0` では元の info を返す。`capture` の `checked_add` が失敗した場合は、その chunk の capture だけ元値を返す。`frame_position` は既存どおり `u64` 上限で saturate し、wrap しない。`capture: None` と `frame_position: None` は `None` のまま維持する。`callback` は加算対象ではないため、overflow fallback の影響を受けない。

公開型、`MediaTime`、`MediaDuration`、RT 契約は変更しない。合成は整数演算のみで allocation を伴わない。

## capture provenance の境界

nonzero frame offset chunk の `capture` 値は、packet 先頭の backend 報告値と stream sample rate から adapter が計算する。本 slice は公開 provenance model を変更せず、入力された provenance label をそのまま維持する。したがって、この値を backend が consumer chunk ごとに直接測定した instant として docs や evidence に記録してはならない。

provenance label をどう再分類すべきかは consumer compatibility を含む公開契約の論点であり、本 slice の範囲外とする。今回の修正は provenance を落とさず、合成の事実を文書と test-spec に明示する。これは timestamp の隠蔽ではなく、`callback` 契約修正に必要な範囲を超えて公開意味論を変えない選択である。

## output との意味対応

output と input で使う媒体時刻の field は異なるが、責務分離は同じである。

| direction | invocation / delivery ordering | media timing / position |
| --- | --- | --- |
| output | `OutputTimestamp.callback` | `OutputTimestamp.playback` |
| input | `InputTimestamp.callback` | `InputTimestamp.capture` と `InputCallbackInfo.frame_position` |

consumer が media placement を必要とする場合、output では `playback`、input では `capture`/`frame_position` を使う。どちらの direction でも `callback` を media position として使わない。

## 却下・延期した案

- `callback` と `capture` の両方を固定する案は、chunk 先頭 frame の capture media timing を失うため却下する。
- output と同じく `playback` だけを進める案は、input に `playback` field がないため採用できない。
- adapter 後で timestamp を clamp または monotonicize する案は、backend の真の異常と合成 artifact を区別できなくするため却下する。
- 分割をやめる案は、bounded scratch と consumer capacity contract を破るため却下する。
- capture provenance の再分類は、公開契約と consumer compatibility の判断を伴うため本 slice では行わない。合成の事実を隠さず、後続の設計論点として残す。

## 影響と残リスク

- 同一 backend input packet 内の consumer chunk で `callback` が同値になる。同値繰り返しは invocation ordering の逆行ではない。
- `capture` は chunk 先頭 media timing として進むが、raw backend capture 自体が jitter または discontinuity を持つ場合に adapter で補正しない。
- CPAL no-position path では `frame_position` が `None` のままである。consumer impact は調査・記録だけとし、integration evidence は後続で取得する。
- 本 slice はローカル deterministic/unit/canonical 検証までであり、live input backend と Windows EXT-L3 判定は後続の検証境界に残る。
