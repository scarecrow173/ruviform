---
id: "SPEC-rf1220-ppqn-musical-transport-precision"
type: "spec"
status: "implemented"
title: "rf#1220 PPQN musical transport precision 仕様"
created: "2026-12-08"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "docs/designs/rf1220-ppqn-musical-transport-precision.md"
    - "https://github.com/scarecrow173/ruviform/issues/1220"
metadata:
  issue: 1220
---

# rf#1220 PPQN musical transport precision 仕様

## スコープ

本仕様は rf#1220 設計（推奨案 A: exact rational position を transport contract に追加）の実装 slice が満たすべき契約を定義する。frame-indexed PCM、scheduler split、イベント配送の契約は対象外とし、musical transport position の精度、wire 表現、adapter mapping、diagnostics seam に限定する。設計が draft のため本仕様も draft であり、設計決裁後に内容を確定する。

## 用語

- exact position: `media_to_beat` が返す丸められていない rational beat position。
- legacy projection: `TempoMap::time_info(beat, ppqn)` による `NearestEven` integer tick 投影。
- adapter PPQN: CLAP/VST3 fixture 側が tick 解釈に使う PPQN（現行 fixture は 960）。
- project PPQN: consumer が plan に渡す PPQN（synvelis では project 由来、例 480）。

## 契約

### C1: exact position の保持

`call_transport_info` は musical transport が完全（tempo map と PPQN が双方存在）なとき、media position から得た exact beat position を破棄せず、`TransportInfo` の optional exact position snapshot へ保持しなければならない。この保持は legacy projection の成否に連結しない。exact position は正規化済み rational `(num: i64, den: u32)` で、`den != 0`、allocation-free の `Copy` 値として表現される。

### C2: legacy projection の併存

legacy `MusicalTimeInfo` の `position_ticks`/`bar_start_tick`/`ppqn` は従来どおり `time_info` の `NearestEven` 投影で計算する。exact position を供給しても legacy field の意味を変えない。exact position が存在しない transport（musical データ欠損を含む）は現行と同一の振る舞いとする。

### C3: wire 表現

exact position は wire transport の versioned extension として encode/decode される。WIRE_VERSION を bump せずに非 zero reserved を受け入れてはならない。decode は未知の version/presence、`den == 0`、非正規化を malformed として拒否する。shm slot の `TRANSPORT_LEN` を変えない実装を第一候補とし、変える場合は in-flight byte budget の再検証を必須とする。

### C4: adapter mapping の優先順位

CLAP/VST3 host adapter は exact position と adapter-facing musical context（少なくとも integer legacy projection、tempo、signature/bar 情報を含む `MusicalTimeInfo`）が同じ block に存在するとき、ABI native の連続 beat/PPQ field（CLAP `song_pos_beats`、VST3 `projectTimeMusic`）を exact position から単回で変換する。exact position がない場合だけ legacy `position_ticks / ppqn` を使う。legacy fallback は exact position を持つ block と混在させない（同一 block 内で矛盾する位置を配信しない）。`media_to_beat` は成功したが `time_info` による legacy projection または bar-start 構成が失敗した block では、exact position は transport contract と diagnostics に残るが、tempo/signature を伴う adapter-facing musical context は構成できないため `musical` は absent とする。adapter は exact position だけから tempo/signature を捏造せず、musical timeline flag を立てず、失敗を黙って integer quantization fallback へ戻さない。

### C5: 精度保証

project PPQN480 / adapter PPQN960 / 3000.000 BPM / 48 kHz の tiny interior split（1+99 / 99+1 frame）において、B1/B99 とも click 位置が media frame に対して exact でなければならない。half-frame phase が ±1 adapter tick に量子化されてはならない。この契約は exact rational に基づくものであり、特定 PPQN への integer 投影への依存を排除する。

### C6: diagnostics seam

per-call の transport 観測を行う固定長 `Copy` record の seam を提供する。record は media position、exact beat と presence、legacy `position_ticks`/`ppqn`、plan generation/tempo revision/transport generation、physical call geometry を含む。RT path では bounded non-blocking handoff への push のみ行い、整形・I/O・allocation を行わない。queue full では record を捨て drop count を増やす。observer は opt-in であり、無効時は allocation-free fast path を維持する。

### C7: RT contract

exact rational conversion、wire encode、diagnostics push はいずれも allocation-free でなければならない。ブロッキング操作、動的フォーマット、global subscriber の暗黙初期化を RT path に入れない。

## acceptance criteria

- AC1: PPQN480→960 tiny interior split（1+99 / 99+1）で B1/B99 とも frame-exact であることを VST3/CLAP 両 ABI の oracle test が示す。
- AC2: direct conversion oracle が exact adapter tick 7603/7605/7681 の保持と legacy projection 7604/7604/7680 の差分を固定する。
- AC3: diagnostics seam から per-call exact/legacy 両方の transport 値を drain できることを test が示す。
- AC4: rf#1217 PPQN960 oracle が非回帰として Pass し続ける。
- AC5: positive control（grid 上の exact 位置）が Pass、negative sensitivity（期待値 ±1 frame）が Fail になることを evidence が示す。
- AC6: 上記の検証が on/off 両 diagnostics 状態で RT contract を破らない。
