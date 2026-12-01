# rf1118 Provisioned Trace Plan

- Scope: diagnostic-only `os_endpoint` tracing. Do not alter timestamp synthesis, the stream oracle, or the driver.
- Local gates: `mise run fmt`, `mise run check ruviform-audio-test`, `mise run lint ruviform-audio-test`, `mise run test ruviform-audio-test`.
- Run 1: manually dispatch `virtual-audio-driver-probe.yml` at the diagnostic branch SHA. Verify on provisioned Windows x64 that baseline and roundtrip each start and stop independent ETW/WMI sessions, retain ETL/XML, and produce an audio position sidecar with both event types. Compare any effective regression's callback/reference times and backstep against the linked payloads; report trace evidence separately from the existing oracle.
- Optional run 2: only after run 1 is terminal and its artifacts have been inspected, if a technical blocker prevents capture verification or if the first capture supplies ambiguous evidence that a second sample could resolve. No more than two dispatches; a fully observed run without an effective regression is a bounded non-reproduction, not a reason by itself to repeat.
- Capture failure, capture without regression, and regression without an unambiguous event match are distinct outcomes. Payload proximity is not proof of stream identity or causation; no match does not rule out an OS or driver contribution.
