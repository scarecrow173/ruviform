---
id: "DESIGN-Rf1118InputLiveAttribution01"
type: "design"
status: "proposed"
title: "rf#1118 input live attribution evidence 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-live-attribution.md"
  references:
    - "docs/designs/rf1118-input-callback-timestamp-fix.md"
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence 設計

## 設計の中心

本 slice の data shape は `InputTimestampEvent` である。1 event は 1 input callback delivery に対応し、callback instant、capture instant、frame position、frames、epoch、callback interval、regression backstep、host monotonic timestamp、host interval、capture interval、capture latency を保持する。RT callback 内では固定長 atomic slots へ書き込み、control thread が event rows と summary rowsへ投影する。allocation-free の観測経路であり、production timestamp 意味論を変えない。

`InputTimestampInstrument` は output 側の `RenderTimestampInstrument` と同じ責務分担を持つ。epoch classification は既存 `TimestampEpochClassifier` に残し、instrument は capture/frame position の有無、host monotonic、callback overlap、bounded log overflow を追加観測する。classifier は `callback_ns < previous` のときだけ regression を数える。`callback_ns == previous` は repeat callback であり regression ではない。この契約は split chunk が同一 backend invocation instant を共有する input contract fix と一致する。

## artifact 投影

roundtrip input artifact は次の行で構成する。

- `roundtrip_input_timestamp_summary`: regression、capture/frame position の有無、overlap、log overflow、error counter の集計
- `roundtrip_input_timestamp_event`: event ごとの callback/capture/frame_position/host/epoch/interval/backstep
- `roundtrip_input_timestamp_regression_diag`: regression event 前後の backend two-step、host two-step、capture latency、frame position
- `roundtrip_input_timestamp_log`: bounded slots と overflow

diagnostic 行は oracle ではない。Pass/Fail は従来どおり effective regression count と capture oracle が決める。capture oracle が失敗しても diagnostic emission を止めない。

## no-position integration fixture

`crates/ruviform-audio-device/tests/mock_input_backend.rs` の fake backend fixtureは、CPAL path の非報告境界を模して `capture=None` と `frame_position=None` を返す。1 つの oversized backend packet に相当する 3 delivery は同じ callback instant を共有し、次の backend invocation だけが新しい instant を持つ。consumer 側の bounded handoff を通して、frames `[480, 480, 96, 480]`、callback instant の共有、`capture=None`、`frame_position=None` を観測する。fixture は production adapter ではなく public input port と consumer handoff の integration 境界を固定する。production の split synthesis 自体は既存 unit tests が固定している。

## workflow 判断

`.github/workflows/virtual-audio-driver-probe.yml` の os-endpoint-wiring leg は、test filter ごとに `--nocapture` で stderr を `stage-os-endpoint-wiring-*.txt` へ記録する。新しい input rows は同じ stderr channel に出るため、artifact 収集のために workflow を変更しない。workflow diff がないので actionlint 相当は NotApplicable とする。

## 残余境界

upstream SysVAD build、xrun/device-loss fault 観測、capture provenance の再分類、consumer evidence は本設計に含めない。live EXT-L3 の最終判定は merge SHA に対する provisioned run で行い、Coordinator が収集する。
