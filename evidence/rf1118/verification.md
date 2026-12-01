# rf1118 Trace Verification

Code under test: `5ad3660fefdb5c3c105b3eda4de7951095f087d3` in `scarecrow173/ruviform`.

## Local Gates

Windows x64 (build 26300), Rust 1.99.1, default features.

| Gate | Result |
| --- | --- |
| `mise run fmt` | Pass |
| `mise run check ruviform-audio-test` | Pass |
| `mise run lint ruviform-audio-test` | Pass with warnings denied |
| `mise run test ruviform-audio-test` | 159 passed, 0 failed, 3 provisioned tests ignored |

The `os_endpoint` decoder test exercises both event layouts, signed corrections, wrong provider/version, malformed payloads, event-storage overflow, and bounded correlation results. Provisioned capture is assessed separately.

## Provisioned Windows Capture

- Required diagnostic capture: **Pass**. One manual `workflow_dispatch`, [run 46727002290, attempt 1](https://github.com/scarecrow173/ruviform/actions/runs/46727002290), on the code SHA above. GitHub recorded creation at `2026-12-01T19:30:04Z` and a terminal update at `19:39:34Z`; `os-endpoint-wiring` ran `19:35:55Z` to `19:37:19Z`. No second dispatch.
- Environment: `windows-2025` x64, Windows Server 2025 Datacenter `10.0.26100`, CI Rust 1.99.0; provisioned `RvfVirtualAudio.sys` SHA-256 `4d141785a0d7475d601462a72584cec3b4a57d092cc90fe01a97ff645f07cda4`. WASAPI `Ruviform Cable Input` render and `Ruviform Cable Output` capture negotiated 48 kHz stereo F32; the existing impulse fixture, timestamp classifier, and roundtrip oracle were unchanged.
- [Downloaded artifact 15530203828](https://github.com/scarecrow173/ruviform/actions/runs/46727002290/artifacts/15530203828), `virtual-audio-driver-probe-windows-2025-attempt-1`, GitHub archive SHA-256 `d260703da693ce65bf5ec683b558b43e44d4ed23cb9e0fd8a480800a0eea4994`. Trace files are in `os-endpoint-run-metadata-windows-2025/`; the wiring log and stage records are at the artifact root.

| Leg / artifact prefix | ETL / XML bytes | CorrectPosition / AETimestamp decoded | WMI control/callsite | Raw / effective regressions |
| --- | ---: | ---: | --- | ---: |
| `backend-os-trace-baseline-pair0-8868` | 3,522,560 / 36,225,220 | 318 / 332 | 10/10 payloads, 8 mirrors | 2 / 0 |
| `backend-os-trace-roundtrip-pair0-8868` | 5,619,712 / 59,292,229 | 627 / 661 | 12/12 payloads, 10 mirrors | 3 / 0 |

Both legs used distinct session names and recorded `logman` start/stop and `tracerpt` exit `0`. The post-stop `logman delete -ets` reported `Data Collector Set was not found` for both stopped realtime sessions. WMI enable/disable each had one witness in both traces; ordinal 4/5 mirrors and RVF schema `0x2001` events were absent. Both sidecars report a 10 MHz ETW perf clock, no XML scan error, zero payload decode failures, and no event or callback-log overflow. The provisioner cleanup stage reported `leftovers=0; errors=0`.

| `-audio-position-correlation.json` sidecar | SHA-256 |
| --- | --- |
| Baseline | `7fe37fed5e5a8c4b106786bacb141f5886aeb60d38b6059eb064c7d78985b8f5` |
| Roundtrip | `3ebcb7ec92a4dcde6f36dee5d63e713379a527beec17b02d605aa23e3a24c7b4` |

### Correlation and Outcome

The existing `os_endpoint` oracle reported Pass for both legs (wiring test exit `0`). All five raw regressions were within startup grace. **Effective mid-stream regression: bounded non-reproduction**, not a fix or an attribution result for rf1118.

The baseline sidecar demonstrates the join on startup callback `3`: `callback_ns=552330950000`, `reference_callback_ns=552340592900`, backstep `-9642900 ns`. It links XML event `1329`, with `OrigProcessingStart=5523405055`, `NewProcessingStart=5523305824`, and `StartCorrection=-99231`. Under the sidecar's 100 ns payload clock interpretation, the original position is `-87400 ns` from the reference and the corrected position is `-367600 ns` from the regressed callback. AETimestamp event `1263` has `QPCPos=5523405302` (`-62700 ns` from the reference), `DevPos=960`, `StrmPos=1440`, and `Padding=480`; both linked events share the same ETW activity, process, and thread. This is a startup witness for the diagnostic path, not proof that a later regression comes from the same layer. Roundtrip has multiple ETW activities; nearest payload time alone does not establish stream identity. No effective regression was available to attribute.
