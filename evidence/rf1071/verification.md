# rf#1071 AC4-7 offline render verification

対象: `feat/1071-offline-verification-harness` の final proof/code input commit `94301e59ee333025f1d2c8ef64f7a250756ab264`。この head は rf#1072 merge 後の `origin/main` `6367c6f7244b0abf3dafc8f3286b91b8fc4f3929` を通常 merge した merge commitである。canonical lane はこの commit 作成後に開始し、run開始前・終了後とも `git status --porcelain` entry 0の clean treeで実行した。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。ローカル検証であり、merge後CI/統合検証ではない。

## Final-head identity

- final head SHA at verification: `94301e59ee333025f1d2c8ef64f7a250756ab264`
- merged `origin/main`: `6367c6f7244b0abf3dafc8f3286b91b8fc4f3929`
- run started: `2026-11-29T15:14:26Z`
- run completed: `2026-11-29T15:16:58Z`
- clean tree entries before/after: `0` / `0`
- raw metadata: `local/2026-11-30-ac4-ac7-final-head/run-metadata.txt`

検証後の差分は evidence 更新と GitHub PR本文更新だけであり、production code、harness test、capability matrix、mise lane、manifest、lockfileなど proof/code input を変更しない。したがって evidence-only descendant ができても implementation verification baseline は上記 head のままである。この根拠は、evidence-only commit後に `git diff --name-only 94301e59ee333025f1d2c8ef64f7a250756ab264..HEAD` が `evidence/rf1071/` 配下だけを示すことで確認できる。

## 判定マトリクス（canonical = mise）

| lane | verdict | exit | started UTC | completed UTC | evidence |
| --- | --- | ---: | --- | --- | --- |
| `mise run build ruviform-plugin-export` | Pass | 0 | 2026-11-29T15:14:27Z | 2026-11-29T15:14:33Z | `local/2026-11-30-ac4-ac7-final-head/aux-build-plugin-export.txt` |
| `mise run fmt-check` | Pass | 0 | 2026-11-29T15:14:33Z | 2026-11-29T15:14:45Z | `local/2026-11-30-ac4-ac7-final-head/lane01-fmt-check.txt` |
| `mise run check ruviform-audio` | Pass | 0 | 2026-11-29T15:14:45Z | 2026-11-29T15:14:51Z | `local/2026-11-30-ac4-ac7-final-head/lane02-check-audio.txt` |
| `mise run lint ruviform-audio` | Pass | 0 | 2026-11-29T15:14:51Z | 2026-11-29T15:14:54Z | `local/2026-11-30-ac4-ac7-final-head/lane03-lint-audio.txt` |
| `mise run test ruviform-audio` | Pass | 0 | 2026-11-29T15:14:54Z | 2026-11-29T15:15:03Z | `local/2026-11-30-ac4-ac7-final-head/lane04-test-audio.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T15:15:03Z | 2026-11-29T15:15:08Z | `local/2026-11-30-ac4-ac7-final-head/lane05-check-plugin-bridge.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T15:15:08Z | 2026-11-29T15:15:12Z | `local/2026-11-30-ac4-ac7-final-head/lane06-lint-plugin-bridge.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T15:15:12Z | 2026-11-29T15:15:18Z | `local/2026-11-30-ac4-ac7-final-head/lane07-test-plugin-bridge.txt` |
| `mise run check ruviform-plugin-host` | Pass | 0 | 2026-11-29T15:15:18Z | 2026-11-29T15:15:21Z | `local/2026-11-30-ac4-ac7-final-head/lane08-check-plugin-host.txt` |
| `mise run lint ruviform-plugin-host` | Pass | 0 | 2026-11-29T15:15:21Z | 2026-11-29T15:15:23Z | `local/2026-11-30-ac4-ac7-final-head/lane09-lint-plugin-host.txt` |
| `mise run test ruviform-plugin-host` | Pass | 0 | 2026-11-29T15:15:23Z | 2026-11-29T15:15:49Z | `local/2026-11-30-ac4-ac7-final-head/lane10-test-plugin-host.txt` |
| `mise run check-l1-real-plugin` | Pass | 0 | 2026-11-29T15:15:49Z | 2026-11-29T15:15:59Z | `local/2026-11-30-ac4-ac7-final-head/lane11-check-l1-real-plugin.txt` |
| `mise run lint-l1-real-plugin` | Pass | 0 | 2026-11-29T15:15:59Z | 2026-11-29T15:16:05Z | `local/2026-11-30-ac4-ac7-final-head/lane12-lint-l1-real-plugin.txt` |
| `mise run test-l1-real-plugin` | Pass | 0 | 2026-11-29T15:16:05Z | 2026-11-29T15:16:58Z | `local/2026-11-30-ac4-ac7-final-head/lane13-test-l1-real-plugin.txt` |

補助 lane `build ruviform-plugin-export` は host testが要求する runner artifactを先に用意するためだけに実行した。今回の canonical host testは retryなし exit 0である。

## real ABI offline outcome summary

counter列は `passthrough/dropped_submit/results_failed/results_dropped`。baseline confirmationは両ABIとも bit-exact oracle match、`passthrough=64`（warmupのみ）、drop/result failure 0、`verified_issued=true`。128-frame probeは両ABIとも oracle mismatchで Failed、`verified_issued=false`であり、そのscopeはVerifiedに昇格しない。

| ABI | case | status | transport digest | artifact SHA-256 | emitted | counters | verified issued |
| --- | --- | --- | --- | --- | ---: | --- | --- |
| vst3 | baseline_max_frames_measurement | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `1b0708d9c34a93726fdbbaa88009181ffafca54f9ac7e93bb6a216a706118198` | 8192 | 64/0/0/0 | false |
| vst3 | baseline_max_frames_confirmation | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `1b0708d9c34a93726fdbbaa88009181ffafca54f9ac7e93bb6a216a706118198` | 8192 | 64/0/0/0 | true |
| vst3 | callback_chunk_128_probe | Failed | `69ad7e0e68f59d60f590786543913a4270bc640827a948b4f2487de1649b1574` | `1b0708d9c34a93726fdbbaa88009181ffafca54f9ac7e93bb6a216a706118198` | 8192 | 4125/3748/0/0 | false |
| clap | baseline_max_frames_measurement | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `ddf0c5d75897e433e5fb73997abd03203d027b34269c8068555f6731b1e31038` | 8192 | 64/0/0/0 | false |
| clap | baseline_max_frames_confirmation | Pass | `fdd1d4778e3689cb05cfd8163074283199fcaad9a92d20a7f6fde5ebc07ac31e` | `ddf0c5d75897e433e5fb73997abd03203d027b34269c8068555f6731b1e31038` | 8192 | 64/0/0/0 | true |
| clap | callback_chunk_128_probe | Failed | `69ad7e0e68f59d60f590786543913a4270bc640827a948b4f2487de1649b1574` | `ddf0c5d75897e433e5fb73997abd03203d027b34269c8068555f6731b1e31038` | 8192 | 3931/3482/0/0 | false |

完全な機械可読 recordは `offline-outcome.json`、raw stdout/stderrは lane13 logにある。digest計算は production `SaveState` blob bytes、canonical transport program text、fixture binary bytesそれぞれの SHA-256である。initial stateは `StartProcessing` 後・audio submit前に取得し、documented default plain gain 1.0を検証した。outcome中の `adapter_revision` は clean-tree verification head `94301e59ee333025f1d2c8ef64f7a250756ab264` である。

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

## pstack Verification

- Runtime Verification: Pass。上記 canonical 13 laneと補助 export buildを final head/clean treeで実行し、すべて exit 0だった。
- Formal Verification: NotRun / not applicable。本 sliceは formal model/proof artifactを変更・追加しておらず、runtime harness追加を formal proofとして扱わない。

## residual / non-goals

- AC8 crash/timeout injection matrix、render program digest runtime照合、host provenance query、rf#1072 capture provenance語彙統合は未実装。
- sub-`max_frames` splitをpositiveにする render driver/`PluginNode`/host latency model変更はlease外であり実施していない。
- capability matrixの`Verified`はfixture/geometry/host-mode scopeに限定され、arbitrary pluginやABI-wide capabilityではない。
- ここに記録したのはローカル変更範囲の検証である。merge後main SHAに対する必須CI/3OS/full laneは未実行であり、統合受入はCoordinatorがmerge後CI evidenceで確認する。
