# Ruviform

Ruviform は Rust を中心とした再利用可能なマルチメディア基盤です。**現行ワークスペースは 28 crate** を含み、Audio/Video、Media I/O、DSP、Plugin Host、UI/Visualizationなどの基盤実装が存在します。ただし、全ての高度な実行契約が実装済みという意味ではありません。Synvelisの合意済み要件に基づく目標構造と移行計画は[Target Architecture / Migration #192](https://github.com/scarecrow173/ruviform/issues/192)、[詳細設計](docs/designs/synvelis-driven-target-architecture-and-migration.md)、[責務境界ADR](docs/adr/synvelis-driven-generic-execution-boundaries.md)を参照してください。

音声処理と動画処理、およびその下位の計算基盤（DSP・解析・codec・container・SIMD）を、同じ基盤の上で再利用可能な形で提供する方向性を構想しています。対象読者は、リポジトリの訪問者と将来の利用者、コントリビューター、および AI エージェントです。クレート DAG・データモデル・実行モデルなどのアーキテクチャ設計は Issue [#1](https://github.com/scarecrow173/ruviform/issues/1) 由来の設計ベースライン（[docs/designs/ruviform-architecture-design-baseline.md](docs/designs/ruviform-architecture-design-baseline.md)、approved）に記録済みです。残りの公開 API などの詳細とコード実装は後続 Issue で確定・実施します。

## Status

開発ステータス: **既存基盤の実装＋Synvelis駆動の拡張設計・Migration PoC準備段階**（目標Runtimeの完成やRT実機保証を意味しない）

### Phase 1 基盤の実装・検証履歴

以下は初期段階の実装・検証記録です。**「7 crate」は Phase 1 当時の区分**で、現行 Workspace 全体のクレート数ではありません。Windows 11の検証記録は記録時点の結果であり、この README 更新時に全 28 crate の Build/RT Test を再実行したという意味ではありません。

- Rust 1.99.0 ツールチェーン（`mise.toml` で pin、`mise.lock` で固定復元）
- Rust ワークスペース: ルート `Cargo.toml` と Phase 1 基盤 7 クレート `crates/ruviform-math` / `crates/ruviform-rt` / `crates/ruviform-exec` / `crates/ruviform-media-core` / `crates/ruviform-audio-core` / `crates/ruviform-video-core` / `crates/ruviform-video-proc`（Issue #17 で仮置き `crates/ruviform-core` を分割置換。media-core / audio-core / video-core は Issue #18 でデータモデル API を、rt / exec は Issue #21 で RT 基盤 API（rt: `Processor`/`RtProcessor`・`RtContext`・`MasterClock`・SPSC・retire channel・スナップショット交換。exec: スレッド優先度機構）を、video-proc は Issue #26 で色変換カーネルを確定・実装済み。math は引き続きスケルトン）に加え、Issue #20 で `crates/ruviform-media-io`（非 RT 専用のメディア I/O 抽象境界クレート: demux/mux と decode/encode を分離した 4 系統 trait・`Packet`・`AudioFrame`・能力交渉・正規化エラー）と `crates/ruviform-io-symphonia`（symphonia による第一バックエンド PoC・分離クレート + opt-in・demux + decode のみ）を、Issue #23 で adapter クレート `crates/ruviform-audio-device`（cpal を内部依存に閉じ込め、`ruviform_audio_core::device` のポート trait を実装するオーディオデバイスバックエンド adapter）を、Issue #29 で拡張層 `crates/ruviform-plugin-core` / `crates/ruviform-plugin-clap` / `crates/ruviform-plugin-vst3`（規格中立プラグイン基盤と CLAP/VST3 薄アダプタ — binding 方式は `clack`/`vst3` クレートを方式 ADR で決定）を実装済み
- `mise.toml` の検証タスク群（`setup` / `fmt-check` / `check` / `lint` / `test` / `build` / `test-rt` / `bench` / `bench-smoke` / `bench-frozen` / `bench-frozen-e2e` / `*-ci` / `verify-ci`）
- `workflow_dispatch` 専用 CI（`.github/workflows/ci.yml`）— 旧単一構成は ubuntu-latest で実ディスパッチ済み（fmt-check / check-ci / lint-ci / test-ci 全て pass）。現行構成は verify の 3-OS matrix＋`rt-verify`・`bench` レーンで、マージ後に初回ディスパッチして動作確認する

### 目標設計として未完成・PoC が必要な能力

- Typed Multi-port Graph IR、Audio Compiler/PDC、Transport Span と Plugin Block 能力の整合、Stateful RT Processor Ownership。
- Rational Beat・可変 PPQN の既存 960 依存コードからの移行（[Issue #189](https://github.com/scarecrow173/ruviform/issues/189)）。
- PCM WAV 実 Encode/Mux/Finalize（[#191](https://github.com/scarecrow173/ruviform/issues/191)）、Stateful-safe Offline Render、Node/Port Probe と Multiwindow/Docking。

### 検討中（要 PoC）

- WebView UI: 基礎 Host/IPC 等の実装は存在する。Multiwindow/Docking/Job Scope、描画 Backend の最終採否・OS 実機検証は要 PoC（[#181](https://github.com/scarecrow173/ruviform/issues/181)/[#182](https://github.com/scarecrow173/ruviform/issues/182)）。
- `wgpu` 等のネイティブ GPU 描画: エンジン層の opt-in adapter として設計済み。採否は要 PoC
- ネイティブ UI: 採否は要 PoC

### 決定済み・未確定

- **決定済み**: 対応プラットフォーム（Windows・macOS・Linux、x86_64＋aarch64）— platform ADR と設計ベースラインで決定。edition 2024 — Issue #34 で確定。MSRV 1.89 — Issue #34 で 1.85 確定後、Issue #52 / docs/adr/workspace-msrv-1-85-1-89-fearless-simd.md で 1.89 に引上げ
- **未確定**: media-core / audio-core / video-core のデータモデル API・rt / exec の RT 基盤 API・video-proc の色変換カーネル API・media-io の抽象境界 API 以外の公開 API、サポート形式（io-symphonia PoC の対応範囲は PoC 実証であり正式採否は後続 Issue）、ライセンス、最終的なクレート分割（設計ベースラインにクレート DAG 設計案として記録済み・実装 Issue で確定）。`Cargo.toml` の `license` の現行値は仮置き

リアルタイム（RT）契約について: 「RT-safe」等の保証範囲は API 単位で定義・明示され、保証は Ruviform 自身の RT 対応実装に限定されます（利用側コードの RT 安全性は保証しません）。検証可能な違反は CI で検出しますが、CI 成功は完全証明ではなく、OS レベルのハードリアルタイム保証は提供しません。Issue #22 の RT 検証レーンで、`rt_*` テストが `assert_no_alloc` 測定窓内でプラグイン境界（CLAP `process` 経路・VST3 `prepare_block`/`finish_block`・`IAudioProcessor::process`）と audio-device コールバック経路を実行し、窓内の alloc/dealloc を機械検出します。CLAP アダプタは `thread-check` 拡張により、ホストが非オーディオスレッドと応答した `process` を defined rejection します。機械検出の対象は alloc/dealloc と当該スレッド契約に限られ、ブロッキング操作・I/O・実行時間無界・ロック保持時間等の静的制約は引き続きドキュメント契約とコードレビューの責務です。現時点では、Issue #18 で実装されたデータモデルの値型・バッファ型、Issue #21 で実装された RT 基盤 API（`Processor` / `RtProcessor` / `RtContext` / `MasterClock` / SPSC・retire channel / スナップショット交換 / スレッド優先度機構）、Issue #26 の video-proc カーネル API に API 単位の RT 契約ラベル（RT-suitable / non-RT only 等）が付与されており、Issue #20 の media-io / io-symphonia の公開 API は非 RT 専用のため全て non-RT only です。詳細は設計ベースラインの「RT 契約（API 単位の保証定義）」「RT 違反検出の分担」節を参照してください。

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

# 3. Rust 検証（通常は対象クレートのみ）
mise run fmt-check                # cargo fmt --all -- --check
mise run check ruviform-rt        # 対象クレートの型チェック
mise run lint ruviform-rt         # 対象クレートの Clippy (-D warnings)
mise run test ruviform-rt         # 対象クレートのテスト
mise run build ruviform-rt        # 実行・Linkが必要なときだけ

# Workspace全体（現OS・標準Feature）を任意に確認する場合
mise run check-full
mise run lint-full
mise run test-full
mise run build-full
mise run verify-full              # fmt-check -> lint-full -> test-full
```

`*-full` は CI 専用ではなく、実行範囲が Workspace 全体であることを示します。Rust toolchain は `mise.toml` の `[tools]` で pin され通常開発と共通です。通常のローカル実行は dev/test Profile、CI では `MISE_ENV=ci` により Cargo `ci` Profile（`target/ci/`）を使用します。広範囲の検証を日常ローカルで繰り返す必要はありません（[POLICIES.md](POLICIES.md)）。

## Repository layout

| パス | 役割 |
| --- | --- |
| `Cargo.toml` / `Cargo.lock` | Rust ワークスペース定義（共通 lint・`[profile.dev]` / `[profile.ci]`）と依存 lockfile |
| `crates/` | 現行28 crate（基盤、Audio/Video、Media I/O、Plugin、UI/Vizなど）。最新のcrate一覧は[crates/README.md](crates/README.md)とワークスペースの[Cargo.toml](Cargo.toml)。旧Phase 1の7 crateは初期の実装履歴であり、全体一覧ではない |
| `mise.toml` / `mise.lock` | 開発ツール・検証タスクの正本と固定復元用 lockfile |
| `apm.yml` / `apm.lock.yaml` | APM 依存パッケージ・対象エージェント・MCP の定義と lockfile |
| `.pre-commit-config.yaml` | prek による言語非依存の Git フック |
| `.gitattributes` | 改行・テキスト属性と Git LFS 対象拡張子のルール |
| `.gitignore` | 秘密情報・生成物（`target/`・APM 配布物等）の除外 |
| `.github/workflows/ci.yml` | `workflow_dispatch` 専用の手動 CI |
| `AGENTS.md` | エージェント共通の作業契約・開発規約 |
| `README.md` | このファイル |
| `docs/` | 設計・仕様・ADR・計画・タスク・実装記録などの文書群 |

LFS とテストフィクスチャの方針: `.gitattributes` の音声（wav / flac / mp3 / ogg / opus / aac / m4a / aif / aiff）・動画（mp4 / mov / mkv / avi / webm / m2ts）・大型編集ソース（psd / blend）を LFS 対象とするルールは維持します。小さなテストフィクスチャは非メディア形式（JSON / YAML 等）で Git に置き、CI は必要になるまで LFS オブジェクトを取得しません。

## Documentation

- [docs/designs/overview.md](docs/designs/overview.md) — 設計成果物の全体マップ
- [docs/designs/ruviform-architecture-design-baseline.md](docs/designs/ruviform-architecture-design-baseline.md) — Ruviform アーキテクチャ設計ベースライン（Issue #1 由来・approved）
- [docs/designs/dev-foundation.md](docs/designs/dev-foundation.md) — Rust 開発基盤の設計（Issue #2 由来）
- [docs/specs/](docs/specs/) — 仕様と Acceptance Criteria
- [docs/adr/](docs/adr/) — 設計判断の記録（ADR）
- Issue [#1](https://github.com/scarecrow173/ruviform/issues/1) — プロダクト本体の詳細設計（設計ベースライン approved・実装は後続 Issue）
- Issue [#2](https://github.com/scarecrow173/ruviform/issues/2) — Rust 開発基盤の構築（完了）
- Issue [#3](https://github.com/scarecrow173/ruviform/issues/3) — リポジトリ文書・識別子の Ruviform 向け整備

## Contributing

- 作業契約・開発規約の正本は [AGENTS.md](AGENTS.md) です。変更は GitHub Issue を起点に進めます
- コミットは論理的な変更単位に分け、Conventional Commits を基本とします
- prek によるコミットフックが有効です（`mise run setup` で導入）。全ファイルへの手動実行は `mise exec -- prek run --all-files` を使用してください

## License

**ライセンスは未決定です。** `LICENSE` ファイルは存在せず、配布方針は確定していません。`Cargo.toml` の `license = "MIT"` は配布方針確定までの仮置きであり、ライセンスの決定を意味しません。
