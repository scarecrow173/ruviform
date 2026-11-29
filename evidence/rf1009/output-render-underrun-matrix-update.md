# output render underrun capability matrix 同期 evidence（Issue #1009）

## 作業条件

| 項目 | 値 |
| --- | --- |
| 作業種別 | docs-only。製品コード、driver、harness、workflow、provisioned run は変更・実行していない |
| 対象 Issue | https://github.com/scarecrow173/ruviform/issues/1009 |
| 作業ブランチ | `docs/1009-output-render-underrun-matrix` |
| Dispatch run id | `run_e9e66b833704` |
| 対象 SHA / base `origin/main` | `697f7377de1abdaa9e2586134d52625aaf9b70e5` |
| OS | Microsoft Windows NT 10.0.26300.0（`cmd /c ver`: 10.0.26300.9974） |
| 実行日時 | 2026-11-29 10:32 UTC |

base SHA は dispatch 後の作業開始時に `git fetch origin main` で再確認した。探索時点の `697f7377de1abdaa9e2586134d52625aaf9b70e5` から変わっていないため、この SHA を正本として記録する。

## 同期した判断

PR #1077 で確定した判断は、output render underrun が現行 cpal/shared-mode WASAPI output contract に対する調査済みの正式 Unsupported であるというものである。backend から adapter error callback へ届く render-side xrun signal がないため、現行製品境界では反証可能な typed output xrun oracle を構成できない。この判断は output 部分の close 解釈であり、input positive/negative が Fail のまま残る Issue #1009 全体の close ではない。

本 slice はその provenance を capability matrix/runbook へ同期する。typed output xrun implementation、native output path、cpal patch/replacement、exclusive mode 化、padding/clock inference の実装または承認は行わない。

## 参照した根拠

| 対象 | 参照箇所 | 確認内容 |
| --- | --- | --- |
| `docs/designs/issue-1009-output-render-underrun.md` | 60, 67-73 | 正式 Unsupported の意味、D-OUT-2 の cpal/WASAPI render path、D-OUT-4 の output 限定 close 解釈、D-OUT-6 の evidence 分類、D-OUT-7 の matrix/runbook gate、D-OUT-8 の再評価条件 |
| `docs/designs/issue-1009-output-render-underrun.md` | 120-126 | 後続 gate が matrix/runbook の output render underrun 行を根拠付き Unsupported とし、input Fail と分離すること |
| `evidence/rf1009/output-render-underrun-investigation.md` | 151-165 | O6。正式 Unsupported は未調査の保留ではなく、Issue #1009 全体の close ではないこと |
| `evidence/rf1009/output-render-underrun-investigation.md` | 167-176 | driver write-position staleness、glitch report/ETW trace、loopback capture PCM、callback stall、padding/clock position を adapter Pass oracle にしない分類 |
| `evidence/rf1009/output-render-underrun-investigation.md` | 178-193 | typed output xrun を現行 cpal output で観測できない結論と、matrix/runbook へ input Fail と混ぜずに記録する後続境界 |

これらの内容は matrix へ入れた判断と矛盾しない。特に D-OUT-4 は output 部分の正式 Unsupported を認める一方で Issue 全体の close を認めておらず、D-OUT-7 は capability matrix/runbook へ design と investigation evidence への参照付きで残すことを要求している。

## capability matrix/runbook の変更

`docs/designs/issue-629-provisioning-runbook.md` では、採用経路 capability matrix の `output render underrun injection/observation` 行だけを中核対象として更新した。行の判定は `Unsupported` のまま維持し、「調査/実装は後続 slice」という stale な中間記述を削除した。最終文言の要点は次のとおりである。

- 現行 cpal/shared-mode WASAPI output contract では render-side xrun signal が adapter error callback へ届かず、typed output xrun oracle を構成できない。
- 根拠として `docs/designs/issue-1009-output-render-underrun.md` への同ディレクトリ relative link と、`../../evidence/rf1009/output-render-underrun-investigation.md` への relative link を置いた。
- driver ETW/write-position staleness/loopback capture PCM/callback stall は diagnostic evidence または auxiliary oracle に留まり、typed output xrun evidence へ昇格しない。
- input capture positive/negative の Fail とは分離された output 側の contract-level 判断であり、Issue #1009 全体の close ではない。

凡例は最小限だけ補強した。従来の `Unsupported` 定義は bounded な実験による negative evidence だけを対象にしていたため、文書化された backend/adapter contract から導かれた output 側の contract-level Unsupported を同じ語で正確に表せなかった。そこで `Unsupported` を「bounded な実験または文書化された backend/adapter contract により、現行構成で再現・観測できないと確定」とした。他 docs、workflow、spec へは波及させていない。

## NotRun/Unsupported と既存行の区別

本 output 行は、未実測の `NotRun` ではない。また、bounded な starvation experiment が negative だったという意味でもない。cpal 0.18.2/upstream の WASAPI render contract、ruviform adapter error callback、WASAPI public surface、driver diagnostic evidence の突合せによって、現行 backend contract では typed oracle の root fact を構成できないと確定した contract-level Unsupported である。

次の既存行は実測記録として維持し、本 slice で書き換えていない。

- `input capture overflow deterministic injection → typed xrun observation` の Fail 行。
- `input capture content gap negative control` の Fail 行。
- `bounded user-mode starvation xrun probe（歴史的 negative evidence）` の Unsupported 行。

output の正式 Unsupported を input positive/negative の Fail の埋め合わせには使っていない。

## scope 外だった作業

driver、harness、workflow、provisioning、provisioned runner は変更・実行しなかった。本 slice は docs-only の matrix/runbook 同期であり、typed output xrun implementation や input xrun H1-H4/H6 の attribution、driver ETW/WMI/PortCls probe、provisioned 実走を目的にしないためである。rf#1034 evidence は lease/scope の非競合を確認する範囲だけ read-only input として扱い、`drivers/rvf-virtual-audio/**`、`crates/ruviform-audio-test/tests/os_endpoint.rs`、`evidence/rf1034/**` を含む rf#1034 lease paths とは direct path overlap がない。

`.github/workflows/virtual-audio-driver-probe.yml` と `docs/specs/issue-629-provisioning-runbook.md` の comment/contract 同期は本 slice では実施していない。必要であっても lease 外なので残件とする。docs index（`docs/**/README.md`）も編集・再生成していない。Issue #1009 の close、Issue 本文/checkbox 更新、AC5 完了宣言、rf#629/rf#251 の受入完了宣言も行っていない。

## canonical verification

| lane | command | OS | exit code | verdict | 要点 |
| --- | --- | --- | ---: | --- | --- |
| fmt-check | `mise run fmt-check` | Microsoft Windows NT 10.0.26300.0 | 0 | Pass | `cargo fmt --all -- --check` が完了 |
| prek all files | `mise exec -- prek run --all-files` | Microsoft Windows NT 10.0.26300.0 | 0 | Pass | trim trailing whitespace、EOF、YAML/TOML、mixed line ending、BOM、private key、actionlint changed workflows が Pass。illegal windows names は対象ファイルなしで Skipped |

## 実行しなかった lane

次の lane は本 slice で実行していない。実行していないため Pass とは記録しない。

| lane | verdict | 理由 |
| --- | --- | --- |
| `mise run check ruviform-audio-device` | NotRun | crate/product/test code を変更していないため |
| `mise run lint ruviform-audio-device` | NotRun | crate/product/test code を変更していないため |
| `mise run test ruviform-audio-device` | NotRun | crate/product/test code を変更していないため |
| `mise run lint-audio-real-input` | NotRun | crate/product/test code を変更していないため |
| `mise run test-ci-daily` | NotRun | workflow/CI contract file を変更していないため |
| `mise run test-ci-tracker` | NotRun | workflow/CI contract file を変更していないため |
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | NotRun | workflow file を変更していないため |
| pstack Runtime Verification | NotRun | production/runtime code と runtime behavior を変更しない docs-only slice のため |
| pstack Formal Verification | NotRun | verified code、model、property を変更しない docs-only slice のため |
| driver build / virtual endpoint runtime lane / xrun filtered provisioned/runtime lane / workflow_dispatch | NotRun | driver/harness/provisioning を変更せず、provisioned 実走もしない docs-only slice のため |

## 残件

- input xrun H1-H4/H6、driver ETW/WMI/PortCls probe、input provisioned evidence は未解決のまま残る。
- `.github/workflows/virtual-audio-driver-probe.yml` と `docs/specs/issue-629-provisioning-runbook.md` の comment/contract 同期は本 slice の残件である。
- docs index（`docs/**/README.md`）は Coordinator が統合時に整備する。
- Issue #1009 の close 判定、AC5 完了宣言、input provisioned evidence、typed output xrun implementation は本 slice の成果ではない。
