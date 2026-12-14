# 開発環境・CI リファレンス

## 検証入口

[初回セットアップ](../README.md#quickstart)後、`mise tasks` で対象を選びます。各タスクのコマンド・対象 feature・前提条件は [mise.toml](../mise.toml) にあります。通常の変更で全 OS や全 feature の検査は不要です（[検証範囲](../POLICIES.md)）。

## mise タスク体系

- `test-rt` は測定窓外の処理やブロッキングを証明しません。ベンチの smoke は性能の合格判定ではありません。
- `test-audio-real-input` には入力機器と OS の録音権限、`test-midi-real-device` には実デバイスが必要です。仮想エンドポイントでの成功を実機の証拠にしません。実プラグインの検証には規格別の fixture とホストが必要です。
- GUI は `test-ui-driver-contract` と `test-ui-gpui` を区別します。Fake、Xvfb、実デスクトップは相互の証明になりません。実画面では [操作と観測](../.agents/skills/verify-ruviform/SKILL.md) を分けます。WebView/DOM の [旧経路](discovery/issue-465-legacy-webview-inventory.md) は RF 本体から撤去済みです。
- Playwright のブラウザ実体は `PLAYWRIGHT_BROWSERS_PATH` に依存します。ライブラリがインストール済みでも同じ場所に存在するとは限りません。大容量 I/O 境界試験を明示的に実行する場合は 4 GiB 超のファイルを扱える領域が必要です。

## CI ワークフロー構成（`.github/workflows/ci.yml`）

- [Full CI](../.github/workflows/ci.yml) は dispatch 専用です。PR の作成やマージは検証成功を意味しません。[集計](../ci/summary/summary.mjs) の対象 SHA と実際の checkout を照合します。
- [Daily CI](../.github/workflows/daily-ci.yml) は GitHub 自体の停止やスケジュール欠落を検出できません。長期欠落時は実行履歴の最終成功時刻を確認します。履歴が不完全な状態を成功と判断しません。
- [障害追跡](../ci/tracker/README.md) にはイベントが届かない場合があります。手動 close と自動復旧を区別してください。[Consumer 検証](../.github/workflows/consumer-verify.yml) は別の判定であり、一方の結果をもう一方に転用できません。

## Consumer 影響分類の運用（Issue #219）

公開 API / feature / behavior / dependency / CI 基盤の変更 PR は本文の Consumer 影響欄で Synvelis・AudioLens を独立して `impacted` / `no impact` / `unknown` に分類する。`unknown` 残置は互換性未確認であり、merge 前にレビュアーが分類欄の記入と `unknown` 解消先リンクを確認する（required check 化していないため human gate）。記入有無・`unknown` 解消先・分類内容の妥当性の確認は全てレビュアーが担う（機械検査 lane は Issue #366 Stage 1 で撤去）。PR 本文の記入形式は `.github/PULL_REQUEST_TEMPLATE.md` が正本。
