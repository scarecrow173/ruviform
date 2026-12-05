---
id: "DISC-PZXzzHRXfnvatIchgHgLEJ"
type: "discovery"
status: "resolved"
title: "Issue #465 Legacy WebView 基盤の棚卸し — 撤去対象・移行先・consumer 影響"
created: "2026-11-10"
updated: "2026-12-05"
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
    - "crates/ruviform-ui/src/bridge.rs"
    - "crates/ruviform-ui/src/detect.rs"
    - "crates/ruviform-ui-webview/src/lib.rs"
    - "crates/ruviform-ui-gpui/src/lib.rs"
    - "mise.toml"
    - ".github/workflows/ci.yml"
    - ".github/workflows/consumer-verify.yml"
    - "evidence/rf465/inventory.json"
    - "evidence/rf465/README.md"
    - "evidence/rf465/audit-2026-12-05.json"
    - "evidence/rf465/d1d2-removal-2026-12-05.json"
  defers: []
  deferred-by: []
---

# Issue #465 Legacy WebView 基盤の棚卸し

Issue #465 P0/P1 の調査成果物。旧 WebView-first GUI 基盤の全構成要素を
「現行使用 / legacy 保持 / 撤去候補」に分類し、driver-neutral 側の
移行先と consumer 影響を記録する。**本書は棚卸しの記録であり、共通 WebView adapter や consumer 依存資産の
物理撤去（P2）は両 consumer の legacy 参照・配布・CI 撤去（AL #189 /
SV #232）と Native 受入を gate とする別 PR の判断事項である**。#419 GPUI 採用
判定は 2026-11-16 に CONDITIONAL 採用（#384 ADR status=accepted、
PR #718）として決裁済み、#532 DComp 制約も 2026-11-21 に close 済み
（§4 参照）のため、採用判定 gate 自体は解消している。#532 の
class C residual も #917 で確定機序の期待拒否診断へ再定義済みであり、
残る gate は製品側撤去と consumer 側の Native/Plugin Dock 受入である。
D1 `ui/browser-test` と D2 `ui/showcase` の撤去は実施済みだが、P2 全体は引き続き NotRun。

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

### 2.1 Synvelis（`G:/repositry/audio-products/synvelis`、2026-12-05 再実測）

| 資産 | 現状 | 影響 |
| --- | --- | --- |
| `Cargo.toml` + `crates/synvelis-app/Cargo.toml` | `ruviform-ui`（必須）+ optional `ruviform-ui-webview`/`ruviform-ui-gpui`/`ruviform-ui-test`。features `webview`/`native`/`gpui-test`/`uitest`/`real-os-scenario` | WebView/GPUI 両 feature が併存。現行 lock pin は `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`。`ruviform-ui-webview` は Cargo.lock に現存する |
| `crates/synvelis-app/src/bin/synvelis.rs`（feature `webview`） | `SessionConfig`/`WebViewWindowConfig`/`detect_backend`/`run_multi` を使用。`src/assets.rs` も `ruviform_ui_webview::EmbedAssets` を使用 | 旧 WebView bin は現役。SV #232 で撤去予定だが OPEN |
| `crates/synvelis-app/src/bin/synvelis-native.rs`（feature `native`） | `GpuiDriver`/`WindowDriver`/`ViewHost` を組み立てる Native GUI | Native 代替は存在するが、製品受入 SV #114 と Plugin Dock 受入 SV #176 は OPEN |
| `synvelis-workspace` | `WorkspaceManager<H: WindowHandle>`・`HostEvent`・`WindowHandle`・`WindowConfig` を generic に使用 | 旧 `WindowHandle` trait に現役依存 |
| `ui/`（SolidJS frontend） | vendored `@ruviform/ui/{core,components,binding,viz,guitest}` を `sync-ruviform-ui.mjs` で pin SHA から生成。`ui/test/conformance.test.ts` は `@ruviform/ui-guitest` を import | WebView frontend 本体と conformance 利用は現役。`ui/showcase`・`ui/browser-test` は sync PACKAGES/package.json/tsconfig/source import に存在しない |
| mise/CI | `check-app-webview`/`lint-app-webview`/`test-app-webview` と dev/build/run の webview task は残る。`.github/workflows/` に webview job はない | webview lane は local 検証のみ。撤去時は mise と product assets を同時整理する |

### 2.2 AudioLens（`G:/repositry/audio-products/audio-lens`、2026-12-05 再実測）

| 資産 | 現状 | 影響 |
| --- | --- | --- |
| `Cargo.toml` + `crates/al-gui/Cargo.toml` | `ruviform-ui`/`ruviform-ui-theme`/`ruviform-viz`/optional `ruviform-ui-gpui` は残るが、`ruviform-ui-webview` workspace dep・optional dep・`webview` feature はない | PR #270（2026-11-24 merge）で旧 WebView surface は撤去済み。現行 lock pin は `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` で、lock 内に `ruviform-ui-webview` はない |
| `crates/al-gui/src/bin/al-gui.rs` + `crates/al-gui/assets/` | 両方とも存在しない | 旧 WebView bin/frontend asset は撤去済み |
| `crates/al-gui/src/bin/al-desktop.rs` + `src/desktop.rs` | `GpuiDriver`/`WindowDriver`/`ViewMount` 組立の Native GUI。`desktop.rs` は lifecycle を旧 `HostEvent` 語彙へ正規化する | GPUI が製品経路。旧 `HostEvent` 互換は残るため ruviform 側 API 面はまだ保留 |
| `ui/`（`@audiolens/gui-headless`） | plain TypeScript/DOM-standard + happy-dom tests。`ui/src`/`ui/test` は generated vendor 配下の `@ruviform/ui/{core,components,binding,viz}` を参照。vendor 実体は gitignore 済み生成物で、この checkout には未展開 | headless TS 層は現役であり、`ui/{core,components,binding,viz}` の ruviform 側削除はできない。`ui/showcase`/`ui/browser-test`/`ui/guitest` は sync 対象にも import にもない |
| mise/CI | `check-ui-webview`/`lint-ui-webview`/`test-ui-webview`、`.github/actions/webview-verify`、`webview-verify{,-macos}` jobs は存在しない。GPUI/headless lane は存続 | WebView lane 撤去は完了。AL #189 は OS/consumer 検証が残り OPEN |

### 2.3 consumer 共通の影響まとめ（2026-12-05 再実測）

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
