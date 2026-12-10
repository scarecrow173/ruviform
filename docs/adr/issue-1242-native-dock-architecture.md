---
id: "ADR-1242-native-dock-architecture"
type: "adr"
status: "proposed"
title: "L1 Native Dock アーキテクチャ — cross-process editor attach 方式の比較と推奨（Issue #1242）"
created: "2026-12-11"
updated: "2026-12-11"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1242"
    - "https://github.com/scarecrow173/synvelis/issues/176"
  derives-from:
    - "docs/designs/issue-115-l1-gui-cross-process-parenting.md"
    - "docs/designs/issue-872-l1-oos-plugin-editor-host.md"
    - "docs/adr/plugin-isolation-strategy.md"
    - "docs/adr/plugin-gui-embedding.md"
    - "docs/designs/rf1242-docked-attach-boundary.md"
  derived-by:
    - "docs/designs/rf1242-native-dock-poc.md"
  related:
    - "docs/designs/issue-389-plugin-editor-session.md"
    - "docs/designs/issue-630-editor-verbs.md"
  defers: []
  deferred-by: []
---

# L1 Native Dock アーキテクチャ

## Context

Issue #1242 は「production generic L1 runner が任意 plugin artifact を
child process で serve し、editor を host の dock 領域へ native 表示
する」ことを要求する。Synvelis #176 は外部 plugin の実 native editor
を製品 dock 領域内へ表示することを初期必須要件としており、これは
「floating window の重ね合わせ」では代替できない製品要求である。

現行状態は 2 つの確定事項の間にある。

- **wire v15 capability 契約は着地済み**: `Hello.capabilities` は
  bit0 `GUI_FLOATING` と bit4 `GUI_DOCKED` の 2 mechanism bit を持ち、
  `OpenGui{Floating}` は bit0、`OpenGui{Docked}` は bit4、post-open
  verb family はどちらかの bit で充足される
  （`docs/designs/rf1242-docked-attach-boundary.md`）。production
  artifact runner は `GUI_DOCKED` を広告せず、docked 要求は各層で
  typed `Unsupported` に fail-close する。
- **cross-process window の直接埋め込みは承認済み設計が禁じている**:
  `docs/designs/issue-115-l1-gui-cross-process-parenting.md` は
  越境 `SetParent`/`WS_CHILD` を「条件付き（脆弱）」と判定し、
  crash isolation・全 OS 成立性・runner 構造の 3 層で defer を確定
  した。解除条件 (a)–(d) のうち (a) wire versioning は #119 で
  確定済みだが、(b)–(d) は未充足である。

本 ADR はこの矛盾を設計レベルで整理する。禁止事項を削除するのでは
なく、製品要求と技術制約を比較し、実現方式の採否判断材料と PoC
計画を提供する。**本 ADR は方式の比較と推奨であり、production
実装の着手承認ではない** — 採用方式に必要な実装は明示的な設計
決裁後に別 Issue で着手する（directive §5.6）。

## 要求の独立定義

以下の要求を相互に独立に定義する。「同一論理 Instance」と
「同一物理 process / 同一 ABI object / 同一 controller」を混同
しない。

| # | 要求 | 内容 |
| --- | --- | --- |
| R1 | Dock 領域内表示 | native editor が host の dock 領域内に描画・入力可能な形で見える。別 toplevel window の重ね合わせは満たさない |
| R2 | 同一論理 Instance | editor 操作と DSP/state が同一 plugin instance を指す。物理的に同一 process・同一 ABI object・同一 controller thread である必要はない — 規格ごとの意味論は後述 |
| R3 | Audio Routing 併存 | editor open/表示中も同一 instance の audio routing が有効で `process` が継続する |
| R4 | State 整合 | plugin state（parameter・editor 内部状態）と editor 表示が矛盾しない。save/restore と editor の生存期間の関係が定義される |
| R5 | Crash 隔離 | plugin process の crash が host process を巻き込まない（L1 の存在理由 — `plugin-isolation-strategy` ADR） |
| R6 | Hang 隔離 | plugin process の hang が host UI thread を凍結しない |
| R7 | RT 非干渉 | GUI/dock 関連操作が audio thread の契約（no-alloc・bounded・deadline）を侵さない |
| R8 | Focus/Input/Resize/Close | dock 内での focus 移動・入力配送・resize・clip・close/detach が定義済み verdict を持つ |
| R9 | OS 別成立性 | 対象 OS（最低 Windows、可能なら macOS/Linux）で機構が存在する |
| R10 | 規格別成立性 | VST3/CLAP の双方で plugin 側改変なしまたは最小改変で成立する |

**Instance 同一性の規格別意味論**: VST3 では `IPlugView`（editor）と
`IAudioProcessor`（DSP）は別 interface object であり、process を
分けても「同一 plugin instance」の製品意味論は保てる — CLAP の
`clap_plugin_gui` と audio callback も同様に分離可能である。
wire の `instance` handle + `OpenGui` + `ParentLease` は既にこの
「論理 instance」粒度を model 化している。

## Considered Options

### Option A — In-process Native Dock（L0 経路）

plugin と native editor を host process 内に置き、既存 L0
`open_gui` の in-process attach（Windows HWND・CLAP gui ext）で
dock 領域へ埋め込む。

- **Plugin identity**: 同一 process・同一 object — R2 を最も強く
  満たす
- **Isolation**: なし — plugin crash/hang が host を巻き込む。
  `plugin-isolation-strategy` ADR が L0 に課した既知の trade-off
  であり、信頼 plugin 向けの既定経路としては確定済み
- **RT**: `process` は in-process RT thread — 既存 RT 契約そのまま
- **Compatibility**: VST3/CLAP の Windows HWND attach は実装済み
  （`docs/designs/issue-389-plugin-editor-session.md` R5 表）。
  macOS NSView・Linux X11/XID は未実装
- **Composition**: native child HWND/NSView を GPUI/dock へ —
  DComp child-HWND occlusion は #532 で残件管理、NSView/XID は
  未着手
- **Lifecycle**: L0 session ops（open/close/resize/hide/reparent）
  は成熟 — 実 dock 受入の大部分が `plugin-dock-real` lane で
  実測済み
- **Feasibility**: **今日すでに部分成立** — L0 の docked attach は
  Windows VST3/CLAP で動く。残件は consumer composition と
  非 Windows attach
- **Residual risk**: 信頼できない plugin を載せられない。
  crash/hang が要求される利用形態では R5/R6 を満たさない

### Option B — Cross-process Native Window Attach

plugin editor を child process 内で所有する native HWND とし、
host 側 dock 領域の HWND を越境 parent とする（`SetParent`/
`WS_CHILD` — issue-115 が評価した禁止 topology）。

- **Plugin identity**: wire `instance` handle で同一論理 instance
  を維持 — R2 は session 粒度で満たせる
- **Isolation**: **弱体化** — 越境親子は入力キューを暗黙結合し、
  child の hang・ポンプ停止が host UI thread へ波及し得る。
  child crash 時の孤児 HWND repair・reparent 規則を別途必要とする
- **RT**: audio は shm ring のまま不変。GUI verb は wire —
  R7 への直接影響はない
- **Compatibility**: Windows のみ条件付き成立（issue-115 判定:
  「条件付き（脆弱）」）。X11 は XEmbed 旧式機構のみ、Wayland は
  `xdg-foreign` が toplevel hint のみで原理的に不可、macOS は
  越境 view embed の公認機構なし — **R9 を現状満たさない**
- **Composition**: foreign HWND を DComp/GPUI の子として扱う —
  occlusion・clipping・per-monitor DPI・z-order の弱保証。
  WebView2 foreign-parent は undocumented 領域
- **Lifecycle**: 最も複雑 — orphan HWND・generation/lease 陳腐化・
  focus handoff・detach 失敗時の回復を全て自前で定義する必要がある
- **Performance**: pixel copy なしで native 表示できるが、入力
  キュー結合のコストと hang 伝播リスクを払う
- **Feasibility**: issue-115 の 4 判定基準中 1–3 を同時に満たさず
  defer 確定。Windows 限定・isolation 弱体化を受け入れる場合のみ
  再検討の余地がある
- **Residual risk**: **高** — issue-115 が文書化した失敗形
  （入力キュー結合・UIPI/integrity・lifetime/race・focus/input
  所有）をそのまま引き受ける。採用には issue-115 解除条件 (b)–(d)
  の充足または明示的な再承認が必要

### Option C — Remote Surface / Composition

plugin GUI を child process 側で所有し、host 側へ surface または
描画結果を合成して dock 領域へ表示する。2 つの亜種がある。

- **C1 surface-export**: plugin が合意済み shared surface
  （DComp shared texture / IOSurface / dmabuf）へ直接描画する。
  任意の既存 VST3/CLAP plugin は自身の HWND/NSView と message
  loop を所有するため、plugin 側に surface 描画 shim を要求する
  — **実 plugin 互換性（R10）を構造的に満たせない**。規格準拠
  plugin を対象とする限り非現実的
- **C2 window-capture composite**: child は自身の toplevel window
  （現行 floating attach の延長）を保持し、host が OS の window
  capture 機構（Windows: Windows Graphics Capture / DWM
  thumbnail 相当、macOS: ScreenCaptureKit/IOSurface、Linux:
  PipeWire/XDG portal 系）でその pixel を取得し、GPUI/DComp で
  dock 領域へ合成する。入力は wire verb または OS 入力転送で
  child window へ配送する

C2 の評価:

- **Plugin identity**: child が DSP・editor・state を一括所有 —
  R2 を process 粒度で最も強く満たす
- **Isolation**: **強い** — window parent-child 結合が存在しない
  ため、issue-115 の失敗形（入力キュー結合・UIPI・orphan HWND）
  を構造的に回避する。child crash → surface が defined failure
  に遷移し host は生存、hang → stale frame + watchdog verdict で
  host UI は応答を保つ。R5/R6 を L1 のまま維持できる唯一の方式
- **RT**: audio 経路は無変更。capture/composite は非 RT の GPU
  経路 — R7 を侵さない
- **Compatibility**: 規格側の要求は「child が自分の window を
  持つ」ことだけで、既存 VST3/CLAP plugin は無改変で動く。
  OS 側は capture 機構が各 OS に存在する（Windows WGC、macOS
  ScreenCaptureKit、Linux PipeWire）が、入力転送の品質は OS 別に
  差が出る — R9 は「機構の存在」では満たすが R8 の入力忠実度は
  PoC で実測が必要
- **Composition**: host が composition を所有するため GPUI/DComp
  との整合は設計可能。dock 領域は通常の texture/surface node と
  して扱える
- **Lifecycle**: surface lease・generation・detach・child 死亡時の
  defined failure を session 層で管理 — B より単純（host 側に
  orphan native window が生まれない）
- **Performance**: capture + compose で 1 frame 以上の latency と
  GPU copy コストが載る。CPU/GPU/latency は PoC の計測対象
- **Feasibility**: 機構は存在するが、**入力・focus・IME・
  accessibility・latency の実測が未検証** — PoC 必須
- **Residual risk**: 入力忠実度（実 OS 入力として child に届くか、
  合成イベントとの差異）、IME composition、accessibility tree、
  「pixel は native だが入力経路は合成」という製品受入上の意味
  論。スクリーンショット・操作不能 preview・floating の重ね合わせ
  を dock とみなさない、という directive の制約に対し、C2 は
  「操作可能な live surface」であることを証明する必要がある

### Option D — Floating Editor（現行 baseline）

現行 L1 floating: child 所有 toplevel window、host は埋め込まない
（issue-872 確定 topology）。

- R1 を満たさない（dock 領域内に見えない）。R2–R8 は floating
  attach の範囲で既に実測済み（`real-session-*` lane）。
  Native Dock 必須要求の**採用案にはならない**が、明示的
  fallback（`Degraded{Floating}` + `OpenOutcome::Degraded`）と
  して契約上の位置を持つ — wire v15 と typed verdict はこの
  baseline を前提に整備済み

## 評価軸の比較

| 評価軸 | A. In-process | B. Cross-process attach | C. Remote surface | D. Floating |
| --- | --- | --- | --- | --- |
| Architecture | host process 内・native view | child HWND + host HWND 越境 parent | child window → capture → host compose | child toplevel・非埋め込み |
| Plugin identity | 同一 process/object（最強） | 同一論理 instance（wire handle） | 同一論理 instance（child 一括所有） | 同一論理 instance |
| Isolation | なし（crash/hang が host へ） | 弱体化（queue 結合・orphan HWND） | 強い（process 境界維持） | 強い |
| RT | 既存契約そのまま | 音声無変更・GUI は wire | 音声無変更・compose は非 RT | 音声無変更 |
| Compatibility | Win VST3/CLAP のみ実装済・他 OS 未 | Win 条件付き・他 OS 原理的不可が多い | 規格無改変・OS capture 機構依存 | 全 OS・現行実績 |
| Composition | native child view・DComp occlusion 残件 | foreign HWND・DPI/z-order 弱保証 | host 所有 compose・GPUI/DComp 親和 | host 非関与 |
| Lifecycle | L0 ops 成熟 | 最複雑（orphan/focus/lease） | 中（surface lease/generation） | 確立済み |
| Performance | 最良（copy なし） | pixel copy なし・queue 結合コスト | capture+compose の latency/GPU コスト | なし |
| Feasibility | **部分成立（今日動く）** | issue-115 で defer 確定 | 機構あり・入出力実測未了 | **成立・出荷済み** |
| Residual risk | 信頼 plugin 限定 | 高（issue-115 失敗形） | 入力/IME/a11y/latency/製品意味論 | R1 未達 |

## 実現可能性と採用可否の区別

- **A** は技術的に今日動くが、R5/R6（crash/hang 隔離）を構造的に
  満たせない — 「信頼 plugin の dock」としては採用済み経路であり、
  Native Dock 全般の解にはならない
- **B** は Windows で「動く」が issue-115 が確定した通り脆弱であり、
  R9（全 OS）を現状満たさない — 実現可能性は「条件付き存在」、
  採用可否は現行証拠では否
- **C2** は機構の存在が確認でき、isolation を維持したまま R1–R8
  の大部分を設計上満たせる見込み — ただし入力忠実度・latency・
  IME/a11y・製品意味論は **PoC 実測前は採否不能**。実現可能性は
  「有望・未証明」、採用可否は PoC 結果待ち
- **D** は baseline であり採用案ではない

## 推奨

1. **第一候補は C2（window-capture composite）** — L1 の存在理由
   である crash/hang isolation を維持したまま dock 領域表示を
   設計でき、規格準拠 plugin に無改変で適用できる唯一の方式。
   入力・focus・IME・latency の成立性は PoC で判定する
2. **B は保留** — issue-115 の禁止判定を本 ADR が削除しない。
   C2 が PoC で不成立となった場合の再検討対象として、解除条件
   (b)–(d) の充足または新規の実機証拠を条件に残す。B を採用する
   には issue-115 の明示的な再承認が必要
3. **A は L0 trusted 経路として存続** — isolation を要求しない
   利用形態の native dock は既に成立しており、本 ADR の対象外
   だが代替経路として記録する
4. **D は現行維持 + 明示 fallback** — wire v15 の typed verdict
   契約が保証する `Degraded{Floating}` 経路を製品 fallback として
   残す

## 移行影響（採用が決裁された場合）

- **wire**: `OpenGui{Docked}` + `GUI_DOCKED` bit は v15 で定義済み。
  C2 では `ParentLease` が HWND parent ではなく surface/capture
  対象を指す意味論になるため、payload 拡張または新 verb が必要に
  なる可能性が高い — #119 policy に従い `WIRE_VERSION` bump を
  前提とする。`GUI_DOCKED` bit の意味を「child window の capture
  対象としての docked attach」と再定義するか、新 bit を割くかは
  設計決裁事項
- **ruviform-plugin-export（runner）**: C2 では plugin window を
  capture 可能な状態で保持する役割が増える（visible/offscreen
  配置・capture 権限）。入力転送を host→child の OS 入力として
  行う場合、child window への focus/入力配送経路が必要
- **ruviform-plugin-host**: dock slot が foreign HWND parent では
  なく surface texture を持つ構成に変わる。session ops の
  `AttachMode::Docked` 写像先が surface attach に変わる
- **consumer（synvelis）**: dock UX は surface node を dock 領域へ
  貼るだけで済む設計にできる。audio-lens は native dock を使わ
  ない限り影響なし（directive §5.8）
- **evidence**: `evidence/rf1242/docked-capability-boundary.json`
  の全 `NotRun` lane が PoC/実装 lane へ順次置き換わる。現行の
  fail-closed 契約はそのまま維持され、広告しない capability を
  Pass に見せない原則は変わらない

## PoC 計画

技術 PoC の詳細は `docs/designs/rf1242-native-dock-poc.md` を
参照。概要:

- **対象**: Windows 実 OS window、正規 VST3 ABI test editor
  （`test_editor` の実 `IPlugView`）、production `PluginHost` +
  l1-runner child、同一 instance の audio routing
- **positive**: dock 領域への live surface 表示、独立 pixel
  oracle、input/focus 配送、resize/clip、close/detach、state
  整合、RT 非干渉
- **negative/fault**: child crash/hang、editor open failure、
  parent surface 消失、stale lease/generation、detach failure、
  close 中異常終了、Unsupported capability、明示 fallback —
  host 生存だけでなく UI/audio/session/resource の継続範囲を
  独立評価する
- **範囲外**: production 実装、macOS/Linux、CLAP（VST3 先行）、
  物理 audio/MIDI 機器・市販 plugin

## Consequences

- 本 ADR が `proposed` のままの間、Issue #1242 の Native Dock
  製品要求は**未達として保持**される — typed `Unsupported` 契約
  の完成は Native Dock 実現の完了ではない（directive §5.9）
- C2 の PoC が不成立の場合、B の再審査（issue-115 解除条件
  (b)–(d)）または A の isolation 緩和受容のいずれかを人間の
  設計決裁に委ねる — 本 ADR はその判断材料を提供する
- wire v15 の `GUI_DOCKED` bit は「定義済みだが未広告」のまま
  存置する — bit の存在は docked 対応の証拠ではない

## Verification

- 文書レビュー: 本 ADR の比較表が directive §5.6 の評価軸
  （Architecture/Plugin identity/Isolation/RT/Compatibility/
  Composition/Lifecycle/Performance/Feasibility/Residual risk）を
  網羅していること、要求定義が instance 同一性の 3 概念を区別
  していることを確認
- PoC 実測: `docs/designs/rf1242-native-dock-poc.md` の positive/
  negative case が実施され、結果が本 ADR の Feasibility 欄へ
  フィードバックされること
