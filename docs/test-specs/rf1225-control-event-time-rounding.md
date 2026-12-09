---
id: "TSPEC-Rf1225ControlRounding01"
type: "test-spec"
status: "proposed"
title: "rf#1225 control event time rounding — test spec"
created: "2026-12-09"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1225"
  verifies:
    - "docs/specs/rf1225-control-event-time-rounding.md"
    - "docs/designs/rf1225-control-rounding-contract-judgment.md"
  references:
    - "docs/discovery/rf1225-control-rounding-inventory.md"
metadata:
  issue: 1225
---

# rf#1225 control event time rounding — test spec

## Purpose

control event の time conversion contract が、defined rounding、exact-only rejection、collision ordering、tempo segment、loop refire を混同しないことを固定する。対象テストは `crates/ruviform-audio-plugin-bridge/tests/param_delivery.rs` の `rf1225_*` oracle とする。production implementation の意味を変えず、契約が変わった場合にFailできることを優先する。

## Fixture

独立 fixture は 3000 BPM / 48 kHz とする。この条件では 1 beat = 960 frame であり、`BeatPosition::new(n, 1920)` の ideal position は `n/2` frame である。偶数 `n` は frame-exact、奇数 `n` は exact half-frame tie になる。rf#1220 の 7603/7605/7681 fixture は使わない。

## Rules

- Rule: frame-exact positive control は rounding を伴わず、exact engine frame に届く。call boundary 上の event は half-open interval に従って次の physical call に属する。
- Rule: odd `n` の half-frame phase は single `NearestEven` で丸める。`n=1,3,5,7` はそれぞれ frame `0,2,2,4` になる。隣接 tie が down/up へ分かれることを確認する。
- Rule: delivery は rounded frame grid を観測し、元の half-frame phase を復元しない。
- Rule: `n=127` と `n=129` は distinct な authored rational position だが、`beat_to_media` で frame 64 に rounding collision を起こす。oracle はこの equality を直接確認し、sub-frame phase が conversion 地点で失われることを示す。wire ordering は `(position_ticks, source_sequence)` に従い、insertion order や pre-rounding rational order から復元しない。同一 parameter では source-order last-wins の前提を保つ。
- Rule: 96 kHz base の 1 tick は 48 kHz frame baseで exact conversion できず、plan builder は reject する。builder は implicit rounding fallback を行わない。現行公開 error は `Error::TimeOverflow` であることを oracle で固定する。
- Rule: tempo segment change をまたぐ conversion は、各 authored beat が属する segment に従う。constant tempo へ縮退した実装は oracle で検出する。
- Rule: loop boundary では rounded frame grid が occurrence ごとに同じ位置で再発火する。loop wrap で再丸めや位相修復を行わない。
- Rule: 上記の検証は plugin へ届く `EventList` の `(frame_offset, param_id, value)` で行い、変換だけのユニット assertion に閉じない。fine-base rejection のように plan に入らないケースは builder 境界で検証する。

## Examples

- Given: 3000 BPM / 48 kHz、`n=128` と `n=256` When: 256 frame render Then: frame 64 と frame 128 に届き、後者は次 call の offset 0 になる。
- Given: `n=125` と `n=131` When: conversion Then: ideal 62.5/65.5 frame が nearest-even で frame 62/66 になり、その offset で届く。
- Given: `n=129` seq0、`n=127` seq1 を seq1, seq0 の順で insert When: どちらも frame 64 へ丸まる Then: plan ordering は seq0, seq1 となり、wire order も同じ順になる。insertion order を写す実装ではこの oracle は Fail する。
- Given: 96 kHz `MediaTime` 1 tick When: 48 kHz frame baseの plan builder へ渡す Then: event は plan に入らず `Error::TimeOverflow` になる。
- Given: beat 0.5 で 3000 BPM から 1500 BPM へ変わる tempo map When: beat 0.75 を conversion Then: constant tempo の 720 frame ではなく 960 frame になる。
- Given: loop `[0,192)` と rounded frame 128/190 の events When: 384 frame render Then: 各 lap の対応する physical call で同じ offset 32/94 が再発火する。

## Guarantees

- frame-exact positive control だけでなく、half-frame phase と tie-to-even が plugin delivery まで検証される。
- rounding collision で `source_sequence` が ordering owner であることが検証される。
- fine-base direct `MediaTime` が exact-only rejection であることが検証される。
- tempo segment と loop occurrence が rounding contract と独立に保たれることが検証される。
- oracle が現行 error vocabulary を明示するため、後続 issue で語彙を変える場合は意図的な契約変更として diff に現れる。

## Non-goals

- exact rational scheduling、sub-frame delivery、audio-rate continuous control の実装検証。
- rf#318 の activation 判定そのもの。
- production implementation の変更。
- rt_ no-alloc lane の追加。今回追加した oracle は非 RT integration/evidence テストである。

## Risk

この規約を外すと、rounding を exactness と誤認した修正、builder での暗黙 rounding、collision 後の位相復元、offline/live の意味誤読が入る。逆に oracle を現行挙動の単なる写し取りとして扱うと、後続設計で必要な契約変更を検出できない。したがって期待値は fixture arithmetic と spec の両方から独立に説明できる形を維持する。
