---
id: "SPEC-034JOoOaExdxXgKrQ80l7x"
type: "spec"
status: "approved"
title: "chunk 分割時の OutputCallbackInfo timestamp 合成"
created: "2026-10-21"
updated: "2026-12-03"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/59"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  changes:
    added: []
    modified:
      - type: "file"
        path: "crates/ruviform-audio-device/src/convert.rs"
      - type: "file"
        path: "crates/ruviform-audio-device/src/stream.rs"
      - type: "file"
        path: "crates/ruviform-audio-device/src/device.rs"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by:
    - "../plans/implement-issue-59-chunk-timestamp.md"
    - "../adr/chunk-outputcallbackinfo-timestamp.md"
  depends-on:
    - "../designs/audio-device-boundary-and-poc.md"
    - "../adr/select-audio-device-backend.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../../AGENTS.md"
    - "./rf1118-output-callback-timestamp-fix.md"
  refines: []
  refined-by: []
  derives-from:
    - "../designs/audio-device-boundary-and-poc.md"
    - "../adr/select-audio-device-backend.md"
  derived-by:
    - "../adr/chunk-outputcallbackinfo-timestamp.md"
    - "../designs/chunk-timestamp-design.md"
    - "../plans/implement-issue-59-chunk-timestamp.md"
    - "../designs/rf1118-output-callback-timestamp-fix.md"
  verifies: []
  verified-by:
    - "../test-specs/chunk-timestamp-contracts.md"
    - "../test-specs/rf1118-output-callback-timestamp-fix.md"
  references:
    - "https://github.com/scarecrow173/ruviform/pull/47"
    - "https://github.com/scarecrow173/ruviform/issues/25"
    - "./issue-1034-render-timestamp-contract.md"
    - "./rf1118-adapter-chunk-attribution.md"
  defers: []
  deferred-by: []
---

# chunk 分割時の OutputCallbackInfo timestamp 合成

## What Should Be Built

`write_interleaved` が backend callback の frame count を `frames_capacity` ごとの複数 chunk に分割するとき、consumer へ渡す `OutputCallbackInfo` で backend invocation instant と media timing を混同しない。同一 backend callback から分割された全 chunk は同じ `timestamp.callback` を共有し、`timestamp.playback` だけを chunk 先頭 frame の media timing offset 分進める。

本書は 2026-12-03 の契約 revision を含む。rf#1118 の attribution で、従来の「`callback` と `playback` の両方に chunk-start offset を加算する」規則が backend invocation instant の意味を破り、consumer-visible timestamp を逆行させると確定した。この revision は、その旧規則の `callback` 加算部分を取り消す。`playback` に対する chunk-start offset 合成は維持する。

## Why Now

当初の Issue #59 では、全 chunk に同一 instant を渡す近似によって chunk 先頭の再生時刻が失われることが問題だった。一方、rf#1118 では、chunk-start offset を `callback` にも加算した結果、adapter 内部の分割 chunk が backend invocation ではない時刻を invocation instant として公開し、次の backend callback に対して逆行することが分かった。

`OutputTimestamp.callback` の公開意味は callback fired instant であり、rf#1034 の同一 stream epoch 内単調性 oracle もその意味に依存する。backend callback は consumer chunk ごとに新しく発火するわけではないため、分割 chunkに別々の callback instant を合成する根拠はない。media position が必要な consumer は `callback` ではなく `playback` を使う。

## Users and Value

- engine 実装者: `callback` を backend invocation ordering/diagnostics に使い、`playback` を media timing に使い分けられる
- adapter 利用者: backend callback が分割されても、`callback` の同一 stream epoch 内単調性を backend raw timestamp の性質として解釈できる
- 検証担当者: adapter が timestamp を clamp せず、invocation instant を正しく保存していることを deterministic test で確認できる

## Scope

### In Scope

- `DataCallbackState` に `sample_rate`（`u32`、Hz）を保持し、open 時 `negotiated.stream.sample_rate` から取得する
- `write_interleaved` の per-chunk `OutputCallbackInfo` 合成: `playback` にだけ `chunk_start_frame * 1e9 / sample_rate` ナノ秒（`MediaTime` at `DEVICE_CLOCK_TIMEBASE` 整数 tick）のオフセットを `checked_add` で加算する
- 同一 backend callback から分割された全 chunk で `callback` を同一値に保つ
- `playback` 合成不能時（`checked_add` 失敗）のフォールバック: その chunk の `playback` にはオフセットを適用せず元の値を渡す。`callback` は合成対象ではないため、この失敗で変わらない
- per-chunk timestamp の単体テストと、1056-frame backend callback が 480/480/96 に分割された後に近接した backend callback が来ても consumer `callback` timestamp が逆行しない deterministic regression test

### Out of Scope

- `MasterClock` への実配線（Issue #25）
- 公開型の追加・変更。`OutputTimestamp` / `OutputCallbackInfo` の型形状は変えない
- backend からの追加 timestamp 報告の活用。cpal が backend invocation 1 回につき 1 組の timestamp を提供する前提は維持する
- input path の production semantics 変更。構造上の類似調査と evidence 記録だけを行う
- timestamp clamping、smoothing、monotonicize、backend raw timestamp の fresh-QPC 置換、startup grace や許容逆行幅の緩和
- consumer oracle、driver、CPAL/vendor 実装の変更

## Requirements

- `callback` は backend invocation instant とする。同一 backend callback から分割された chunk では同じ値を繰り返してよく、この繰り返しは regression ではない
- `callback` を frame position、chunk-start media timing、または再生予定時刻として使ってはならない。media timing が必要な consumer は `playback` を使う
- `playback` は backend-reported な buffer head の予定再生 instant に、chunk 先頭 frame の `f_k / sample_rate` 秒を加えた media timing 推定値とする。backend が測定した per-chunk instant ではないことを隠さない
- `playback` は optional/backend dependent のままとする。`None` の場合は `None` を維持し、`callback` や別値で代替しない
- オフセットは `f_k * 1e9 / sample_rate` を整数除算でナノ秒へ変換する。半端フレーム以下の誤差は tick 粒度で切り捨てる
- `checked_add` が失敗した場合、その chunk の `playback` は元値を渡す。timestamp を落とさないが、合成値を clamp したり別時刻へ置き換えたりもしない
- 単一 chunk（`n <= max_chunk`）ではオフセット 0 とし、`callback`/`playback` とも backend 報告値の写像を変えない
- RT 契約維持: 合成は整数演算のみ・確保なし・`Copy` 値型のままとする
- backend raw `callback` が逆行した場合に adapter で補正しない。本契約は逆行の隠蔽ではなく、adapter が生成していた虚偽の invocation instant を除去する修正である

## Acceptance Criteria

- [x] chunk 分割時（`n > max_chunk`）、k 番目 chunk の `callback` が元 instant と一致し、`playback` が元 instant + `f_k * 1e9 / sample_rate` ナノ秒に一致する（単体テスト）
- [x] 1056 frames / capacity 480 frames / 48 kHz の backend callback が consumer frames `[480, 480, 96]` に分割され、3 件とも同じ `callback` を持つ。直後に近接した 480-frame backend callback が来ても consumer-visible `callback` 系列が逆行しない
- [x] 同じ deterministic regression test で `playback` が chunk ごとに +0 ms / +10 ms / +20 ms 進む
- [x] `playback: None` の場合も panic せず、`playback` は `None` のまま、`callback` は全 chunk で同じ値を保つ
- [x] `playback` の `checked_add` 失敗時に元 instant がそのまま渡る（フォールバックテスト）
- [x] 単一 chunk 時（`n <= max_chunk`）は instant が変化しない
- [x] `mise run test ruviform-audio-device` が pass する

## Deferred Design Concerns

- `playback` の合成値は buffer position に基づく推定であり、backend が個々の consumer chunk を測定した DAC 時刻ではない。backend から richer timestamp が得られる場合の provenance 表現は別設計とする
- input path にも `callback`/`capture` を進める同型の合成構造がある。output と違って capture instant は frame 0 の media timing を直接表すため、同じ修正を機械的に適用しない。実害の measured evidence がない間は production input path を変更しない
- consumer が `callback` を media position として使っている場合は `playback` への移行を検討する。ただし `playback` は optional/backend dependent であり、hardware latency を含むため、代替契約の全面再設計は本 revision の範囲外とする

## Sources and Relations

- Issue [#59](https://github.com/scarecrow173/ruviform/issues/59) — PR #47 レビュー指摘の追跡
- Issue [#1118](https://github.com/scarecrow173/ruviform/issues/1118) — adapter attribution と production contract revision の根拠
- [../designs/audio-device-boundary-and-poc.md](../designs/audio-device-boundary-and-poc.md)「コールバック配管」— 近似の明記と「厳密な per-chunk timestamp 合成は将来検討」の保留項
- [../adr/select-audio-device-backend.md](../adr/select-audio-device-backend.md) — cpal 採否・timestamp 提供範囲の前提
- [./issue-1034-render-timestamp-contract.md](./issue-1034-render-timestamp-contract.md) — `callback` を同一 stream epoch 内の単調性 oracle に使う consumer 契約
- [./rf1118-adapter-chunk-attribution.md](./rf1118-adapter-chunk-attribution.md) — 旧契約が生成した backward jump の attribution evidence
- [./rf1118-output-callback-timestamp-fix.md](./rf1118-output-callback-timestamp-fix.md) — 本 revision を適用する production 修正 slice
