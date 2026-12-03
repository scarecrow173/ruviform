---
id: "DESIGN-Rf1118OutputCallbackTimestampFix01"
type: "design"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
  references:
    - "docs/designs/rf1118-adapter-chunk-attribution.md"
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "docs/specs/issue-1034-render-timestamp-contract.md"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix 設計

## 採択

`docs/designs/rf1118-adapter-chunk-attribution.md` の選択肢 A を採択する。backend invocation instant は分割 chunk 間で共有し、chunk-start offset は `playback` の media timing 側だけへ適用する。

この設計は、`OutputTimestamp.callback` の既存の公開意味を保つ最小の整合的変更である。rf1034 契約は `callback` を backend invocation/callback-fired instant とし、同一 stream epoch 内で単調非減少を要求する。同一 backend callback から生成された consumer chunk は backend invocation ではないので、chunk ごとに異なる invocation instant を合成する根拠はない。

## playback の決定

`playback` は現行の chunk-start media timing 意味を維持する。chunk 先頭 frame `f_k` の予定再生 instant は、buffer head の backend-reported playback instant からおよそ `f_k / sample_rate` 秒後である。この意味は Issue #59 で解決しようとした chunk 先頭 media timing の喪失を防ぐ。

ただし、合成 playback は backend-measured per-chunk instant ではない。backend は invocation 1 回につき 1 組の timestamp を返し、adapter は buffer position から推定する。この provenance を rustdoc と仕様に明記し、`playback` optional/backend dependent の性質は変えない。`None` を代替合成しない。

## 実装形状

`crates/ruviform-audio-device/src/convert.rs::chunk_timestamp_info` で次の写像を行う。

```text
callback' = callback
playback' = playback + floor(frame_offset * 1e9 / sample_rate) ns
```

`sample_rate == 0` または frame_offset 0 では元の info を返す。playback の `checked_add` が失敗した場合は、その playback だけ元値を返す。callback は加算対象ではないため overflow fallback の影響を受けない。公開型、`MediaTime`、`MediaDuration`、RT 契約は変更しない。

## 却下・延期した案

- B: `callback` を synthesized chunk-start instant と再定義する案は、rf1034 の invocation instant 契約と単調性 oracle を破壊するため却下する。
- C: invocation instant と chunk-start media timing を公開型で分離する案は意味分離としては明示的だが、公開 API 変更であり本 slice の境界外である。`playback` が既に media timing 側の値を持つため、今回は型変更なしで責務を分ける。
- D: consumer oracle の役割分離だけでは adapter が虚偽の invocation instant を公開する原因は残る。oracle 緩和も禁止されているため採用しない。
- E: chunk 分割禁止は bounded scratch と RT 負荷の設計を壊すため採用しない。
- clamp/smoothing/monotonicize/fresh-QPC 置換は、backend invocation instant の保存ではなく症状隠蔽であるため採用しない。

## input path の構造調査

input path の `read_interleaved` / `chunk_input_timestamp_info` も chunk offset を `callback` と `capture` の双方へ加算し、`frame_position` を進める。構造上は output と同型である。

ただし input timestamp では `capture` が frame 0 の capture instant として media timing を直接表し、chunk 先頭 frame の capture instant を進めること自体には意味がある。`callback` を進めることの是非はあるが、rf#1118 の measured evidence は output path に限定される。本 slice では input の実害を測定していないため、production input path は変更しない。結果は Deferred/NotRun として `evidence/rf1118/output-callback-timestamp-fix.md` に記録する。

## 影響と残リスク

- 同一 backend callback 内の consumer chunk で `callback` が同値になる。rf1034 の単調非減少 oracle は同値を regression としないため整合する。
- `callback` を chunk media position として使っていた consumer は誤用になる。契約文書で `playback` 使用を明確化する。
- `playback` の跨 callback 値は adapter で補正しない。backend raw playback 自体の provenance と optional 性を保持する。
- 本 slice はローカル deterministic/unit/canonical 検証までであり、rf1034 baseline の複数回 provisioned run と EXT-L3 判定は merge 後の統合検証に残る。
