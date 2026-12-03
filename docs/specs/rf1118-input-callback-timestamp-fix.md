---
id: "SPEC-Rf1118InputCallbackTimestampFix01"
type: "spec"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-input-callback-timestamp-fix.md"
  references:
    - "docs/specs/rf1118-input-chunk-attribution.md"
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "docs/designs/rf1118-input-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の production input timestamp 契約修正 slice の仕様を定める。先行する input attribution slice で、backend raw `callback`/`capture`/`frame_position` が単調でも、adapter が大きな input packet を分割するとき `callback` に chunk-start offset を加算するため、consumer-visible `callback` が `-9,780,200 ns` 逆行すると確認した。本 slice は、その原因層である adapter の timestamp synthesis を修正する。Refs #1118。

公開型、公開 API 形状、output path、driver、CPAL/vendor 実装、consumer repository は変更しない。timestamp clamping、smoothing、monotonicize、backend raw timestamp の fresh-QPC 置換、startup grace や許容逆行幅の緩和は行わない。input の capture provenance と frame position を落とす修正も行わない。

## 修正後の契約

同一 backend input packet から分割された全 consumer chunk は、同じ `InputTimestamp.callback` を保持する。`callback` は backend invocation instant、すなわち host が input callback delivery を観測した instant であり、chunk 先頭 frame の capture media timing ではない。adapter 内で発火した consumer chunk は新しい backend invocation ではないため、chunk ごとの callback instant を合成しない。

`capture` は capture-side media timing として chunk 先頭 frame に対応させる。backend が packet 先頭の capture instant を報告し、chunk が `frame_offset` から始まるとき、その chunk の `capture` は `capture + floor(frame_offset * 1e9 / sample_rate) ns` とする。`frame_position` があるときは `frame_position + frame_offset` とする。いずれも chunk の capture position を表す値として進行させ、固定しない。

`capture` の provenance、`Some`/`None` 境界、`frame_position` の `Some`/`None` 境界は入力された backend 報告を維持する。CPAL path のように backend が capture instant や frame position を報告しない場合は `None` のままとし、adapter が代替値を合成しない。`capture` の `checked_add` 失敗時は、その chunk の元 capture instant を保持し、timestamp を落とさない。clamp や別時刻への置換はしない。

consumer は `callback` を media position として使ってはならない。recorded sample の media placement または continuity 判断が必要な場合は、利用可能な provenance を保つ `capture` と `frame_position` を使う。output path では同じ invocation/media timing の分離を `callback` と `playback` で表す。input path に `playback` はなく、capture side の media timing は `capture` と `frame_position` が担う。

## 要求

1. `read_interleaved` の chunk 分割で、`callback` は元の backend invocation instant を全 chunk にコピーする。
2. `capture` には chunk 先頭 frame の media timing offset を加算し、capture provenance を変更しない。
3. `frame_position` には chunk 先頭 frame 数を加算する。`None` は `None` のままとする。
4. 単一 chunk ではオフセットを 0 とし、入力された `InputCallbackInfo` を変えない。
5. `capture` の `checked_add` 失敗時は元 instant を保持し、timestamp を落とさない。`frame_position` は既存どおり saturate し、wrap しない。
6. backend raw `callback`/`capture`/`frame_position` 自体が逆行または不連続な入力を adapter で補正しない。本修正は adapter が生成していた虚偽の invocation instant を除去するものであり、症状隠蔽ではない。
7. 1056 frames / capacity 480 frames / 48 kHz → `[480, 480, 96]` 分割の deterministic regression test で、近接した次 backend callback に対して consumer-visible `callback` が逆行しないことを示す。
8. 同じ test で `capture` と `frame_position` が chunk position に従って進み、capture provenance が維持されることを示す。
9. overflow、capture 非報告、frame position 非報告の境界を unit test または evidence で説明する。
10. output と input の timestamp 意味を docs で揃え、consumer が media position を必要とする場合に `callback` ではなく output では `playback`、input では `capture`/`frame_position` を使うことを明記する。

## 受入条件との関係

本 slice が直接担うのは、input adapter の production contract correction、deterministic regression evidence、境界条件の unit test、およびローカル canonical verification である。CPAL no-position integration impact、live input backend evidence、Windows EXT-L3 evidence、upstream SysVAD 比較、consumer repository の修正は本 slice では実施しない。それらは NotRun/Deferred として evidence に記録し、Issue を close しない。

## 非目標

- output path の変更
- `InputTimestamp`、`InputCallbackInfo`、`TimestampProvenance` など公開型・公開 API 形状の変更
- capture provenance model の再設計
- timestamp clamping、smoothing、monotonicize、fresh-QPC 置換
- driver、CPAL/vendor、upstream SysVAD、consumer repository の修正
- EXT-L3 workflow 変更
- docs index の更新
- Issue close
