---
id: "IMPLEXP-Rf1118InputLiveAttribution01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 input live attribution evidence 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-live-attribution.md"
  verifies:
    - "docs/test-specs/rf1118-input-live-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence 実験記録

## 実験環境

- OS: Windows 11 / x86_64
- 実行環境: Orca worktree `G:/orca/workspaces/ruviform/rf1118-input-live-attribution`
- verification entrypoint: mise task
- live provisioned virtual endpoint: ローカルでは未プロビジョン

## Runtime Verification

### input roundtrip instrumentation

`crates/ruviform-audio-test/tests/os_endpoint.rs` の unit lane で次を確認した。

- repeat callback instant は regression にならず、interval が `Some(0)` で残る。
- input event row が callback/capture/frame position/host monotonic/frames/epoch/interval/regression backstep field を持つ。
- capture/frame position 非報告が `none` sentinel として event artifact に残る。
- capture interval、capture latency、host interval、epoch reset、overlap counter、regression diagnostic field が残る。
- capture oracle failure でも input diagnostic emission は suppress されない。

結果: Pass。`mise run test ruviform-audio-test` exit code 0、`os_endpoint` 46 passed / 0 failed / 3 ignored。

### no-position integration fixture

`crates/ruviform-audio-device/tests/mock_input_backend.rs` の `cpal_no_position_split_chunks_keep_none_boundaries_end_to_end` で、fake backend から public input stream、bounded handoff まで次を確認した。

- split chunk 相当の 3 delivery が同一 callback instant を共有する。
- `capture=None` と `frame_position=None` が consumer block でも `None` のままである。
- frame position は合成されない。
- drop/starve/in-flight counter は 0 である。

結果: Pass。`mise run test ruviform-audio-device` exit code 0、`mock_input_backend` 13 passed / 0 failed。

### canonical commands

| command | exit code | result |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass |

workflow は変更しなかったため actionlint 相当は NotApplicable。vendor cpal の既存 warnings は lint gate の対象 crate ではなく、本変更で増減させていない。

## NotRun / Deferred

- provisioned live input roundtrip: NotRun。ローカル環境に provisioned endpoint がない。`audio_virtual_endpoint_round_trip` は ignored のまま。
- merge 後 EXT-L3 2 run: NotRun。Coordinator が merge SHA に対して実行する。
- upstream SysVAD build: Deferred。
- xrun/device-loss fault 観測拡張: Deferred。
- capture provenance 再分類: Deferred。
- consumer evidence: Deferred。

## 解釈

input path の deterministic evidence は output path と同じ event-level granularity になった。CPAL 型 backend が capture/frame position を報告しない場合でも、instrumentation と integration fixture は `None` の意味を保持し、callback instant の repeat を regression と誤認しない。これは production timestamp 意味論を変更せずに観測可能性だけを拡張する結果である。
