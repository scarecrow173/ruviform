---
id: "TSPEC-Rf1118CpalRawProbe01"
type: "test-spec"
status: "proposed"
title: "rf#1118 CPAL raw scheduling probe テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-cpal-raw-probe.md"
  references:
    - "docs/test-specs/rf1118-native-scheduling-probe.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 CPAL raw scheduling probe テスト仕様

## 目的と判定の位置づけ

本書は Issue `scarecrow173/ruviform#1118` Phase 1 の CPAL diagnostic slice における case matrix、反復数、観測時間、停止条件を事前に固定する。対象は vendored CPAL 0.18.2 の test-only 診断 hook 経由で観測する CPAL/WASAPI output path であり、stream は production adapter 公開 API 経由で開く。production timestamp、driver、CPAL の既定挙動、consumer oracle は変更しない。

case verdict は「bounded な観測系列を取得できたか」を判定する。trigger 未発生は Fail ではなく `NoTrigger`、観測不能は `Unsupported` であり、仮説の反証や修正証明ではない。endpoint 不在は harness の正直な NotRun 終端である。原因層確定、upstream SysVAD 比較、R05〜R07、production 修正は後続 slice とする。

## 固定条件

- sample format: f32、output stream、shared mode（CPAL 既定経路）
- 観測: case あたり bounded で preallocate された adapter 側 series と、CPAL 内診断の bounded 1,024 event buffer
- scheduling 注入位置: wake index 32 付近（Native probe の 32 回目 wakeup と対応）
- stream は case 内で停止しない。GetBuffer 保持中の待機・available frames 超過書込み・人工 timestamp/callback は行わない

## case matrix（14 case）

Native probe と同じ家族構成・同一語彙で揃える。

| case | family | initial delay | post-burst delay | 備考 |
| --- | --- | --- | --- | --- |
| r01-control | R01 | 0 | なし | 注入なし対照 |
| r02-delay15ms-iter1/2 | R02 | 15ms | なし | delay sweep 反復 |
| r02-delay25ms-iter1/2 | R02 | 25ms | なし | delay sweep 反復 |
| r03-post7ms | R03 | 25ms | 7ms | post-burst timing |
| r03-post8_47ms | R03 | 25ms | 8.47ms | post-burst timing |
| r03-post10ms | R03 | 25ms | 10ms | post-burst timing |
| r03-post12ms | R03 | 25ms | 12ms | post-burst timing |
| r04-phase0/2/5/8ms | R04 | 25ms | なし | 注入 wake index を位相相当で変化 |
| r08-cpal-raw | R08 | 0 | なし | CPAL raw comparison・adapter 対応付け |

R04 は Native の write phase offset ではなく注入 wake index の変更で近似する。差異は summary の notes に記録する。

## artifact 契約

case ごとに `cpal-wasapi-events-<case>.jsonl`（CPAL 内診断イベント系列）と `cpal-wasapi-summary-<case>.json`（schema `rf1118-cpal-wasapi-case-summary/v1`）を出力し、run 全体で 1 件の RunMetadata を出力する。summary には fixed conditions、trigger status、raw regression 分析（stream position/correlated QPC/device position/callback/playback）、burst 時 P/b/d、説明モデル残差、IAudioClock2 可用性、Native probe との差異 notes、後続 slice の `NotRun`/`Deferred` を記録する。欠測を正常扱いしない。

## workflow 契約

`virtual-audio-driver-probe.yml` の独立 stage `cpal-wasapi-scheduling-probe` は、controller exit、14 artifact line、14 summary、14 event series、1 RunMetadata、copy failure、metadata identity/result を fail-closed で確認する。既存 baseline/roundtrip/native/MIDI legs の oracle・stage 判定は変更しない。
