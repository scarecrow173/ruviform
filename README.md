# Ruviform

Ruviform は Rust を中心とした、音声・動画・プラグイン・UI のための共通基盤です。製品固有の操作や意味づけは Consumer が担います。

## Status

[機能・入口・宣言依存の索引](docs/knowledge/architecture-overview.md#ワークスペース索引) から [Cargo.toml](Cargo.toml) と [クレート別資料](crates/README.md) を辿れます。[移行設計](docs/designs/synvelis-driven-target-architecture-and-migration.md) は目標であり、実装完了・実機動作・Consumer 採用の証拠ではありません。

[リアルタイム契約](docs/adr/realtime-contract-and-verification-policy.md) は API ごとに異なります。`test-rt` の割付検出だけでは、待ち時間の上限、呼出側の処理、OS のハードリアルタイム性は保証できません。

## Quickstart

以下の手順は Windows 11 x64（Git Bash）でのみ実機検証済みです。**macOS / Linux では未検証**です。

### 前提条件

- mise が導入済みであること（winget や公式インストーラ等、リポジトリ外の前提）。clone 後の初回実行時に `mise trust` が必要です
- ネットワーク: GitHub（releases / API と APM の git 依存）、crates.io / static.crates.io、static.rust-lang.org、PyPI への到達
- git 認証: APM 依存の git リポジトリ取得に HTTPS 経由の git 認証（Git Credential Manager 等）が必要です。非対話環境では `GIT_TERMINAL_PROMPT=0` を推奨します
- 書き込み権限: mise による `~/.local` / `AppData` への書き込み、リポジトリ内 `.git/hooks` の更新（prek）と `.git/config` の更新（git lfs --local）が可能であること

### 手順

```sh
git clone https://github.com/scarecrow173/ruviform.git && cd ruviform

# 1. ツール復元（mise.lock に記録済みの固定バージョンを復元）
mise install
#    ※global mise config でリポジトリ管理外のツールを設定している環境では、
#    それらも併せて解決・インストールされます（repo 管理ツールは lockfile
#    記録の固定バージョンが使われます）。

# 2. APM 依存・prek フック・リポジトリローカル Git LFS のセットアップ
mise run setup                    # = apm install && prek install && git lfs install --local

# lockfile の厳格検証が必要な場合（apm.yml と apm.lock.yaml が非同期なら失敗）:
mise exec -- apm install --frozen

# 3. 変更したクレートを検証（例）
mise run fmt-check
mise run check ruviform-rt
mise run lint ruviform-rt
mise run test ruviform-rt
```

## Repository layout

- [mise タスク](mise.toml)・[環境と CI の注意点](docs/development-environment.md)・[コミットフック](.pre-commit-config.yaml)
- テストに使う音声・動画等の LFS 対象は [.gitattributes](.gitattributes) を参照。小さなフィクスチャには Git で扱える JSON 等を優先します。CI で LFS の実体が取得されるとは限りません。

## Documentation

- [設計の全体像](docs/designs/overview.md)・[アーキテクチャ](docs/designs/ruviform-architecture-design-baseline.md)・[責務境界](docs/adr/synvelis-driven-generic-execution-boundaries.md)
- [仕様](docs/specs/README.md)・[設計](docs/designs/README.md)・[テスト](docs/test-specs/README.md)・[判断の記録](docs/adr/README.md)・[運用上の注意点](docs/knowledge/README.md)

## Contributing

- [作業の入口](AGENTS.md)・[判断基準](POLICIES.md)を参照し、変更は GitHub Issue を起点に進めます
- コミットは論理的な変更単位に分け、Conventional Commits を基本とします
- prek によるコミットフックが有効です（`mise run setup` で導入）。全ファイルへの手動実行は `mise exec -- prek run --all-files` を使用してください

## License

**ライセンスは未決定です。** `LICENSE` ファイルは存在せず、配布方針は確定していません。`Cargo.toml` の `license = "MIT"` は配布方針確定までの仮置きであり、ライセンスの決定を意味しません。
