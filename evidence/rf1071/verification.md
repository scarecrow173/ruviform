# rf#1071 AC4-7 offline render verification

対象: `feat/1071-offline-verification-harness` の検証時 working tree。base/head at verification は `f1865381c7da2a254b146d601cdc8349087fea74`（最新 `origin/main` fast-forward 済み、当時 branch commit なし）。実測内容は未コミット working treeであり、正確な識別子は `offline-outcome.json` の source file SHA-256に記録する。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。ローカル検証であり、merge後CI/統合検証ではない。

## 判定マトリクス（canonical = mise）

| lane | verdict | exit | evidence |
| --- | --- | ---: | --- |
| `mise run build ruviform-plugin-export` | Pass | 0 | `local/2026-11-29-ac4-ac7/aux-build-plugin-export.txt` |
| `mise run fmt-check` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane01-fmt-check.txt` |
| `mise run check ruviform-audio` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane02-check-audio.txt` |
| `mise run lint ruviform-audio` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane03-lint-audio.txt` |
| `mise run test ruviform-audio` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane04-test-audio.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane05-check-plugin-bridge.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane06-lint-plugin-bridge.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane07-test-plugin-bridge.txt` |
| `mise run check ruviform-plugin-host` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane08-check-plugin-host.txt` |
| `mise run lint ruviform-plugin-host` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane09-lint-plugin-host.txt` |
| `mise run test ruviform-plugin-host` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane10-test-plugin-host.txt` |
| `mise run check-l1-real-plugin` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane11-check-l1-real-plugin.txt` |
| `mise run lint-l1-real-plugin` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane12-lint-l1-real-plugin.txt` |
| `mise run test-l1-real-plugin` | Pass | 0 | `local/2026-11-29-ac4-ac7/lane13-test-l1-real-plugin.txt` |

補助 lane `build ruviform-plugin-export` は host testが要求する runner artifactを先に用意するためだけに実行した。今回の canonical host testは retryなし exit 0である。

## real ABI offline outcome summary

counter列は `passthrough/dropped_submit/results_failed/results_dropped`。baseline confirmationは両ABIとも bit-exact oracle match、`passthrough=64`（warmupのみ）、drop/result failure 0、`verified_issued=true`。128-frame probeは両ABIとも oracle mismatchで Failed、`verified_issued=false`であり、そのscopeはVerifiedに昇格しない。

| ABI | case | status | transport digest | artifact SHA-256 | emitted | counters | verified issued |
| --- | --- | --- | --- | --- | ---: | --- | --- |
| vst3 | baseline_max_frames_measurement | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `5d54f2efd3dbff4cc4a974fb76c5a1ec38f1f53adf13fef00280c3c627b6a794` | 8192 | 64/0/0/0 | false |
| vst3 | baseline_max_frames_confirmation | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `5d54f2efd3dbff4cc4a974fb76c5a1ec38f1f53adf13fef00280c3c627b6a794` | 8192 | 64/0/0/0 | true |
| vst3 | callback_chunk_128_probe | Failed | `69ad7e0e68f59d60f590786543913a4270bc640827a948b4f2487de1649b1574` | `5d54f2efd3dbff4cc4a974fb76c5a1ec38f1f53adf13fef00280c3c627b6a794` | 8192 | 3940/2962/0/0 | false |
| clap | baseline_max_frames_measurement | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `a9422c99c5841c16bad7296e6a43d1796fb56e57180229ed2606d1bc7474eae1` | 8192 | 64/0/0/0 | false |
| clap | baseline_max_frames_confirmation | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `a9422c99c5841c16bad7296e6a43d1796fb56e57180229ed2606d1bc7474eae1` | 8192 | 64/0/0/0 | true |
| clap | callback_chunk_128_probe | Failed | `69ad7e0e68f59d60f590786543913a4270bc640827a948b4f2487de1649b1574` | `a9422c99c5841c16bad7296e6a43d1796fb56e57180229ed2606d1bc7474eae1` | 8192 | 4145/3374/0/0 | false |

完全な機械可読 recordは `offline-outcome.json`、raw stdout/stderrは lane13 logにある。digest計算は production `SaveState` blob bytes、canonical transport program text、fixture binary bytesそれぞれの SHA-256である。initial stateは `StartProcessing` 後・audio submit前に取得し、documented default plain gain 1.0を検証した。

## latency/PDCと oracle alignment

測定scopeは 48 kHz stereo、activation/callback 8192 frames、lookahead 64である。production host/node latencyは `64 * 8192 = 524288` framesで、`host.latency_frames`と`PreparedRender::total_latency()`の両方をassertした。`job_end = range_end + tail + latency = 532480` まで駆動してpipeline drainし、PDC emission position `p`がinput position `p`に対応することを independent oracleとの bit-exact一致で確認した。warmup 64 submitのみpass-throughで、emitted windowのdrop/substitutionは0だった。

## AC mapping

| AC | verdict | 根拠 |
| --- | --- | --- |
| AC4 real ABI positive harness | Pass（scoped） | VST3/CLAP `test_stateful` cdylibを production scan/load/instantiate/activate/start/attach + `PreparedRender`/`render()`で測定。mock/doubleはPass根拠にしていない |
| AC5 deterministic stateful oracle | Pass（scoped） | initial state、gain events at 137/2048/5000、transport position、latency/PDC、tailを含む independent `rf1071-stateful-gain-oracle-v1`と`to_bits` bit-exact一致 |
| AC6 non-default split | Pass（negative non-promotion） | callback chunk 128は両ABIでbit-exact不変ではなく、Failed/no Verifiedを記録。baseline exact-chunk scope以外へ一般化しない |
| AC7 L1 capability measurement | Pass（scoped） | 両ABIを個別測定し、`Backend::L1.offline_render`のみ scoped `Verified`。`Backend::Clap`/`Backend::Vst3`/L0はUnknown |
| AC8 failure vocabulary | Partial / residual | missing artifactはassert failure、provisional failure時confirmationはNotRun、oracle/L1 anomalyはFailedとして記録。crash/timeout injection matrixは後続 |
| AC9 preflight regression | Pass | canonical audio/plugin-bridge lanesと既存preflight testsがPass |

## residual / non-goals

- AC8 crash/timeout injection matrix、render program digest runtime照合、host provenance query、rf#1072 capture provenance語彙統合は未実装。
- sub-`max_frames` splitをpositiveにする render driver/`PluginNode`/host latency model変更はlease外であり実施していない。
- capability matrixの`Verified`はfixture/geometry/host-mode scopeに限定され、arbitrary pluginやABI-wide capabilityではない。
- ここに記録したのはローカル変更範囲の検証である。merge後main SHAに対する必須CI/3OS/full laneは未実行であり、統合受入はCoordinatorがmerge後CI evidenceで確認する。
