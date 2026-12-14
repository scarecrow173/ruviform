---
id: "DISC-PZXzzHRXfnvatIchgHgLEJ"
type: "discovery"
status: "resolved"
title: "Issue #465 Legacy WebView 基盤の棚卸し — 撤去対象・移行先・consumer 影響"
created: "2026-11-10"
updated: "2026-12-14"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/465"
    - "https://github.com/scarecrow173/ruviform/issues/384"
    - "https://github.com/scarecrow173/ruviform/issues/257"
    - "https://github.com/scarecrow173/ruviform/issues/455"
    - "https://github.com/scarecrow173/audio-lens/issues/189"
    - "https://github.com/scarecrow173/synvelis/issues/232"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "docs/adr/driver-neutral-gui-gpui-driver-webview-first-issue-384.md"
    - "docs/designs/issue-384-driver-neutral-gui-contract.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/specs/issue-465-legacy-webview-p0p1.md"
    - "docs/designs/issue-465-legacy-webview-p0p1.md"
    - "docs/adr/issue-465-legacy-webview-retirement-status.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by:
    - "docs/specs/issue-465-legacy-webview-p0p1.md"
    - "docs/designs/issue-465-legacy-webview-p0p1.md"
  verifies: []
  verified-by: []
  references:
    - "crates/ruviform-ui/src/lib.rs"
    - "crates/ruviform-ui/src/event.rs"
    - "crates/ruviform-ui/src/window.rs"
    - "crates/ruviform-ui/src/ipc.rs"
    - "crates/ruviform-ui/src/render.rs"
    - "crates/ruviform-ui/src/detect.rs"
    - "crates/ruviform-ui-gpui/src/lib.rs"
    - "mise.toml"
    - ".github/workflows/ci.yml"
    - ".github/workflows/consumer-verify.yml"
    - "evidence/rf465/inventory.json"
    - "evidence/rf465/README.md"
    - "evidence/rf465/audit-2026-12-05.json"
    - "evidence/rf465/d1d2-removal-2026-12-05.json"
    - "evidence/rf465/audit-2026-12-09.json"
    - "evidence/rf465/audit-2026-12-11.json"
    - "evidence/rf465/audit-2026-12-12.json"
  defers: []
  deferred-by: []
---

# Issue #465 Legacy WebView 基盤の棚卸し

## 2026-12-14 現行の移行境界

- D3/D7: RF の `ruviform-ui-webview` と examples / feature / 依存 / grant /
  専用 mise タスク・CI step を撤去。標準経路は [GPUI](../../crates/ruviform-ui-gpui/README.md)。
- D6: [移行 API](../../crates/ruviform-ui/README.md)。`post_event(&Event)` は
  スクリプトの代わりに typed event を配信する。旧 URL / devtools / DOM tier は提供しない。
  `BackendReport` は native でも利用する。IPC・Job・Close・有界 range read・Dock・CLI は維持。
- D4/D5: 両製品の `tools/sync-ruviform-ui.mjs` に合わせて core / components /
  binding / viz、Synvelis が使う guitest と Rust 共用 fixtures を維持。
  独立 PoC、履歴、`ruviform-viz` は削除対象外。
- [Synvelis #232](https://github.com/scarecrow173/synvelis/issues/232) は製品側で後続対応。
  `c2897284` は optional 依存の解決時点で新 RF と非互換。現行 pin `60519d02` を保ち、
  更新と同時に旧 bin / feature / 依存 / assets・配布を外す。
  `synvelis-app` と `synvelis-workspace` の `src/host.rs` 計 3 実装と
  `tests/sv113_dock.rs` は `eval` から `post_event` へ切替える。
  `WindowConfig` の 4 項目を指定する箇所では不要な struct update を削る。
- [AudioLens #189](https://github.com/scarecrow173/audio-lens/issues/189) は撤去済み。
  `113354b5` の Cargo 宣言に旧 adapter はなく、pin は同じ `60519d02`。
  両製品とも変更・受入試験なし。移行前は lock を保持し、巻き戻す際は製品と RF の pin を一緒に戻す。

[台帳](../../evidence/rf465/inventory.json) の `cutover` が現行判断。以下の §1〜8 は当時の監査・判断履歴。

分類凡例:

- **現行**: driver-neutral 契約または標準 Driver として維持される面。
- **legacy**: 動作は維持するが新規機能・parity 目標の対象外。P2 で
  撤去判断される候補。
- **共有**: WebView adapter と driver-neutral 契約の双方が使うため、
  WebView 撤去後も残る部分。

## 1. Ruviform 側の棚卸し

### 1.1 crate / adapter 層

| 資産 | 分類 | 現状 | 移行先 / 扱い | 撤去 owner |
| --- | --- | --- | --- | --- |
| `crates/ruviform-ui` | 現行+legacy 混在 | driver-neutral 契約（`driver`/`view`/`behavior`/`dock`/`native_slot`）と旧 WebView 向け面が同居 | 旧 API 面は本書 §1.2 で個別分類 | P2（別 PR） |
| `crates/ruviform-ui-webview` | legacy（現役 adapter） | #423 で `WindowDriver` 実装へ移行済み。公開 API は `run_multi`/`SessionConfig`/`WebViewWindowConfig`/`detect_backend`/`webview_available`/`EmbedAssets` | 撤去時は consumer の WebView feature/bin が先に退役する必要あり | P2（#465 後続） |
| `crates/ruviform-ui-gpui` | 現行（標準 Driver） | GPUI adapter。#463 等の継続改善対象 | — | 撤去対象外 |
| `crates/ruviform-ui-theme` | 現行 | DTCG theme interpreter。driver 非依存 | — | 撤去対象外 |
| `crates/ruviform-ui-test` | 現行+legacy 混在 | `FakeDriver`/driver-lab/`rvf.uitest.v1` は現行契約検証に使用。`FakeHost`/`HeadlessIo`/`run_multi` 配線の WebView 経路 lane は legacy | driver-neutral lane（`driver_parity`/`driver_contract`/boundary guard）を正本として維持 | P2 で WebView 配線 lane のみ縮退判断 |
| `crates/ruviform-poc-native-dock` | 現行（検証 harness） | GPUI Native Dock 検証用 | — | 撤去対象外 |

### 1.2 `ruviform-ui` 旧 API 面の分類

| API | 分類 | 移行先（driver-neutral） | 備考 |
| --- | --- | --- | --- |
| `ipc` モジュールの `Intent`/`Event`/`ErrorBody`/`codes`/`parse_intent`/`SCHEMA_VERSION`（`rvf.ipc.v1`） | **共有・維持** | そのまま共通契約 | `driver.rs` が `Action(Intent)` で直接使用。wire schema は driver 非依存 |
| `HostEvent::{Ready{url}, Message(String)}` | legacy | `driver::WindowLifecycle`（`Ready` は url なし、`Action(Intent)` が Message の typed 後継） | `Ready.url` は WebView ナビゲーション固有。AudioLens `desktop.rs` は `Ready` を写像しない判断済み |
| `HostEvent` の Resized/Focused/ScaleFactorChanged/Moved/CloseRequested/Destroyed/Tick | legacy（意味は共通） | `driver::WindowLifecycle` の同名相当 variant | 意味論は driver-neutral へ移植済み。旧 enum は adapter 互換のため保持 |
| `HostHandle`（`eval`/`resize`/`focus`/`request_close`） | legacy | `driver::WindowDriver`（`eval` なし、`post_event`/`capabilities` あり） | `eval` は JS 実行で WebView 固有。resize/focus/close は `WindowDriver` に同等あり |
| `window::WindowHandle`（`eval`/`resize`/`focus`/`create_window`/`request_close`/`respond_close`/`destroy_window`/`windows`/`monitors`/`exit`） | legacy | `driver::WindowDriver` + `WindowSpec` | `eval` と `WindowConfig{url,devtools}` が WebView 前提。close/monitor/lifecycle 意味は移植済み |
| `window::WindowConfig{url,devtools}` | legacy | `driver::WindowSpec`（title/size/position/resizable のみ） | `url`/`devtools` は WebView adapter 固有。`WindowSpec` に対応項目なし（#384 設計の意図どおり） |
| `window::WindowId`/`WindowEvent`/`RoutedEvent`/`CloseDecision`/`MonitorInfo` | legacy（実装上は現役） | `driver::DriverEvent`/`WindowLifecycle` 系 | WebView adapter・FakeHost・consumer（synvelis-workspace 等）が現役使用。driver-neutral 側の ID 体系は #386 設計で別途確立 |
| `render::RenderTier::{Dom,Canvas2d,Webgl2}` | legacy | GPUI 描画モデル（`ruviform-ui-gpui` の element/canvas 描画）+ driver-neutral ViewSpec | WebView/DOM 前提の tier。新規 ViewSpec はこれらを対象にしない（#455 not-planned と整合） |
| `render::RenderTier::NativeSurface`/`NativeSurfaceHost`/`SurfaceRegion`/`SurfaceId` | legacy（superseded 寄り） | `native_slot` モジュール（`SurfaceSlotId`/`SlotLease`/`NativeSurfaceSlot`/`SurfaceSlotRegistry`、Issue #388） | crate README が「native dock 埋込の正本は native_slot」と明記済み |
| `bridge::BRIDGE_JS`/`dispatch_script`（`window.__rvf`・`window.ipc.postMessage`/`evaluate_script` 輸送） | legacy | driver-neutral では `Action(Intent)` 直接配送。JS bridge は WebView adapter のみが使用 | `rvf.ipc.v1` schema 自体は共有（上記） |
| `detect::BackendReport`/`BackendState` | legacy | GPUI driver の capability/`WindowCapabilities` 機構 | WebView2/WKWebView/WebKitGTK 検出は WebView adapter 固有 |
| `assets::AssetSource`/`MapAssetSource`/`resolve_path`/`mime_for` | 共有寄り legacy | frontend asset 配信の driver-neutral 等価物は未確立（P2 以降の検討事項） | `rvf://app` scheme 経由の配信は WebView adapter 実装。型自体は backend 非依存 |
| `data::DataRegistry`/`DataSource`/`VecDataSource`/`DataRequest` | 共有寄り legacy | 同上（bounded binary pull の意味論は driver 非依存だが wire 配信は `rvf://data` = WebView scheme） | paging 契約は `ruviform-ui-webview` README が正本 |
| `service`/`runtime`（`Service`/`UiRuntime`/`JobSpec`/`JobContext`） | **現行・維持** | そのまま共通基盤 | driver-neutral `dispatch_window_intent` 経路も同一 runtime を使用 |
| `demo::DemoService` | 現行 | そのまま | headless `demo_cli`/`demo_dock` example が正本利用 |
| `dock`/`native_slot`/`driver`/`view`/`behavior` | 現行 | — | Issue #384/#386/#387/#388 の driver-neutral 契約 |

`#[deprecated]` 付与の判断: **本 P1 では付与しない**。旧 API は
`ruviform-ui-webview` adapter・`ruviform-ui-test` の WebView lane・
両 consumer が現役で使用しており、crate 外利用に warning を発生させると
`lint-ui-webview` 等の `-D warnings` lane と consumer 側 lint を破壊する。
移行先は doc コメントで明示し、物理削除は P2 の別判断に委ねる。

### 1.3 `ui/*` TypeScript 資産

| パッケージ | 分類 | 内容 | 扱い |
| --- | --- | --- | --- |
| `ui/core` | legacy | DOM 非依存の headless 契約型（Gesture/Receipt 等） | headless 契約の意味論は Rust 共通契約へ移植済み（#387/#390）。TS 実装自体は WebView frontend 資産 |
| `ui/components` | legacy | Web Components / SolidJS 部品 | 同上 |
| `ui/viz` | legacy | Canvas2D/WebGL2 Reference Viz | GPUI 側に `ruviform-ui-gpui` の meter/timeaxis/spectrogram 描画が別系統で存在 |
| `ui/binding` | legacy | `rvf.ipc.v1` TS binding | schema は共有だが TS client は WebView frontend 専用 |
| `ui/guitest` | legacy 寄り | 決定的 GUI テスト基盤（fixture corpus 共有） | `src/` は TS 実装（`ui/{binding,core}` へ相対 import・SV vendor）で **保留**、`fixtures/` は Rust/TS 共用正本で **削除禁止**（§5 行別判定） |
| `ui/showcase` | 撤去済み | ショーケース + 検証 fixture（DOM 実装） | D1 `ui/browser-test` と原子的に物理撤去済み。撤去記録は §5 と `evidence/rf465/d1d2-removal-2026-12-05.json` を参照 |
| `ui/browser-test` | 撤去済み | Playwright + 実 Chromium ハーネス（Issue #310） | D2 `ui/showcase` と原子的に物理撤去済み。撤去記録は §5 と `evidence/rf465/d1d2-removal-2026-12-05.json` を参照 |

### 1.4 `poc/`・サンプル

| 資産 | 分類 | 備考 |
| --- | --- | --- |
| `poc/ui` | legacy | WebView 技術選定 PoC（wry+tao・Solid・WebGL2 実測）。ADR `ui-tech-selection-poc` の証拠元。履歴証拠として保持 — Issue 受入条件「歴史的 PoC は保管」により本監査では **例外（保持）**（§5） |
| `poc/plugin-gui` | legacy | Plugin GUI 埋込 PoC（旧 WebView 前提）。同上 **例外（保持）** |
| `crates/ruviform-ui-webview/examples/*` | legacy | `demo_app`/`demo_multi`/`e2e_smoke` は WebView adapter の動作確認用 |
| `crates/ruviform-ui/examples/demo_cli.rs`/`demo_dock.rs` | 現行 | headless 検証であり driver 非依存 |

### 1.5 mise / CI / lockfile / README

| 資産 | 分類 | 内容 |
| --- | --- | --- |
| `mise.toml` `check-ui-webview`/`lint-ui-webview`/`test-ui-webview` | legacy lane | `ruviform-ui-webview --features webview` の検証 lane。CI `ui-verify` が呼ぶ |
| `mise.toml` `install-ui-{core,components,viz,binding,guitest}`/`setup-ui`/`check-ui-headless`/`test-ui-headless`/`check-ui-components`/`test-ui-components`/`build-ui-components`/`check-ui-viz`/`test-ui-viz`/`build-ui-viz`/`check-ui-binding`/`test-ui-binding`/`build-ui-binding`/`check-ui-guitest`/`test-ui-guitest` | legacy lane | 残る 5 package の `ui/*` npm 検証。CI `ui-verify`/`ui-verify-macos` が呼ぶ。showcase/browser-test 専用 task は撤去済み |
| `mise.toml` `test-ui-driver-contract`/`check-ui-driver-boundary`/`test-ui-parity`/`test-ui-native-slot`/`test-ui-component-view`/`test-ui-gpui`/`check-ui-gpui`/`lint-ui-gpui`/`test-ui-consumer-observation` | **現行** | driver-neutral 契約・GPUI driver の検証 lane |
| `mise.toml` `example-ui-webview-e2e` | legacy | WebView E2E 手動 example |
| `mise.toml` `poc-native-dock`/`poc-native-dock-layout` | 現行 | GPUI Native Dock 検証 |
| `.github/workflows/ci.yml` `ui-verify`/`ui-verify-macos` jobs | legacy lane | WebKitGTK 依存導入を含む。browser/showcase step と browser artifact は撤去済みで、job ID・matrix・checkout SHA evidence は維持される。driver-neutral lane（`verify` 内の contract/boundary 呼出）とは別 job |
| `.github/workflows/consumer-verify.yml` の consumer 側 `setup-ui`/`check-ui`/`test-ui`/`build-ui` step | consumer 側 lane | consumer repo の mise task を呼ぶ情報 lane。consumer の WebView UI が残る間は必要 |
| ルート `Cargo.toml` workspace members（`ruviform-ui-webview`） | legacy member | P2 で member 除外判断。現時点では除外しない。`poc/ui`・`poc/plugin-gui` は自前 `[workspace]` と lockfile を持つ独立ワークスペースで root members ではない（§1.4 参照） |
| `Cargo.lock` / `ui/*/package-lock.json` | 追跡継続 | 依存 pin の正本。変更なし |
| `README.md` / `crates/README.md` / `docs/development-environment.md` | 記述の歴史化対象 | WebView UI を現行機能として記述している箇所に legacy 注記を追加（P0） |
| `docs/adr/ui-architecture-webview-hybrid.md`/`ui-tech-selection-poc.md` | 歴史（superseded 済み） | 2026-11-07 に #384 ADR へ supersede 済み。banner あり、追記不要 |
| `docs/specs|designs|test-specs` Issue #310/#311/#312 系 | 歴史化対象 | WebView/DOM 前提の GUI テスト基盤 spec。`rvf.ipc.v1` schema と `ruviform-ui-test` の driver-neutral lane は共有/現行として区別して注記 |

## 2. Consumer repo 棚卸し（読み取りのみ・編集なし）

### 2.1 Synvelis（`G:/repositry/audio-products/synvelis`、2026-12-05 時点の履歴値）

| 資産 | 現状 | 影響 |
| --- | --- | --- |
| `Cargo.toml` + `crates/synvelis-app/Cargo.toml` | `ruviform-ui`（必須）+ optional `ruviform-ui-webview`/`ruviform-ui-gpui`/`ruviform-ui-test`。features `webview`/`native`/`gpui-test`/`uitest`/`real-os-scenario` | WebView/GPUI 両 feature が併存。現行 lock pin は `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`。`ruviform-ui-webview` は Cargo.lock に現存する |
| `crates/synvelis-app/src/bin/synvelis.rs`（feature `webview`） | `SessionConfig`/`WebViewWindowConfig`/`detect_backend`/`run_multi` を使用。`src/assets.rs` も `ruviform_ui_webview::EmbedAssets` を使用 | 旧 WebView bin は現役。SV #232 で撤去予定だが OPEN |
| `crates/synvelis-app/src/bin/synvelis-native.rs`（feature `native`） | `GpuiDriver`/`WindowDriver`/`ViewHost` を組み立てる Native GUI | Native 代替は存在するが、製品受入 SV #114 と Plugin Dock 受入 SV #176 は OPEN |
| `synvelis-workspace` | `WorkspaceManager<H: WindowHandle>`・`HostEvent`・`WindowHandle`・`WindowConfig` を generic に使用 | 旧 `WindowHandle` trait に現役依存 |
| `ui/`（SolidJS frontend） | vendored `@ruviform/ui/{core,components,binding,viz,guitest}` を `sync-ruviform-ui.mjs` で pin SHA から生成。`ui/test/conformance.test.ts` は `@ruviform/ui-guitest` を import | WebView frontend 本体と conformance 利用は現役。`ui/showcase`・`ui/browser-test` は sync PACKAGES/package.json/tsconfig/source import に存在しない |
| mise/CI | `check-app-webview`/`lint-app-webview`/`test-app-webview` と dev/build/run の webview task は残る。`.github/workflows/` に webview job はない | webview lane は local 検証のみ。撤去時は mise と product assets を同時整理する |

### 2.2 AudioLens（`G:/repositry/audio-products/audio-lens`、2026-12-05 時点の履歴値）

| 資産 | 現状 | 影響 |
| --- | --- | --- |
| `Cargo.toml` + `crates/al-gui/Cargo.toml` | `ruviform-ui`/`ruviform-ui-theme`/`ruviform-viz`/optional `ruviform-ui-gpui` は残るが、`ruviform-ui-webview` workspace dep・optional dep・`webview` feature はない | PR #270（2026-11-24 merge）で旧 WebView surface は撤去済み。現行 lock pin は `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` で、lock 内に `ruviform-ui-webview` はない |
| `crates/al-gui/src/bin/al-gui.rs` + `crates/al-gui/assets/` | 両方とも存在しない | 旧 WebView bin/frontend asset は撤去済み |
| `crates/al-gui/src/bin/al-desktop.rs` + `src/desktop.rs` | `GpuiDriver`/`WindowDriver`/`ViewMount` 組立の Native GUI。`desktop.rs` は lifecycle を旧 `HostEvent` 語彙へ正規化する | GPUI が製品経路。旧 `HostEvent` 互換は残るため ruviform 側 API 面はまだ保留 |
| `ui/`（`@audiolens/gui-headless`） | plain TypeScript/DOM-standard + happy-dom tests。`ui/src`/`ui/test` は generated vendor 配下の `@ruviform/ui/{core,components,binding,viz}` を参照。vendor 実体は gitignore 済み生成物で、この checkout には未展開 | headless TS 層は現役であり、`ui/{core,components,binding,viz}` の ruviform 側削除はできない。`ui/showcase`/`ui/browser-test`/`ui/guitest` は sync 対象にも import にもない |
| mise/CI | `check-ui-webview`/`lint-ui-webview`/`test-ui-webview`、`.github/actions/webview-verify`、`webview-verify{,-macos}` jobs は存在しない。GPUI/headless lane は存続 | WebView lane 撤去は完了。AL #189 は OS/consumer 検証が残り OPEN |

### 2.3 consumer 共通の影響まとめ（2026-12-05 時点の履歴値）

| 観点 | 結論 |
| --- | --- |
| pin | AL/SV とも `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`（AL は 25 ruviform packages・webview なし、SV は 36 ruviform packages・webview あり）。この pin は撤去開始時の ruviform `origin/main` `46d2d1a646c73548bc8d131032f49d00cabd91b7` の ancestor で、各 repo 内では単一 pin。両 consumer の pin は現時点で同じ値だが、撤去 PR の merge 後は pin 更新まで main tuple ではない |
| 共通 Adapter 撤去 | Synvelis が `ruviform-ui-webview` optional dep/feature/bin/assets で現役利用するため禁止。AudioLens の参照消失だけでは条件を満たさない |
| `ui/{core,components,viz,binding}` | 両 consumer の vendor/headless TS 参照が残るため保留 |
| `ui/guitest` | Synvelis vendor と conformance test が現役利用。fixtures は ruviform 側共有正本でもあるため削除禁止 |
| `ui/showcase`/`ui/browser-test` | 両 consumer の sync PACKAGES・package 依存・source import に参照なし。2026-12-05 の read-only sweep は両 repo とも exit 1（一致なし）で、ruviform 側では原子的撤去を実施済み |
| 歴史的資産 | `poc/ui`・`poc/plugin-gui` は独立 workspace の歴史的 PoCとして保持。RESULTS.md だけでなくコードも削除しない |

## 3. 移行先の決定（記録）

| 旧面 | 移行先 | 状態 |
| --- | --- | --- |
| `HostEvent`/`HostHandle`/`WindowHandle`/`WindowConfig` | `driver::{WindowDriver,WindowSpec,WindowLifecycle,DriverEvent,WindowCapabilities}`（Issue #386） | 契約確立済み。adapter 実装は webview/gpui/test に存在 |
| `HostEvent::Message(String)` raw IPC | `WindowLifecycle::Action(Intent)`（typed） | WebView adapter が `postMessage` decode を担当 |
| `HostHandle::eval`/`WindowHandle::eval` | なし（driver-neutral に eval 相当なし。必要なら driver-specific extension） | WebView 固有のため撤去候補 |
| `RenderTier::{Dom,Canvas2d,Webgl2}` | GPUI element/canvas 描画 + ViewSpec | WebView 新規 parity 目標にはしない（#455 not-planned） |
| `render::NativeSurfaceHost` | `native_slot`（Issue #388） | 移行済み（README 明記） |
| `bridge`/`detect`/`rvf://` scheme 配信 | WebView adapter 内に封じ込め。driver-neutral 公開面からは外す方向 | P2 判断 |
| `ui/*` TS 資産 | headless 契約意味論は Rust 側（`behavior`/`view`/driver-lab fixture）へ移植済み。TS 実装の存続は consumer frontend の要否次第 | P2 判断 |
| `ui/browser-test`（Playwright） | driver-lab の Fake/GPUI parity fixture（`test-ui-driver-contract`/`test-ui-parity`）が新標準 | 2026-12-05 の D1/D2 slice で撤去済み |

## 4. P1 引き渡し状況と P2 ゲート状態（2026-12-05 現行化）

- **P1（per-repo Issue 管理）: 引き渡し済み**。consumer 側の物理撤去 Owner は AudioLens #189・Synvelis #232（ともに OPEN）であり、ruviform 側は本書と `evidence/rf465/` を引き渡し証跡とする。P0/P1 記録・分類・doc コメント注記は PR #475、consumer Owner 引き渡しは PR #535、現行 main 基準の台帳は PR #616 系で main へ反映済み。
- **採用判定 gate: 解消済み**。#419 は CLOSED — GPUI 後継 ADR は PR #718 で status=accepted・CONDITIONAL 採用。#262/#294/#464/#627 も CLOSED。
- **#532 DComp 制約: CLOSED（2026-11-21）**。class A は方式 A（GPUI fork clip-partition、gpui v0.2.2-rf2）で根治。class C residual は Issue #917/PR #919 で、as-child `WS_EX_LAYERED` 拒否を確定機序どおりの期待値として記録する診断行へ re-scope 済み。2026-12-03 版にあった「honest Fail 固定」という扱いは現行ではない。
- **ruviform 側の検証基盤: 着地済み**。#630/#631 に加え、#388/#389 も CLOSED。virtual-first の実 ABI Test Plugin、実 Window Scenario Runner、NativeSurfaceSlot、Plugin Editor Session は ruviform 側では利用可能。製品意味論の受入は consumer issue へ分離されている。
- **Synvelis の headless PluginDock 基盤: 着地済み**。SV PR #618（headless PluginDock panel）と PR #619（doc chain 登録）は merged。これらは SV #176 の製品受入完了や WebView 撤去ではない。
- **残 gate（P2 実施条件）**: SV #232 の製品側撤去、SV #114/#176 の Native/Plugin Dock 受入、AL #189 の撤去後検証。AL #127 の consumer 追従・回帰も OPEN。AL は PR #270 で webview bin/feature/dep/assets/webview CI を撤去済みだが、SV 側が現役のため共通 Adapter 撤去順序は未達。
- **P2（物理撤去）: D1/D2 のみ実施済み、全体は NotRun**。2026-12-05 の slice で `ui/browser-test`・`ui/showcase`・両者の mise/CI 契約を原子的に撤去した。WebView crate、vendored `ui/{core,components,viz,binding,guitest}`、legacy lane 全体、consumer repo の撤去は行っていない。
- Issue #465 は Open 維持。撤去後も本チェーンは歴史証拠として保持する。

## 5. 行別物理削除判定監査（2026-12-05 再実測）

Issue 本文の判定ルールに照らした行別監査と、その後の D1/D2 撤去結果を記録する。2026-12-05 監査の機械可読証跡は `evidence/rf465/audit-2026-12-05.json`、D1/D2 撤去証跡は `evidence/rf465/d1d2-removal-2026-12-05.json`、判断ログは `evidence/rf465/decision-log.tsv`。

### 5.1 判定ルール（正本）

- 削除可は「**Legacy consumer 利用なし・独立 Oracle PASS・同一 SHA tuple PASS・rollback 可能**」の 4 条件をすべて満たす行だけ。
- 削除順は「**AL #189 / SV #232 の製品 legacy 参照・配布・CI の候補差分を独立計測 → Ruviform 共通 WebView Adapter 削除**」。製品が旧依存を保持したまま共通 Adapter を先に消すことは禁止。
- 判定は「**削除可 / 保留 / 例外（+理由）**」で記録する。

### 5.2 監査手順と観測値

対象 SHA: ruviform `origin/main` = `46d2d1a646c73548bc8d131032f49d00cabd91b7`、AudioLens HEAD = `7e1203765bd9b2f89760f824176c960dc010795d`、Synvelis HEAD = `4b9e28ec5b98591f3e8f72ec367afb81b4e7d4d1`。D1/D2 撤去開始時に再実測した。

(a) **consumer/vendor 参照 grep**（読み取り専用・consumer 変更なし）:

- sync PACKAGES は Synvelis `ui/core,components,binding,viz,guitest`、AudioLens `ui/core,components,binding,viz`。`ui/showcase`・`ui/browser-test` は両 consumer の sync/package/tsconfig/source import に存在しない。docs/evidence の歴史記述は active dependency とみなさない。
- AudioLens は PR #270 により `ruviform-ui-webview` dep/feature、`al-gui` bin、assets、webview mise/CI lane を撤去済み。現行 pin `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`（25 packages）に webview package はない。headless TS は vendored `ui/{components,binding,viz}` を直接 import し、sync は `ui/core` を含む。
- Synvelis は pin `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`（36 packages）で `ruviform-ui-webview` optional dep、`synvelis` bin、`EmbedAssets`、mise webview task、vendored `ui/guitest` を現役保持する。
- 両 consumer の pin は `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` で一致し、ruviform `origin/main` の ancestor。撤去 PR の merge 後は consumer pin 更新まで main tuple ではない。

(b) **fixture 共有監査**:

- `ui/guitest/fixtures` は `crates/ruviform-ui/tests/ipc_conformance.rs:24` が `../../ui/guitest/fixtures` を直接読み、`crates/ruviform-ui-webview/src/scheme.rs:308` が `fixtures/ipc/data.v1.json` を直接読む。`ipc_conformance` は現行 crate `ruviform-ui` の共有契約テストであり、WebView 撤去後も残る側が本 corpus に依存する。
- Synvelis `ui/test/conformance.test.ts` は `@ruviform/ui-guitest` を import する。`ui/guitest` package 本体と fixtures を分けて考える必要がある。
- driver-lab fixture と theme fixture は別 corpus であり、guitest の ipc/binding/scenario corpus を複製していない。

(c) **代替 Oracle（driver-neutral/headless）実在照合**:

- `test-ui-driver-contract`/`test-ui-parity`/`check-ui-driver-boundary`/`test-ui-native-slot`/`test-ui-component-view`/`test-ui-golden`/`test-ui-scenario-contract{,-fake,-gpui}`/`test-ui-consumer-observation`/`test-ui-real-scenario`/`test-ui-offscreen-xvfb`/`test-ui-real-os-scenario`/`test-ui-windowed-uitest`/`test-ui-plugin-dock{,-console,-real,-real-headless,-real-clap,-real-clap-headless}` が mise に存在する。
- CI では `verify`・`ui-gpui-verify{,-macos}`・`ui-gpui-offscreen-verify` が現行 lane を実行する。これらは `ui/browser-test`/`ui/showcase` の削除可否を評価する独立 Oracle として実在するが、consumer 製品受入を代替するものではない。

### 5.3 行別判定結果

| # | 行 | 判定 | 根拠 |
| --- | --- | --- | --- |
| D1 | `ui/browser-test`（package 全体） | **撤去済み** | 2026-12-05 の D1/D2 slice で D2 と原子的に物理撤去。consumer sweep は両 repo exit 1、独立 Oracle 実在、rollback 可を確認し、mise browser/install/chromium task、`setup-ui`、ci.yml `ui-verify`/`ui-verify-macos` の Playwright/cache/test step、ci contract test を同一変更で整理した |
| D2 | `ui/showcase`（package 全体） | **撤去済み** | 2026-12-05 の D1/D2 slice で D1 と原子的に物理撤去。D1 の入力で逆方向依存はなく、未移植の DOM 固有カバレッジは保持契約ではない。mise showcase task と CI step を同一変更で整理した |
| D3 | `crates/ruviform-ui-webview`（crate/feature/deps/examples/mise lanes） | **保留** | Synvelis が optional dep/feature/bin/assets で現役利用。AL は PR #270 で参照撤去済みだが、SV #232・SV #114/#176 の受入が残る |
| D4 | `ui/core`・`ui/components`・`ui/viz`・`ui/binding` | **保留** | AL/SV の vendor 対象であり、consumer の headless/frontend が現役利用。consumer 側参照と vendor 解消が先 |
| D5 | `ui/guitest`（`src/` TS 実装 + package） | **保留** | SV vendor と `ui/test/conformance.test.ts` が現役利用。fixtures は D8 で別判定 |
| D6 | `crates/ruviform-ui` 旧 API 面 | **保留** | SV host/workspace、AL desktop.rs、ruviform-ui-test、crate tests が現役利用。consumer・テスト基盤の両方が依存 |
| D7 | legacy `ui-*` mise lanes / `ui-verify` CI / consumer-verify consumer tasks | **保留** | vendored package と WebView adapter の現行検証に使用。D1/D2 分の mise lane・CI step・`ci-yml-contract.test.mjs` 契約は撤去 slice で整理済み。残る lane/job 自体の撤去は保留 |
| D8 | `ui/guitest/fixtures` | **例外（削除禁止）** | `rvf.ipc.v1`/`rvf://data` の共用正本 corpus。現行 `ruviform-ui` `ipc_conformance` が直接依存。移転と参照書換え完了まで一切削除しない |
| D9 | `poc/ui`・`poc/plugin-gui` | **例外（保持）** | 歴史的 PoC。独立 `[workspace]` で root members 外。Issue 受入条件の保管方針に従い、RESULTS.md だけでなくコードも保持する |
| D10 | AL 側行（Owner AL #189） | **保留（consumer repo・部分的に撤去済み）** | webview dep/feature/bin/assets/CI は PR #270 で撤去済み。AL #189 は OS/consumer 検証が残り OPEN。`ui/` headless TS と vendored `ui/{core,components,binding,viz}` は現役 |
| D11 | SV 側行（Owner SV #232） | **保留（consumer repo）** | `ruviform-ui-webview` dep/feature/bin/frontend/vendor/guitest が現役。SV #232/#114/#176 は OPEN。SV #618/#619 は headless PluginDock 基盤の着地であり、WebView surface の撤去ではない |

### 5.4 判定上の注意（次 slice への引き渡し）

- **tuple の現状態**: 撤去開始時の AL/SV pin はともに `8ed7cd7d` で一致する。撤去 PR の merge 後は、両 consumer をその main SHA へ更新するまで単一 tuple 前提の検証は使えない。
- **D1/D2 の実施記録**: 2 行は 1 PR で原子的に撤去し、mise lane・CI step・contract test を同一変更で整理した。部分撤去は `ui/showcase/dist` 参照と deps ポリシを壊すため採用しなかった。
- **D8 の移転**: 移転先候補は `crates/ruviform-ui-test/fixtures/` または `crates/ruviform-ui` 直下。Rust 2 箇所・`ui/guitest` TS lane・SV vendor 対応が済むまで削除しない。
- **PoC の扱い**: `poc/ui`・`poc/plugin-gui` は「コードは削除、文書だけ保持」ではなく、歴史的 PoC としてディレクトリごと保持する。再評価が必要なら別 ADR/Issue で行う。
- **#532 class C の扱い**: class C residual は #917 で期待拒否診断へ re-scope 済みであり、D1/D2 の削除可否を直接否定しない。consumer Native/Plugin Dock 受入は SV #114/#176・AL #127/#189 で個別に判定する。
- **検証の意味**: D1/D2 の物理撤去は leaf package と CI/mise 契約の整合を検証するものであり、WebView crate retirement や consumer 製品受入を完了扱いにしない。

## 6. 2026-12-09 非破壊再監査（履歴 — 現行正本は §7）

本節は 2026-12-09 に現行 main と両 consumer checkout を read-only で
再監査した最新値である。物理削除、feature 無効化、consumer 変更、CI
変更は行っていない。機械可読証跡は
`evidence/rf465/audit-2026-12-09.json`、台帳正本は
`evidence/rf465/inventory.json`。

### 6.1 対象 SHA と consumer pin

| repo | checkout SHA | 状態 |
| --- | --- | --- |
| ruviform | `627b2929406210d21d3c0100b5377cf939f08130` | origin/main HEAD（2026-12-08T11:47:29+09:00） |
| audio-lens | `0dd5d1b4b8e480d790c099fbb7c3345c8ee93d8d` | origin/main HEAD・clean・read-only |
| synvelis | `ec6aca347475669b50b49dbf35e3b31af9c33a19` | origin/main HEAD・clean・read-only |

| consumer | ruviform pin | ruviform package | `ruviform-ui-webview` | 関係 |
| --- | --- | --- | --- | --- |
| audio-lens | `3fcdc3ed2f6cc7a88cb4614ac769dac3044d4c3d` | 25 | 0 件 | ruviform HEAD の ancestor（30 commits behind）。SV pin の ancestor |
| synvelis | `437aaa8ab81a23c92915573dcd56c50fbb817899` | 36 | 1 件 | ruviform HEAD の ancestor（28 commits behind）。AL pin の descendant |

両 pin は D1/D2 撤去 commit `16844674` を含むが、AL/SV で分岐しており
同一 SHA tuple ではない。共通 WebView adapter 撤去の前提となる
「両 Consumer の参照消失」と「同一 tuple 検証」は未達である。

### 6.2 残存 WebView 固有資産（撤去候補・暫定維持）

| repo | 残存資産 | 現行判定 |
| --- | --- | --- |
| ruviform | `crates/ruviform-ui-webview`、optional deps `wry/tao/http/dpi/rust-embed`、feature `webview`、examples、`check/lint/test-ui-webview`、`example-ui-webview-e2e`、`ui-verify`/`ui-verify-macos` 内の webview lane | **保留**。Synvelis が現役利用。AL 撤去済みだけでは共通 adapter 撤去条件を満たさない |
| ruviform | `ui/{core,components,viz,binding,guitest/src}` と対応 npm/mise/CI lane | **保留**。AL/SV の vendor/headless/frontend が現役利用 |
| ruviform | 旧 `ruviform-ui` API 面（`HostEvent`/`HostHandle`/`WindowHandle`/`WindowConfig`/DOM 系 `RenderTier`/`bridge`/`detect`） | **保留**。AL `desktop.rs`、SV workspace/host、ruviform-ui-test、crate tests が現役利用 |
| ruviform | `ui/showcase`・`ui/browser-test` | **撤去済み**。2026-12-05 の原子撤去を現行 main で再確認。3 repo の active reference sweep は exit 1 |
| audio-lens | `ruviform-ui-webview` dep/feature、`al-gui` bin、assets、webview mise/CI lane | **撤去済み**。現行 checkout/Cargo.lock に実体なし。AL #189/#127 の検証は OPEN |
| synvelis | `ruviform-ui-webview` optional dep、feature `webview`、bin `synvelis`、`assets.rs`/`EmbedAssets`、SolidJS `ui/`、vendor `ui/{core,components,binding,viz,guitest}`、mise webview lane | **保留（現役）**。SV #232/#114/#176 は OPEN。GitHub workflows には webview 参照がないが、`ui-verify`/`ui-verify-macos` の frontend headless TS lane は残る |

### 6.3 誤削除禁止の保護対象

| 資産 | 保護理由 |
| --- | --- |
| `rvf.ipc.v1` schema（`crates/ruviform-ui/src/ipc.rs`）と `ui/guitest/fixtures` | Driver-neutral `WindowLifecycle::Action(Intent)`、GPUI/windowed IO、ui-test、consumer が共有する wire/schema/corpus。WebView 専用ではない |
| `crates/ruviform-ui/src/{driver,view,behavior,dock,native_slot,service,runtime}` | Driver-neutral/GPUI 移行先の正本。legacy API 撤去時も残る |
| `crates/ruviform-ui-gpui`・`crates/ruviform-ui-test`・Semantic/headless Scenario・`rvf.uitest.v1`・golden/windowed/real-scenario lanes | Fake/GPUI/headless/実 Window 検証の共通契約。WebView parity 資産ではない |
| `crates/ruviform-viz` | driver/DOM 非依存の独立可視化プリミティブ。`ui/viz` の Canvas/WebGL renderer と混同しない |
| `crates/ruviform-cli-sample`、AudioLens `al-cli`、Synvelis `synvelis-cli` | headless/CLI 経路。GUI/WebView 依存なしの製品・基盤機能 |
| AudioLens `al-desktop`/GPUI lanes、Synvelis `synvelis-native`/`syn-ctl`/`uitest` | 代替 Native/GPUI と external-control seam。撤去対象ではない |
| Synvelis `pc_c4_webview_composition.rs`、`build.rs`、`tools/check-ruviform-rev.mjs` | 名前に webview を含む・関連するだけで削除しない。composition 契約試験と単一 revision guard は保護対象 |
| `poc/ui`・`poc/plugin-gui`・歴史 docs/evidence | Issue の保管方針による例外。独立 workspace の歴史的 PoC はコードごと保持 |

### 6.4 行別判定の現行値

| 行 | 判定 | 2026-12-09 の根拠 |
| --- | --- | --- |
| D1/D2 `ui/browser-test`/`ui/showcase` | 撤去済み | 現行 main で absent。active reference は 3 repo とも exit 1 |
| D3 `crates/ruviform-ui-webview` | 保留 | SV が dep/feature/bin/assets で現役。SV #232/#114/#176・AL #189/#127 OPEN |
| D4 `ui/core`/`components`/`viz`/`binding` | 保留 | AL/SV vendor 対象。AL vendor は gitignore 生成物で checkout に未展開だが sync 契約と source import は現役 |
| D5 `ui/guitest/src` | 保留 | SV vendor と conformance test が現役 |
| D6 旧 `ruviform-ui` API 面 | 保留 | AL/SV/ruviform-ui-test/crate tests が現役 |
| D7 legacy mise/CI/consumer-verify lane | 保留 | vendored package と WebView adapter の現行検証に使用。browser/showcase 専用分のみ撤去済み |
| D8 `ui/guitest/fixtures` | 例外（削除禁止） | `ipc_conformance.rs` と WebView scheme test が直接読む共用正本 |
| D9 `poc/ui`/`poc/plugin-gui` | 例外（保持） | 歴史的 PoC としてコードごと保持 |
| D10 AL legacy surface | 保留（surface 撤去済み） | dep/feature/bin/assets/CI は不在。検証 issue は OPEN。headless TS vendor は現役 |
| D11 SV legacy surface | 保留（現役） | dep/feature/bin/frontend/vendor/guitest が現役 |

`crates/ruviform-ui-webview` README/lib.rs には legacy/preview 注記が
既に存在する。lib.rs の consumer 例は AL 撤去以前の記述を残すが、
本 audit ではコード注記を変更せず、現行状態を台帳側で正本化した。

## 7. 2026-12-11 非破壊再監査（履歴 — 現行正本は §8）

本節は 2026-12-11 に現行 main と両 consumer origin/main を
read-only で再監査した最新値である。物理削除、feature 無効化、
consumer 変更、CI 変更は行っていない。機械可読証跡は
`evidence/rf465/audit-2026-12-11.json`、台帳正本は
`evidence/rf465/inventory.json`。

### 7.1 対象 SHA と consumer pin

| repo | 監査対象 SHA | 状態 |
| --- | --- | --- |
| ruviform | `a06f0c0c026c3be08275b460540e0a5898f0426d` | origin/main HEAD。audit worktree はこの SHA から開始 |
| audio-lens | `69ead2ea3f91011dfbfafb583e18dce0ec222eb6` | origin/main HEAD を git object 経由で監査。local checkout `7453e9c0` は 11 commits behind（clean） |
| synvelis | `2f86aba4da033f96dc5ccc1195beff18801640d3` | origin/main HEAD を git object 経由で監査。local checkout `6b06a95d` は 13 commits behind（clean） |

両 consumer の local checkout は clean だが origin/main より
behind であり、webview 関連面（bin/assets/uitest/ui//Cargo.toml
feature/mise/CI）に HEAD..origin/main の差分はない。差分は
Cargo.lock pin と無関係 file のみ（AL: formal-verification 系、
SV: `ruviform-midi-device` test-only 追加と TIM-02/param-notice 系）。

| consumer | ruviform pin（origin/main / checkout） | ruviform package | `ruviform-ui-webview` | 関係 |
| --- | --- | --- | --- | --- |
| audio-lens | `41b54ecc…` / `b2526842…` | 25 | 0 件 | 両 pin とも ruviform HEAD の ancestor。checkout pin は origin/main pin の ancestor |
| synvelis | `41b54ecc…` / `b2526842…` | 37（checkout 36。+`ruviform-midi-device` は origin/main の TIM-02 test-only） | 1 件 | 同上。AL/SV で pin が**再収束**し同一 tuple 状態 |

2026-12-09 の pin 分岐（AL `3fcdc3ed` / SV `437aaa8a`）から、両
consumer が同一 pin へ収束した。ただし SV の webview 参照は残る
ため、共通 WebView adapter 撤去の前提となる「両 Consumer の参照
消失」は未達である。

### 7.2 残存 WebView 固有資産（撤去候補・暫定維持）

§6.2 と同一構造で、2026-12-11 の実測でも分類は不変。

| repo | 残存資産 | 現行判定 |
| --- | --- | --- |
| ruviform | `crates/ruviform-ui-webview`、optional deps `wry/tao/http/dpi/rust-embed`、feature `webview`、examples、`check/lint/test-ui-webview`、`example-ui-webview-e2e`、`ui-verify`/`ui-verify-macos` 内の webview lane | **保留**。Synvelis が両 pin で現役利用。AL #189 close と AL #127 OPEN だけでは共通 adapter 撤去条件を満たさない |
| ruviform | `ui/{core,components,viz,binding,guitest/src}` と対応 npm/mise/CI lane | **保留**。AL/SV の vendor/headless/frontend が現役利用 |
| ruviform | 旧 `ruviform-ui` API 面（`HostEvent`/`HostHandle`/`WindowHandle`/`WindowConfig`/DOM 系 `RenderTier`/`bridge`/`detect`） | **保留**。AL `desktop.rs`、SV workspace/host、ruviform-ui-test、crate tests が現役利用。627b2929→a06f0c0c の差分は driver-neutral 側（`behavior.rs`/`view.rs` 追加）のみ |
| ruviform | `ui/showcase`・`ui/browser-test` | **撤去済み**。2026-12-05 の原子撤去を現行 main で再確認。active reference sweep は exit 1 |
| audio-lens | `ruviform-ui-webview` dep/feature、`al-gui` bin、assets、webview mise/CI lane | **撤去済み**。origin/main に実体なし。**AL #189 は 2026-12-09T13:42:47Z に COMPLETED close**（前回 audit 生成後の変化）。AL #127 は OPEN |
| synvelis | `ruviform-ui-webview` optional dep、feature `webview`、bin `synvelis`、`assets.rs`/`EmbedAssets`、SolidJS `ui/`、vendor `ui/{core,components,binding,viz,guitest}`、mise webview lane | **保留（現役）**。SV #232/#114/#176 は OPEN。GitHub workflows には webview 参照がないが、`ui-verify`/`ui-verify-macos` の frontend headless TS lane は残る |

### 7.3 誤削除禁止の保護対象

§6.3 と同一集合を維持し、以下を追加確認した。

| 資産 | 保護理由 |
| --- | --- |
| `rvf.ipc.v1` schema（`crates/ruviform-ui/src/ipc.rs`）と `ui/guitest/fixtures` | Driver-neutral `WindowLifecycle::Action(Intent)`、GPUI/windowed IO、ui-test、consumer が共有する wire/schema/corpus。WebView 専用ではない |
| `crates/ruviform-ui/src/{driver,view,behavior,dock,native_slot,service,runtime}` | Driver-neutral/GPUI 移行先の正本。legacy API 撤去時も残る。627b2929→a06f0c0c で `behavior.rs`/`view.rs` に契約追加あり（拡張中） |
| `crates/ruviform-ui-gpui`・`crates/ruviform-ui-test`・Semantic/headless Scenario・`rvf.uitest.v1`・golden/windowed/real-scenario lanes・`painted_bounds`（#1245/#1248）・plugin-dock lanes | Fake/GPUI/headless/実 Window 検証の共通契約。WebView parity 資産ではない |
| `crates/ruviform-viz` | driver/DOM 非依存の独立可視化プリミティブ。`ui/viz` の Canvas/WebGL renderer と混同しない |
| `crates/ruviform-cli-sample`、AudioLens `al-cli`、Synvelis `synvelis-cli` | headless/CLI 経路。GUI/WebView 依存なしの製品・基盤機能 |
| AudioLens `al-desktop`/GPUI lanes、Synvelis `synvelis-native`/`syn-ctl`/`uitest` | 代替 Native/GPUI と external-control seam。撤去対象ではない |
| Synvelis `pc_c4_webview_composition.rs`、`build.rs`、`tools/check-ruviform-rev.mjs` | 名前に webview を含む・関連するだけで削除しない。composition 契約試験と単一 revision guard は保護対象 |
| Synvelis `ruviform-midi-device`（TIM-02 OS-endpoint lane の test-only dep、sv#126） | production composition は backend-agnostic のまま。WebView 撤去対象ではない |
| `poc/ui`・`poc/plugin-gui`・歴史 docs/evidence | Issue の保管方針による例外。独立 workspace の歴史的 PoC はコードごと保持 |

### 7.4 行別判定の現行値

| 行 | 判定 | 2026-12-11 の根拠 |
| --- | --- | --- |
| D1/D2 `ui/browser-test`/`ui/showcase` | 撤去済み | 現行 main で absent。active reference は exit 1 |
| D3 `crates/ruviform-ui-webview` | 保留 | SV が両 pin で dep/feature/bin/assets 現役。SV #232/#114/#176 OPEN。AL #189 close・AL #127 OPEN では条件未達 |
| D4 `ui/core`/`components`/`viz`/`binding` | 保留 | AL/SV vendor 対象（AL sync 4 package、SV sync 5 package）で現役 |
| D5 `ui/guitest/src` | 保留 | SV vendor（PACKAGES に `ui/guitest` 含む）と conformance test が現役 |
| D6 旧 `ruviform-ui` API 面 | 保留 | AL/SV/ruviform-ui-test/crate tests が現役。旧 API 面の縮小なし |
| D7 legacy mise/CI/consumer-verify lane | 保留 | vendored package と WebView adapter の現行検証に使用。consumer-verify.yml の差分は obs-cases ingest で webview lane 非関連 |
| D8 `ui/guitest/fixtures` | 例外（削除禁止） | `ipc_conformance.rs`・`scheme.rs`・`Cargo.toml` が直接読む共用正本 |
| D9 `poc/ui`/`poc/plugin-gui` | 例外（保持） | 歴史的 PoC としてコードごと保持 |
| D10 AL legacy surface | 保留（surface 撤去済み・owner CLOSED） | dep/feature/bin/assets/CI は不在。AL #189 COMPLETED close、AL #127 OPEN。headless TS vendor は現役 |
| D11 SV legacy surface | 保留（現役） | dep/feature/bin/frontend/vendor/guitest が origin/main pin 41b54ecc で現役 |

### 7.5 Issue 状態の変化（2026-12-09 audit 以降）

- **AL #189: OPEN → CLOSED（COMPLETED 2026-12-09T13:42:47Z）**。
  AL 側の webview surface 撤去は完了扱い。残存する `ui/` headless
  TS layer の存続判断は AL#127 回帰範囲と RF#465 P2 で追跡する。
- **SV #618/#619: Issue 記録を修正 — 実体は MERGED PR**
  （headless PluginDock panel / doc chain 登録）。
- **SV #230: CLOSED**（check-ruviform-rev 統治機構）。
- RF #419/#262/#388/#389/#532/#294/#464/#630/#631、SV #232/#114/#176、
  AL #127 の状態は不変。

### 7.6 コード注記の修正

`crates/ruviform-ui-webview/src/lib.rs` の legacy/preview 注記に
あった consumer 例（`AudioLens` `al-gui` webview feature）は AL
PR #270 による撤去後の stale 記述だったため、本 slice で現行値
（現行 consumer は Synvelis `synvelis` webview bin のみ）へ修正
した。doc comment のみの変更で、feature・依存・API は不変。

## 8. 2026-12-12 非破壊再監査 + P2 slice consumer 依存マトリクス（現行正本）

本節は Issue #465 P2 RF 側 slice として 2026-12-12 に現行 main と
両 consumer origin/main を read-only で再監査した最新値である。
物理削除、feature 無効化、consumer 変更、CI 変更は行っていない。
機械可読証跡は `evidence/rf465/audit-2026-12-12.json`、台帳正本は
`evidence/rf465/inventory.json`。

### 8.1 対象 SHA と consumer pin

| repo | 監査対象 SHA | 状態 |
| --- | --- | --- |
| ruviform | `1b68a19772a3a8a335111254d37f2aae129ef95c` | origin/main HEAD。audit worktree はこの SHA から開始（branch を `git reset --hard origin/main` で最新化） |
| audio-lens | `4283aa75cf672ee84c0f90cbd759ec753781a0e4` | origin/main HEAD を git object 経由で監査。local checkout も同一 SHA（tracked 面 clean） |
| synvelis | `20ae9f0379348cf5c388a499b6fcfacba48b66e0` | origin/main HEAD を git object 経由で監査。local checkout `6b06a95d` は 83 commits behind（clean） |

consumer lock pin は 2026-12-12 の再監査で**再び分岐**した。

| consumer | ruviform pin（origin/main / checkout） | ruviform package | `ruviform-ui-webview` | 関係 |
| --- | --- | --- | --- | --- |
| audio-lens | `41b54ecc…` / `41b54ecc…` | 25 | 0 件 | 両 pin 同一。ruviform HEAD の ancestor で D1/D2 撤去 commit `16844674` を含む |
| synvelis | `52c99529…` / `b2526842…` | 37（checkout 36。+`ruviform-midi-device` は origin/main の TIM-02 test-only） | 1 件 | 両 pin とも ruviform HEAD の ancestor。origin/main pin は PR #1264 merge の `52c99529` へ前進 |

2026-12-11 の再収束（両者 `41b54ecc`）から、SV origin/main のみ
`52c99529` へ前進し AL は `41b54ecc` に留まる分岐状態へ戻った。
SV の webview 参照は両 pin で現役のため、共通 WebView adapter
撤去の前提となる「両 Consumer の参照消失」は未達である。

### 8.2 Synvelis の webview 使用 API（P2 slice の技術的依存の確定）

`git show origin/main:<path>` で SV origin/main `20ae9f03` の
使用面を API 単位で確定した。機械可読記録は
`audit-2026-12-12.json` の `synvelis_webview_api_usage`。

| 面 | 内容 |
| --- | --- |
| feature | `synvelis-app` feature `webview` = `dep:ruviform-ui-webview` + `ruviform-ui-webview/webview` + `dep:rust-embed`（非 default） |
| bin | `[[bin]] synvelis`（`src/bin/synvelis.rs`、`required-features = ["webview"]`） |
| 使用 item | `ruviform_ui_webview::EmbedAssets`（`crates/synvelis-app/src/assets.rs` — `UiAssets` rust-embed を `shared()` で `AssetSource` 化）、`{SessionConfig, WebViewWindowConfig, detect_backend, run_multi}`（`src/bin/synvelis.rs`） |
| 未使用公開 item | `webview_available` / `backend_name` / `version` は SV 未使用だが crate 公開 API の一部として crate と共に存続（個別 trim は行わない） |
| `ruviform_ui` 旧 API | SV は `BackendReport`/`BackendState`/`DataRegistry`/`LogicalSize`/`WindowSpec`/`WindowDriver`/`WindowId`/`WindowLifecycle`/`HostEvent`/`ipc::*`/`behavior::*`/`dock::*`/`view::*`/`native_slot::*`/`driver::*` を現役利用 |
| `ruviform_ui` bridge | `BRIDGE_JS`/`dispatch_script` の consumer 参照は 0 件 — `ruviform-ui-webview` crate 内部のみが使用（crate 撤去時の同時整理候補） |

### 8.3 残存 WebView 固有資産（撤去候補・暫定維持）

§7.2 と同一構造で、2026-12-12 の実測でも分類は不変。

| repo | 残存資産 | 現行判定 |
| --- | --- | --- |
| ruviform | `crates/ruviform-ui-webview`、optional deps `wry/tao/http/dpi/rust-embed`、feature `webview`、examples、`check/lint/test-ui-webview`、`example-ui-webview-e2e`、`ui-verify`/`ui-verify-macos` 内の webview lane | **保留**。Synvelis が両 pin で現役利用（§8.2 の API 使用面）。examples は live crate の唯一の real-window 検証面のため crate と一体で保持 |
| ruviform | `ui/{core,components,viz,binding,guitest/src}` と対応 npm/mise/CI lane | **保留**。AL/SV の vendor/headless/frontend が現役利用 |
| ruviform | 旧 `ruviform-ui` API 面（`HostEvent`/`HostHandle`/`WindowHandle`/`WindowConfig`/DOM 系 `RenderTier`/`bridge`/`detect`） | **保留**。SV workspace/host/bin、AL `desktop.rs`、ruviform-ui-test、crate tests が現役利用。a06f0c0c→1b68a197 の差分は driver-neutral 面に変更なし |
| ruviform | `ui/showcase`・`ui/browser-test` | **撤去済み**。2026-12-05 の原子撤去を現行 main で再確認。active reference sweep は exit 1 |
| audio-lens | `ruviform-ui-webview` dep/feature、`al-gui` bin、assets、webview mise/CI lane | **撤去済み**。origin/main に実体なし。AL #189 は 2026-12-09T13:42:47Z に COMPLETED close。AL #127 は OPEN |
| synvelis | `ruviform-ui-webview` optional dep、feature `webview`、bin `synvelis`、`assets.rs`/`EmbedAssets`、SolidJS `ui/`、vendor `ui/{core,components,binding,viz,guitest}`、mise webview lane | **保留（現役）**。SV #232/#114/#176 は OPEN。GitHub workflows には webview 参照がないが、`ui-verify`/`ui-verify-macos` の frontend headless TS lane は残る |

### 8.4 consumer 未参照の安全な撤去対象と破壊的撤去対象

本 slice の再棚卸しで、**AL/SV 双方から一切参照されない
WebView 専用資産（dead bin・未使用 feature・不要 CI leg・
packaging 設定）は検出されなかった**。`ui-verify`/`ui-verify-macos`
CI legs、`check/lint/test-ui-webview` mise tasks、
`example-ui-webview-e2e` はすべて SV の webview lane が直接または
間接に依存する（SV `bin/synvelis` は `webview` feature 経由で
crate を使用し、examples の `e2e_smoke` は real-window 検証面）。
`ci/metrics` の webview-verify job-name pattern は consumer CI
classifier の forward-compatible 設定として保持する。

残存する破壊的撤去対象は `audit-2026-12-12.json` の
`destructive_removal_candidates` に機械可読で記録し、Issue #465
コメントと後続 Issue 分離の判断材料とする。主な対象:

- `crates/ruviform-ui-webview` 全体（SV §8.2 の技術的依存）
- webview feature 依存の workspace/mise/CI 構成
  （`check/lint/test-ui-webview`、`example-ui-webview-e2e`、
  `ui-verify`/`ui-verify-macos` jobs 内の webview steps）
- vendored `ui/{core,components,viz,binding,guitest}` の
  consumer vendor 対象（AL/SV 双方が現役参照）
- `crates/ruviform-ui` 旧 API 面のうち bridge（`BRIDGE_JS`/
  `dispatch_script`）は consumer 参照 0 件で crate 撤去時の
  同時整理候補。その他の旧 API 面は SV/AL/ruviform-ui-test が
  現役利用するため個別撤去は行わない

いずれも consumer 移行（SV #232 の webview 撤去 + Native/Plugin Dock
受入 SV #114/#176、AL #127 回帰完了）が技術的前提であり、本 slice
では実施しない。

### 8.5 誤削除禁止の保護対象

§7.3 と同一集合を維持し、以下を再確認した。

| 資産 | 保護理由 |
| --- | --- |
| `rvf.ipc.v1` schema（`crates/ruviform-ui/src/ipc.rs`）と `ui/guitest/fixtures` | Driver-neutral `WindowLifecycle::Action(Intent)`、GPUI/windowed IO、ui-test、consumer が共有する wire/schema/corpus。WebView 専用ではない |
| `crates/ruviform-ui/src/{driver,view,behavior,dock,native_slot,service,runtime}` | Driver-neutral/GPUI 移行先の正本。legacy API 撤去時も残る |
| `crates/ruviform-ui-gpui`・`crates/ruviform-ui-test`・Semantic/headless Scenario・`rvf.uitest.v1`・golden/windowed/real-scenario lanes・plugin-dock lanes | Fake/GPUI/headless/実 Window 検証の共通契約。WebView parity 資産ではない |
| `crates/ruviform-viz`・`ruviform-ui-theme`・`ruviform-cli-sample` | driver/DOM 非依存の独立資産・headless CLI。`ui/viz` の Canvas/WebGL renderer と混同しない |
| AudioLens `al-desktop`/GPUI lanes、Synvelis `synvelis-native`/`syn-ctl`/`uitest` | 代替 Native/GPUI と external-control seam。撤去対象ではない |
| Synvelis `pc_c4_webview_composition.rs`、`build.rs`、`tools/check-ruviform-rev.mjs` | 名前に webview を含む・関連するだけで削除しない。composition 契約試験と単一 revision guard は保護対象 |
| Synvelis `ruviform-midi-device`（TIM-02 OS-endpoint lane の test-only dep） | production composition は backend-agnostic のまま。WebView 撤去対象ではない |
| `poc/ui`・`poc/plugin-gui`・歴史 docs/evidence | Issue の保管方針による例外。独立 workspace の歴史的 PoC はコードごと保持 |

### 8.6 行別判定の現行値

| 行 | 判定 | 2026-12-12 の根拠 |
| --- | --- | --- |
| D1/D2 `ui/browser-test`/`ui/showcase` | 撤去済み | 現行 main で absent。active reference は exit 1 |
| D3 `crates/ruviform-ui-webview` | 保留 | SV が両 pin で dep/feature/bin/assets 現役（§8.2）。SV #232/#114/#176 OPEN。AL #189 close・AL #127 OPEN では条件未達 |
| D4 `ui/core`/`components`/`viz`/`binding` | 保留 | AL/SV vendor 対象（AL sync 4 package、SV sync 5 package に guitest を含む）で現役 |
| D5 `ui/guitest/src` | 保留 | SV vendor（PACKAGES に `ui/guitest` 含む）と conformance test が現役。AL は vendor 対象外 |
| D6 旧 `ruviform-ui` API 面 | 保留 | SV host/workspace・bin、AL `desktop.rs`、ruviform-ui-test、crate tests が現役利用。a06f0c0c→1b68a197 の差分は webview 面に変更なし |
| D7 legacy mise/CI/consumer-verify lane | 保留 | vendored package と WebView adapter の現行検証に使用。browser/showcase 専用分のみ撤去済み |
| D8 `ui/guitest/fixtures` | 例外（削除禁止） | `ipc_conformance.rs`・`scheme.rs`・`Cargo.toml` が直接読む共用正本 |
| D9 `poc/ui`/`poc/plugin-gui` | 例外（保持） | 歴史的 PoC としてコードごと保持 |
| D10 AL legacy surface | 保留（surface 撤去済み・owner CLOSED） | dep/feature/bin/assets/CI は不在。AL #189 COMPLETED close、AL #127 OPEN。headless TS vendor は現役 |
| D11 SV legacy surface | 保留（現役） | dep/feature/bin/frontend/vendor/guitest が origin/main pin 52c99529 / checkout b2526842 で現役 |

### 8.7 Issue 状態の変化（2026-12-11 audit 以降）

- consumer pin: AL/SV の再収束（両者 `41b54ecc`）から**再分岐**
  （AL `41b54ecc` / SV origin/main `52c99529`・checkout `b2526842`）。
- RF #465・#419/#262/#388/#389/#532/#294/#464/#630/#631、
  SV #232/#114/#176、AL #127 の状態は不変。
- SV origin/main は `2f86aba4`→`20ae9f03`（70 commits）へ進行したが、
  差分は Cargo.lock pin 前進・TIM-03 test・mise/formal 系で
  webview 使用面に変更なし。
- ruviform main は `a06f0c0c`→`1b68a197` へ進行（前回 slice の
  merge を含む）。`crates/ruviform-ui-webview` の変更は前回 slice の
  doc comment 修正のみで機能・依存・API は不変、`ui/*`・`poc/*`・
  driver-neutral crate 群に変更なし。残りの差分は plugin/audio 系の
  実装と evidence/docs。

### 8.8 本 slice の実施内容と非実施内容

- 実施: 台帳・evidence・doc chain の 2026-12-12 現行化、SV webview
  使用 API の機械可読記録（`synvelis_webview_api_usage`）、
  破壊的撤去対象一覧（`destructive_removal_candidates`）の追加、
  Issue #465 への残存撤去対象コメント。
- 非実施: 物理削除・feature 無効化・consumer 変更・CI 変更。
  consumer 未参照の安全な撤去対象は検出されなかったため、
  本 slice のコード変更は 0 件である。
