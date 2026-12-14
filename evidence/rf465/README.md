# evidence/rf465 — Issue #465 WebView 移行台帳（現行 main 基準）

**2026-12-14 P2:** [台帳](inventory.json) の `cutover` と
[移行先](../../docs/discovery/issue-465-legacy-webview-inventory.md) が優先。
RF の専用 adapter と旧 JS API は撤去済み。両製品は読み取りのみ。

## 過去の監査（2026-12-12 まで）

Issue #465 の WebView 台帳化・分類検証の証拠成果物。P0/P1（PR #475）
と 2026-12-03/2026-12-05/2026-12-09/2026-12-11 現行化を、2026-12-12
時点の ruviform main と両 consumer origin/main（git object
read-only）で非破壊に再監査した。

**2026-12-05 の D1/D2 slice で `ui/browser-test`・`ui/showcase` は
原子的に物理撤去済み。2026-12-12 の再監査でもそれ以外の P2
（WebView crate・vendored `ui/{core,components,viz,binding,guitest}`・
legacy lane 群）は SV #232・consumer Native/Plugin Dock 受入・AL #127
の撤去後検証が残るため NotRun/保留である。本 slice は台帳更新と
SV の `ruviform-ui-webview` 実使用 API の機械可読記録
（`synvelis_webview_api_usage`）・破壊的撤去対象一覧
（`destructive_removal_candidates`）の追加のみで、物理削除・
feature 無効化・consumer 変更・CI 変更を行っていない。**

## ファイル

| ファイル | 内容 |
| --- | --- |
| `inventory.json` | 台帳正本（機械可読）。`entries[]` に資産単位の分類・根拠・Owner・退役 Trigger・P0/P1 差分を記録 |
| `audit-2026-12-12.json` | 最新の read-only 再監査 + P2 slice consumer 依存マトリクス。対象 SHA、consumer pin、Issue 状態、監査コマンド、SV webview API 使用面、D1〜D11 の現行判定、保護対象、破壊的撤去対象一覧を記録 |
| `audit-2026-12-11.json` | 前回の read-only 再監査（履歴）。consumer pin 分岐時点の根拠を保持 |
| `audit-2026-12-09.json` | 前々回の read-only 再監査（履歴）。consumer pin 収束時点の根拠を保持 |
| `audit-2026-12-05.json` | 2026-12-05 の行別物理削除判定監査（履歴）。D1/D2 撤去時点の根拠を保持 |
| `d1d2-removal-2026-12-05.json` | D1/D2 物理撤去の実施証跡。撤去開始時 SHA、consumer read-only sweep、削除ファイル集計、mise/CI 契約 diff 要約、検証コマンド、pstack Verification を記録 |
| `audit-2026-12-03.json` | 初回監査の履歴証跡。SHA/pin/Issue 状態は 2026-12-12 版を現行とする |
| `decision-log.tsv` | 非破壊監査の append-only 判断ログ |

## 対象 SHA（2026-12-12）

| repo | SHA | 備考 |
| --- | --- | --- |
| scarecrow173/ruviform | `1b68a19772a3a8a335111254d37f2aae129ef95c` | origin/main HEAD。audit worktree はこの SHA から開始（branch を `git reset --hard origin/main` で最新化） |
| scarecrow173/audio-lens | `4283aa75cf672ee84c0f90cbd759ec753781a0e4` | origin/main HEAD。local checkout も同一 SHA（tracked 面 clean、untracked `NUL` ファイルのみ）— 監査は origin/main の git object で実施 |
| scarecrow173/synvelis | `20ae9f0379348cf5c388a499b6fcfacba48b66e0` | origin/main HEAD。local checkout `6b06a95d` は 83 commits behind（clean）— 監査は origin/main の git object で実施 |

consumer pin は 2026-12-12 再監査で**再び分岐**した。AL は
origin/main/checkout とも `41b54ecc`、SV は origin/main
`52c99529`（PR #1264 merge）/ checkout `b2526842`。両 pin は
現行 ruviform main の ancestor で、D1/D2 撤去 commit
`16844674fa2b740c1525cbb0529e73d7f223f785` を含む。

| consumer | ruviform pin (origin/main) | ruviform pin (checkout) | ruviform package | `ruviform-ui-webview` | 状態 |
| --- | --- | --- | --- | --- | --- |
| audio-lens | `41b54eccc860dd2b91ed1620d6b8272464b9391b` | `41b54eccc860dd2b91ed1620d6b8272464b9391b` | 25 | 0 件 | ruviform main の ancestor。checkout == origin/main |
| synvelis | `52c99529ff97ed04b7f1f1051591a98a22711587` | `b252684211675b7bcc1f5cfd0a0611f7858d9165` | 37（checkout は 36。+`ruviform-midi-device` は origin/main の TIM-02 test-only 追加） | 1 件 | 両 pin とも ruviform main の ancestor。checkout は 83 commits behind |

## 収集方法

- Ruviform: `rg` 相当の全文検索、`Cargo.toml`/`mise.toml`/`.github/workflows/` 精読、現行 main の path 実在確認。
- AL/SV: 両 repo の local checkout は clean だが AL は origin/main
  と一致、SV は origin/main より behind のため、`git cat-file`/
  `git show`/`git ls-tree` で **origin/main の git object を
  read-only で監査**した。working tree・branch は一切変更して
  いない。`Cargo.lock` の `ruviform*` package source を機械集計し、
  pin の一意性と ancestor 関係を確認した。checkout 側 pin も併記
  する。
- Synvelis の webview 使用 API は `git show origin/main:<path>`
  で `src/bin/synvelis.rs`・`crates/synvelis-app/src`・
  `tools/sync-ruviform-ui.mjs` を精読し、`synvelis_webview_api_usage`
  として機械可読に記録した。
- Issue 状態: `gh issue view` で RF #419/#532/#630/#631/#388/#389/
  #294/#464、AL #189/#127、SV #232/#114/#176/#230 を確認した。
  SV #618/#619 は Issue ではなく MERGED PR として記録を修正した。
- AudioLens PR #270（2026-11-24 merge）で `al-gui` bin、webview
  feature/dep、assets、webview verify CI が撤去済みであることを
  origin/main で再確認した。owner issue AL #189 は
  2026-12-09T13:42:47Z に COMPLETED close。
- `ui/vendor/ruviform` は両 consumer で gitignore 済み生成物である。
  両 origin/main の git tree にも存在しない。AudioLens でも
  `tools/sync-ruviform-ui.mjs` と `ui/src` import は vendor 生成物を
  現役参照するため、checkout 上の欠如を「参照消失」とみなさない。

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

## 集計（2026-12-12 inventory）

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

## 2026-12-12 の主な差分

**consumer pin / tuple:**

- consumer pin が**再び分岐**。AL は origin/main/checkout とも
  `41b54ecc`、SV は origin/main `52c99529`（PR #1264 merge）/
  checkout `b2526842`。SV checkout は origin/main より 83 commits
  behind だが clean で webview 関連面に差分なし。
- 両 pin は D1/D2 撤去 commit を含む ruviform main の ancestor。
- Synvelis は `ruviform-ui-webview` を lock に保持し、product
  bin/frontend から現役利用する（origin/main で ruviform package
  37件、+`ruviform-midi-device` は TIM-02 の test-only 追加）。
  実使用 API は `feature webview`・`bin synvelis`・`EmbedAssets`・
  `SessionConfig`・`WebViewWindowConfig`・`detect_backend`・
  `run_multi` と API 単位で確定（`synvelis_webview_api_usage`）。
  AudioLens は webview surface を撤去済みだが、vendored TS package
  は現役である。

**gate / Issue 状態:**

- RF #419/#532/#630/#631/#388/#389/#294/#464 は CLOSED。ruviform
  側基盤は着地済みだが、製品受入は SV #114/#176・AL #127 に残る。
- AL #189 は 2026-12-09T13:42:47Z に COMPLETED close。AL 側の
  webview surface 撤去は完了扱い。
- AL #127・SV #232/#114/#176 は OPEN。WebView crate と vendored
  package の物理撤去条件は成立していない。
- SV #618/#619 は Issue ではなく MERGED PR（記録を修正）。
- SV #230（check-ruviform-rev 統治）は CLOSED。

**ruviform main の差分（a06f0c0c→1b68a197、前回 slice merge を含む）:**

- `crates/ruviform-ui-webview` の変更は前回 slice の doc comment
  修正のみ（機能・依存・API 不変）。`ui/*`・`poc/*` は変更なし。
- 残りの差分は plugin/audio 系の実装・evidence/docs で、WebView
  撤去対象の分類に影響しない。

**consumer 未参照の安全な撤去対象:**

- 監査の結果、AL/SV 双方から一切参照されない WebView 専用資産
  （dead bin・未使用 feature・不要 CI leg・packaging 設定）は
  **検出されなかった**。`ui-verify`/`ui-verify-macos` CI legs、
  `check/lint/test-ui-webview` mise tasks、`example-ui-webview-e2e`
  はすべて SV の webview lane が直接または間接に依存する
  （SV `bin/synvelis` は `webview` feature 経由で crate を使用し、
  examples の `e2e_smoke` は real-window 検証面）。

**破壊的撤去対象（consumer 移行後に後続 Issue で扱う）:**

- `destructive_removal_candidates` に機械可読で記録:
  - `crates/ruviform-ui-webview` 全体（SV が dep/feature/bin/assets
    で現役使用）
  - webview feature 依存の workspace/mise/CI 構成
    （`check/lint/test-ui-webview`、`example-ui-webview-e2e`、
    `ui-verify`/`ui-verify-macos` jobs）
  - vendored `ui/{core,components,viz,binding,guitest}` の
    consumer vendor 対象（AL/SV 双方が現役参照）

**保護対象の明示:**

- `rvf.ipc.v1` schema、`ui/guitest/fixtures`、Driver-neutral API、
  GPUI/Fake/Headless/Semantic Scenario、`rvf.uitest.v1`、独立 Viz、
  headless CLI を WebView 撤去対象から明確に除外する。
- Synvelis の `pc_c4_webview_composition.rs` は名前に webview を含むが
  driver-neutral composition 契約試験であり、名前だけで削除しない。
- Synvelis の単一 revision guard（`build.rs`/`check-ruviform-rev.mjs`）
  は vendor 消失後も保護対象である。
- Synvelis の `ruviform-midi-device`（TIM-02 OS-endpoint lane の
  test-only dep）も保護対象 — production composition は
  backend-agnostic のまま。

## 行別削除判定サマリ（現行）

| 行 | 判定 | 根拠 |
| --- | --- | --- |
| D1 `ui/browser-test` | 撤去済み | 2026-12-05 の撤去を現行 main で再確認。active reference なし |
| D2 `ui/showcase` | 撤去済み | D1 と同じ原子撤去。active reference なし |
| D3 `crates/ruviform-ui-webview` | 保留 | Synvelis が optional dep/feature/bin/assets で現役利用（両 pin で lock 残存） |
| D4 `ui/core`/`components`/`viz`/`binding` | 保留 | AL/SV の vendor 対象で現役利用 |
| D5 `ui/guitest/src` | 保留 | SV vendor/conformance が現役利用 |
| D6 旧 `ruviform-ui` API 面 | 保留 | AL/SV/ruviform-ui-test/crate tests が現役利用 |
| D7 legacy mise/CI/consumer-verify lane | 保留 | vendored package と WebView adapter の現行検証に使用 |
| D8 `ui/guitest/fixtures` | 例外（削除禁止） | `rvf.ipc.v1`/`rvf://data` の共用正本 corpus |
| D9 `poc/ui`/`poc/plugin-gui` | 例外（保持） | 歴史的 PoC。Issue の保管方針によりコードごと保持 |
| D10 AL legacy WebView surface | 保留（surface 撤去済み・owner CLOSED） | dep/feature/bin/assets/webview CI は撤去済み。AL #189 COMPLETED close、AL #127 OPEN。検証 issue は OPEN |
| D11 SV legacy WebView surface | 保留（現役） | dep/feature/bin/frontend/vendor/guitest が現役（origin/main pin 52c99529 / checkout b2526842） |

## 検証

- `python -m json.tool evidence/rf465/inventory.json`
- `python -m json.tool evidence/rf465/audit-2026-12-12.json`
- `python -m json.tool evidence/rf465/audit-2026-12-11.json`
- `python -m json.tool evidence/rf465/audit-2026-12-09.json`
- `python -m json.tool evidence/rf465/audit-2026-12-05.json`
- `python -m json.tool evidence/rf465/d1d2-removal-2026-12-05.json`
- `mise run fmt-check`
- `mise exec -- prek run --all-files`

D1/D2 の物理撤去検証（`check-no-legacy-showcase` 等）は
`d1d2-removal-2026-12-05.json` と当時の PR 証跡を参照する。本
2026-12-12 slice は docs/evidence のみの非破壊監査であり、
GUI-L2 と EXT-L3 は NotRun である。
