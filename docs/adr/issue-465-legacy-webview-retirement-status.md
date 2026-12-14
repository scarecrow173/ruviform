---
id: "ADR-mNxXAe50ct0jI4imZUBwuT"
type: "adr"
status: "proposed"
title: "Issue #465 旧 WebView 実装群を legacy/preview に分類し物理撤去を別 gate に委ねる"
created: "2026-11-10"
updated: "2026-12-12"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/465"
    - "https://github.com/scarecrow173/ruviform/issues/384"
    - "https://github.com/scarecrow173/ruviform/issues/419"
    - "https://github.com/scarecrow173/ruviform/issues/455"
  changes:
    added:
      - type: "doc"
        path: "docs/discovery/issue-465-legacy-webview-inventory.md"
      - type: "doc"
        path: "docs/specs/issue-465-legacy-webview-p0p1.md"
      - type: "doc"
        path: "docs/designs/issue-465-legacy-webview-p0p1.md"
      - type: "doc"
        path: "docs/plans/implement-issue-465-legacy-webview-p0p1.md"
      - type: "doc"
        path: "docs/tasks/implement-issue-465-legacy-webview-p0p1.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "../specs/issue-465-legacy-webview-p0p1.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../specs/issue-465-legacy-webview-p0p1.md"
    - "../designs/issue-465-legacy-webview-p0p1.md"
    - "../discovery/issue-465-legacy-webview-inventory.md"
    - "driver-neutral-gui-gpui-driver-webview-first-issue-384.md"
  refines: []
  refined-by: []
  derives-from:
    - "../specs/issue-465-legacy-webview-p0p1.md"
    - "../designs/issue-465-legacy-webview-p0p1.md"
  derived-by: []
  verifies: []
  verified-by: []
  references: []
  defers: []
  deferred-by: []
---

# Issue #465 旧 WebView 実装群を legacy/preview に分類し物理撤去を別 gate に委ねる

> **2026-12-14 の決定:** RF の移行を製品の pin 更新から分離した。
> 共通 WebView adapter を撤去し、GPUI と headless の契約を維持する。
> [移行先と Consumer への影響](../discovery/issue-465-legacy-webview-inventory.md) を参照。
> 以下は旧判断の履歴であり、現行の保留条件ではない。

## Context

Issue #384 の確定仕様 v2 で GUI 方針は Driver-neutral 契約 + GPUI
標準 Driver（仮決定）へ移行したが、旧 WebView 実装（`wry`/`tao`
adapter・`ui/*` TS・旧 `ruviform-ui` API 面・関連 mise/CI lane）の多くは
consumer が現役利用するため残存している。consumer 非依存が確認された
`ui/browser-test` と `ui/showcase` は、2026-12-05 の D1/D2 slice で
原子的に撤去済みである。
Issue #465 はこの残存物の段階的廃止を扱うが、P2 の物理撤去は
両 consumer の製品側撤去（AL #189 / SV #232）と Native 受入を
前提とする（#419 GPUI 採用判定は 2026-11-16 に CONDITIONAL 採用・
status=accepted として決裁済み — More Information 参照）。

現状の問題は「旧実装が現行機能として読める文書・API 記述が残り、
新規実装者が WebView parity を目標と誤認しうる」ことにある。

## Decision

1. 旧 WebView 関連資産を **legacy/preview** に分類する。分類は
   `docs/discovery/issue-465-legacy-webview-inventory.md` を正本とし、
   「現行」「legacy」「共有」の 3 値で記録する。
2. Driver-neutral 契約（`driver`/`view`/`behavior`/`dock`/
   `native_slot`）と GPUI 標準 Driver、`rvf.ipc.v1` の共有 schema、
   `ruviform-ui-test` の driver-neutral lane は**現行**として維持する。
3. 旧 `ruviform-ui` API 面（`HostEvent`/`HostHandle`/`WindowHandle`/
   `WindowConfig`/`RenderTier` DOM 系/`bridge`/`detect`）は doc
   コメントで legacy と移行先を明記する。`#[deprecated]` と物理削除は
   P2 に委ねる。
4. **物理撤去（P2）は本 ADR では決定しない**。別 PR の判断事項と
   する。判定ルールは Issue 本文（2026-11-10 節）の「Legacy
   consumer 利用なし・独立 Oracle PASS・同一 SHA tuple PASS・
   rollback 可能な行だけ消す」+ 順序「製品撤去（AL #189/SV #232）
   → 共通撤去」が正本であり、行別判定の監査結果は棚卸し §5 に
   記録する（2026-12-05 現行化）。D1/D2 の撤去は、この行別判定で
   条件を満たした leaf package に限定された実施であり、共通 WebView
   adapter や consumer 依存資産の P2 gate を解除した意味ではない。
5. WebView を新規 `ViewSpec` の parity 対象にせず、WebView 描画不足を
   GPUI 受入 blocker にもしない（#455 not-planned と整合）。

## Consequences

- Good, because: 旧資産の存続理由と撤去条件が一箇所に集約され、
  新規作業が誤って WebView parity を目標にすることを防げる。
  consumer への破壊的影響なしに移行先が文書化される。
- Bad, because: legacy 表記の維持管理が必要。P2 gate が長期化すると
  旧 API 面の doc コメントが陳腐化するリスクがある（inventory を
  更新して追跡する）。

## Alternatives Considered

### Option A — 即時削除

* Bad, because: Synvelis は WebView feature/bin・`ui/*` vendored
  asset・`run_multi`/`HostEvent` を現役利用し、AudioLens も vendored
  `ui/{core,components,binding,viz}` と旧 `HostEvent` 正規化を残す。
  削除は consumer 移行完了が前提。

### Option B — parity 維持（旧前提の継続）

* Bad, because: #384/#455 で否定済み。2 系統の共通契約第二正本化と
  検証コスト倍増を招く（#384 ADR Option C と同じ理由）。

### Option C — 本 ADR の選択（legacy 分類 + 段階的撤去）

* Good, because: 現行契約を明確化しつつ、consumer 互換を壊さずに
  撤去条件を明示できる。

## More Information

- 棚卸し正本: [inventory](../discovery/issue-465-legacy-webview-inventory.md)（§5 に 2026-12-05 実施の行別削除判定監査と D1/D2 撤去結果）
- D1/D2 撤去証跡: `evidence/rf465/d1d2-removal-2026-12-05.json`
- 2026-12-12 非破壊再監査 + P2 slice consumer 依存マトリクス: `evidence/rf465/audit-2026-12-12.json`（inventory §8 が現行正本。前回 `audit-2026-12-11.json` は履歴）
- 後継関係: 本 ADR は [driver-neutral-gui-gpui-driver-webview-first-issue-384.md](driver-neutral-gui-gpui-driver-webview-first-issue-384.md) の移行表・縮退順序を Issue #465 の P0/P1 として実行するものであり、GPUI 最終採用判断（#262/#419）を代替しない。
