# rf#1206 sub-max_frames positive split design proposal 検証 evidence

## 対象

- verification target SHA: `dd6442dbd84746dcb1c069d3d77c5efda5df2747`（design document commit）
- 取り込み済み `origin/main`: `61649da8efcd667fbf442a6513c9c29f2d47d50e`（merge-base も同じ）
- 検証時 branch: `feat/1206-submax-split-design`
- OS/Arch: Windows 11 / x86_64（`Windows-11-10.0.26300-SP0` / `AMD64`）
- 実行環境: Orca worktree `G:/orca/workspaces/ruviform/rf1206-submax-design`
- ツール: mise `2026.11.2 windows-x64`、node `v26.12.1`、rustc `1.99.1 (58cf8f9c3 2026-10-13)`
- 検証種別: ローカル検証（変更範囲の検証）。merge後 main SHA に対する必須CIが統合検証の証拠であり、このファイルは統合受入の成功証拠にしない。
- 注: この report、`decision-log.tsv`、`local/` raw log は target SHA の後に commit される evidence-only 差分である。設計文書の検証対象内容は target SHA `dd6442dbd84746dcb1c069d3d77c5efda5df2747` に固定されている。implementation/runtime code は変更していない。

## 参照した入力

- ruviform Issue #1206: out-of-process L1 PCM delivery の sub-`max_frames` positive split support 検討。
- `docs/designs/plugin-l1-out-of-process.md`
- `docs/designs/rf1071-offline-render-support.md`
- `docs/specs/rf1071-offline-render-support.md`
- `docs/test-specs/rf1071-offline-render-support.md`
- `docs/designs/rf1200-scheduled-control-contract.md`
- synvelis PR #889 merge commit `5227a1d326f1d3b8a29356689ff42ff50c0c4658` / `evidence/sv127/tim03-s1-scheduled-transport-verification.md`
- 現行 implementation（read-only）: `crates/ruviform-plugin-host/src/l1/data.rs`、`crates/ruviform-plugin-host/src/l1/mod.rs`、`crates/ruviform-plugin-host/src/endpoint.rs`、`crates/ruviform-audio-plugin-bridge/src/node.rs`、`crates/ruviform-audio-plugin-bridge/src/cap.rs`、`crates/ruviform-audio/src/render.rs`

## 確認した root cause と設計判断

`origin/main` `61649da8efcd667fbf442a6513c9c29f2d47d50e` で次を read-only 確認した。行番号は同 SHA のものである。

- `crates/ruviform-plugin-host/src/l1/data.rs:1017-1075`: L1 RtLeg は `expected = block - lookahead_blocks` の physical call count horizon を使う。
- `crates/ruviform-plugin-host/src/l1/data.rs:1266-1314`: output copy は current output window へ直接行われ、absolute frame/output placement metadata がない。
- `crates/ruviform-plugin-host/src/l1/mod.rs:3848-3857`: latency は `(depth - 1) * staging.frame_capacity`、つまり lookahead blocks × activated `max_frames`。
- `crates/ruviform-plugin-host/src/endpoint.rs:119-121,169-178`: endpoint public surface も同じ固定 latency を保持・公開する。
- `crates/ruviform-audio-plugin-bridge/src/node.rs:423-466,649-663,689-803`: `PluginNode` は exact physical split と exact `ProcessOutcomeReport` を作る。
- `crates/ruviform-audio/src/render.rs:757-778`: offline render PDC は fixed `total_latency` を全 frame に一律 subtract する。
- `crates/ruviform-audio-plugin-bridge/src/cap.rs:157-164,297-305`: rf1071 capability note は 128-frame sub-max split が bit-exact を維持せず Verified scope 外であることを保持する。

設計文書 `docs/designs/rf1206-sub-max-frames-positive-split.md` は、少なくとも 3 つの必須選択肢（案 A/B/C）に加えて参考案 D を比較し、推奨案を **案 C: variable block shape を明示した別 contract/attestation scope として positive 化する** と記録した。これは owner/ユーザー決裁前の proposal であり、最終採否を確定していない。implementation、wire/shm/sequence metadata 変更、spec/test-spec 更新、real ABI oracle 実装は行っていない。

## canonical lane 結果

対象 SHA 固定後に、branch worktree で次を実行した。raw log の modified 時刻を完了時刻として記録する。`mise exec -- prek run --all-files` は slice 指定の hygiene lane だが mise task ではないため補助証拠として分類する。

| lane | 分類 | exit code | result | 完了 UTC | raw log | log SHA-256 |
| --- | --- | ---: | --- | --- | --- | --- |
| `mise run fmt-check` | canonical | 0 | Pass | 2026-12-06T04:52:01Z | `evidence/rf1206/local/fmt-check.txt` | `d9e30b38ec3f2bb2561f7d67fe2080be9bc7db4e4d6053fb11b0302d36847184` |
| `mise run test-ci-daily` | canonical | 0 | Pass（114 tests passed / 0 failed） | 2026-12-06T04:52:03Z | `evidence/rf1206/local/test-ci-daily.txt` | `4280137ba4fc588a344ef067a63efe274a52cec38b5246d54f2d9abbd1b82ff6` |
| `mise run test-ci-tracker` | canonical | 0 | Pass（108 tests passed / 0 failed） | 2026-12-06T04:52:04Z | `evidence/rf1206/local/test-ci-tracker.txt` | `228156a0648e8827a13ffeb2e06a50175fecc8c9b44e56a0d8947454a1d340a8` |
| `mise exec -- prek run --all-files` | 補助証拠（hygiene。mise task ではない） | 0 | Pass | 2026-12-06T04:52:06Z | `evidence/rf1206/local/prek-all-files.txt` | `d4300057fb488defbc1102fe5d3414dfcd693308c5e3075bba5f11050bd568b6` |

`fmt-check` は Windows `os error 206` を再現せず exit 0 だった。cargo/rustfmt/node/prek を直接実行した結果を canonical evidence として使っていない。上記のうち `fmt-check`、`test-ci-daily`、`test-ci-tracker` は canonical mise lane、`prek` は補助証拠である。

## slice 完了条件に対する判定

| 完了条件 | result | 根拠 |
| --- | --- | --- |
| `docs/designs/rf1206-sub-max-frames-positive-split.md` を新規作成し、現行 contract、root cause、計測根拠、少なくとも 3 つの選択肢、trade-off、推奨案、owner/ユーザー確認点、採用時 prerequisite、検証計画を記録する | Pass | target SHA `dd6442dbd84746dcb1c069d3d77c5efda5df2747`、design blob `7f001519b866289565a844cccf621aaa521b118b` |
| 実装しない。Rust code、wire/shm/sequence metadata、spec/test-spec、test harness、docs index、consumer 側回避策、negative split/head-clamp legacy 経路を変更しない | Pass | commit `dd6442db` は design document 1 file のみ。evidence-only 差分を除き lease 外変更なし |
| `evidence/rf1206/verification-report.md` と必要な生ログを残す | Pass | 本 report と `evidence/rf1206/local/*.txt` / `*.exit` |
| docs index を編集しない | Pass | `docs/**/README.md` に変更なし |
| PR 本文に partial slice、`Refs #1206`、ローカル/統合検証の区別、pstack Verification、決裁が必要な選択肢、lease 外変更の有無を書く | NotRun（この report 作成時点） | PR 作成時に確認する |

## Issue #1206 全体の受入条件に対する現状

| 受入条件 | result | 理由 |
| --- | --- | --- |
| 設計判断: positive split を表現するか否かの結論が記録されている | NotRun（Issue 全体） / Pass（design proposal slice） | 本 slice は選択肢と推奨案を記録したが、owner/ユーザー決裁前であり最終結論ではない |
| 採用の場合: B=1 / B=W-1 tiny-edge positive split が real ABI oracle で検証できる | NotRun | implementation と real ABI oracle は後続 implementation slice。本 slice で実行していない |
| 非採用の場合: 理由と documented limitation としての確定が記録される | NotRun | 非採用は未決裁。案 A として必要記録を設計文書へ記載したのみ |

## pstack Verification 分類

| 分類 | result | 根拠 |
| --- | --- | --- |
| Runtime Verification | NotApplicable（positive split product runtime）/ Pass（docs-only local lanes） | implementation がなく、positive split の runtime 受入を主張しない。canonical mise lane `fmt-check`、`test-ci-daily`、`test-ci-tracker` は exit 0 を確認したが、これらは audio runtime/real ABI oracle ではない |
| Formal Verification | NotRun | 本 slice は docs-only design proposalであり、新規 proof target/formal lane を実行していない。設計文書の存在を Formal Verification とみなさない |
| session-subagent / independent review | NotRun | worker指示で sub-dispatch/helper workerを使わず、単一 workerで実施した。独立reviewを実行済みとは主張しない |

## OS-L1 / GUI-L2 / EXT-L3

- OS-L1 Windows: Pass（docs-only slice に指定された canonical/ hygiene laneの範囲）。audio runtime implementation の OS-L1 Pass ではない。
- OS-L1 macOS/Linux: NotRun。ローカル Windows 結果で代替しない。merge後の対象 SHA CI証拠が必要。
- GUI-L2: NotApplicable。GUI/window pathを変更していない。
- EXT-L3 / real ABI oracle: NotRun。implementation sliceで VST3/CLAP oracleを実行する必要がある。本 sliceで実行していない。

## 本 slice が主張しない範囲

- positive sub-`max_frames` split の runtime/real ABI 受入 Pass。
- owner/ユーザーによる採否決裁。
- wire/shm/sequence metadata、L1 data plane、PluginNode、offline render/PDC、attestation scope、spec/test-spec の実装変更。
- negative split/head-clamp legacy 経路の変更。
- Synvelis/AudioLens 側の Unsupported cell positive 化、恒久回避策、重複実装。
- `*-full`、Feature Matrix、MSRV、3OS 横断、GUI-L2、real ABI implementation oracle。
- docs index 同期。docs index は Coordinator が統合時に整備する。

## 補助記録

`evidence/rf1206/decision-log.tsv` は本 slice の主要判断を簡潔に記録した補助ログである。正式な判定は本 report と design document を正本とする。
