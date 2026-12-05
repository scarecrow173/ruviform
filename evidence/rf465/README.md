# evidence/rf465 — Issue #465 WebView 移行台帳（現行 main 基準）

Issue #465 の WebView 台帳化・分類検証の証拠成果物。P0/P1（PR #475）
と 2026-12-03 現行化を、2026-12-05 時点の ruviform main と両 consumer
checkout / Cargo.lock pin で再監査した。

**2026-12-05 の D1/D2 slice で、行別監査で条件付き削除可と判定された
`ui/browser-test`・`ui/showcase` を原子的に物理撤去した。P2 全体
（WebView crate・vendored `ui/{core,components,viz,binding,guitest}`・
legacy lane 群）は SV #232・consumer Native/Plugin Dock 受入・AL #189
の撤去後検証が残るため実施していない。**

## ファイル

| ファイル | 内容 |
| --- | --- |
| `inventory.json` | 台帳正本（機械可読）。`entries[]` に資産単位の分類・根拠・Owner・退役 Trigger・P0/P1 差分を記録 |
| `audit-2026-12-05.json` | 2026-12-05 の行別物理削除判定監査。対象 SHA、consumer pin、Issue 状態、監査コマンド、D1〜D11 の判定を記録 |
| `d1d2-removal-2026-12-05.json` | D1/D2 物理撤去の実施証跡。撤去開始時 SHA、consumer read-only sweep、削除ファイル集計、mise/CI 契約 diff 要約、検証コマンド、pstack Verification を記録 |
| `audit-2026-12-03.json` | 前回監査の履歴証跡。class C residual の扱いと consumer pin は 2026-12-05 版が現行 |
| `decision-log.tsv` | 非破壊監査の append-only 判断ログ |

## 対象 SHA

| repo | SHA | 備考 |
| --- | --- | --- |
| scarecrow173/ruviform | `46d2d1a646c73548bc8d131032f49d00cabd91b7` | origin/main（2026-12-05 D1/D2 撤去開始時） |
| scarecrow173/audio-lens | `7e1203765bd9b2f89760f824176c960dc010795d` | origin/main HEAD・clean checkout |
| scarecrow173/synvelis | `4b9e28ec5b98591f3e8f72ec367afb81b4e7d4d1` | origin/main HEAD・clean checkout |

consumer pin は撤去開始時の再実測では両者一致する。撤去 PR merge 後は consumer pin 更新まで main tuple ではない。

| consumer | ruviform pin | 状態 |
| --- | --- | --- |
| audio-lens | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 25 ruviform packages。`ruviform-ui-webview` なし。ruviform main の ancestor |
| synvelis | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 36 ruviform packages。`ruviform-ui-webview` あり。ruviform main の ancestor。AL pin と同一 |

## 収集方法

- Ruviform: `rg` 相当の全文検索、`Cargo.toml`/`mise.toml`/`.github/workflows/` 精読、現行 main の path 実在確認。
- AL/SV: ローカル checkout を read-only で列挙。`Cargo.lock` の
  `ruviform*` package source を機械集計し、pin の一意性と ancestor
  関係を確認した。consumer repo への変更はない。
- Issue 状態: `gh issue view` で RF #419/#532/#630/#631/#388/#389、
  AL #189/#127、SV #232/#114/#176/#618/#619 を確認した。
- AudioLens PR #270（2026-11-24 merge）で `al-gui` bin、webview
  feature/dep、assets、webview verify CI が撤去済みであることを
  現行 checkout の欠如で確認した。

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
| ruviform | 8（うち RV-009/RV-010 は撤去済み） | 16 | 11 | 4 |
| audio-lens | 1 | 1 | 5 | 0 |
| synvelis | 2 | 1 | 3 | 0 |

ruviform の exception は `docs` 系 2 件に加え、`poc/ui`・
`poc/plugin-gui` を歴史的 PoC として保持する判定を含む。

## 2026-12-05 の主な差分

**gate / 証拠経路:**

- RF #419 は CLOSED/COMPLETED。CONDITIONAL 採用は accepted ADR に反映済み。
- RF #532 は CLOSED/COMPLETED。class A は根治済み。class C residual は
  Issue #917/PR #919 で、as-child `WS_EX_LAYERED` 拒否を確定機序の
  期待値として記録する診断行へ re-scope された。2026-12-03 版の
  「honest Fail 維持」という記述は現行ではない。
- RF #630/#631/#388/#389 は CLOSED/COMPLETED。virtual-first の実 ABI
  Test Plugin、実 Window Scenario Runner、NativeSurfaceSlot、Plugin
  Editor Session の ruviform 側基盤は着地済み。製品固有の受入は
  SV #114/#176・AL #127/#189 に残る。
- AL #189・SV #232・SV #114・SV #176 は OPEN。SV #618/#619 は merged
  で、headless PluginDock panel と文書 chain は着地済みだが、WebView
  撤去や SV #176 の製品受入完了ではない。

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
  削除可と判定された。2026-12-05 の D1/D2 slice で原子的撤去を実施し、
  mise lane・CI step・contract test・docs・本 evidence を同一変更で更新した
  （実施証跡: `d1d2-removal-2026-12-05.json`）。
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
- `python -m json.tool evidence/rf465/audit-2026-12-05.json`
- `python -m json.tool evidence/rf465/d1d2-removal-2026-12-05.json`
- consumer checkout に対する read-only path/rg/Cargo.lock 監査
- `gh issue view` による Issue 状態確認

D1/D2 撤去 slice の正規検証は `mise tasks validate`、`mise run setup-ui`、
`mise run test-ci-daily`、`mise run test-ci-summary`、
`mise exec -- actionlint .github/workflows/ci.yml`、`mise run fmt-check`、
`mise exec -- prek run`、active reference rg sweep。実行結果と exit code は
`d1d2-removal-2026-12-05.json` と PR 本文に記録する。workspace 全体の
Build/Test は本スライスの必須検証に含めない。
