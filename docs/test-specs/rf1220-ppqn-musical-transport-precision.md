---
id: "TESTSPEC-rf1220-ppqn-musical-transport-precision"
type: "test-spec"
status: "implemented"
title: "rf#1220 PPQN musical transport precision テスト仕様"
created: "2026-12-08"
updated: "2026-12-09"
owners:
  - "scarecrow173"
relations:
  source:
    - "docs/specs/rf1220-ppqn-musical-transport-precision.md"
    - "docs/designs/rf1220-ppqn-musical-transport-precision.md"
  depends-on:
    - "docs/test-specs/rf1217-dynamic-transport-oracle.md"
metadata:
  issue: 1220
---

# rf#1220 PPQN musical transport precision テスト仕様

## 目的と前提

rf#1220 実装 slice で追加する oracle テストと diagnostics 検証を定義する。前提条件の数値は synvelis PR 921 evidence（`evidence/rf1220/quantization-trace.md` に抜粋固定）とする。テスト対象は実装 slice の変更である。実装 slice では TS-01〜TS-06 を canonical laneで実行し、結果を `evidence/rf1220/verification.md` に記録する。

## テストマトリクス

| ID | レベル | 対象 | 条件 | 期待 |
| --- | --- | --- | --- | --- |
| TS-01 | unit/integration | direct conversion | 3000.000 BPM、48 kHz、PPQN480 plan、exact adapter tick 7603/7605/7681 に対応する media position | exact position が rational で保持される。legacy projection は 7604/7604/7680（NearestEven） |
| TS-02 | unit | wire codec round-trip | exact position 付き/なし transport | encode/decode round-trip が一致。未知 version、`den == 0`、非正規化は malformed |
| TS-03 | integration | transport scheduler | PPQN480 musical plan で physical split を跨ぐ call | per-call exact position が連続し、half-frame phase が integer tick に量子化されない |
| TS-04 | real ABI (EXT-L3 相当) | VST3/CLAP oracle | PPQN480→960 conversion row `(W100/B1, seek 15359, offset 1)` | exact click output frame 402。legacy `NearestEven` では 401 へずれるため非 vacuous |
| TS-05 | real ABI | VST3/CLAP oracle | immediate-continuation row `(W100/B99, seek 15360, offset 0)`、callback 数 6 | exact では click positions が `[499]`。legacy では `[499,500]` の duplicate が観測可能 |
| TS-06 | positive control | direct + ABI | grid 上 exact 位置 `(W128/B100, seek 15360, offset 0)` | legacy/exact 一致、click output frame 612 で frame-exact |
| TS-07 | negative sensitivity | oracle validation | 期待 click frame ±1 の評価、および実 ABI row の 401/402 分離と B99 duplicate 観測 | 両方向で Fail。correct expectation のみ Pass |
| TS-08 | diagnostics | seam drain | observer 有効で production call を走行 | per-call exact/legacy 両値を drain できる。queue full 時 drop count が増える |
| TS-09 | RT contract | allocation 検証 | diagnostics on/off 両方 | `rt_transport_diagnostics_disabled_process_does_not_alloc` / `rt_transport_diagnostics_enabled_process_does_not_alloc` が canonical `mise run test-rt` で検出され、RT path で allocation なし |
| TS-10 | 非回帰 | rf#1217 PPQN960 oracle | 単一 PPQN direct shape | 従来どおり Pass |

## oracle 設計の詳細

- independent law は fixture click law `ceil((boundary_tick - position_ticks) * sample_rate * 60000 / (bpm_milli * ppqn))` を oracle 側で独立に再実装し、production 変換結果と共有しない。行ごとの `(case, seek_frame, expected_click_offset)` で駆動し、`click_offsets == [0]` を仮定せず `independent_click_source_frame = apply_frame + click_offsets[0]` とする。
- TS-04/TS-05 は synvelis shape（project PPQN480、adapter PPQN960、3000.000 BPM、48 kHz、W100 window）を ruviform 側 oracle へ再現する。15360 frame は beat 16 ちょうどで PPQN480 exact `7680` tick、15359 frame は PPQN480 exact `7679.5` tick / PPQN960 exact `15359` tickである。tempo map は test 内で直接構築し synvelis へ依存しない。
- negative sensitivity は検証 helper が意図的にずらした期待値を拒否できることに加え、実 ABI row が exact 402 / legacy 401 の 1 frame 分離と B99 の duplicate `[expected,expected+1]` を検出できることを確認する。production コードを変更しない。
- evidence は `evidence/rf1220/` へ row 単位（case、seek frame、project tick、exact/legacy の分離、expected/observed click、pass/fail）で残す。

## 検証レベルと記録

TS-01〜TS-03、TS-08〜TS-09 は unit/integration（ローカル mise タスクで実行可能）。TS-04〜TS-07 は real ABI を伴うため実行環境と lane を PR の Verification に明記し、未実施なら NotRun/Unsupported と理由を記録する。ローカル検証と merge 後 CI の統合検証は区別する。
