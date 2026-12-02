# GPUI Input の検証記録

## 2026-12-02 real Input GUI-L2 focus/clipboard 受入診断

- 対象ブランチ: `bugfix/1112-real-input-focus`、修正コミット `cff3356a88c626c586d11e7816492f5060370c9a`。
- 取り込み済み main: `8bd289c06dd494acbf107777aaf4c285362586c4`（差分は docs index 1 行のみ）。実検証の大半は直下のコード差分が同じ `cff3356a` 時点で実行した。
- ローカル環境: Windows 11 Pro x86_64、NVIDIA GeForce RTX 4070 SUPER、Rust 1.99.1、interactive desktop。
- 共通 fixture: [`input-command.json`](../../crates/ruviform-ui-test/fixtures/driver-lab/parity/input-command.json)。

### 診断結果

1. focus 失敗は単なる未クリックだけでは説明できない。GPUI は `focus: true` の window を root entity 構築中に activate でき、`AppRoot::new` が `observe_window_activation` を購読する前に初期 active 遷移が確定すると、`WindowLifecycle::Focused` が harness の履歴へ届かない。このとき OS 上は foreground/active でも `window_focused` が false のまま残り、OS input op が `NotRun { reason: "window w1 is not the focused window" }` で停止する。
2. 修正は `RealOsGuiTest::run` の startup settle 後に、live window handle を app context で読み、`Window::is_window_active()` の snapshot から focus map を seed する。`WindowLifecycle::Focused` を捏造せず、初期状態の観測だけを OS truth に合わせる。購読後の遷移は従来どおり lifecycle event で更新する。
3. clipboard paste の直接原因候補は環境準備不足だった。今回は実行前に `Set-Clipboard -Value 'rvf1112'` でテスト用文字列を用意した。harness は clipboard を書き換えていない。実ユーザー clipboard の内容は採取・記録していない。
4. 修正後も focus 補助なしの連続 3 回は Windows が test window を foreground にしなかったため `NotRun` になった。これは受入対象の入力失敗ではなく foreground 前提条件の未充足として扱い、タスクで許可された computer-use の実クリック補助を使って受入本体を実行した。補助は window を foreground にする click のみで、文字入力・paste・IME・Enter の受入本体は harness の Win32 `SendInput` / IME path が実行した。

### Windows GUI-L2 実行証跡（AC3）

実行手順:

```sh
powershell.exe -NoProfile -Command "Set-Clipboard -Value 'rvf1112'"
RUST_TEST_THREADS=1 RUVIFORM_RF1112_IME=1 RUVIFORM_RF1112_CLIPBOARD=1 mise run test-ui-real-scenario real_os_input_widget
```

computer-use 補助:

```sh
orca computer click --app pid:12044 --x 100 --y 10 --restore-window --json
```

結果:

| 項目 | 要求 / 結果 | 証拠 |
| --- | --- | --- |
| real window focus、Tab 移動、文字入力、Backspace、Enter | Required / Pass | `real_os_input_widget` exit 0、1 passed。[ログ](windows-gui-l2-real-os-input.txt) |
| 範囲内整数 `960` の submit | Required / Pass | 共通 fixture 通り `{ "ticks": 960 }` の Action を検証する assertion を含む同テスト Pass |
| 範囲外 `961`・非数 `x` の拒否とエラー state | Required / Pass | 同テスト Pass。Action 非発行と error state を assertion |
| IME `あ` の確定と Enter submit | Required / Pass | `RUVIFORM_RF1112_IME=1` を有効化した同テスト Pass |
| OS clipboard paste | Required / Pass | `RUVIFORM_RF1112_CLIPBOARD=1`、事前準備済み clipboard で同テスト Pass。paste が submit しないことも assertion |
| focus 補助の computer-use 観測 | Required / Pass | [click 結果 JSON](windows-gui-l2-computer-use-click.json) は `ok: true`、`delivery: foreground`。[クリック時 screenshot](windows-gui-l2-focus-click.png) |
| focus 補助なし実行 | Required / NotRun（環境前提） | 修正後の補助なし 3 回は foreground 未確保で `NotRun`。[代表ログ](windows-gui-l2-unassisted-notrun.txt)。受入 Pass へ転用していない |
| 組版単位削除、選択、途中挿入、コピー/切り取り、複数行 Input | NotApplicable / Unsupported | 現行 renderer は末尾編集と単一行に限定。Pass へ読み替えない |

補助なし初回実行では一度 Pass を観測したが、その後の補助なし実行は foreground 未確保で NotRun になった。再現性のある受入証跡としては、computer-use click を使った exit 0 run を採用する。

### ローカル検証（変更範囲）

すべて Windows x86_64、コマンドは `mise run` に続く引数。要約の生ログは [local-verification-summary.txt](local-verification-summary.txt)。

| コマンド | exit | 結果 |
| --- | --- | --- |
| `fmt-check` | 0 | Pass |
| `check ruviform-ui-gpui --features gpui-test` | 0 | Pass |
| `lint ruviform-ui-gpui --features gpui-test` | 101 | Fail（既存・範囲外）。`tests/consumer_observation.rs` など未変更テストの既存 clippy warning が `-D warnings` に抵触。今回変更した `gpui_driver/real_window.rs` 起因ではなく、警告抑制やテスト無効化はしていない |
| `check ruviform-ui-gpui --features real-scenario` | 0 | Pass |
| `lint ruviform-ui-gpui --features real-scenario` | 0 | Pass。今回変更した real-window driver を含む |
| `test-ui-gpui` | 0 | Pass |
| `test-ui-consumer-observation` | 0 | Pass |
| `test-ui-scenario-contract` | 0 | Pass |
| `check-ui-driver-boundary` | 0 | Pass |

回帰 coverage は、修正前に同じ focus 症状で失敗していた既存 GUI-L2 `real_os_input_widget` が担う。headless/fake では OS activation race を再現できないため、fake へ実 GUI 証拠を転用したり、合成イベントを追加したりはしていない。

### macOS / Linux OS-L1（AC4）

現時点で branch head 固有の macOS / Linux CI は未取得。既存の基点 SHA `d38c7c8fece0786a340cca0002322dea7bc06294` に対する CI run [`46862783111`](https://github.com/scarecrow173/ruviform/actions/runs/46862783111) では、対象プラットフォームの個別 job は次の通りだった。

| OS / lane | 結果 | 区分 |
| --- | --- | --- |
| macOS `verify-macos` | success | Pass（基点 SHA の CI 証拠） |
| macOS `ui-gpui-verify-macos` | success | Pass（基点 SHA の CI 証拠） |
| Linux `verify (ubuntu-latest)` | success | Pass（基点 SHA の CI 証拠） |
| Linux `ui-gpui-verify (ubuntu-latest)` | success | Pass（基点 SHA の CI 証拠） |
| macOS / Linux GUI-L2 | NotRun | Deferred。今回の必須受入に含めない |

同じ run 全体は `l1-real-verify (windows-latest)` の `attach_integration::attach_midi_note_off_releases_to_silence` 失敗で failure だった。これは `ruviform-plugin-test-clap` の既存 Windows plugin lane で、今回の `ruviform-ui-gpui` 変更範囲外である。修正せず、ここに分類だけ記録する。PR head に対する macOS / Linux CI は push 後に確認し、未取得のまま残る場合は統合判定時の NotRun 扱いとする。

### 残存制限

- `lint ruviform-ui-gpui --features gpui-test` の既存 lint failure は未解決。Input の実害とは切り分けたが、CI に同じ lint gate がある場合は別途対処が必要。
- Windows GUI-L2 は interactive desktop と foreground 権限に依存する。computer-use は foreground 補助に限定し、keyboard/text/paste/IME の受入本体を代行していない。
- ローカル検証は変更範囲の証拠であり、統合検証は merge 後の対象 SHA の CI 証拠で判定する。docs index は Coordinator が統合時に整備する。

---

## 2026-12-01 初回実装時の検証記録

- 2026-12-01、`scarecrow173/ruviform`、実装 SHA `eeefcbab3771d8862d66eb70dad7e326e1aba386`、基点 `1ed3fc785157dbf13c8a57ab09ea7407b2961b17`。
- ローカル環境: Windows x86_64 build 26300、Rust 1.99.1、GPUI `v0.2.2-rf2` (`b3144f28`)。Fake は headless、GPUI は `gpui-test` の模擬ウィンドウで実行した。
- 共通 fixture: [`input-command.json`](../../crates/ruviform-ui-test/fixtures/driver-lab/parity/input-command.json)、Git blob `222245bc8ff3e47ef508ef6a78eca98d98ae3e6d`。

## 入力契約の確認

`Input` はコンポーネントキーごとに下書きを保持する。クリックまたは Tab でフォーカスし、文字入力とペーストは末尾に追加する。Backspace は末尾の Unicode スカラー値を一つ削除する。未変換の IME 文字列がないときの Enter で `ViewHost::submit_input` を呼ぶ。拒否時は下書きと `InvalidInput.detail` を表示し、Action は発行しない。編集を再開すると検証エラーは消える。

| ケース | 期待値・観測 | 要求 / 結果 |
| --- | --- | --- |
| Integer の範囲内・範囲外・非数入力 | `960` は `{ "ticks": 960 }` で Action を一件発行。`961` と `x` は Action なし。Fake のエラー詳細と GPUI の描画計画は、それぞれ `961 is above 960` と `"x" is not an integer`。 | Required / Pass |
| Number、Text、consumer 非依存の Action | `0.5` は JSON 数値、` a ` は空白込みの文字列。共通 fixture の `target`、`action`、`param` と一致する。consumer の実アプリや routing は検証していない。 | Required / Pass |
| ペーストと単一行編集 | 模擬クリップボードの Unicode テキストを追加し、改行は追加せず、Backspace で末尾の補助平面文字一つを削除。確定前の Action はなし。 | Required / Pass（模擬プラットフォームのみ） |
| 組版単位での削除、選択、途中位置への挿入、コピー・切り取り、複数行 | この renderer は末尾編集に限定する。IME の候補位置は入力欄単位で、変換中の選択範囲や候補 UI の精密な配置は扱わない。 | NotApplicable / Unsupported |

## ローカル検証

すべて Windows x86_64。表のコマンドは `mise run` に続く引数を示す。

| コマンド | exit | 結果 |
| --- | --- | --- |
| `fmt-check` | 0 | Pass |
| `check ruviform-ui`、`lint ruviform-ui`、`test ruviform-ui` | 各 0 | Pass |
| `check ruviform-ui-test`、`lint ruviform-ui-test` | 各 0 | Pass |
| `test-ui-parity`、`test-ui-driver-contract` | 各 0 | Pass。`ui_dvr_03_parity_input_command` を実行。 |
| `check ruviform-ui-gpui --features gpui-test` | 0 | Pass |
| `lint ruviform-ui-gpui --features gpui-test` | 101 | Fail。既存テストの警告が `-D warnings` に抵触（例: `render.rs` の長いテスト関数、`consumer_observation.rs` のリテラル区切り・精度キャスト）。警告を抑制せず、Input と無関係な既存テストは変更していない。 |
| `check ruviform-ui-gpui --features real-scenario`、`lint ruviform-ui-gpui --features real-scenario` | 各 0 | Pass。実ウィンドウ用テストの型・lint チェックのみ。 |
| `test-ui-gpui`、`test-ui-consumer-observation` | 各 0 | Pass。`input_command_draws_draft_and_validation_and_submits_from_keyboard` を実行。 |
| `test-ui-scenario-contract`、`check-ui-driver-boundary` | 各 0 | Pass |

実装の契約は例示テストで検証した。形式的証明は追加・実行していない。

## OS 別の受入状況

| OS / レベル | 要求 / 結果 | 理由・後続 |
| --- | --- | --- |
| Windows GUI-L2: フォーカス、文字入力、Backspace、Enter、拒否表示 | Required / NotRun | 専有できる対話型デスクトップを確保していない。`real_os_input_widget` で実ウィンドウの下書きと Action を確認し、フォーカス表示とエラー表示を実画面で確認する。 |
| Windows GUI-L2: IME | Required / NotRun | 同上。IME 有効なレイアウトで、ネイティブ確定メッセージ、入力欄への反映、Enter まで Action が発行されないことを確認する。 |
| Windows GUI-L2: クリップボード | Required / NotRun | 同上。模擬クリップボードの Pass は実 OS のペーストに転用しない。 |
| macOS / Linux OS-L1 | Required / NotRun | 統合後の対象 SHA の CI で native build/check/test の結果を個別確認する。 |
| macOS / Linux GUI-L2 | Deferred / NotRun | 現行の必須受入には含めない。 |

Windows の後続検証は対話型デスクトップで `RUST_TEST_THREADS=1` を設定して `mise run test-ui-real-scenario` を実行する。IME ケースは `RUVIFORM_RF1112_IME=1` で有効化する。クリップボードケースはテスト専用の文字列 `rvf1112` を OS のクリップボードに用意し、`RUVIFORM_RF1112_CLIPBOARD=1` で有効化する。ハーネスはクリップボードを書き換えない。オプトインを省いた場合、そのケースは NotRun のままとする。

ローカル結果は変更範囲の証拠であり、統合検証は merge 後の対象 SHA の CI 証拠で判定する。docs index は Coordinator が統合時に整備する。
