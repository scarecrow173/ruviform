---
id: "TSPEC-034JOtlBoKc1LUny4Iu67z"
type: "test-spec"
status: "approved"
title: "chunk timestamp 合成の契約テスト"
created: "2026-10-21"
updated: "2026-12-03"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/59"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on: []
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "./rf1118-output-callback-timestamp-fix.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by: []
  verifies:
    - "../specs/chunk-timestamp-synthesis.md"
  verified-by: []
  references:
    - "https://github.com/scarecrow173/ruviform/issues/25"
    - "../specs/issue-1034-render-timestamp-contract.md"
  defers: []
  deferred-by: []
---

# chunk timestamp 合成の契約テスト

## Purpose

`write_interleaved` の chunk 分割時に、consumer へ渡す `OutputCallbackInfo` が backend invocation instant と chunk-start media timing を区別することを検証する。本書は 2026-12-03 の契約 revision に合わせた oracle である。rf#1118 で確定した backward jump は adapter が `callback` を進めたことへの回帰テストで防ぎ、timestamp clamping や oracle 緩和では隠さない。

## Feature

`OutputCallbackInfo` per-chunk timestamp 合成（`ruviform-audio-device`）

## Rules

- Rule: 同一 backend callback から分割された全 chunk の `callback` instant は元の backend invocation instant と一致する
- Rule: chunk 先頭フレーム `f_k` に対し `playback` instant だけが `f_k * 1e9 / sample_rate` ナノ秒だけ base instant から進む
- Rule: `callback` の繰り返しは regression ではない。consumer は `callback` を media position として解釈せず、media timing には `playback` を使う
- Rule: `playback: None` でも panic せず `playback` は `None` のまま維持される
- Rule: `playback` の `checked_add` 失敗時はその instant に元値を渡し、timestamp を失わない
- Rule: 単一 chunk（`n <= max_chunk`）では `callback`/`playback` が変化しない（オフセット 0）
- Rule: 合成は整数演算のみ・確保なし・RT 契約を破らない

## Examples

- Given `frames_capacity = 4`・`sample_rate = 48000`・10 フレームの入力、When `write_interleaved` を実行、Then chunk 0/1/2 の `callback` instant はすべて base と一致し、`playback` instant は base + 0 / `4*1e9/48000` / `8*1e9/48000` ns である（≈ 83_333ns / 166_666ns — 1ns 未満の端数は tick 粒度で切捨て）
- Given 1056 frames・`frames_capacity = 480`・`sample_rate = 48000` の backend callback、When adapter が consumer callback を 480/480/96 frames に分割する、Then 3 件の `callback` instant は同一値で、`playback` instant は +0 ms / +10 ms / +20 ms 進む
- Given 上記の分割に続いて近接した 480-frame backend callback、When backend raw callback instant が単調増加する、Then consumer-visible `callback` instant 系列も逆行しない
- Given `playback: None` の `OutputCallbackInfo`、When chunk 分割が発生、Then `callback` は全 chunk で同じ値を保ち、`playback` は `None` のまま
- Given base `playback` instant が `i64::MAX` 近傍で `checked_add` が `Err`、When chunk 分割が発生、Then その chunk の `playback` instant は元値のままで、`callback` は base invocation instant のまま
- Given `n <= max_chunk`、When `write_interleaved` を実行、Then `info` は変更されない（`callback`/`playback` が base と一致）

## Guarantees

- `DataCallbackState` の `sample_rate` は `negotiated.stream.sample_rate`（`u32`）で open 時に確定し、callback 内で変わらない
- `MediaDuration`/`MediaTime::checked_add`/`DEVICE_CLOCK_TIMEBASE` の既存 API のみで playback offset を合成する
- `OutputCallbackInfo`/`OutputTimestamp`/`MediaTime` は `Copy` 値型のまま
- deterministic regression test は backend raw callback input の単調性を明示し、adapter 構造によって consumer-visible `callback` が逆行しないことを確認する。clamp や smoothing で後付け修正しない
- backend raw `callback` 自体が逆行する入力に対して adapter が補正しないことは、既存の pass-through テストで担保する

## Non-goals

- backend 真の DAC 時刻との一致。合成 `playback` はバッファ内位置に基づく推定であり、backend-measured per-chunk instant ではない
- `MasterClock` 実配線（Issue #25）
- cpal 以外 backend の timestamp 契約
- input path production semantics の変更または同型修正の妥当性判定
- startup grace、許容逆行幅、consumer oracle の緩和
