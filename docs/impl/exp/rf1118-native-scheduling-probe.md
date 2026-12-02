---
id: "IMPLEXP-Rf1118NativeSchedulingProbe01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 Native WASAPI scheduling-controlled timestamp probe 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-native-scheduling-probe.md"
  references:
    - "docs/impl/ir/rf1118-native-scheduling-probe.md"
metadata:
  issue: 1118
---

# rf#1118 Native WASAPI scheduling-controlled timestamp probe 実験記録

## ローカル実行の観測

開発 worktree には virtual render endpoint が provisioned されていない。補助証拠として `cargo test --offline -p ruviform-audio-test --test native_wasapi_clock_probe native_wasapi_scheduling_probe -- --ignored --test-threads=1 --nocapture` を実行したところ、14 case すべてが `endpoint-absent` を記録し、test は RunMetadata `result=not-run` で終了した。これは endpoint 不在の正直な NotRun であり、native trigger の未発生や仮説反証ではない。

同じ実行で 14 件の `native-wasapi-events-*.jsonl`、14 件の `native-wasapi-summary-*.json`、1 件の RunMetadata が生成され、`Invoke-NativeWasapiClockProbe.ps1` は 29 ファイルを copy し、copy failure は 0 だった。`r01-control` の summary では `trigger_status=unsupported`、`write_events=0`、`execution_error=virtual render endpoint absent` が記録された。欠測を正常な timestamp 系列として扱っていない。

## 判定に使えないこと

ローカル実行では stream が開かれていないため、burst trigger、raw QPC regression、説明モデル残差、IAudioClock2 の結果について何も結論できない。provisioned runner の manual workflow 実行がこの slice の EXT-L3 証拠入口である。

## canonical 検証

- `mise run fmt-check`: Pass
- `mise run check ruviform-audio-test`: Pass
- `mise run lint ruviform-audio-test`: Pass
- `mise run test ruviform-audio-test`: Pass
- `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml`: Pass（`mise run actionlint` task は存在しないため、mise 管理ツールの直接入口を使用）
- PowerShell parser check: Pass

これらはローカル検証である。統合検証は merge 後の対象 SHA に対する必須 CI と、manual `virtual-audio-driver-probe` lane の artifact によって確認する。
