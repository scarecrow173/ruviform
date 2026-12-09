# evidence/rf465 — Issue #465 WebView 移行台帳（現行 main 基準）

Issue #465 の WebView 台帳化・分類検証の証拠成果物。P0/P1（PR #475）
と 2026-12-03/2026-12-05 現行化を、2026-12-09 時点の ruviform main
と両 consumer checkout / Cargo.lock pin で非破壊に再監査した。

**2026-12-05 の D1/D2 slice で `ui/browser-test`・`ui/showcase` は
原子的に物理撤去済み。2026-12-09 の再監査でもそれ以外の P2
（WebView crate・vendored `ui/{core,components,viz,binding,guitest}`・
legacy lane 群）は SV #232・consumer Native/Plugin Dock 受入・AL #189
の撤去後検証が残るため NotRun/保留である。本 slice は台帳更新のみで、
物理削除・feature 無効化・consumer 変更・CI 変更を行っていない。**

## ファイル

| ファイル | 内容 |
| --- | --- |
| `inventory.json` | 台帳正本（機械可読）。`entries[]` に資産単位の分類・根拠・Owner・退役 Trigger・P0/P1 差分を記録 |
| `audit-2026-12-09.json` | 最新の read-only 再監査。対象 SHA、consumer pin、Issue 状態、監査コマンド、D1〜D11 の現行判定、保護対象を記録 |
| `audit-2026-12-05.json` | 2026-12-05 の行別物理削除判定監査（履歴）。D1/D2 撤去時点の根拠を保持 |
| `d1d2-removal-2026-12-05.json` | D1/D2 物理撤去の実施証跡。撤去開始時 SHA、consumer read-only sweep、削除ファイル集計、mise/CI 契約 diff 要約、検証コマンド、pstack Verification を記録 |
| `audit-2026-12-03.json` | 前回監査の履歴証跡。SHA/pin/Issue 状態は 2026-12-09 版を現行とする |
| `decision-log.tsv` | 非破壊監査の append-only 判断ログ |

## 対象 SHA（2026-12-09）

| repo | SHA | 備考 |
| --- | --- | --- |
| scarecrow173/ruviform | `627b2929406210d21d3c0100b5377cf939f08130` | origin/main HEAD（2026-12-08T11:47:29+09:00）。audit worktree はこの SHA から開始 |
| scarecrow173/audio-lens | `0dd5d1b4b8e480d790c099fbb7c3345c8ee93d8d` | origin/main HEAD・clean checkout・read-only |
| scarecrow173/synvelis | `ec6aca347475669b50b49dbf35e3b31af9c33a19` | origin/main HEAD・clean checkout・read-only |

consumer pin は 2026-12-09 再監査では AL/SV で分岐し、同一 SHA tuple
ではない。両 pin は現行 ruviform main の ancestor で、D1/D2 撤去
commit `16844674fa2b740c1525cbb0529e73d7f223f785` を含む。

| consumer | ruviform pin | 状態 |
| --- | --- | --- |
| audio-lens | `3fcdc3ed2f6cc7a88cb4614ac769dac3044d4c3d` | 25 ruviform packages。`ruviform-ui-webview` なし。ruviform main の ancestor（30 commits behind）。SV pin の ancestor |
| synvelis | `437aaa8ab81a23c92915573dcd56c50fbb817899` | 36 ruviform packages。`ruviform-ui-webview` あり。ruviform main の ancestor（28 commits behind）。AL pin の descendant |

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
- `ui/vendor/ruviform` は両 consumer で gitignore 済み生成物である。
  Synvelis checkout には現存するが、AudioLens checkout には未展開。
  AudioLens でも `tools/sync-ruviform-ui.mjs` と `ui/src` import は
  vendor 生成物を現役参照するため、checkout 上の欠如を「参照消失」
  とみなさない。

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

## 集計（2026-12-09 inventory）

| repo | remove_candidate | reuse | provisional | exception |
| --- | --- | --- | --- | --- |
| ruviform | 8（うち RV-009/RV-010 は撤去済み） | 16 | 11 | 4 |
| audio-lens | 1 | 3 | 5 | 0 |
| synvelis | 2 | 5 | 3 | 0 |

ruviform の exception は `docs` 系 2 件に加え、`poc/ui`・
`poc/plugin-gui` を歴史的 PoC として保持する判定を含む。
consumer の reuse 増分は、headless CLI、GPUI/native/uitest、
driver-neutral composition 試験、revision guard を誤削除禁止の
保護行として明示したものである。

## 2026-12-09 の主な差分

**consumer pin / tuple:**

- AL pin は `3fcdc3ed`、SV pin は `437aaa8a`。同一 tuple ではない。
- 両 pin は D1/D2 撤去 commit を含むが、ruviform main より古い。
- Synvelis は `ruviform-ui-webview` を lock に保持し、product
  bin/frontend から現役利用する。AudioLens は webview surface を
  撤去済みだが、vendored TS package は現役である。

**gate / 証拠経路:**

- RF #419/#532/#630/#631/#388/#389 は CLOSED。ruviform 側基盤は
  着地済みだが、製品受入は SV #114/#176・AL #127/#189 に残る。
- AL #189/#127・SV #232/#114/#176 は OPEN。WebView crate と vendored
  package の物理撤去条件は成立していない。
- `ui/showcase`/`ui/browser-test` は 3 repo の active reference sweep
  で exit 1。docs/evidence の歴史記述は依存とみなさない。

**保護対象の明示:**

- `rvf.ipc.v1` schema、`ui/guitest/fixtures`、Driver-neutral API、
  GPUI/Fake/Headless/Semantic Scenario、`rvf.uitest.v1`、独立 Viz、
  headless CLI を WebView 撤去対象から明確に除外する。
- Synvelis の `pc_c4_webview_composition.rs` は名前に webview を含むが
  driver-neutral composition 契約試験であり、名前だけで削除しない。
- Synvelis の単一 revision guard（`build.rs`/`check-ruviform-rev.mjs`）
  は vendor 消失後も保護対象である。

## 行別削除判定サマリ（現行）

| 行 | 判定 | 根拠 |
| --- | --- | --- |
| D1 `ui/browser-test` | 撤去済み | 2026-12-05 の撤去を現行 main で再確認。active reference なし |
| D2 `ui/showcase` | 撤去済み | D1 と同じ原子撤去。active reference なし |
| D3 `crates/ruviform-ui-webview` | 保留 | Synvelis が optional dep/feature/bin/assets で現役利用 |
| D4 `ui/core`/`components`/`viz`/`binding` | 保留 | AL/SV の vendor 対象で現役利用 |
| D5 `ui/guitest/src` | 保留 | SV vendor/conformance が現役利用 |
| D6 旧 `ruviform-ui` API 面 | 保留 | AL/SV/ruviform-ui-test/crate tests が現役利用 |
| D7 legacy mise/CI/consumer-verify lane | 保留 | vendored package と WebView adapter の現行検証に使用 |
| D8 `ui/guitest/fixtures` | 例外（削除禁止） | `rvf.ipc.v1`/`rvf://data` の共用正本 corpus |
| D9 `poc/ui`/`poc/plugin-gui` | 例外（保持） | 歴史的 PoC。Issue の保管方針によりコードごと保持 |
| D10 AL legacy WebView surface | 保留（surface 撤去済み） | dep/feature/bin/assets/webview CI は撤去済み。検証 issue は OPEN |
| D11 SV legacy WebView surface | 保留（現役） | dep/feature/bin/frontend/vendor/guitest が現役 |

## 検証

- `python -m json.tool evidence/rf465/inventory.json`
- `python -m json.tool evidence/rf465/audit-2026-12-09.json`
- `python -m json.tool evidence/rf465/audit-2026-12-05.json`
- `python -m json.tool evidence/rf465/d1d2-removal-2026-12-05.json`
- `mise run fmt-check`
- `mise exec -- prek run --all-files`

D1/D2 の物理撤去検証（`check-no-legacy-showcase` 等）は
`d1d2-removal-2026-12-05.json` と当時の PR 証跡を参照する。本
2026-12-09 slice は docs/evidence-only の非破壊監査であり、GUI-L2 と
EXT-L3 は NotRun である。
