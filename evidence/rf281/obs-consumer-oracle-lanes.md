# OBS-06 consumer oracle lane wiring — 検証証跡

[Ruviform #281](https://github.com/scarecrow173/ruviform/issues/281) のうち、`.github/workflows/consumer-verify.yml` への OBS consumer oracle lane wiring（headless slice）の検証記録。canonical map・証拠境界の正本は [spec](../../docs/specs/issue-281-obs-consumer-oracle-lanes.md)、実装記録は [implementation record](../../docs/impl/ir/issue-281-obs-consumer-oracle-lanes.md)。棚卸し証跡の [consumer-evidence-inventory.md](consumer-evidence-inventory.md) とは別 slice の記録であり、本ファイルは lane wiring 変更範囲のローカル検証だけを対象とする。

## 基点 SHA

| 項目 | SHA |
| --- | --- |
| 作業開始時 base（`origin/main`、fetch 済） | `6367c6f7244b0abf3dafc8f3286b91b8fc4f3929` |
| 最終検証前に取り込んだ `origin/main` | `ee29d0aa23c0f818155c4c5b377e543c5a7c6861`（PR #1079 merge。本 slice の編集範囲と非重複、merge は conflict なし） |

開始時の open PR 重複確認: `#1057`（virtual-audio/driver evidence 系）と `#1079`（plugin offline render 系）の変更ファイルは `.github/workflows/consumer-verify.yml`・`ci/consumer-verify/`・本 doc chain と重複しなかった。`#1080` は開始時点で merge 済みで base に含まれる。

## 実行した検証

実施環境: Windows 11 x64（MINGW64 / Git Bash、`uname`: `MINGW64_NT-10.0-26300 x86_64`）、mise 管理 toolchain。最終検証は merge 後の tree（`f79f8134` merge commit）に対して実行した。

| コマンド | OS | exit code | 結果 |
| --- | --- | --- | --- |
| `mise run test-ci-consumer-verify` | Windows | 0 | `tests 98 / pass 98 / fail 0` |
| `mise exec -- node --test ci/consumer-verify/` | Windows | 0 | `tests 98 / pass 98 / fail 0`（mise task と同一内容の補助証拠 — canonical = mise） |
| `mise exec -- actionlint .github/workflows/consumer-verify.yml` | Windows | 0 | 指摘なし |
| `mise exec -- prek run --all-files` | Windows | 0 | 全 hook Passed（trim trailing whitespace / fix end of files / check yaml / check toml / mixed line ending / fix utf-8 byte order marker / detect private key / actionlint。check illegal windows names は no files で Skipped） |

merge 前の中間検証でも同 4 コマンドが exit 0 を確認済み（base `6367c6f7` 上の同一差分）。merge は本 slice の編集ファイルに触れないため、最終結果は merge 後 tree での実測値を正本とする。

## 検証がカバーする範囲

- workflow 構造契約: OBS canonical file path・canonical command・probe→run→record 3 分岐・SV static owner `not_run` 行・owner（AL #127 / SV #28）・代用禁止・`check`/`test` lane 非依存・`resolved_ruviform_sha`+`oracle` 記録・`fixture_version` 非記録。
- evidence 器の schema v2 語彙・fail-closed 行列（既存 contract test の非退行を含む 98 件）。
- YAML 構文・GitHub Actions 構造（actionlint）とリポジトリ衛生 hook。

## 未実施項目（NotRun）と理由

| 項目 | 判定 | 理由・後続 |
| --- | --- | --- |
| `consumer-verify.yml` の workflow_dispatch 実走 | `NotRun` | merge 後の Coordinator gate。本 slice は wiring のみで、local contract test green は実 lane Pass ではない |
| exact cross-consumer tuple（`ef848f5c` 等）の採取証拠 | `NotRun` | 同上。sv#28 / PR #725 は exact tuple acceptance に必要だが本 slice の着手 blocker ではない。候補 SHA 使途（PR head `8b3e979b36a592eb89f3386eaf73c106eee1861f` か merge 後 main か）は Coordinator が固定する |
| 3OS OS-L1 target-SHA 証拠 | `NotRun` | workflow は `workflow_dispatch` 専用で対象 SHA の実走が必要。merge 後 CI 証拠が正本 |
| Windows GUI-L2 / EXT-L3 証拠 | `NotRun` | 本 lane は `OS-L1` / `deterministic-backend` の headless oracle であり、GUI・実機・実 plugin の証拠として扱わない設計。別 gate |
| Synvelis PCM/RT/Project non-interference oracle の実走 | `NotRun` | canonical test file/command 未定義（sv#28 Owner）。ruviform 側は製品 oracle を実装せず、workflow は command `-` の static owner `not_run` 行を記録する。`rf628_oracle` / `rf628_oracle_rt_alloc` / `test-rt` / `test-full` での代用 Pass は禁止 |
| per-case machine-readable `expected`/`observed` | `NotRun` | consumer test が機械可読値を emit せず emitter/ingest 未接続。値を捏造しない contract 境界として spec に明記 |
| `fixture_version` の記録 | 対象外（省略は意図的） | OBS canonical test が versioned fixture（`ruviform-audio-test`）を利用していることを確認できないため。rf628 の版情報を無関係 lane へ転用しない |

## 統合検証との区別

本記録は変更範囲のローカル検証であり、統合受入の成功ではない。統合検証は merge 後の対象 SHA に対する必須 CI 結果（Coordinator が確認）を正本とする。
