---
id: "SPEC-Rf1118OutputCallbackTimestampFix01"
type: "spec"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix"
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
    - "docs/test-specs/rf1118-output-callback-timestamp-fix.md"
  references:
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "docs/specs/issue-1034-render-timestamp-contract.md"
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の production output timestamp 契約修正 slice の仕様を定める。先行する attribution slice で、CPAL/WASAPI raw timestamp は monotonic であり、逆行は adapter が large backend callback を分割するとき `callback` にも chunk-start offset を加算することで生じると確立した。本 slice は、その原因層で修正する。

公開型、公開 API 形状、consumer oracle、driver、CPAL/vendor 実装は変更しない。timestamp clamping、smoothing、monotonicize、backend raw timestamp の fresh-QPC 置換、startup grace や許容逆行幅の緩和は行わない。input path の production semantics も変更しない。

## 修正後の契約

同一 backend callback から分割された全 consumer chunk は、同じ `OutputTimestamp.callback` を保持する。`callback` は backend invocation instant であり、chunk 先頭 frame の media timing や再生予定時刻ではない。adapter 内で発火した consumer chunk は backend invocation ではないため、chunk ごとの callback instant を合成しない。

`playback` には、backend-reported な buffer head の予定再生 instant に chunk 先頭 frame の `frame_offset / sample_rate` 秒を加えた推定値を引き続き使う。この値は backend が個々の consumer chunk を測定した instant ではない。`playback` は optional/backend dependent のままとし、`None` を維持する。

consumer は `callback` を media position として使ってはならない。media timing が必要な場合は `playback` を使う。`callback` の同一 stream epoch 内単調非減少 oracle は維持し、同一値の繰り返しは regression ではない。

## 要求

1. `write_interleaved` の chunk 分割で、`callback` は元の backend invocation instant を全 chunkにコピーする。
2. `playback` だけに `frame_offset * 1e9 / sample_rate` ns の整数オフセットを加算する。単一 chunk ではオフセットを 0 とする。
3. `playback` の `checked_add` 失敗時はその chunk の元の `playback` instant を保持し、timestamp を落とさない。clamp や別時刻への置換はしない。
4. backend raw `callback` 自体が逆行する入力を adapter で補正しない。本修正は adapter が生成していた虚偽の invocation instant を除去するものであり、症状隠蔽ではない。
5. `docs/specs/chunk-timestamp-synthesis.md` と `docs/test-specs/chunk-timestamp-contracts.md` を契約 revision として更新し、旧「callback/playback 双方加算」規則との差を明記する。
6. 1056 frames / capacity 480 frames / 48 kHz → `[480, 480, 96]` 分割の deterministic regression test で、近接した次 backend callback に対して consumer-visible `callback` が逆行しないことを示す。
7. 同じテストで `playback` が chunk ごとに +0 ms / +10 ms / +20 ms 進むことを示す。
8. input path の同型構造は調査だけ行い、実害の measured evidence がないため NotRun/Deferred として evidence に記録する。

## 受入条件との関係

Issue 受入条件のうち、本 slice が直接担うのは原因層修正、原因 Property の回帰テスト、ローカル canonical/test evidence である。rf1034 baseline case を複数回 provisioned run で effective regressions 0 と確認する統合検証、Windows EXT-L3 evidence、upstream SysVAD 比較、R05-R07 は merge 後または後続 slice で Coordinator が確認する。本 slice だけで Issue を close しない。

## 非目標

- 公開 API の型変更、公開型への invocation/media timing フィールド追加
- consumer harness の Pass/Fail oracle 緩和
- input path の意味論変更
- driver、CPAL/vendor、consumer repository の修正
- upstream SysVAD 比較
- docs index の更新
- Issue close
