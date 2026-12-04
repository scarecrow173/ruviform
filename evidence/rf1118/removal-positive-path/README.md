# rf#1118 removal positive path evidence

## 範囲

この directory は `test/1118-removal-positive-path` slice の harness evidence を記録する。driver production semantic、workflow YAML、timestamp contract の変更証拠ではない。中心 artifact は `ext-l3-47374667605-summary.json` であり、run artifact から抜き出した照合用 file と併せて使う。

## 事前 analysis: run 47300558606

`run47300558606-pnp-veto-analysis.json` は、positive sequence が得られなかった run `47300558606` の forensic ETW 分析である。`ROOT\MEDIA\0000` の query removal は 3 round とも `audiodg.exe` に veto され、event 1000 は `Vetoed By: ROOT\MEDIA\0000\Driver\RvfVirtualAudio` を記録した。test-owned stream destroy 後も trace window 終了まで `AdapterGuardReleaseEnd` と successful remove dispatch がなく、weak terminal/devnode deletion が lifecycle quiescence を意味しないことが確認できた。

この analysis は OS audio service の残存参照仮説を support するが、service restart が sufficient であることは証明しない。

## EXT-L3 run 47374667605

- target SHA: `a349fff3ec7db049b1d69881f51000e4f57e0c8e`
- workflow run: `47374667605` / attempt 1 / Windows Server 2025
- watch: `gh run watch 47374667605 --repo scarecrow173/ruviform --exit-status` exit code 0
- artifact: `virtual-audio-driver-probe-windows-2025-attempt-1`

結果は `gate_satisfied` だった。post-measurement handle-release phase は observed file と `during-disable` probe の後、gate wait の前に実行され、AudioEndpointBuilder / Audiosrv はともに `Running -> Running`、`overall_exit=0`、schema validation `valid=true` だった。

lifecycle positive sequence は same FDO `0XFFFF9A8B8D52EC60` で観測された。

1. `AdapterGuardReleaseEnd RemainingInstances=0` — `2026-12-04T16:30:19.1761691Z`
2. `PcDispatchIrpReturn Minor=2 Status=STATUS_SUCCESS` — `2026-12-04T16:30:19.1765279Z`

forensic timeline では、最初の query removal round は `audiodg.exe` に 3 回 veto され、test-owned stream destroy 後の service restart 中に新しい removal round が始まり、surprise removal → guard release → remove dispatch success が約 0.4 ms の幅で揃った。この時間相関は causal proof ではない。

positive sequence に従って recreate は `ROOT\MEDIA\0000`、bind OK、problem code 0、`start-not-busy-observed` だった。endpoint surface は recovery poll 1 で audio pair 1 と MIDI loopback presence を回復し、capture reopen は re-enumerated device で clean open-start-stop、callbacks 38 を記録した。

timestamp/xrun 非回帰は次のとおりである。

- os-endpoint-wiring: input/output regressions 0、effective 0、run metadata `pass`
- fault-case `xrun_probe`: Pass
- xrun case `capture-content-gap-input-negative`: Pass
- xrun case `capture-overflow-drop-input`: Fail。ただし pre-slice run `47300558606` と result/detail が同一であり、この slice による regression ではなく既存 positive-oracle gap として分類する

## 残る欠測

- `device_loss_audio` は capture reopen に成功したが typed stream invalidation が surface せず `Unsupported`。これは recovery failure ではなく invalidation observability gap である。
- disable stimulus は refused だったため、remove-recreate fallback を使った。
- cleanup は `leftovers=0`、`errors=0`、service status `ok`。
- 2 本目の EXT-L3 run は実行しない。positive sequence、recreate、endpoint surface、capture reopen、timestamp/xrun 非回帰、cleanup が 1 本目で artifact 照合でき、残りは timeout/observability failure ではなく分類済みの事実だからである。

## 主な file

- `ext-l3-47374667605-summary.json` — 受入条件ごとの curated summary
- `ext-l3-47374667605-gate-artifact.json` — removal gate artifact schema v3
- `ext-l3-47374667605-realtime.csv` / `ext-l3-47374667605-deferred.csv` — lifecycle ETW decode
- `ext-l3-47374667605-timeline-extract.json` — forensic ETW から抽出した PnP/lifecycle timeline
- `ext-l3-47374667605-fault-results.json` — fault case machine-readable results
- `ext-l3-47374667605-stage-fault-cases.txt` — controller log
- `ext-l3-47374667605-stage-cleanup.txt` — cleanup log
- `local-removal-gate-selftest.json` — synthetic positive/negative selftest
