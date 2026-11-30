# evidence/rf1071

rf#1071 scoped offline render verificationの証跡。

## render program digest runtime verification（2026-11-30）

- `verification.md`: digest runtime照合 sliceの lane判定、schema v4 outcome matrix、positive/negative digest証拠、residual/NotRun分類。
- `offline-outcome.json`: schema `rf1071-offline-run/4` の aggregate。case record schemaは `rf1071-offline-outcome/4` で、attested transport program digest、runtime再計算digest、match結果、capture provenance、artifact metadata、failure分類を含む。
- `local/digest-runtime-windows-x86_64/`: 指定13 canonical laneの raw logと `lane-status.tsv`。

重要: capability matrixの `Backend::L1.offline_render=Verified` は、両ABI fixture・48 kHz stereo・8192-frame activation/callback・lookahead 64・deterministic gain program・canonical render program digest一致という測定scopeだけを意味する。callback chunk 128 probeはbit-exact不変ではなかったため、そのscopeはVerifiedではない。

## host provenance query verification（2026-11-30）

- `verification.md`: host provenance query sliceの lane判定、schema v5 outcome matrix、positive provenance証拠、instance/binary mismatch negative、residual/NotRun分類。
- `offline-outcome.json`: schema `rf1071-offline-run/5` の aggregate。case record schemaは `rf1071-offline-outcome/5` で、host provenance query一致結果、capture provenance、runtime transport digest、artifact metadata、failure分類を含む。
- `local/*.txt` と `local/*.exit`: host provenance query sliceで再実行した19 canonical laneの raw logと exit metadata。

重要: host provenance queryの Verified は、両ABI fixture・48 kHz stereo・8192-frame activation/callback・lookahead 64・deterministic gain program・実測 artifact SHA-256・production L1経路という測定scopeだけを意味する。callback chunk 128 probeはbit-exact不変ではなかったため、そのscopeはVerifiedではない。

## 過去証跡

- `local/2026-11-30-ac4-ac7-final-head/`: rf#1072 merge後の AC4-7 final head証跡。
- `local/capture-provenance-windows-x86_64/`: capture provenance integration sliceの raw log。
- `local/2026-11-29-ac4-ac7/`: rf#1072 merge前の preliminary evidence。final acceptance evidenceへ転用しない。
- `local/`直下の `*.txt`/`*.exit` はhost provenance query sliceの raw evidence。それ以前の `run-verification.log` やfoundation sliceの記録はreal ABI positive evidenceへ転用しない。
