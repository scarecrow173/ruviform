---
id: "DESIGN-OVERVIEW"
type: "design"
status: "draft"
title: "System Design Overview"
created: "2026-10-19"
updated: "2026-12-14"
owners: []
relations:
  source: []
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on: []
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../../AGENTS.md"
    - "ruviform-architecture-design-baseline.md"
  refines: []
  refined-by: []
  derives-from:
    - "dev-foundation.md"
    - "replace-template-derived-docs-with-ruviform.md"
  derived-by: []
  verifies: []
  verified-by: []
  references: []
  defers: []
  deferred-by: []
---

# System Design Overview

Ruviform の設計成果物の全体マップ。開発基盤は GitHub Issue #2 由来の Rust 開発基盤（`dev-foundation.md`、approved）で確定済み。プロダクト本体のアーキテクチャ設計ベースライン（クレート DAG・データモデル・RT/オフライン実行モデル・DSP/SIMD・プラグイン・UI・検証計画・ロードマップ）は Issue #1 由来の `ruviform-architecture-design-baseline.md`（approved）がエントリポイントである。

## System Boundaries

- **ツールチェーン層**: `mise.toml` / `apm.yml` を正本とし、`mise.lock` / `apm.lock.yaml` / `Cargo.lock` で再現性を確定する層。Rust toolchain・開発タスク・APM 依存を含む。
- **Rust ワークスペース層**: [ルート定義](../../Cargo.toml) と [実在 member・入口・宣言依存](../knowledge/architecture-overview.md#ワークスペース索引)。公開上の分類は配置や実行経路を規定しない。
- **CI 層**: `.github/workflows/ci.yml`。`workflow_dispatch` のみ・`contents: read`・Linux 必須検証・`--profile ci` での検証とディスク計測を担当する層。
- **ドキュメント層**: `docs/` 配下の spec / ADR / design 群と `AGENTS.md` の運用契約。README／AGENTS 本文の改稿は #3 の境界。#1 設計ベースライン approved に伴う設計反映の差分更新は #1 A.8 タスクとして実施。

## Product Architecture（Issue #1）

以下は **Issue #1 時点の構想**。GPU などの候補も含み、実装一覧ではない。詳細・クレート一覧・実行モデル・検証計画・ロードマップの正本は [ruviform-architecture-design-baseline.md](ruviform-architecture-design-baseline.md) を参照。

```text
Applications / Hosts / Integrations（利用側）
        │
Engines:  ruviform-audio / ruviform-video
        │
Domain foundations:  ruviform-dsp / ruviform-audio-analysis / ruviform-video-proc
                     ruviform-media-io（demux/mux・decode/encode の抽象境界）
                     ruviform-audio-core / ruviform-video-core
        │
Primitives:  ruviform-media-core / ruviform-rt / ruviform-exec / ruviform-math
        ▲
Optional platform adapters（opt-in・基礎層への依存は下向きのみ）:
  ruviform-audio-device / ruviform-gpu / ruviform-io-* / ruviform-ui-webview

拡張層:  ruviform-plugin-core / -host / -export / -clap / -vst3、ruviform-ui
```

- 依存は上位 → 下位のみ（循環依存禁止）。基礎クレートから GUI・オーディオデバイス・GPU への強制依存を作らない。
- メディア I/O・codec・外部ライブラリは `ruviform-media-io` の抽象境界の背後にある分離クレート（opt-in）として扱い、外部型・エラー・機能フラグを公開 API に露出しない。
- RT/非 RT は API・ライフサイクルで分離。RT パスは事前確保・有界・alloc/dealloc 禁止。検証可能な違反は CI、静的不可分は文書＋レビュー。

## Core Components

- `mise.toml` — ツールバージョンと開発タスク（`fmt` / `check` / `lint` / `test` / `build` 系）の唯一の入口
- `Cargo.toml`（workspace ルート）— Cargo プロファイル・edition・lint 共通ポリシーの置き場
- [実装済みの構成要素と利用入口](../knowledge/architecture-overview.md#ワークスペース索引) — 実際の member を検索する。
- `.github/workflows/ci.yml` — 手動ディスパッチの検証ワークフロー
- lockfile 群 — `mise.lock` / `apm.lock.yaml` / `Cargo.lock`（すべて Git 追跡）

## Data Flow

- セットアップ: `mise install` → `mise lock` → `mise run setup`（APM・prek・LFS）→ `apm lock` → lockfile commit → `mise install --locked` で復元検証
- ローカル検証: `mise run fmt/check/lint/test/build`（`dev` プロファイル・フルデバッグ維持）
- 手動 CI: dispatch → checkout → `df -h` → `mise install --locked` → prek 検証 → `*-ci` タスク（`--profile ci`・`CARGO_INCREMENTAL=0`）→ 事後ディスク計測

## SDK 利用ガイド

[実装索引](../knowledge/architecture-overview.md#ワークスペース索引) → [型の所有元](../../crates/README.md) → [製品 SDK](../../crates/ruviform/README.md) → [RT 契約](../adr/realtime-contract-and-verification-policy.md) → 下記の組合せ・検証・移行例の順に読む。まず宣言依存を確認し、入口を変更したら `mise run check-sdk-features` で不要な機能の混入を調べる。SDK が定めるのは型・入出力・拒否条件。構成、解析指標、プロジェクトの意味、イベントループは呼出側が選ぶ。[検証方針](../../POLICIES.md) に従い、未計測と非対応を区別する。

### 用途別入口

feature は特記しなければ `ruviform` のもの。既定は空。状態は選択方式（既定・明示選択・互換・実験・計画）であって安定版や動作認定ではない。

| 用途 | 推奨経路と元の型 | 必要feature・外部要件 | RT・準備と回収 | 精度・時間 | テスト | 状態 |
| --- | --- | --- | --- | --- | --- | --- |
| 入力 | [SourceReader](../../crates/ruviform-media-reader/src/lib.rs) または [Demuxer / Decoder](../../crates/ruviform-media-io/src/lib.rs) を直接選択 | media-reader と codec-avi または codec-symphonia、対応入力 | 読取側が非RTで開き停止後に破棄。非対応モードを暗黙変換しない | 正規f32とNative f64は別。フレーム対応を保持 | [ブロック境界seek](../../crates/ruviform-media-reader/tests/seek_across_blocks.rs)、合成源可 | 明示選択 |
| 解析 | [SpectrumAnalyzer](../../crates/ruviform-audio-analysis/src/spectrum.rs) と [Fft](../../crates/ruviform-numeric/src/fft.rs) を用途で分ける | audio-analysis または numeric | 解析者が非RTで長さ検証・窓と作業領域準備、完了後回収 | 表示f32 / 数値f64。窓の開始と長さを指定 | [合成信号](../../crates/ruviform/tests/analysis_headless.rs) | 明示選択 |
| 書出し | [WavEncoder / WavMuxer](../../crates/ruviform-io-wav/src/lib.rs) または直接 [NativeF64WavWriter](../../crates/ruviform-io-wav/src/native_f64.rs) | media-writer だけではcodecなし。codec-wav は正規入力、Nativeは直接依存 | 出力側が非RTで形式・容量確認、確定・再読取検証後に公開。非対応形式や失敗時に成功扱いしない | 正規f32とf64 interleavedを分離。サンプル数とチャンネル数を検査 | [往復](../../crates/ruviform-io-wav/tests/roundtrip.rs)・[f64](../../crates/ruviform-io-wav/tests/native_f64.rs)、メモリ代替可 | 明示選択 |
| 再生 | [Validator](../../crates/ruviform-graph/src/validate.rs) → [Compiler](../../crates/ruviform-audio/src/typed/compile.rs) → [GraphRuntime](../../crates/ruviform-audio/src/typed/runtime.rs) | audio-engine。出力機器は audio-device と OS、[Host](../../crates/ruviform-audio-device/src/lib.rs) が別途必要 | 非RTで列挙・準備、未対応形式は拒否。所有者を固定し処理、停止後に非RT回収 | 発行されたポートと計画の世代、ブロック座標を保持 | [実行](../../crates/ruviform-audio/tests/typed_runtime.rs)、仮想出力は実機の代替証拠でない | 明示選択 |
| 時刻変換 | [MediaTime::convert_exact / convert](../../crates/ruviform-media-core/src/time.rs) | media-time、音楽時間は music | 呼出側が基準と丸めを選ぶ。表現不能・オーバーフローを処理 | 有理時間。epoch・座標原点を揃え、秒の浮動小数点で同一性を判定しない | [厳密変換](../../crates/ruviform-media-core/tests/exact_time.rs) | 明示選択 |
| Job | [JobExecutor / QueuedJob](../../crates/ruviform-exec/src/executor.rs) または [OfflineJob](../../crates/ruviform-exec/src/job.rs) | exec を直接利用 | 非RT所有者が生成・投入。満杯や終了を処理し、取消後も終端を確認して回収 | 状態は観測時点。取消要求と完了結果は別 | [状態遷移](../../crates/ruviform-exec/tests/job_state.rs) | 明示選択 |
| Plugin | [PluginHost](../../crates/ruviform-plugin-host/src/composite.rs) に同一プロセスの factory か分離用 OutOfProcessSpec を登録 | plugin-host。plugin-clap / plugin-vst3 や子ランナーと実ABIは別に選択 | 非RTで登録・初期化。非対応時は隔離を弱めず拒否。ホストが停止・破棄を管理 | サンプル時間と配送遅延を区別 | [L1経路](../../crates/ruviform-plugin-host/tests/l1_proxy_e2e.rs)、空Scanでは実ABI未証明 | 明示選択 |
| UI | [ViewHost](../../crates/ruviform-ui/src/view.rs) と [GPUI driver](../../crates/ruviform-ui-gpui/src/lib.rs) を分ける | ui。アプリから ui-gpui の gpui を直接選択。WebView は [互換経路](../../crates/ruviform-ui-webview/src/lib.rs) | UI所有者が生成・取付・detach。能力不足はUnsupported、音声RTから駆動しない | AttachEpoch と generation。実時間と画面更新を分離 | [部品](../../crates/ruviform-ui-test/tests/component_view.rs)、Fakeで実入力・画素判定不可 | 明示選択・互換 |
| 検証 | [ruviform-test](../../crates/ruviform-test/README.md) のPCM・仮想時計・FakeGuiTest | dev-dependencies で audio / ui を明示 | テスト側が生成し終了ごとに破棄。未対応能力を成功にしない | tick と ns、環境と判定を別記 | [fixture・Fake](../../crates/ruviform-test/tests/facade.rs) | 既定は空・明示選択 |

### 3段階の図

矢印は利用関係。Cargo の辺でも全用途の必須実行順でもない。例えば PCM 書出しに Graph は要らない。

```text
レシピ       入力 → 解析              PCM → 検証付き確定
                ↓                            ↓
組合せ       SourceReader   Validator → Compiler → GraphRuntime   PluginHost
                ↓                            ↓
基礎型       AudioBuffer   TimeBase   ruviform_numeric::fft::Fft   ruviform_rt::channel (SPSC)
```

基礎型の実装：[AudioBuffer](../../crates/ruviform-audio-core/src/buffer.rs)、[TimeBase](../../crates/ruviform-media-core/src/time.rs)、[SPSC](../../crates/ruviform-rt/src/spsc.rs)。
別経路として [ruviform_video_core::VideoFrame](../../crates/ruviform-video-core/src/frame.rs) / [ruviform_video::VideoSession](../../crates/ruviform-video/src/session.rs)、[io-file](../../crates/ruviform-io-file/src/staged.rs)、[script](../../crates/ruviform-script/src/lib.rs)、[observability](../../crates/ruviform-observability/src/lib.rs)、[ui](../../crates/ruviform-ui/src/lib.rs) / [viz](../../crates/ruviform-viz/src/lib.rs) も直接利用できる。SDK の再公開範囲と実装範囲は異なる。

### 契約の読み方

宣言 → 検証 → 非RT準備 → 実行 → 非RT確定・回収。RT は事前確保と所有者固定、逐次 Offline は状態継続、並列化は独立単位に限る（読取専用の解析窓は重複可）。Config＝設定、Spec＝要求、Descriptor＝属性、Capabilities＝提供範囲、Limits＝容量制約、Budget＝消費上限。Plan / Prepared＝計画 / 準備済み、Session / Handle＝実行期間 / 参照権、Snapshot / Revision＝観測断面 / 版、Receipt / Report＝適用結果 / 観測報告。ドメイン固有のID・Errorは統合しない。

[移行設計 §6](synvelis-driven-target-architecture-and-migration.md) の M0＝棚卸し、M1＝IR、M2＝コンパイル・PDC、M3＝時間・イベント、M4＝Plugin連携、M5＝入出力、M6＝逐次Render・公開、M7＝Dock・移行は能力の関係であり、リリース順や実証範囲ではない。

### 移行の実例

| 利用例 | 直接 import → SDK | feature | 実際に検証する範囲 |
| --- | --- | --- | --- |
| AudioLens 型 | `ruviform_numeric::fft::Fft` → `ruviform::numeric::fft::Fft` | numeric | [analysis_headless](../../crates/ruviform/tests/analysis_headless.rs)：合成波形の f32 スペクトル、1 + 2⁻⁴⁰ の f64 FFT。実ファイルの復号試験ではない |
| Synvelis 型 | `ruviform_graph::Validator` → `ruviform::audio::graph::Validator` | audio-engine | [daw_headless](../../crates/ruviform/tests/daw_headless.rs)：48 kHz Stereo の接続・未接続の IR 判定、PPQN 境界と未登録 Scan。実再生や実 ABI の試験ではない |

- 実入力では [DecodeMode::Native](../../crates/ruviform-media-io/src/decode.rs) 対応時の [NativeAudioFrame](../../crates/ruviform-media-io/src/frame.rs) を対象チャンネル別に取り出し、f32 を経由せず numeric に渡す。Canonical は f32 planar なので表示用解析と混同しない。
- 再生は検証済み IR を typed compiler に渡し、非RTで準備した計画を公開する。分離が必要なら `register_out_of_process` を選び、失敗しても同一プロセスへ自動で戻さない。

[元の型との同一性](../../crates/ruviform/tests/type_identity.rs) と [個別機能試験](../../crates/ruviform/tests/feature_ports.rs) を確認し、利用実績がある直接 import は併存させる。旧 API 撤去・一括移行は行わない。AudioLens / Synvelis の pin、製品固有の Oracle、配布物・実機の追従は各製品で別に判定する。

## Non-Functional Constraints

- 再現性: 固定 lockfile からの復元（`mise install --locked` / APM frozen install 相当）
- 権限最小化: CI は `contents: read` のみ、自動トリガーなし
- ディスク使用量: `ci` プロファイルでデバッグ情報・増分コンパイル由来の容量を削減し計測を記録
- デバッグ可能性: ローカル `dev` のフルデバッグ情報を維持し、CI の容量対策を波及させない

## Detailed Design Documents

- [dev-foundation.md](dev-foundation.md) — Rust 開発基盤の設計（最小ワークスペース・CIプロファイル・手動CI）(approved)
- [issue-28-ui-poc.md](issue-28-ui-poc.md) — Issue #28 UI 技術検証 PoC の設計（使い捨て検証ハーネスと計測・評価方式、`poc/ui/` 独立ワークスペース・`ui-poc` 実験ハーネス・採否 ADR へのエビデンス供給）(approved)
- [replace-template-derived-docs-with-ruviform.md](replace-template-derived-docs-with-ruviform.md) — テンプレート由来ドキュメント・識別子のRuviform固有化の設計（README/AGENTS 改稿・識別子更新の文書設計、Issue #3）(approved)
- [ruviform-architecture-design-baseline.md](ruviform-architecture-design-baseline.md) — Ruviform アーキテクチャ設計ベースライン（クレート DAG・データモデル・RT/オフライン実行モデル・DSP/SIMD・プラグイン・UI・検証計画・暫定ロードマップ、Issue #1）(approved)
- [shared-foundations-and-modularization-policy.md](shared-foundations-and-modularization-policy.md) — 汎用 Foundation・Observability（Logging/Profiling/Metrics/Diagnostics/Debug）と段階的なクレート分割・依存/RT 境界の設計方針（Issue #101。`ruviform-foundation` 等は構成候補であり未実装）(approved)
- [foundation-observability-minimal-api.md](foundation-observability-minimal-api.md) — Foundation/Observability 候補モジュールの最小 API スケッチ・新設時期トリガ・依存 DAG・Counter 選定の設計（Issue #103。#101 設計の「適用・移行順序」2・3）(draft)
- [audio-device-boundary-and-poc.md](audio-device-boundary-and-poc.md) — オーディオデバイス境界（ポート trait・cpal adapter・コールバック配管）と PoC 検証設計（Issue #23）(approved)
- [time-model-extension.md](time-model-extension.md) — 時間モデル拡張の設計（FrameRate/TimeBase 意味分離・Timecode 拡張・丸め誤差累積方針、Issue #42）(approved)
- [ofx-host-adapter.md](ofx-host-adapter.md) — OFX ホストアダプタ詳細設計（video 契約境界・C ABI バインディング・セッション/lifecycle・image/time/param 意味論、Issue #98）(approved)
- [engine-plugin-host-integration.md](engine-plugin-host-integration.md) — エンジン/利用側へのプラグイン統合設計（non-RT 制御/RT 処理所有分離・`Send` endpoint + `FnMut` ノード接着・plan 退役シーム、Issue #113）(draft)
- [issue-115-l1-gui-cross-process-parenting.md](issue-115-l1-gui-cross-process-parenting.md) — L1 GUI 採否設計（プロセス境界越し親ウィンドウ埋め込みの OS 別調査・`Unsupported` 維持判定と境界 pin・`gui_open` keep-for-future、Issue #115）(draft)
- [issue-121-l1-diagnostics.md](issue-121-l1-diagnostics.md) — L1 診断の counter・子 stderr・失敗原因通知の設計（Issue #121。終了・通知・計数の詳細は未確定）(draft)
- [issue-384-driver-neutral-gui-contract.md](issue-384-driver-neutral-gui-contract.md) — Driver-neutral GUI 契約詳細（依存方向・ID 体系・crate 配置・旧 WebView API 移行表・NativeSurfaceSlot/PluginEditorSession 共通骨格・Native Dock Gate、Issue #384。後継 ADR `driver-neutral-gui-gpui-driver-webview-first-issue-384.md` の詳細。GPUI 最終採用は #262/#388/#389 実機証拠後）(approved)
- [issue-385-dtcg-resolved-theme.md](issue-385-dtcg-resolved-theme.md) — DTCG interpreter/Resolver 設計（`rvf-dtcg-profile.v1` 採用範囲・alias/mode/override merge・4 層 precedence・typed 不変 `ResolvedTheme`・crate `ruviform-ui-theme`、Issue #385）(approved)
- [issue-309-probe-time-context-and-alignment.md](issue-309-probe-time-context-and-alignment.md) — Probe 時間コンテキストと観測整列契約の設計（`ProbeClockMark`/`ProbeTimeContext`・`align_observation_points` の `Aligned`/`Conditional`/`Incomparable`・coverage/loss mask 再構成、Issue #309。実装は後続 dispatch）(approved)
