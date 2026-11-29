# rf#1071 AC8 offline crash/timeout outcome matrix verification

対象: `test/1071-offline-crash-timeout-matrix` の final proof/code/docs head `4747dc74075ec13d73a1063938f8e45682a5e96f`。base `origin/main` は `2d5a99f3fcf8780469595d095eb0822fa48598a6`。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。これはローカル変更範囲の検証であり、merge後CI/3OS/full laneの統合検証ではない。

## Final-head identity

- final head SHA at verification: `4747dc74075ec13d73a1063938f8e45682a5e96f`
- base `origin/main`: `2d5a99f3fcf8780469595d095eb0822fa48598a6`
- run started: `2026-11-29T17:42:38Z`
- run completed: `2026-11-29T17:50:35Z`
- raw logs: `local/ac8-windows-x86_64/`

canonical lane実行中に raw logを `evidence/rf1071/local/` へ書いたため、verification中の working tree は evidence-only の未コミット差分を持つ。proof/code/docs input は verification headコミット後に変更していない。outcome内の evidence artifact hashは自己参照にならないよう、run時点で存在した前版 evidence fileの hashである。

## 判定マトリクス（canonical = mise）

| command | verdict | exit | started UTC | completed UTC | evidence |
| --- | --- | ---: | --- | --- | --- |
| `mise run fmt-check` | Pass | 0 | 2026-11-29T17:42:38Z | 2026-11-29T17:49:01Z | `local/ac8-windows-x86_64/fmt-check.txt` |
| `mise run check ruviform-plugin-host` | Pass | 0 | 2026-11-29T17:42:49Z | 2026-11-29T17:49:15Z | `local/ac8-windows-x86_64/check_ruviform-plugin-host.txt` |
| `mise run lint ruviform-plugin-host` | Pass | 0 | 2026-11-29T17:43:00Z | 2026-11-29T17:49:17Z | `local/ac8-windows-x86_64/lint_ruviform-plugin-host.txt` |
| `mise run test ruviform-plugin-host` | Pass | 0 | 2026-11-29T17:49:18Z | 2026-11-29T17:49:39Z | `local/ac8-windows-x86_64/test_ruviform-plugin-host.txt` |
| `mise run check-l1-real-plugin` | Pass | 0 | 2026-11-29T17:43:21Z | 2026-11-29T17:49:40Z | `local/ac8-windows-x86_64/check-l1-real-plugin.txt` |
| `mise run lint-l1-real-plugin` | Pass | 0 | 2026-11-29T17:43:23Z | 2026-11-29T17:49:42Z | `local/ac8-windows-x86_64/lint-l1-real-plugin.txt` |
| `mise run test-l1-real-plugin` | Pass | 0 | 2026-11-29T17:44:06Z | 2026-11-29T17:50:35Z | `local/ac8-windows-x86_64/test-l1-real-plugin.txt` |

## 補助 setup / 初回失敗記録

| command | verdict | exit | started UTC | completed UTC | evidence |
| --- | --- | ---: | --- | --- | --- |
| `mise run build ruviform-plugin-export` | Pass | 0 | 2026-11-29T17:43:40Z | 2026-11-29T17:43:44Z | `local/ac8-windows-x86_64/build_ruviform-plugin-export.txt` |
| `mise run test ruviform-plugin-host` | Fail | 101 | 2026-11-29T17:43:06Z | 2026-11-29T17:43:21Z | `local/ac8-windows-x86_64/test_ruviform-plugin-host_initial_missing_runner.txt` |
| `mise run test ruviform-plugin-host` | Pass | 0 | 2026-11-29T17:43:44Z | 2026-11-29T17:44:06Z | `local/ac8-windows-x86_64/test_ruviform-plugin-host_first_retry.txt` |

最終 headでの canonical host testは exit 0である。それ以前の初回実行では `ruviform-plugin-l1-runner.exe` artifact未buildにより exit 101となったため、dispatch許可どおり `mise run build ruviform-plugin-export` を補助 setupとして実行し、同一 canonical commandの retryが exit 0であることを確認した。初回失敗とretryの両方を evidenceとして残す。これはコード失敗ではなく runner artifact未buildである。

## real ABI offline outcome matrix

counter列は `passthrough/dropped_submit/results_failed/results_dropped`。`verified issued` は positive final confirmationでのみ trueである。crash/timeout negative caseでは preflightを通すための test-local attestation inputを使うが、positive Verified evidenceとして発行・採用していない。完全な transport digest、artifact hash、state digest、generated output/evidence artifact、counters、crash/timeout observationは `offline-outcome.json` を参照する。

| ABI | case | status | failure kind | emitted | counters | verified issued | crash/timeout observation |
| --- | --- | --- | --- | ---: | --- | --- | --- |
| clap | attestation_live_input_scope_mismatch | Fail | attestation_scope_mismatch | - | -/-/-/- | false | - |
| clap | baseline_max_frames_confirmation | Pass | - | 8192 | 64/0/0/0 | true | - |
| clap | baseline_max_frames_measurement | Pass | - | 8192 | 64/0/0/0 | false | - |
| clap | callback_chunk_128_probe | Fail | oracle_mismatch | 8192 | 4071/3657/0/0 | false | - |
| clap | missing_required_fixture_validation | Fail | missing_required_input_artifact | - | -/-/-/- | false | - |
| clap | plugin_crash_abort_in_render | Fail | plugin_crash_abort | 8192 | 65/0/0/0 | false | cause=Transport, exit=-1073740791, timeout_ms=- |
| clap | plugin_crash_exit42_in_render | Fail | plugin_crash_exit | 8192 | 6/0/0/0 | false | cause=Transport, exit=42, timeout_ms=- |
| clap | plugin_timeout_hang_in_render | Fail | plugin_timeout_hang | 8192 | 65/0/0/0 | false | cause=Timeout, exit=1, timeout_ms=500 |
| vst3 | attestation_live_input_scope_mismatch | Fail | attestation_scope_mismatch | - | -/-/-/- | false | - |
| vst3 | baseline_max_frames_confirmation | Pass | - | 8192 | 64/0/0/0 | true | - |
| vst3 | baseline_max_frames_measurement | Pass | - | 8192 | 64/0/0/0 | false | - |
| vst3 | callback_chunk_128_probe | Fail | oracle_mismatch | 8192 | 4122/3689/0/0 | false | - |
| vst3 | missing_required_fixture_validation | Fail | missing_required_input_artifact | - | -/-/-/- | false | - |
| vst3 | plugin_crash_abort_in_render | Fail | plugin_crash_abort | 8192 | 65/0/0/0 | false | cause=Transport, exit=-1073740791, timeout_ms=- |
| vst3 | plugin_crash_exit42_in_render | Fail | plugin_crash_exit | 8192 | 10/0/0/0 | false | cause=Transport, exit=42, timeout_ms=- |
| vst3 | plugin_timeout_hang_in_render | Fail | plugin_timeout_hang | 8192 | 65/0/0/0 | false | cause=Timeout, exit=1, timeout_ms=500 |

outcome schemaは `rf1071-offline-outcome/2`で、実行結果語彙は POLICIES §3の `Pass`/`Fail`/`NotRun`/`Unsupported`。この matrixに自然な `Unsupported` caseはなかったため捏造せず、`outcome_vocabulary_negative_controls`が `Unsupported` の非縮退を固定した。provisional measurementが両ABIでPassしたため、confirmation `NotRun` rowは発生しなかった。

## AC8判定根拠

- positive baseline非後退: 両ABIの measurement/confirmationは independent gain oracleと bit-exact一致、`passthrough=64`（warmupのみ）、drop/result failure 0。confirmationだけ `verified_issued=true`。
- verification failure: callback chunk 128 probeは両ABIで `Fail + oracle_mismatch`、counter anomalyを伴い、そのscopeを Verifiedへ昇格しない。
- missing artifact: 実 fixtureを削除せず、同一 validation境界への存在しない temp path probeが両ABIで `Fail + missing_required_input_artifact`。silent skip/`NotRun`/`Unsupported`ではない。
- scope mismatch: live-input mismatch attestationは両ABIの real attach/preflightで `Unknown`へ投影され、preflight reject。outcomeは `Fail + attestation_scope_mismatch`、`verified_issued=false`。
- crash: `test_fault`の in-band fault eventが frame 1で abort/exit(42)を発火し、両ABIとも lifecycle `Failed`、notification cause、exit codeを記録。exit caseは code 42。first-observed causeは transport EOFとして `Transport`になるが、raw exit statusとlifecycle/notificationを別fieldで残す。
- timeout: frame 1で hangを発火し、render後の bounded `SaveState` probeが `Err(Ipc)`、notification cause `Timeout`、case-local `command_timeout=500 ms`を記録。substitute/passthrough outputを成功へ潰していない。
- causal ordering: required input fixture、runner、generated output、evidence artifactを別fieldで記録し、crash/timeout後の generated output状態を missing input artifactと混同しない。

## pstack Verification

- Runtime Verification: Pass。上記 canonical mise laneを final proof/code/docs headで実行し、全指定lane exit 0。real ABI matrix 16 outcomeを確認した。
- Formal Verification: NotRun / not applicable。本 sliceは formal model/proof artifactを変更・追加していない。

## residual / non-goals

- render program digest runtime照合、host provenance query、rf#1072 capture provenance語彙統合、sub-`max_frames` split positive化、consumer側 artifact eligibility利用は未対応。
- `Backend::L1.offline_render`のscoped `Verified`は既存AC4-7 positive baselineに限定し、ABI-wide capabilityや arbitrary pluginへ一般化しない。
- 3OS/Daily/full laneは未実行であり Passと記録しない。merge後 main SHAに対する必須CI結果はCoordinatorが統合検証として確認する。
- docs index（`docs/**/README.md`）は生成物であり本PRでは更新しない。Coordinatorが統合時に整備する。
