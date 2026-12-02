# evidence/rf465 — Issue #465 WebView 移行台帳（現行 main 基準）

Issue #465 の WebView 台帳化・分類検証の証拠成果物。P0/P1（PR #475）
と現行化（PR #616 系）の棚卸しを、2026-12-03 時点の ruviform main と
両 consumer checkout / Cargo.lock pin で再検証した。

**本スライスは分類・記録のみ。物理撤去（P2）は SV #232・consumer
Native 受入・AL #189 の撤去後検証が残るため一切実施しない。**

## ファイル

| ファイル | 内容 |
| --- | --- |
| `inventory.json` | 台帳正本（機械可読）。`entries[]` に資産単位の分類・根拠・Owner・退役 Trigger・P0/P1 差分を記録 |
| `audit-2026-12-03.json` | 2026-12-03 の行別物理削除判定監査。対象 SHA、consumer pin、Issue 状態、監査コマンド、D1〜D11 の判定を記録 |
| `decision-log.tsv` | 非破壊監査の append-only 判断ログ |

## 対象 SHA

| repo | SHA | 備考 |
| --- | --- | --- |
| scarecrow173/ruviform | `41fed79ba73cebceefe378883917b087d43ece7a` | origin/main（2026-12-03） |
| scarecrow173/audio-lens | `9d7684565bc9f94cefe1ebb8fb5ba7c239809410` | origin/main HEAD・clean checkout |
| scarecrow173/synvelis | `74a835823db8f8eb88d69252609124474dd0b5f6` | origin/main HEAD・clean checkout |

consumer pin は単一 tuple ではない。

| consumer | ruviform pin | 状態 |
| --- | --- | --- |
| audio-lens | `8c1db4a30af5190730aa67efac5379e19ffd167b` | 25 ruviform packages。`ruviform-ui-webview` なし。SV pin の descendant |
| synvelis | `c6d87d19167aa56f23d9eaa46f02e85f2faf1fa7` | 36 ruviform packages。`ruviform-ui-webview` あり。ruviform main の ancestor |

## 収集方法

- Ruviform: `rg` 相当の全文検索、`Cargo.toml`/`mise.toml`/`.github/workflows/` 精読、現行 main の path 実在確認。
- AL/SV: ローカル checkout を read-only で列挙。`Cargo.lock` の
  `ruviform*` package source を機械集計し、pin の一意性と ancestor
  関係を確認した。consumer repo への変更はない。
- Issue 状態: `gh issue view` で RF #419/#532/#630/#631、AL #189、
  SV #232/#114/#176 を確認。RF #419/#532/#630/#631 は CLOSED、
  consumer 側の上記 Issue は OPEN。
- AudioLens PR #270（2026-11-24 merge）で `al-gui` bin、webview
  feature/dep、assets、webview verify CI が撤去済みであることを
  現行 checkout の欠如と PR 本文で確認した。

## 分類凡例（4 分類）

| token | 日本語 | 意味 |
| --- | --- | --- |
| `remove_candidate` | 削除対象 | WebView 固有・共有意味論なし。P2 gate 成立後の撤去候補 |
| `reuse` | 再利用対象 | driver-neutral 契約・共有 schema・独立資産。誤削除禁止 |
| `provisional` | 暫定維持 | legacy だが現役 consumer/test/共有 fixture が依存。Owner+退役 Trigger 付きで維持 |
| `exception` | 例外 | 歴史証拠・明示的保持方針の資産。Owner+保持理由を記録 |

consumer の撤去済み資産には `current_state: "removed"` を付し、
分類は撤去前の性質ではなく台帳上の扱いを示す。撤去済みであることは
物理削除の完了を意味するが、Owner Issue の受入完了を意味しない。

## 集計

| repo | remove_candidate | reuse | provisional | exception |
| --- | --- | --- | --- | --- |
| ruviform | 8 | 16 | 11 | 4 |
| audio-lens | 1 | 1 | 5 | 0 |
| synvelis | 2 | 1 | 3 | 0 |

ruviform の exception は `docs` 系 2 件に加え、`poc/ui`・
`poc/plugin-gui` を歴史的 PoC として保持する判定を含む。

## 2026-12-03 の主な差分

**gate / 証拠経路:**

- RF #419 は CLOSED/COMPLETED。CONDITIONAL 採用は accepted ADR に反映済み。
- RF #532 は CLOSED/COMPLETED。class A は根治、class C residual は
  honest Fail として維持。
- RF #630/#631 は CLOSED/COMPLETED。virtual-first の実 ABI Test Plugin
  Suite と実 Window Scenario Runner は着地済み。製品固有の受入は
  SV #114/#176・AL #127/#189 に残る。
- AL #189・SV #232・SV #114・SV #176 は OPEN。

**consumer:**

- AudioLens は PR #270 で webview bin/feature/dep/assets/webview CI を
  撤去済み。現行 Cargo.lock に `ruviform-ui-webview` はない。ただし
  `ui/` headless TS は vendored `ui/{core,components,binding,viz}` を
  参照し続ける。
- Synvelis は `ruviform-ui-webview` optional dep/feature、`synvelis`
  bin、`EmbedAssets`、webview mise task、vendored
  `ui/{core,components,binding,viz,guitest}` を現役保持する。

**行別削除判定:**

- `ui/browser-test` と `ui/showcase` は consumer sync/source 参照がなく、
  driver-neutral/headless Oracle が実在するため、原子的撤去を条件に
  削除可。本 slice では削除しない。
- `ui/guitest/fixtures` は `rvf.ipc.v1`/`rvf://data` の共用正本であり、
  `crates/ruviform-ui/tests/ipc_conformance.rs` が直接読むため削除禁止。
- `poc/ui`・`poc/plugin-gui` は独立 workspace の歴史的 PoCとして保持。
- `crates/ruviform-ui-webview` と vendored `ui/{core,components,viz,binding,guitest}`、旧 `ruviform-ui` API 面、legacy mise/CI lane は保留。

## 保護対象の検証（誤削除防止）

| 資産 | 台帳上の分類 | 検証 |
| --- | --- | --- |
| `rvf.ipc.v1` schema（`crates/ruviform-ui/src/ipc.rs`） | `reuse`（RV-023） | driver.rs `Action(Intent)`・ui/binding・fixtures・consumer が依存。WebView 専用として削除しない |
| Semantic/headless Scenario（#464） | `reuse`（RV-028） | `test-ui-scenario-contract` が Fake+GPUI 両 adapter で契約検証 |
| 独立可視化（`crates/ruviform-viz`） | `reuse`（RV-031） | driver/DOM 非依存。`ui/viz` とは別系統 |
| `ui/guitest/fixtures` 共有 corpus | `reuse`（RV-016） | Rust `ipc_conformance.rs` が直接読み、TS lane と単一正本 |
| headless/CLI（非 UI crate・demo_cli/demo_dock） | `reuse`（RV-032/RV-037） | driver boundary guard で webview 依存なしを強制 |

## 検証コマンド（本スライスで実行）

- `python -m json.tool evidence/rf465/inventory.json`
- `python -m json.tool evidence/rf465/audit-2026-12-03.json`
- consumer checkout に対する read-only path/rg/Cargo.lock 監査
- `gh issue view` による Issue 状態確認

正規の軽量検証として `mise run fmt-check` と `mise exec -- prek run`
を実行し、結果は PR 本文に記録する。物理削除を行わないため、workspace
全体の Build/Test は本スライスの必須検証に含めない。
