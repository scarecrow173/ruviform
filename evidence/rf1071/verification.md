# rf#1071 capture provenance offline verification evidence

対象: `feature/1071-capture-provenance` の implementation/docs verification head `eaa9ef0a833073a6193cc62d5343f0e62cf42e75`。base `origin/main` は `2cd67b18a44c77ea692f6290d6827bda68aaead4`。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。これはローカル変更範囲の検証であり、merge後CI/3OS/full laneの統合検証ではない。

## Final-head identity

- implementation/docs verification head: `eaa9ef0a833073a6193cc62d5343f0e62cf42e75`
- base `origin/main`: `2cd67b18a44c77ea692f6290d6827bda68aaead4`
- run started: `2026-11-29T20:29:21Z`
- run completed: `2026-11-29T20:32:12Z`
- raw logs: `local/capture-provenance-windows-x86_64/`
- evidence commit note: 本 evidence 更新自体は verification head の evidence-only descendant に含める。implementation/docs は verification head コミット済みであり、lane実行内容から変更していない。

## 判定マトリクス（canonical = mise）

| lane | command | verdict | exit | started UTC | completed UTC | raw log |
| --- | --- | --- | ---: | --- | --- | --- |
| `fmt-check` | `mise run fmt-check` | Pass | 0 | 2026-11-29T20:29:21Z | 2026-11-29T20:29:33Z | `local/capture-provenance-windows-x86_64/fmt-check.log` |
| `check-ruviform-audio` | `mise run check ruviform-audio` | Pass | 0 | 2026-11-29T20:29:33Z | 2026-11-29T20:29:40Z | `local/capture-provenance-windows-x86_64/check-ruviform-audio.log` |
| `lint-ruviform-audio` | `mise run lint ruviform-audio` | Pass | 0 | 2026-11-29T20:29:40Z | 2026-11-29T20:29:44Z | `local/capture-provenance-windows-x86_64/lint-ruviform-audio.log` |
| `test-ruviform-audio` | `mise run test ruviform-audio` | Pass | 0 | 2026-11-29T20:29:44Z | 2026-11-29T20:29:58Z | `local/capture-provenance-windows-x86_64/test-ruviform-audio.log` |
| `check-ruviform-audio-plugin-bridge` | `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T20:29:58Z | 2026-11-29T20:30:00Z | `local/capture-provenance-windows-x86_64/check-ruviform-audio-plugin-bridge.log` |
| `lint-ruviform-audio-plugin-bridge` | `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T20:30:00Z | 2026-11-29T20:30:03Z | `local/capture-provenance-windows-x86_64/lint-ruviform-audio-plugin-bridge.log` |
| `test-ruviform-audio-plugin-bridge` | `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-29T20:30:03Z | 2026-11-29T20:30:05Z | `local/capture-provenance-windows-x86_64/test-ruviform-audio-plugin-bridge.log` |
| `check-ruviform-plugin-host` | `mise run check ruviform-plugin-host` | Pass | 0 | 2026-11-29T20:30:05Z | 2026-11-29T20:30:08Z | `local/capture-provenance-windows-x86_64/check-ruviform-plugin-host.log` |
| `lint-ruviform-plugin-host` | `mise run lint ruviform-plugin-host` | Pass | 0 | 2026-11-29T20:30:08Z | 2026-11-29T20:30:10Z | `local/capture-provenance-windows-x86_64/lint-ruviform-plugin-host.log` |
| `test-ruviform-plugin-host` | `mise run test ruviform-plugin-host` | Fail | 101 | 2026-11-29T20:30:10Z | 2026-11-29T20:30:23Z | `local/capture-provenance-windows-x86_64/test-ruviform-plugin-host.log` |
| `check-l1-real-plugin` | `mise run check-l1-real-plugin` | Pass | 0 | 2026-11-29T20:30:23Z | 2026-11-29T20:30:27Z | `local/capture-provenance-windows-x86_64/check-l1-real-plugin.log` |
| `lint-l1-real-plugin` | `mise run lint-l1-real-plugin` | Pass | 0 | 2026-11-29T20:30:27Z | 2026-11-29T20:30:29Z | `local/capture-provenance-windows-x86_64/lint-l1-real-plugin.log` |
| `test-l1-real-plugin` | `mise run test-l1-real-plugin` | Pass | 0 | 2026-11-29T20:30:29Z | 2026-11-29T20:31:17Z | `local/capture-provenance-windows-x86_64/test-l1-real-plugin.log` |
| `auxiliary-test-ruviform-plugin-export` | `mise run test ruviform-plugin-export` | Pass | 0 | 2026-11-29T20:31:36Z | 2026-11-29T20:31:48Z | `local/capture-provenance-windows-x86_64/auxiliary-test-ruviform-plugin-export.log` |
| `test-ruviform-plugin-host-retry` | `mise run test ruviform-plugin-host` | Pass | 0 | 2026-11-29T20:31:48Z | 2026-11-29T20:32:12Z | `local/capture-provenance-windows-x86_64/test-ruviform-plugin-host-retry.log` |

`test-ruviform-plugin-host` の初回 exit 101 は、lease外の既存インフラ前提である `ruviform-plugin-l1-runner` binary 未生成による `editor_session_l1` 5件の infrastructure failureであり、本 slice の実装不良ではない。補助 setup として `mise run test ruviform-plugin-export`（exit 0）で runner binaryを生成し、同一 canonical commandの retryが exit 0になった。初回失敗を隠さず表へ残す。

## real ABI outcome matrix

| ABI | baseline confirmation | capture provenance | byte oracle | split probe | capture negative |
| --- | --- | --- | --- | --- | --- |
| vst3 | Pass / verified_issued=true | Declared/Agreed/VerifiedAgreement/Activated | SaveState identical=true | Fail / verified_issued=false | Pass / verified_issued=false |
| clap | Pass / verified_issued=true | Declared/Agreed/VerifiedAgreement/Activated | SaveState identical=true | Fail / verified_issued=false | Pass / verified_issued=false |

- positive confirmationは両ABIとも `Pass` かつ `verified_issued=true`。captureは `Declared/Agreed/VerifiedAgreement/Activated/CoordinatedCapture`、agreement token結果は `ExactEchoConsumed`、raw tokenは記録しない。
- capture bytesと同一state `SaveState` byte oracleの一致、およびStartProcessing後byte oracleとの一致は両ABIとも `true`。boundary移行で digestが変わる事実は観測されなかった。
- callback chunk 128 probeは既存どおり両ABIとも `Fail`、`verified_issued=false`。sub-`max_frames` positive化は行っていない。
- capture negative matrixは両ABIとも negative validationとして `Pass`、capability unsupported/byte-only save/host-stable/token reuse入力が positive `Verified`へ昇格しないことを確認した。
- AC8 matrixは後退させていない: `missing_required_fixture_validation`、`attestation_live_input_scope_mismatch`、`plugin_crash_abort_in_render`、`plugin_crash_exit42_in_render`、`plugin_timeout_hang_in_render` が両ABIに記録され、crash/timeout legsは capture `Unsupported/NoCapture/ByteOnlySave` と `verified_issued=false` を保持する。

## schema v3

`RF1071_OUTCOME_JSON` case schemaは `rf1071-offline-outcome/3`。各caseは capture capability/mode/provenance/lifecycle boundary/initial-state source、agreement token結果、raw token非記録・ephemeral明示、`SaveState` oracle byte一致、post-start byte一致、positive/negative judgment、非空detail、`verified_issued`を持つ。raw token・nonce・expiryはscope identityにもoutcomeにも記録しない。

## NotRun / residual

- `*-full`、Feature Matrix、MSRV、3OS横断はローカル必須検証では NotRun。branch CI / merge後 CI / Daily CI へ委譲する。
- render program digest runtime照合、host provenance query、sub-`max_frames` positive化、consumer利用、Created boundary、echo-mismatch/expiry real ABI拡張は未対応。
- docs indexは Coordinator-ownedであり、本 Workerは編集・再生成していない。
