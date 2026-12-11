# Issue #867 clap-validator release pin 再評価 — 検証記録

upstream `free-audio/clap-validator` の fix 入り release を調査し、
存在しないことを確認した上で、現行 commit pin `0.4.1-5-g47e2424`
（`pin-47e2424/` provisioned binary）で canonical ABI validator lane を
現行 HEAD で再実走した記録。release pin 置換は upstream release 未出の
ため実施不可 — pin 定義・宣言的除外構成は変更していない。

## 実行環境

| 項目 | 値 |
| --- | --- |
| OS | Windows (win32/x64)、Git Bash MINGW64 |
| Node | v26.12.1（mise 管理） |
| git HEAD | `a34cd65f9715a915c4c9b79def9e012a6eb528e3`（run.json 記録値） |
| Rust | mise 管理 toolchain（cargo 1.99.1 / rustc 1.99.1） |

## upstream release 調査結果（2026-12-12 時点）

| 確認先 | 結果 |
| --- | --- |
| `gh release list --repo free-audio/clap-validator` | 最新は `0.4.1`（2026-07-22 公開）。それ以降の release なし |
| `gh api repos/free-audio/clap-validator/tags` | 最新 tag は `0.4.1`。0.4.1 以降の tag なし |
| crates.io sparse index `cl/ap/clap-validator` | `NoSuchKey` — clap-validator は crates.io 未公開。release 経路は GitHub のみ |
| upstream master HEAD | `1ca4c22f3214089d8c422a8df096d977adfe7ce7`（2026-12-05）— pin `47e2424` より 26 commits ahead |

fix 関連 commit はすべて master の `[Unreleased]` にあり、release tag を
含まない:

- `7596871984e669823a90a71ff5823131a978df57` "do not panic when a plugin
  calls exit(0)"（2026-11-21）— upstream issue #44（sandboxed child が
  status 0 で result file 無し終了 → `run_sandboxed` panic → validator
  exit 101 / JSON 無し）の修正。issue #44 は 2026-11-21 に completed で
  close 済み。CHANGELOG `[Unreleased]` の "Fixed erroneous main process
  panic on `exit(0)`" に対応。
- preset-discovery deadlock 修正（PR #41 merge `47e2424`）は現行 pin に
  既に含まれる。さらに master には `6d51e062a` "fix absolute path check
  for preset-discovery on windows (#55)"、`d53df4b9b` "fix subprocess
  leak on timeout" 等の後続修正があるが、いずれも未 release。

**結論**: fix（param-fuzz panic 修正 = upstream issue #44 関連）を含む
最初の release tag は**存在しない**。Issue #867 作業内容 2-4 の
「release tag へ置換」「release 版での除外再評価」「release 版での
unfiltered leg 再実行」はいずれも前提不成立のため実施不可。pin は
`0.4.1-5-g47e2424` のまま継続し、本 Issue は upstream release 公開時の
再評価条件を保持する追跡 Issue として残る。

## 現行 pin での再現性確認（canonical lane・HEAD `a34cd65f`）

```sh
CLAP_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/pin-47e2424/clap-validator.exe" \
VST3_VALIDATOR="$LOCALAPPDATA/ruviform/plugin-abi-validator/vst3sdk-build/bin/Release/validator.exe" \
mise run test-plugin-abi-validator
```

- verdict: **Failed** / exit **1**
- 構造化結果: `evidence/rf630/abi-validator/run.json`
  （schema `rf630-abi-validator-run/2`、repo.head = `a34cd65f`）
- 使用 binary: clap-validator sha256
  `b4bd645877bba3d5abe4300a84c5785312ce16f7d1179a2fd3177eedc45afe26`
  （前回記録と同一 pin-47e2424 binary）、VST3 SDK validator sha256
  `5889a89685cd0362941659011ec82d8584e0ebb39d77030d1a2b2cbd2d68a4fd`
- fixture build: `cargo build -p ruviform-plugin-test-clap
  -p ruviform-plugin-test-vst3` exit 0

### leg 別結果

| leg | status | counts | 備考 |
| --- | --- | --- | --- |
| clap test_gain | **Failed** | 28 success / 14 skipped / 1 warning / 1 failed | `param-conversions` |
| clap test_fault | **Failed** | 24 / 9 / 1 / 3 failed | `state-reproducibility-*` |
| clap test_stateful | Passed | 34 / 9 / 1 / 0 | |
| clap test_instrument | Passed | 33 / 11 / 0 / 0 | |
| clap test_editor | Passed | 22 / 14 / 1 / 0 | |
| clap test_spawn_fail | Passed | 8 / 1 skipped / 0 warning / exit 1 | declared expectation met（35 declined） |
| clap test_fault unfiltered（informational） | Failed | JSON 出力・4 failed / 4 crashed | verdict 対象外 |
| vst3-sdk-validator | Passed | 329 passed / 0 failed | suite 拡大に伴い前回 282 から増加 |

### Failed の原因分析（fixture 側・pin 無関係）

validator binary は前回 Pass 記録（HEAD `5099cbe5`）と同一
（sha256 一致）のため、差分は fixture DLL 側。`5099cbe5..a34cd65f`
で plugin fixture に入った変更が原因:

- **test_gain `param-conversions`**: `value_to_text()` returned true
  for 100 out of 200 calls（例: `ReadOnlyMeter: 0.0000`）。
  `9931eb79`（#1095、Refs #1089）で追加された read-only
  `ReadOnlyMeter`（id 1）は `value_to_text` を実装せず
  `Err` を返す（`plugin.rs` は Gain id のみ対応）。validator は
  value_to_text の対応が param 全体で all-or-nothing であることを
  要求するため、部分対応が fail になる。決定的に再現
  （直接 `clap-validator validate` で再実行済み）。
- **test_fault `state-reproducibility-{basic,binary,buffered}`**:
  "After reloading the state, these parameter values changed without a
  rescan request: Fault (0) - 0.00 vs 1.00"。`5053186f`（#1073）で
  追加された state-permission denial が原因 — stepped `Fault` param
  （plain [0.0, 9.0]）が `(8.0, 9.0]` band（`FaultMode::
  PermissionDenied`）にあると `save`/`load` が fixture policy で
  refuse される（`fault.rs` `state_permission_armed`）。validator の
  reproducibility test が param を範囲端（max = 9.0）へ設定すると
  save が拒否され、reload 後に default へ戻るため drift として
  fail する。3 case とも決定的に再現。test_editor は同じ Fault param
  を持つが state-permission 拡張を実装しないため影響なし。
- これらは opt-in lane（`test-plugin-abi-validator`、CI-required
  gate ではない）でのみ観測される fixture/validator 契約の衝突であり、
  本 Issue の pin 評価とは独立した base HEAD 既存の問題。別 Issue
  `scarecrow173/ruviform#1283` として起票済み。

### `test_fault` unfiltered leg の再評価

- 前回記録（HEAD `5099cbe5`）: validator exit 101・JSON 無しの
  tool-side panic で **Unsupported**。
- 今回（HEAD `a34cd65f`、同一 pin binary）: JSON が出力され
  **Failed**（4 failed / 4 crashed）。crash は `0xc0000409`
  （param-set-events / param-set-no-cookies / param-fuzz-basic /
  param-fuzz-sample-accurate — abort 系 fault band の踏み）、
  `param-fuzz-modulation` は `CLAP_PROCESS_ERROR`（error band）。
  state-reproducibility 3 件も上記と同じ失敗。
- param-fuzz は乱数のため band の踏み方は実行ごとに変わり、
  exit(0)-without-output（upstream #44 の panic 経路）を踏むか
  abort/error band を踏むかで informational leg の status
  （Unsupported / Failed）は変わり得る。いずれにせよ informational
  leg は verdict 対象外であり、fatal fault modes を param 変異
  case が踏むのは fixture の意図どおり。
- upstream fix（`759687198`）未 release のため release 版での
  解消確認は依然不可。現行 pin では panic 経路自体は残存するが、
  今回の実行では panic に至らず JSON が得られた — Unsupported の
  解消を意味しない（fix 未適用のまま、fuzz の乱数結果に依存）。

## 宣言的除外の再評価

- **preset-discovery（library-level）**: `preset-discovery-(crawl|load)`
  の宣言的除外は #752 で既に解除済みであり、現行 pin（PR #41 fix
  入り）では canonical leg が除外なしで実行される構成を維持。
  今回の run.json 全 fixture leg の command に
  `--exclude preset-discovery-*` は無く、raw log でも
  preset-discovery 3 case の success を確認（test_gain 等で
  実測）。release 版での再評価は release 未出のため N/A — 現行 pin
  での状態は「除外不要・canonical leg 復帰済み」のまま正しい。
- **`param-(set|fuzz)`（plugin-level、test_fault / test_editor）**:
  fixture が意図的に arm する fatal fault modes（abort/exit/hang）を
  param 変異 case が踏むと sandboxed child が設計どおり crash する
  ための除外であり、validator 版に依存しない fixture 契約。
  release 版でも除外は必要 — 継続。

## contract test / 非回帰

| コマンド | exit | 結果 |
| --- | --- | --- |
| `node --test ci/plugin-abi-validator/tests/` | 0 | Pass |
| `mise run fmt-check` | 0 | Pass |
| `mise exec -- prek run --all-files` | 0 | Pass |
| `mise run test-plugin-abi-validator` | 1 | verdict **Failed**（上記のとおり fixture 側原因。pin 起因ではない） |

文書・evidence のみの変更のため Rust package の check/lint/test は
POLICIES.md §5 に従い対象外とした。validator lane 自体が対象 package
（`ruviform-plugin-test-clap` / `ruviform-plugin-test-vst3`）の
fixture build を内包して実行済み。

## 未検証・後続（正直な記録）

- upstream release（fix 入り）が公開されるまで release pin 置換・
  release 版での除外/unfiltered 再評価は不可。Issue #867 は追跡
  Issue として Open 継続が妥当。
- test_gain `param-conversions`・test_fault `state-reproducibility-*`
  の fixture/validator 契約衝突は本 Issue 対象外の base 既存問題
  として `scarecrow173/ruviform#1283` に起票済み（本 slice の変更では
  悪化も改善もしていない）。
- `test_fault` unfiltered leg の Unsupported は upstream #44 fix の
  release 待ちとして継続記録。今回の Failed（JSON あり）は fuzz
  依存の観測値であり、fix 適用の証拠ではない。
