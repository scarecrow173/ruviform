# Issue #867 clap-validator release pin 再評価 — 再検証記録（2026-12-13）

前回記録（`validator-release-reeval-verification.md`、HEAD `a34cd65f`、
2026-12-12）に続く再検証。upstream release の再調査と、現行 commit pin
`0.4.1-5-g47e2424`（`pin-47e2424/` provisioned binary）での canonical
ABI validator lane の現行 HEAD 再実走を記録する。fix 入り release は
依然として存在しないため、pin 定義・宣言的除外構成は変更していない。

## 実行環境

| 項目 | 値 |
| --- | --- |
| OS | Windows (win32/x64) |
| Node | v26.12.1（mise 管理） |
| git HEAD | `60519d022002566c737d53eb7994baef61b3cd4f`（= origin/main、run.json 記録値） |
| Rust | mise 管理 toolchain |

## upstream release 調査結果（2026-12-13 再確認）

| 確認先 | 結果 |
| --- | --- |
| `gh release list --repo free-audio/clap-validator` | 最新は `0.4.1`（2026-07-22 公開）。前回調査から新規 release なし |
| `gh api repos/free-audio/clap-validator/tags` | 最新 tag は `0.4.1`。0.4.1 以降の tag なし |
| upstream master HEAD | `1ca4c22f3214089d8c422a8df096d977adfe7ce7`（2026-12-05）— 前回記録と同一。pin `47e2424`（`47e242404df89f3c8454aaf1c02bb0caca6db2ce`、2026-11-16）より 26 commits ahead |
| upstream issue #44 | CLOSED（2026-11-21）。修正 commit `759687198` は master の `[Unreleased]` にあり release tag を含まない |

**結論**: param-fuzz panic 修正（upstream issue #44 関連）を含む最初の
release tag は**存在しない**（前回調査から変化なし）。pin 置換・
release 版での宣言的除外再評価・release 版での unfiltered leg 再実行は
いずれも前提不成立のため NotRun — 理由は「fix 入り release 未公開」。
pin は `0.4.1-5-g47e2424` のまま継続し、本 Issue は upstream release
公開時の再評価条件を保持する追跡 Issue として残る。

## 現行 pin での再現性確認（canonical lane・HEAD `60519d02`）

```sh
CLAP_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/pin-47e2424/clap-validator.exe" \
VST3_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/vst3sdk-build/bin/Release/validator.exe" \
mise run test-plugin-abi-validator
```

- verdict: **Passed** / exit **0**
- 構造化結果: `evidence/rf630/abi-validator/run.json`
  （schema `rf630-abi-validator-run/2`、repo.head = `60519d02`）
- evaluation.summary: total 7 / passed 7 / failed 0 / notRun 0 /
  unsupported 0
- 使用 binary: clap-validator sha256
  `b4bd645877bba3d5abe4300a84c5785312ce16f7d1179a2fd3177eedc45afe26`、
  VST3 SDK validator sha256
  `5889a89685cd0362941659011ec82d8584e0ebb39d77030d1a2b2cbd2d68a4fd`
  — いずれも前回記録と同一 binary（pin-47e2424 build）
- fixture build: `cargo build` exit 0

### leg 別結果

| leg | status | counts | 備考 |
| --- | --- | --- | --- |
| clap test_gain | Passed | 29 success / 14 skipped / 1 warning / 0 failed | 前回 Failed だった `param-conversions` は #1283 修正で解消 |
| clap test_fault | Passed | 27 / 9 / 1 / 0 | 前回 Failed だった `state-reproducibility-*` 3 件は #1283 修正で解消 |
| clap test_stateful | Passed | 34 / 9 / 1 / 0 | |
| clap test_instrument | Passed | 33 / 11 / 0 / 0 | |
| clap test_editor | Passed | 23 / 14 / 0 / 0 | |
| clap test_spawn_fail | Passed | 8 / 1 skipped / exit 1 | declared expectation met（35 declined） |
| clap test_fault unfiltered（informational） | Failed | 30 / 9 skipped / 1 failed / 4 crashed | verdict 対象外 |
| vst3-sdk-validator | Passed | 329 passed / 0 failed | |

前回 run（HEAD `a34cd65f`）で観測された fixture 側契約衝突
（test_gain `param-conversions`、test_fault `state-reproducibility-*`）
は `scarecrow173/ruviform#1283` で修正済み（CLOSED）であり、今回の
Passed はその反映。pin 起因の差分ではない。

### `test_fault` unfiltered leg（現行 pin・informational）

- status **Failed**、exit code 1、JSON report あり（counts:
  success 30 / skipped 9 / failed 1 / crashed 4）。
- crashed: `param-set-events` / `param-set-no-cookies` /
  `param-fuzz-basic` / `param-fuzz-sample-accurate`（いずれも
  `0xc0000409` abort — abort/error band の fault mode 踏み）、
  failed: `param-fuzz-modulation`（`CLAP_PROCESS_ERROR`）。
- 今回の実行では upstream #44 の panic 経路（sandboxed child が
  status 0 で result file 無し終了 → validator exit 101 / JSON 無し）
  には至らず JSON が得られた。param-fuzz は乱数のため band の踏み方は
  実行ごとに変わり、Unsupported / Failed の観測 status は変わり得る。
  fix 未適用のまま fuzz 結果に依存する観測値であり、fix 適用の証拠
  ではない。informational leg は verdict 対象外。

## 宣言的除外の状態

- **preset-discovery（library-level）**: 宣言的除外は解除済みの構成を
  維持。今回の run で `clap-test_gain.txt` / `clap-test_fault.txt` の
  raw log に `preset-discovery-crawl` / `preset-discovery-descriptor` /
  `preset-discovery-load` の success を確認（除外フラグなしで実行）。
  release 版での再評価は release 未出のため **NotRun**（理由: fix 入り
  release 未公開）。現行 pin での状態は「除外不要・canonical leg 復帰
  済み」のまま正しい。
- **`param-(set|fuzz)`（plugin-level、test_fault / test_editor）**:
  fixture が意図的に arm する fatal fault modes を param 変異 case が
  踏むと sandboxed child が設計どおり crash するための除外であり、
  validator 版に依存しない fixture 契約。release 版でも除外は必要 —
  継続（再評価自体は release 未出のため NotRun）。

## contract test / 非回帰

| コマンド | exit | 結果 |
| --- | --- | --- |
| `node --test ci/plugin-abi-validator/tests/` | 0 | Pass（33 tests） |
| `mise run fmt-check` | 0 | Pass |
| `mise run test-plugin-abi-validator` | 0 | verdict **Passed**（7/7 canonical legs） |

文書・evidence のみの変更のため Rust package の check/lint/test は
POLICIES.md §5 に従い対象外とした。validator lane 自体が対象 package
（`ruviform-plugin-test-clap` / `ruviform-plugin-test-vst3`）の fixture
build を内包して実行済み。

## 未検証・後続（正直な記録）

- upstream release（fix 入り）が公開されるまで pin 置換・release 版での
  除外/unfiltered 再評価は不可（**NotRun**、理由: release 未公開）。
  Issue #867 は追跡 Issue として Open 継続が妥当。
- `test_fault` unfiltered leg の Unsupported 解消確認は upstream #44
  fix の release 待ちとして継続記録。現行 pin では panic 経路が残存
  するが、今回の実行では panic に至らず JSON が得られた — fuzz 依存の
  観測値であり fix 適用の証拠ではない。
