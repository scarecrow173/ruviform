# OBS-06 Synvelis non-interference oracle wiring — 検証証跡

[Ruviform #281](https://github.com/scarecrow173/ruviform/issues/281) のうち、`.github/workflows/consumer-verify.yml` の Synvelis `obs-noninterference-oracle` を static owner `not_run` から canonical probe→run→record へ接続した slice の検証記録。canonical map と証拠境界の正本は [spec](../../docs/specs/issue-281-obs-consumer-oracle-lanes.md)、設計は [design](../../docs/designs/issue-281-obs-consumer-oracle-lanes.md)、検証意図は [test specification](../../docs/test-specs/issue-281-obs-consumer-oracle-lanes.md) を参照する。旧 `obs-consumer-oracle-lanes.md` は static lane slice の履歴であり、このファイルは後続 wiring slice の記録である。

## 基点 SHA

| 項目 | SHA |
| --- | --- |
| 作業開始時 base（`origin/main`、fetch 済） | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |
| 最終検証前に取り込んだ `origin/main` | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`（fetch 時点で drift なし） |
| Synvelis 補助確認の consumer SHA | `031cbc46cecb26fe9927901fd656f7ddf4eccbcb`（main。`79bb187f62c0dbded0c190ef7eee46904861bbfd` を ancestor に持つ） |

Synvelis の canonical file `crates/synvelis-app/tests/obs_noninterference.rs` と canonical test `obs_noninterference_headless_oracle` の存在を確認した。consumer repo の tracked file は変更していない。

## 実行した検証

実施環境: Windows 11 x64（MINGW64 / Git Bash、`uname`: `MINGW64_NT-10.0-26300 DESKTOP-NH00KUI 3.6.7-fb42d713.x86_64 2026-03-29 11:44 UTC x86_64 Msys`）、mise 管理 toolchain。

| コマンド | OS | exit code | 結果 |
| --- | --- | --- | --- |
| `mise run test-ci-consumer-verify` | Windows | 0 | `tests 98 / pass 98 / fail 0` |
| `mise exec -- node --test ci/consumer-verify/` | Windows | 0 | `tests 98 / pass 98 / fail 0`（mise task と同一内容の補助証拠 — canonical = mise） |
| `mise exec -- actionlint .github/workflows/consumer-verify.yml` | Windows | 0 | 指摘なし |
| `mise exec -- prek run --all-files` | Windows | 0 | 全 hook Passed（trim trailing whitespace / fix end of files / check yaml / check toml / mixed line ending / fix utf-8 byte order marker / detect private key / actionlint。check illegal windows names は no files で Skipped） |

補助確認（canonical 検証の代替ではない）: Synvelis repo `031cbc46cecb26fe9927901fd656f7ddf4eccbcb` で `mise run test synvelis-app --test obs_noninterference` を実行し、Windows・exit code 0・`1 passed; 0 failed` を確認した。この結果は consumer-local の canonical oracle 実走であり、ruviform workflow lane の Pass や exact tuple evidence ではない。

## 検証がカバーする範囲

- workflow 構造契約: Synvelis `obs-noninterference-oracle` の canonical file probe、canonical command run、probe→run→record 3 分岐、owner `scarecrow173/synvelis#28`、`rf628_oracle`・`rf628_oracle_rt_alloc`・`test-rt`・`test-full` 代用禁止、`check`/`test` lane 非依存。
- candidate-bound row 数: AudioLens 15、Synvelis 18。GUI boundary/semantic rows、rf628 oracle file rows、OBS oracle file rows を分けた計数が contract test で固定されている。
- evidence 境界: schema v2 を変更せず、OBS rows が `resolved_ruviform_sha` と `oracle` を持ち、`fixture_version`・`expected`・`observed` を持たないこと。
- YAML 構文・GitHub Actions 構造（actionlint）とリポジトリ衛生 hook。

## pstack Verification classification

| 分類 | 結果 |
| --- | --- |
| Runtime Verification | 実行済み。上表の canonical 4 コマンドはいずれも Windows・exit code 0。補助確認として Synvelis canonical oracle も exit code 0。 |
| Formal Verification | `NotRun`。本 slice は workflow structure/contract の wiring であり、Kani・Lean・property proof などの形式的証明対象を追加していない。 |
| session-subagent verification | `NotRun`。この worker には subagent/helper worker を使わない指示があり、検証は session 内で直接実行した。分類を満たすためだけの subagent は起動していない。 |

## 未実施項目（NotRun）と理由

| 項目 | 判定 | 理由・後続 |
| --- | --- | --- |
| `consumer-verify.yml` の workflow_dispatch 実走 | `NotRun` | merge 後の Coordinator gate。local contract test green は実 lane Pass ではない |
| exact cross-consumer tuple の採取証拠 | `NotRun` | exact tuple acceptance 側の後続 gate。本 slice は wiring のみ |
| 3OS OS-L1 target-SHA CI 証拠 | `NotRun` | workflow は `workflow_dispatch` 専用で対象 SHA の実走が必要。merge 後 CI 証拠が正本 |
| Windows GUI-L2 / EXT-L3 証拠 | `NotRun` | 本 lane は `OS-L1` / `deterministic-backend` の headless oracle であり、GUI・physical device・real plugin の証拠として扱わない。別 gate |
| per-case machine-readable `expected`/`observed` ingest | `NotRun` | consumer-verify 側の ingest は未接続。Synvelis oracle の stdout JSONL をこの slice で schema/evaluator へ接続しない |
| fixture/case/version 照合と `fixture_version` 記録 | `NotRun` | exact tuple acceptance 側の後続 gate。値を捏造・転用しないため lane outcome のみ記録する |
| owner acceptance gate / ruviform#281 acceptance Pass | `NotRun` | 本 slice は umbrella issue の wiring sliceであり、acceptance Pass 付与や close 判定を行わない |
| consumer-local Full CI | `NotRun` | 任意補助確認として canonical oracle のみ実行した。Full CI は本 slice の検証対象外 |

## 統合検証との区別

本記録は変更範囲のローカル検証であり、統合受入の成功ではない。統合検証は merge 後の対象 SHA に対する必須 CI 結果（Coordinator が確認）を正本とする。docs index は生成物なのでこの slice では更新せず、Coordinator が統合時に整備する。
