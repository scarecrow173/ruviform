---
id: "SPEC-HvasimHE9mJVFN1ay6D68D"
type: "spec"
status: "proposed"
title: "Issue #465 Legacy WebView 基盤の段階的廃止 P0/P1 — 文書歴史化と棚卸し"
created: "2026-11-10"
updated: "2026-12-12"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/465"
    - "https://github.com/scarecrow173/ruviform/issues/384"
    - "https://github.com/scarecrow173/ruviform/issues/257"
    - "https://github.com/scarecrow173/ruviform/issues/455"
  changes:
    added:
      - type: "doc"
        path: "docs/discovery/issue-465-legacy-webview-inventory.md"
      - type: "doc"
        path: "docs/designs/issue-465-legacy-webview-p0p1.md"
      - type: "doc"
        path: "docs/adr/issue-465-legacy-webview-retirement-status.md"
      - type: "doc"
        path: "docs/plans/implement-issue-465-legacy-webview-p0p1.md"
      - type: "doc"
        path: "docs/tasks/implement-issue-465-legacy-webview-p0p1.md"
    modified:
      - type: "file"
        path: "crates/ruviform-ui/README.md"
      - type: "file"
        path: "crates/ruviform-ui/src/lib.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/event.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/window.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/ipc.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/render.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/bridge.rs"
      - type: "file"
        path: "crates/ruviform-ui/src/detect.rs"
      - type: "doc"
        path: "docs/specs/issue-310-browser-gui-test-harness.md"
      - type: "doc"
        path: "docs/designs/issue-310-browser-gui-test-harness.md"
      - type: "doc"
        path: "docs/test-specs/issue-310-browser-gui-test-harness.md"
      - type: "doc"
        path: "docs/specs/issue-311-ipc-conformance-replay.md"
      - type: "doc"
        path: "docs/designs/issue-311-ipc-conformance-replay.md"
      - type: "doc"
        path: "docs/test-specs/issue-311-ipc-conformance-replay.md"
      - type: "doc"
        path: "docs/specs/issue-312-test-gui-host-lifecycle.md"
      - type: "doc"
        path: "docs/designs/issue-312-test-gui-host-lifecycle.md"
      - type: "doc"
        path: "docs/test-specs/issue-312-test-gui-host-lifecycle.md"
      - type: "doc"
        path: "docs/development-environment.md"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by:
    - "../designs/issue-465-legacy-webview-p0p1.md"
    - "../plans/implement-issue-465-legacy-webview-p0p1.md"
  depends-on:
    - "../discovery/issue-465-legacy-webview-inventory.md"
    - "../specs/issue-384-driver-neutral-gui-architecture.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../adr/driver-neutral-gui-gpui-driver-webview-first-issue-384.md"
    - "../designs/issue-384-driver-neutral-gui-contract.md"
    - "../adr/issue-465-legacy-webview-retirement-status.md"
  refines: []
  refined-by: []
  derives-from:
    - "../discovery/issue-465-legacy-webview-inventory.md"
  derived-by:
    - "../designs/issue-465-legacy-webview-p0p1.md"
    - "../adr/issue-465-legacy-webview-retirement-status.md"
    - "../plans/implement-issue-465-legacy-webview-p0p1.md"
  verifies: []
  verified-by: []
  references: []
  defers: []
  deferred-by: []
---

# Issue #465 Legacy WebView 基盤の段階的廃止 P0/P1 — 文書歴史化と棚卸し

## 背景

GUI 標準方針は Issue #384（2026-11-07 確定仕様 v2）で
**Driver-neutral 契約 + GPUI 標準 Driver** へ移行した。しかし旧
WebView-first 前提の記述・資産が docs・`ruviform-ui` API・`ui/*`・
PoC・mise/CI lane・両 consumer（synvelis・audio-lens）に残り、
「両 driver を parity 維持する」旧前提と現行契約が混在している。

Issue #465 はこの旧基盤の**段階的廃止・撤去**を 3 repo で整合させる
上位 Issue であり、P2（物理撤去）は consumer 製品側撤去（AL #189 /
SV #232）と Native 受入を gate とする別判断である。#419 GPUI 採用
判定は 2026-11-16 に CONDITIONAL 採用（#384 ADR status=accepted・
PR #718）として決裁済み。本 spec はその **P0（文書歴史化・legacy
明記）と P1（API 棚卸し・consumer 追跡）のみ**を対象とし、P2 は
残 gate 未達のため実施しない。

## 目的

- 旧「両 driver parity 必須」前提の記述を歴史/旧方式として分類し、
  現行の driver-neutral + GPUI 標準 Driver 方針を冒頭で明確化する。
- `legacy`/`preview` 扱いの資産を一覧化し、撤去対象・移行先・
  consumer 影響・撤去 owner を記録する。
- `ruviform-ui` の旧 API 面を棚卸しし、driver-neutral への移行先を
  文書として決定する（実装変更は非破壊的な doc コメント整理のみ）。
- `webview`/`ui/`/Browser(Playwright)/`mise`/Cargo/CI/README の
  利用者を追跡し、consumer 両 repo の現状を読み取り専用で記録する。

## 受入条件

| # | 条件 | 結果の記録先 |
| --- | --- | --- |
| A1 | 旧「両 driver parity」前提を含む docs が歴史/旧方式として識別可能であり、現行契約が driver-neutral + GPUI 標準 Driver であることが明記されている | 本チェーンの docs + 各対象 doc への注記 |
| A2 | legacy 資産の一覧（crate・API・`ui/*`・PoC・mise・CI・lockfile・README）が作成され、各項目に分類・移行先・撤去 owner が記録されている | `docs/discovery/issue-465-legacy-webview-inventory.md` |
| A3 | `ruviform-ui` 旧 API（`eval`/`url`/`devtools`/`Ready{url}`/`Message(String)`/`RenderTier` DOM 系/`rvf.ipc.v1`/bridge/detect）が棚卸しされ、共有 vs 撤去候補が分類され、移行先が決定記録されている | 同上 §1.2/§3 + `crates/ruviform-ui` doc コメント |
| A4 | consumer 両 repo（synvelis・audio-lens）の WebView 資産・利用 API・lock pin・影響が読み取り専用で記録されている | 同上 §2 |
| A5 | P2 が残 gate（AL #189/SV #232 製品撤去 + consumer Native 受入）未達で NotRun/対象外であること、Issue #465 が Open 維持であることが明記されている | 本 spec・ADR・PR 本文 |

## 非目標

- `crates/ruviform-ui-webview`・`ui/`・`poc/`・旧 API 型・Cargo
  member・CI lane の**物理削除・除外**（P2、別 PR）。
- consumer repo（synvelis・audio-lens）の**編集**（読み取りのみ）。
- 旧 API の移動・改名・`#[deprecated]` による warning 発生
  （consumer・adapter が現役利用中のため P1 では付与しない —
  判断根拠は inventory §1.2）。
- 新規機能・dependency・feature・unsafe の追加。
- WebView を新規 `ViewSpec` の parity 対象にすること、または
  WebView 描画不足を GPUI 受入 blocker にすること（#455
  not-planned と整合）。

## 制約

- 編集範囲: `docs/**`、`crates/ruviform-ui/**`（doc コメント等の
  非破壊整理のみ）、`crates/ruviform-ui-test/fixtures/driver-lab/
  boundary.json`（必要時のみ — 今回は変更不要と判断）。
- 検証は `mise.toml` タスクが正本。doc/comment のみの変更のため
  `fmt-check`/`check`/`lint`/`test` と driver 境界 lane を実行する。
- 旧文書は削除せず、履歴証拠として保持したまま分類注記を付ける。

## 現行化記録（2026-12-05）

P0/P1 納品（PR #475・#535）と 2026-12-03 現行化以降の状態変化を反映する
台帳現行化 slice の記録。分類・削除判定の仕様面を現行値へ更新したもので、
本 spec の P0/P1 受入条件（A1〜A5）自体は変更しない。

- **再実測値**: D1/D2 撤去開始時の ruviform `origin/main` は `46d2d1a646c73548bc8d131032f49d00cabd91b7`。consumer lock pin は
  AL/SV とも `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`。この pin は現行 main の ancestor で、両 consumer で一致する。撤去 PR の merge 後は consumer pin 更新まで main tuple ではない。
- **gate 変化**: #419 CLOSED（CONDITIONAL 採用・PR #718）、#532
  CLOSED（class A 根治。class C residual は #917/PR #919 で確定機序の
  期待拒否診断へ re-scope）、#630/#631/#388/#389 CLOSED。残 gate は
  SV #232 の製品撤去、SV #114/#176 の Native/Plugin Dock 受入、AL #189
  の撤去後検証。AL #127 も OPEN。
- **consumer 変化**: AudioLens は PR #270（2026-11-24）で webview
  bin/feature/dep/assets/webview CI を撤去済み。現行 pin に
  `ruviform-ui-webview` はないが、headless TS は vendored
  `ui/{core,components,binding,viz}` を現役利用する。Synvelis は
  `ruviform-ui-webview` dep/feature/bin/frontend/vendor/guitest を現役
  保持し、SV #232 は OPEN。SV #618/#619 は headless PluginDock 基盤
  として merged だが、WebView 撤去ではない。
- **行別削除判定監査と D1/D2 撤去**: `ui/browser-test`+`ui/showcase` は原子的撤去を
  条件とする削除可と判定され、2026-12-05 の D1/D2 slice で物理撤去済み。
  `ui/guitest/fixtures` は移転完了まで削除禁止、`poc/ui`・`poc/plugin-gui` は
  歴史的 PoC として保持、その他共通部は順序ルール上すべて保留。正本は
  [inventory §5](../discovery/issue-465-legacy-webview-inventory.md)、
  `evidence/rf465/audit-2026-12-05.json`、および
  `evidence/rf465/d1d2-removal-2026-12-05.json`。
- **P0/P1 現行化 slice の検証**: docs/evidence のみの変更なので、正規検証は
  `mise run fmt-check` と `mise exec -- prek run` の軽量 laneだった。
- **D1/D2 撤去 slice の位置づけ**: package 削除と CI/mise 契約変更を伴うため、
  検証コマンドと結果は `evidence/rf465/d1d2-removal-2026-12-05.json` と PR 本文に記録する。
  本 spec の P0/P1 受入条件 A1〜A5 は変更しない。

## 現行化記録（2026-12-09）

2026-12-09 の非破壊 read-only 再監査を反映する台帳現行化 slice の記録。
P0/P1 の受入条件と D1/D2 撤去履歴は変更しない。

- **再実測値**: ruviform `origin/main` は `627b2929406210d21d3c0100b5377cf939f08130`、
  AudioLens HEAD は `0dd5d1b4b8e480d790c099fbb7c3345c8ee93d8d`、
  Synvelis HEAD は `ec6aca347475669b50b49dbf35e3b31af9c33a19`。
  consumer lock pin は AL `3fcdc3ed2f6cc7a88cb4614ac769dac3044d4c3d`、
  SV `437aaa8ab81a23c92915573dcd56c50fbb817899` で分岐し、同一 SHA tuple ではない。
- **consumer 状態**: AudioLens は webview dep/feature/bin/assets/webview CI が
  引き続き撤去済みだが、headless TS は vendored `ui/{core,components,binding,viz}`
  を現役利用する。Synvelis は `ruviform-ui-webview` dep/feature/bin/frontend/
  vendor/guitest を現役保持する。
- **現行判定**: D1/D2 は撤去済みを再確認。D3〜D7 と D10/D11 は保留、D8/D9 は
  削除禁止/保持例外。`rvf.ipc.v1`、Semantic/headless Scenario、独立 Viz、
  Driver-neutral API、GPUI/Fake/Headless 契約、headless CLI は保護対象。
- **正本**: [inventory §6](../discovery/issue-465-legacy-webview-inventory.md)、
  `evidence/rf465/inventory.json`、`evidence/rf465/audit-2026-12-09.json`。
  本 slice は docs/evidence-only であり、物理削除・feature 無効化・consumer
  変更・CI 変更を行わない。

## 現行化記録（2026-12-11）

2026-12-11 の非破壊 read-only 再監査を反映する台帳現行化 slice の記録。
P0/P1 の受入条件と D1/D2 撤去履歴は変更しない。

- **再実測値**: ruviform `origin/main` は `a06f0c0c026c3be08275b460540e0a5898f0426d`。
  両 consumer の local checkout は clean だが origin/main より behind
  （AL `7453e9c0` は 11 commits、SV `6b06a95d` は 13 commits）であり、
  監査は両 repo の origin/main git object で実施した
  （AL `69ead2ea3f91011dfbfafb583e18dce0ec222eb6`、
  SV `2f86aba4da033f96dc5ccc1195beff18801640d3`）。
  consumer lock pin は AL/SV とも origin/main で `41b54eccc860dd2b91ed1620d6b8272464b9391b`、
  checkout で `b252684211675b7bcc1f5cfd0a0611f7858d9165` に**再収束**し、
  同一 SHA tuple 状態へ復帰した（2026-12-09 の分岐から変化）。
- **consumer 状態**: AudioLens の webview dep/feature/bin/assets/webview CI
  撤去は不変で、owner issue **AL #189 が 2026-12-09T13:42:47Z に
  COMPLETED close**（前回 audit 生成後の変化）。AL #127 は OPEN。
  Synvelis は `ruviform-ui-webview` dep/feature/bin/frontend/vendor/guitest
  を origin/main pin で現役保持する（ruviform package 37件、
  +`ruviform-midi-device` は TIM-02 の test-only 追加）。SV #618/#619 は
  Issue ではなく MERGED PR、SV #230 は CLOSED。
- **現行判定**: D1/D2 は撤去済みを再確認。D3〜D7 と D10/D11 は保留、
  D8/D9 は削除禁止/保持例外。`rvf.ipc.v1`、Semantic/headless Scenario、
  独立 Viz、Driver-neutral API、GPUI/Fake/Headless 契約、headless CLI、
  SV `ruviform-midi-device` test-only dep は保護対象。
- **コード注記**: `crates/ruviform-ui-webview/src/lib.rs` の stale な
  consumer 例（AL `al-gui` webview feature）を現行値へ修正した。
  doc comment のみで feature・依存・API は不変。
- **正本**: [inventory §7](../discovery/issue-465-legacy-webview-inventory.md)、
  `evidence/rf465/inventory.json`、`evidence/rf465/audit-2026-12-11.json`。
  本 slice は docs/evidence + doc comment のみであり、物理削除・feature
  無効化・consumer 変更・CI 変更を行わない。

## 現行化記録（2026-12-12）

2026-12-12 の非破壊 read-only 再監査を反映する台帳現行化 slice の記録。
P0/P1 の受入条件と D1/D2 撤去履歴は変更しない。

- **再実測値**: ruviform `origin/main` は `1b68a19772a3a8a335111254d37f2aae129ef95c`。
  AL local checkout は origin/main と同一 `4283aa75cf672ee84c0f90cbd759ec753781a0e4`
  （tracked 面 clean）。SV local checkout `6b06a95dc0493397717b8a6f1e12dec9d5c3b07e`
  は origin/main `20ae9f0379348cf5c388a499b6fcfacba48b66e0` より 83 commits
  behind（clean）であり、監査は両 repo の origin/main git object で実施した。
  consumer lock pin は AL が origin/main/checkout とも
  `41b54eccc860dd2b91ed1620d6b8272464b9391b`、SV が origin/main
  `52c99529ff97ed04b7f1f1051591a98a22711587`（PR #1264 merge）/
  checkout `b252684211675b7bcc1f5cfd0a0611f7858d9165` に**再分岐**した
  （2026-12-11 の再収束から変化）。
- **consumer 状態**: AudioLens の webview dep/feature/bin/assets/webview CI
  撤去は不変で、owner issue AL #189 は CLOSED（COMPLETED 2026-12-09）。
  AL #127 は OPEN。Synvelis は `ruviform-ui-webview` dep/feature/bin/frontend/
  vendor/guitest を現役保持する（origin/main で ruviform package 37件、
  +`ruviform-midi-device` は TIM-02 の test-only 追加）。SV #232/#114/#176 は
  OPEN。
- **SV webview 使用 API の確定**: `synvelis_webview_api_usage` に記録 —
  feature `webview`・bin `synvelis`・`EmbedAssets`・`SessionConfig`・
  `WebViewWindowConfig`・`detect_backend`・`run_multi`。`BRIDGE_JS`/
  `dispatch_script` の consumer 参照は 0 件で crate 内部のみ。
- **現行判定**: D1/D2 は撤去済みを再確認。D3〜D7 と D10/D11 は保留、
  D8/D9 は削除禁止/保持例外。`rvf.ipc.v1`、Semantic/headless Scenario、
  独立 Viz、Driver-neutral API、GPUI/Fake/Headless 契約、headless CLI、
  SV `ruviform-midi-device` test-only dep は保護対象。
- **非破壊撤去の結果**: consumer 未参照の安全な撤去対象（dead bin・
  未使用 feature・不要 CI leg・packaging 設定）は検出されず、本 slice の
  コード変更は 0 件。残存する破壊的撤去対象は
  `destructive_removal_candidates` に記録し、consumer 移行を技術的前提と
  する後続 Issue 分離の判断材料とする。
- **正本**: [inventory §8](../discovery/issue-465-legacy-webview-inventory.md)、
  `evidence/rf465/inventory.json`、`evidence/rf465/audit-2026-12-12.json`。
  本 slice は docs/evidence のみであり、物理削除・feature 無効化・
  consumer 変更・CI 変更を行わない。
