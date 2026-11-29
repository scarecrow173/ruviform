# evidence/rf1071

rf#1071 scoped offline render verificationの証跡。

- `verification.md`: AC4-7 sliceの final-head lane判定、real ABI outcome、AC mapping、residual/NotRun/Failed分類。
- `offline-outcome.json`: final head/clean treeで再実走した VST3/CLAP baseline confirmationと callback chunk 128 probeの機械可読record。artifact/state/transport digest、latency、counters、lane exit、開始/完了時刻、source file digestを含む。
- `local/2026-11-30-ac4-ac7-final-head/`: rf#1072 merge後の final head `94301e59ee333025f1d2c8ef64f7a250756ab264` に対する canonical lane raw log、`lane-status.tsv`、`run-metadata.txt`。
- `local/2026-11-29-ac4-ac7/`: rf#1072 merge前の preliminary evidence。final acceptance evidenceへ転用しない。
- `local/`直下の古い `*.txt`/`run-verification.log`は foundation sliceのstructural plumbing証跡であり、real ABI positive evidenceへ転用しない。

重要: capability matrixの `Backend::L1.offline_render=Verified` は、両ABI fixture・48 kHz stereo・8192-frame activation/callback・lookahead 64・deterministic gain programという測定scopeだけを意味する。callback chunk 128 probeはbit-exact不変ではなかったため、そのscopeはVerifiedではない。


## capture provenance integration（2026-11-30）

- `verification.md`: capture provenance integration sliceの final-head lane判定、host runner artifact retry、schema v3 outcome matrix、residual分類。
- `offline-outcome.json`: schema `rf1071-offline-run/4` の aggregate。case record schemaは `rf1071-offline-outcome/3` で、capture capability/mode/provenance/lifecycle boundary/initial-state source、agreement token結果、byte oracle一致、`verified_issued`を含む。
- `local/capture-provenance-windows-x86_64/`: 13 canonical laneと host retry/auxiliary setupの raw log、`lane-status.tsv`。
