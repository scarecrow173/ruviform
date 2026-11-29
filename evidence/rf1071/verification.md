# rf#1071 foundation slice verification

対象: `feat/1071-offline-attestation` の working tree。base/merge-input は `origin/main` = `d3565506eb0ff3bfbea7afefcc749497bda6e746`。初回コミット後の deslop follow-up（constructor validation の rustdoc/test pin と hex 判定の簡素化）を含む working tree。環境は Windows x86_64（MINGW64_NT-10.0-26300）、rustc 1.99.1、mise 2026.11.2。

## 判定マトリクス（canonical = mise）

| lane | verdict | exit | evidence |
| --- | --- | ---: | --- |
| `mise run fmt-check` | Pass | 0 | `local/fmt-check.txt` |
| `mise run check ruviform-audio` | Pass | 0 | `local/check-ruviform-audio.txt` |
| `mise run lint ruviform-audio` | Pass | 0 | `local/lint-ruviform-audio.txt` |
| `mise run test ruviform-audio` | Pass | 0 | `local/test-ruviform-audio.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | `local/check-ruviform-audio-plugin-bridge.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | `local/lint-ruviform-audio-plugin-bridge.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | `local/test-ruviform-audio-plugin-bridge.txt` |
| `mise run check ruviform-plugin-host` | Pass | 0 | `local/check-ruviform-plugin-host.txt` |
| `mise run lint ruviform-plugin-host` | Pass | 0 | `local/lint-ruviform-plugin-host.txt` |
| `mise run test ruviform-plugin-host` | Pass（retry） | 0 | `local/test-ruviform-plugin-host.retry.txt` |
| `mise run check-l1-real-plugin` | Pass | 0 | `local/check-l1-real-plugin.txt` |
| `mise run lint-l1-real-plugin` | Pass | 0 | `local/lint-l1-real-plugin.txt` |
| `mise run test-l1-real-plugin` | Pass | 0 | `local/test-l1-real-plugin.txt` |

補助 lane: `mise run build ruviform-plugin-export` exit 0（`local/build-ruviform-plugin-export.txt`）。これは `ruviform-plugin-l1-runner.exe` を build し、host package test が要求する既存 runner artifact を用意するためだけに実行した。

## host test の初回失敗と再実行

初回の `mise run test ruviform-plugin-host` は exit 101 で、`ruviform-plugin-l1-runner.exe` 未 build に起因する 5 件の `editor_session_l1` failure だった（`local/test-ruviform-plugin-host.initial.txt`）。これは本 slice のコード failure ではなく、package-scoped lane が別 crate `ruviform-plugin-export` の runner bin を前提にする既存の lane 構成問題である。`mise run build ruviform-plugin-export` 後に同一の canonical command を再実行し exit 0 を確認した。初回失敗を隠さず、retry evidence と分けて残す。

## AC mapping（foundation slice）

| AC | verdict | 根拠 |
| --- | --- | --- |
| AC1 scoped Verified contract | Pass（contractのみ） | rustdoc（`typed/runtime.rs`）+ `docs/designs/rf1071-offline-render-support.md` + `docs/specs/rf1071-offline-render-support.md` |
| AC2 bridge scoped attestation + negative tests | Pass（foundation structural） | `attach_with_offline_attestation` + `offline_attestation.rs` 7 tests。positive `Verified` は synthetic projection plumbing であり real ABI execution evidence ではない |
| AC3 capability matrix independent dimension | Pass | `cap.rs` の `offline_render` と unit test pin。全 backend `Unknown` |
| AC4 real ABI positive harness | NotRun / residual | 本 slice では未実装。mock/native structural testを転用しない |
| AC5 deterministic stateful oracle | NotRun / residual | fixture oracle 未実装 |
| AC6 non-default block split proof | NotRun / residual | real ABI positive equivalence 未実装 |
| AC7 L1 capability measurement | NotRun / residual（offline render としては未実測） | `test-l1-real-plugin` は API 非破壊の回帰証拠として Pass だが、offline render Verified evidence ではない |
| AC8 failure matrix | NotRun / residual | verification harness 未実装。型上の status 分類のみ |
| AC9 preflight regression | Pass（production PluginNode foundation regression） | `production_plugin_node_without_attestation_is_rejected_by_preflight` + 既存 render preflight test |

## 統合検証との区別

ここに記録したのはローカル変更範囲の検証である。merge 後 main SHA に対する必須 CI / 3OS / full lane は未実行であり、統合検証は Coordinator が merge 後 CI evidence で確認する。ローカル Pass を統合受入 Pass とみなさない。
