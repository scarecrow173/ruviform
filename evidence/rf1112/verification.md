# GPUI Input の検証記録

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
