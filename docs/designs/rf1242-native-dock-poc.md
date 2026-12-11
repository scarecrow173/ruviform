---
id: "DESIGN-Rf1242NativeDockPoc01"
type: "design"
status: "proposed"
title: "rf#1242 native dock 技術 PoC 提案（ADR issue-1242-native-dock-architecture の C2 検証）"
created: "2026-12-11"
updated: "2026-12-11"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1242"
  refines:
    - "docs/adr/issue-1242-native-dock-architecture.md"
    - "docs/designs/rf1242-docked-attach-boundary.md"
    - "evidence/rf1242/poc-phase0-plan.md"
  verified-by:
    - "evidence/rf1242/docked-capability-boundary.json"
metadata:
  issue: 1242
---

# rf#1242 native dock 技術 PoC 提案

## 目的と位置づけ

`docs/adr/issue-1242-native-dock-architecture.md` が推奨した
**Option C2（window-capture composite）** の成立性を、production
実装に着手する前に最小構成で実測する。PoC の合格は採用決裁の
必要条件であり、十分条件ではない — 採否は PoC 結果と設計決裁の
両方を要する。

本 PoC は wire v15 の fail-closed 契約を**変更しない**。child が
`GUI_DOCKED` を広告しない限り `OpenGui{Docked}` は typed
`Unsupported` のままであり、PoC が広告する場合も「検証用
advertisement」として production runner の既定動作とは分離して
記録する。

## 構成

| 要素 | 採用する既存資産 |
| --- | --- |
| Plugin | `ruviform-plugin-test-vst3` の `test_editor` fixture（実 `IPlugView` を持つ正規 VST3 ABI） |
| Runner | `l1-runner`（generic artifact runner — child process・`Hello.capabilities` negotiation 済み） |
| Host | production `PluginHost` + `PluginEditorSessions`（composite・slot/generation 管理は production 経路） |
| Audio | 同一 `PluginHandle` の Activate → StartProcessing → shm block 処理（`real-session-*` lane と同じ oracle） |
| Window | child 所有 toplevel（現行 floating attach の延長 — 親子 window 結合を作らない） |
| Capture | Windows Graphics Capture（WGC）を第一候補 — 対象 window の live texture を取得。代替として DWM thumbnail を比較対象に残す |
| Compose | host 側で取得 texture を dock 領域へ描画（GPUI surface node または最小 DComp 実装 — 検証用に最小限でよい） |
| Input | 第一候補は wire verb（`SendGuiKey`/`SetGuiFocus`）の child window への配送を child runner が OS 入力として再現する方式。実 OS 入力転送（focus された child window への `SendInput`/message 投稿）は比較対象として別途評価 |

## 判定軸（Requirement / Verification Verdict / Runtime Outcome）

各 case の記録は次の 3 軸を**独立に**扱う（directive §5.13）。
`Degraded` は Runtime Outcome であり Verification Verdict では
ない — Degraded を Native Dock Pass に昇格させない。

- **Requirement**: `Required` / `Deferred` / `NotApplicable` —
  その case が要求する性質の扱い。`Required → Deferred` への
  変更は人間の承認を要し、PoC 結果を見て事後的に緩めない
- **Verification Verdict**: `Pass` / `Fail` / `NotRun` /
  `Unsupported` — 検証実施の結果。fallback 契約の正しさは
  ここで Pass/Fail になる（例: `Unsupported` を typed で返す、
  明示 fallback が定義通り動く）
- **Runtime Outcome**: `Attached` / `Degraded` / `Failed` /
  `Closed` / `Recovering` / `Unavailable` — 実行時に観測される
  状態。例: Docked 要求 → child が `GUI_DOCKED` 未広告 →
  `OpenGui{Docked}` が `Unsupported`（Fallback 契約 Pass）→
  `open_or_degrade` が `Degraded{Floating}` を返す（Runtime
  Outcome Degraded）。この場合 **Native Dock 要求は未達**であり、
  fallback 契約の Pass と Runtime の Degraded は両立する

## Positive Case（成立性の必須項目）

各項目は「実施できた」ではなく「独立 oracle で観測できた」を
合格条件とする。上表の Verification Verdict が `Pass` の場合に
限り、その case が対象とする Requirement の成立を主張できる。

| # | Case | 合格条件 |
| --- | --- | --- |
| P1 | 同一 instance audio routing | editor surface 表示中に同一 `PluginHandle` で `process` block が matched-clean で継続（既存 L1 audio oracle の counter/passthrough 証拠） |
| P2 | Dock 表示 | dock 領域に child window の live pixel が表示される。独立 pixel oracle（dock 領域の capture と child window の capture の照合）で一致を確認 — toplevel fallback は証拠にしない |
| P3 | Live 性 | child editor の表示更新（例: parameter 変更に伴う再描画）が dock 領域へ latency 計測付きで反映される。frame latency の数値を記録する |
| P4 | Input 配送 | dock 領域への入力が child editor に届き、fixture/plugin 側の記録で key/parameter 変化を確認する。入力が host UI をすり抜けないこと |
| P5 | Focus | dock クリックで child editor が focus を得て、host UI への focus 復帰が定義済み動作になる。focus の盗聴・スタックがないこと |
| P6 | Resize/Clip | dock 領域の resize が child window の `SetGuiSize` に伝わり、plugin view geometry receipt と pixel diff で relayout を確認。clip 外の描画が host 側に漏れない |
| P7 | Close/Detach | close で surface が defined verdict で畳まれ、host container が空状態へ戻り、child window・surface lease・generation bookkeeping に orphan が残らない |
| P8 | State 整合 | editor open 中の parameter 変更が `SaveState`/`RestoreState` と矛盾しない。close→reopen で editor 状態が plugin state と整合する |
| P9 | RT 非干渉 | capture/composite/入力配送の各 op 実行中に audio callback が deadline・no-alloc 契約を侵さない（`test-rt` 系 oracle または計測で確認） |

## Negative / Fault Case

「host が生存した」だけでは合格にしない。UI・audio・session・
resource の継続範囲をそれぞれ独立に評価する。

| # | Case | 評価項目 |
| --- | --- | --- |
| N1 | Plugin process crash | host process 生存・audio 継続・session が defined `InstanceFailed`/`Failed` へ遷移・dock surface が defined failure 表示または除去・orphan surface/window なし |
| N2 | Plugin process hang | host UI が応答を保つ（freeze しない）・audio が継続または defined pass-through・stale frame の扱いが定義される・watchdog/timeout verdict が出る |
| N3 | Editor open failure | `OpenGui` が defined `Err` を返し、session が `Failed{cause}` に収束・audio/他 session に波及しない |
| N4 | Parent surface 消失 | dock 領域の destroy/再生成で surface lease が再取得または defined detach され、stale generation の frame が表示されない |
| N5 | Stale lease / generation | 旧 generation の surface frame・input が新 surface へ誤配送されない |
| N6 | Detach failure | surface detach が失敗した場合の defined verdict と resource 後始末 |
| N7 | Close 中の異常終了 | close verb 実行中の child crash で host が defined failure に収束し resource が残らない |
| N8 | Unsupported capability | `GUI_DOCKED` 未広告 child への `OpenGui{Docked}` が wire v15 gate で typed `Unsupported`（既存 pin の維持 — PoC でも regression 確認） |
| N9 | 明示 fallback | `open_or_degrade` 経路が `Degraded{Floating}` + `OpenOutcome::Degraded` を返す — Verification Verdict（fallback 契約）= Pass でも Runtime Outcome = Degraded であり、Native Dock 要求は未達のまま記録する（§5.13） |

## 実施形態

- **lane**: `crates/ruviform-plugin-dock-test` の real-window
  scenario 機構（`plugin-dock-real-scenario`）を拡張するか、
  専用の PoC bin/lane を新設する。JSONL evidence 慣行
  （`evidence/rf1242/`）に従い、各 case の Requirement・
  Verification Verdict（Pass/Fail/NotRun/Unsupported）・
  Runtime Outcome（Attached/Degraded/Failed/Closed/Recovering/
  Unavailable）を独立軸で機械可読に残す — `Degraded` を
  verdict として記録しない（§5.13）
- **環境**: Windows 実機のみ。headless 環境では全 case `NotRun` +
  `environment_blocked` を記録し、Pass を主張しない
- **優先順位**: P1–P3（audio・表示・live 性）→ P4–P6（入力・
  focus・resize）→ P7–P9（close・state・RT）→ N1–N9（fault）。
  P1–P3 が不成立なら後続 case は実施しない（fail-fast）
- **物理機器・市販 plugin は初回必須としない** — 正規 ABI test
  plugin と実 window runner を優先再利用する（directive §5.7）

## PoC が判定する問い

1. WGC 等の capture 経路で child window の live pixel を安定して
   取得できるか（frame drop・latency の実測値）
2. dock 領域への入力を child editor へ「実 OS 入力に近い形」で
   配送できるか — wire verb 合成と実 `SendInput`/focus 転送の
   どちらが IME・drag・modifier を含めて忠実か
3. capture/composite が audio thread・host UI thread に与える
   実コストが許容範囲か
4. fault 系で host・audio・session がどの範囲まで継続可能か

## Out of Scope

- production 実装（wire verb・runner shim・host composition の
  本実装）— 設計決裁後の別 Issue
- macOS/Linux の capture 経路 — Windows PoC 合格後の別 PoC
- CLAP plugin — VST3 で成立確認後に展開
- Option B（cross-process attach）の実機検証 — issue-115 再審査が
  先決。本 PoC の結果が B の必要性を左右する
- consumer 側（synvelis）の dock UX 実装
