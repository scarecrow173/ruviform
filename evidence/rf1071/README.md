# evidence/rf1071

rf#1071 foundation slice の検証証跡。

- `verification.md`: lane 判定マトリクス、AC mapping、residual/NotRun の正直な分類。
- `local/run-verification.log`: 逐次実行した lane の開始/終了と exit code summary。
- `local/<lane>.txt` / `local/<lane>.exit`: 各 `mise run` lane の raw output と exit code。

重要: この directory にある bridge/native fixture test は structural plumbing 証拠であり、real ABI VST3/CLAP の positive Verified execution evidence ではない。L1 lane は API 非破壊の回帰証拠として実行するものであり、offline render Verified 発行の証拠へ転用しない。
