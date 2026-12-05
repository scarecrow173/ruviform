---
id: "IMPLEXP-Rf1118CloseoutReassessment03"
type: "impl-exp"
status: "proposed"
title: "rf#1118 closeout 再評価 3 検証記録"
created: "2026-12-05"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/impl/ir/rf1118-closeout-reassessment-3.md"
  references:
    - "docs/test-specs/rf1118-closeout-reassessment-3.md"
    - "evidence/rf1118/closeout-reassessment-3.md"
    - "evidence/rf1118/closeout-reassessment-3-artifact-audit.json"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 3 検証記録

## 検証の位置づけ

この記録は evidence/docs slice の検証であり、製品機能の再検証ではない。Runtime Verification は、artifact と SHA chain の照合、文書差分の軽量検査を対象とする。Formal Verification は proof target を変更していないため NotApplicable とする。

## EXP-Rf1118CloseoutReassessment03-01: close target SHA chain

実施日: 2026-12-05
環境: Windows worktree、Git、GitHub CLI

| 確認 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| ancestor | `git merge-base --is-ancestor 8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677 543dced72218c93df510896a618024fe4eb80748` | 0 | pin は merge commit の ancestor |
| `crates/` diff | `git diff --name-only 8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677..543dced72218c93df510896a618024fe4eb80748 -- crates/` | 0 | 出力なし |
| 全 diff | `git diff --name-status 8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677..543dced72218c93df510896a618024fe4eb80748` | 0 | 82 ファイル |
| pin Actions | `gh api repos/scarecrow173/ruviform/actions/runs?head_sha=8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 0 | total_count 2 |
| merge exact-SHA Actions | `gh api repos/scarecrow173/ruviform/actions/runs?head_sha=543dced72218c93df510896a618024fe4eb80748` | 0 | total_count 0 |

non-`crates/` diff の分類は `.github/workflows/` 3、`ci/` 2、`docs/` 10、`drivers/` 1、`evidence/` 7、`mise.toml` 1、`tools/` 3、`ui/` 55 だった。`ui/` の多くは legacy browser/showcase 基盤の削除である。`crates/` diff がゼロであるため、production Rust behavior evidence は pin revision lineage で追跡できる。merge exact-SHA CI は 0 件であり、NotRun として残す。

## EXP-Rf1118CloseoutReassessment03-02: GitHub Actions artifact 照合

artifact は一時 directory `C:\Users\akiyoshi\AppData\Local\Temp\rf1118-closeout-audit-artifacts` に download し、JSON を直接読んだ。抽出結果と SHA-256 は `evidence/rf1118/closeout-reassessment-3-artifact-audit.json` に記録した。

| 対象 | run / artifact | 抽出結果 |
| --- | --- | --- |
| pin ci | run [47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457)、ci-summary artifact `15911811543` | verdict pass、17/17 job Pass、22/22 checkout SHA Pass、workflow/checkout SHA は `8ed7cd7d` |
| pin daily-ci | run [47470243703](https://github.com/scarecrow173/ruviform/actions/runs/47470243703)、tuple artifact `15911965002`、report artifact `15911266769` | ci run 47470270457 dispatch を確認。daily tuple decision は `budget-exhausted` warning を持つが、rf#1118 判定には manual consumer-verify を使う |
| consumer-verify | run [47486605668](https://github.com/scarecrow173/ruviform/actions/runs/47486605668) | conclusion success。AudioLens artifact `15919061459`、Synvelis artifact `15919555420` |
| rf#1186 EXT-L3 | run [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202)、artifact `15904860223` | positive overflow formal Unsupported、trigger `blocked-by-non-notification-allocation`。negative injection Pass、bounded stall xrun Pass |
| rf#1191 EXT-L3 | run [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810)、artifact `15924584135` | removal wait `gate_satisfied`。typed invalidation Unsupported。manual clean reopen callbacks=38。permission/stall/negative/MIDI/PCM/cleanup Pass |

rf#1186 と rf#1191 について、probe SHA から merge commit までの measurement surface diff はいずれもゼロだった。対象には driver、tools、workflow、crate、manifest を含める。

## EXP-Rf1118CloseoutReassessment03-03: consumer tuple と lane coverage

| Consumer | tuple | lane coverage |
| --- | --- | --- |
| AudioLens | RF `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、consumer resolved `7e1203765bd9b2f89760f824176c960dc010795d`、shaMatch true | 18 pass / 1 not_run / 2 unsupported / 1 skipped |
| Synvelis | RF `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、consumer resolved `64116fc51fb1c9dd386b20c26db961ab2792b5ab`、shaMatch true | 20 pass / 1 not_run / 3 unsupported / 1 skipped |

AudioLens/Synvelis とも、rf#1118 に関係する rf628 oracle、OBS logging/non-interference、UI headless、GUI fake-driver contract は pass だった。GUI real window、native dock、macOS、consumer-side headless laneは Consumer/別 OS gate の NotRun/Unsupported として残し、rf#1118 の共通 timestamp 修正受入へ転用しない。

## EXP-Rf1118CloseoutReassessment03-04: 文書差分の軽量検証

canonical の軽量検査として次を実行した。

```sh
mise exec -- prek run --files evidence/rf1118/closeout-reassessment-3.md evidence/rf1118/closeout-reassessment-3-artifact-audit.json docs/specs/rf1118-closeout-reassessment-3.md docs/designs/rf1118-closeout-reassessment-3.md docs/test-specs/rf1118-closeout-reassessment-3.md docs/impl/ir/rf1118-closeout-reassessment-3.md docs/impl/exp/rf1118-closeout-reassessment-3.md
```

結果は exit 0。trailing whitespace、end-of-file、mixed line ending、UTF-8 BOM、private key の hook が Pass だった。YAML/TOML/actionlint は対象ファイルがなく skip だった。

補助証拠として `git diff --check`、 `git status --short`、一時 Python による front matter・relative link・JSON 検査を実行した。`git diff --check` は exit 0、差分は意図した新規 7 ファイルのみ、補助 Python 検査は `AUX_DOC_VALIDATION_PASS files=7 frontmatter=6 markdown=6 json=1 relative_links=ok` だった。`git diff --check` と一時 Python 検査は補助証拠であり、canonical は mise 管理の prek である。

## pstack Verification

- Runtime Verification: 実施。上記の git/GitHub API/artifact 照合と文書差分の prek 検証を行った。
- Runtime Verification（製品レーン）: NotRun。新規 EXT-L3、Consumer 実行、workflow dispatch、upstream driver build は evidence-only slice の非目標である。
- Formal Verification: NotApplicable。proof target、formal harness、依存、検証境界を変更していない。
- 独立 review: NotRun。subagent provider unavailable のため成立しなかった。review を Pass 扱いにしない。

## 判定

artifact と SHA chain の照合は close recommendation を作るのに十分だった。製品 lane の Pass/Unsupported/NotRun を増減させる新規実行は行っていない。文書差分の軽量検査は prek exit 0、補助検査 Pass であり、この slice の文書検証は Pass とする。
