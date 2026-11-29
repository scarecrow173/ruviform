# evidence/rf1071

rf#1071 scoped offline render verificationの証跡。

- `verification.md`: AC4-7 sliceの lane判定、real ABI outcome、AC mapping、residual/NotRun/Failed分類。
- `offline-outcome.json`: VST3/CLAP baseline confirmationと callback chunk 128 probeの機械可読record。artifact/state/transport digest、latency、counters、lane exit、source file digestを含む。
- `local/2026-11-29-ac4-ac7/`: 2026-11-29のcanonical lane raw logと`lane-status.tsv`。
- `local/`直下の古い `*.txt`/`run-verification.log`は foundation sliceのstructural plumbing証跡であり、real ABI positive evidenceへ転用しない。

重要: capability matrixの `Backend::L1.offline_render=Verified` は、両ABI fixture・48 kHz stereo・8192-frame activation/callback・lookahead 64・deterministic gain programという測定scopeだけを意味する。callback chunk 128 probeはbit-exact不変ではなかったため、そのscopeはVerifiedではない。
