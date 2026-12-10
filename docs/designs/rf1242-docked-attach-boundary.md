---
id: "DESIGN-Rf1242DockedAttachBoundary01"
type: "design"
status: "proposed"
title: "rf#1242 docked editor attach capability boundary 設計"
created: "2026-12-11"
updated: "2026-12-11"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1242"
  refines:
    - "docs/designs/issue-872-l1-oos-plugin-editor-host.md"
    - "docs/designs/rf1242-generic-l1-artifact-runner.md"
  verified-by:
    - "evidence/rf1242/docked-capability-boundary.json"
metadata:
  issue: 1242
---

# rf#1242 docked editor attach capability boundary 設計

## 目的

Issue #1242 の docked editor attach 残 boundary を、typed capability
contract と fail-closed verdict の形で確定する。実 attach（cross-process
`WS_CHILD`/`SetParent` 系）は Issue #115 の approved 判定と issue-872 の
rf#1242 addendum が禁じる topology であり、本 slice はそれを実装しない。
代わりに「docked を要求したとき各層が何を返すか」「evidence をどう
記録するか」「何があれば lane が走れるか」を機械可読に固定する。

## capability contract（現行実装の確定形）

| 層 | docked 要求時の verdict |
| --- | --- |
| wire 語彙 | `OpenGuiMode::Docked`（`Command::OpenGui` mode=1）。decode は受理するが実装は child 広告次第 |
| 交渉 | `Hello.capabilities` bit4 `WIRE_CAPABILITY_GUI_DOCKED=0x10`。権威は child の `Hello` のみ（`L1GuiCapabilitySource::ChildHello`）— launcher/host は推測も昇格もしない |
| L1 host gate | `L1Instance::execute` が `gui_required_capabilities` で mode 別に要求 bit を決め、未広告なら wire に出さず `Err(HostError::Unsupported)`。post-open verb family は FLOATING/DOCKED どちらかの bit で充足 |
| ops 層 | `L1EditorOps::open(Docked)` は `docked_advertised()` を redeem/wire より先に検査し、未広告なら `Err(EditorOpError::Unsupported)`。`capabilities()` は pre-open に交渉 bit から `dock`/`float` を報告し、open 後は `Opened.capabilities` が supersede する |
| session 層 | `session.open(Docked)` は `Failed{SessionFailCause::Unsupported}` に収束し `Attached{Docked}` を emit しない。`open_or_degrade` だけが `Degraded{Floating}` + `OpenOutcome::Degraded` を明示経路として残し、Native Dock PASS には数えない |
| runner（production artifact runner） | `GUI_DOCKED` を広告しない。`dispatch_gui` が `OpenGui{Docked}` を lazy UI-thread spawn/marshal の前に `Err(HostError::Unsupported)` で拒否し、`run_verb` が同一 verdict を backstop として保持する |
| L0（in-process） | `OpenGuiWithMode{Docked}` は plain `open_gui`（実 docked attach）に写像。`Floating` は `Err(Unsupported)` — L0 に floating 機構はない |

fail-closed の要点: **floating への fallback・generic への退避・
`Degraded` の PASS 昇格はどの層でも起きない**。`Unsupported` は
defined refusal（契約が提供しない）であり、`NotRun`（環境/ topology
が lane を走らせられない）とも `Pass` とも区別される。

## evidence 設計

`evidence/rf1242/docked-capability-boundary.json`（schema
`rf1242.docked-attach-boundary.v2`）が lane 別 verdict の正本。
verdict 語彙は `Pass`/`Fail`/`NotRun`/`Unsupported`/`Degraded`
の 5 値で、`Degraded` は `open_or_degrade` が明示的に選んだ
`Degraded{Floating}` 経路だけを指し docked PASS には数えない。
各 lane は `reason`（なぜ走らないか）・`required_evidence`
（Pass に必要な証拠項目）・`unblock`（何が揃えば走れるか）を持つ。

lane 分割（Issue 受入候補に対応）:

- `vst3_docked_open` / `clap_docked_open` — same stable instance の
  audio routing activation と docked editor open の両立。必要証拠は
  同一 `PluginHandle` での Activate + `OpenGuiWithMode{Docked}` →
  `Opened`（floating 代替なし）+ artifact SHA-256/wire version/
  instance handle の機械可読 binding。
- `parent_native_container` — real child HWND が host-owned
  container 配下に実際に parent されること（`GetParent`/
  `WindowFromPoint` oracle）、dock 領域内 pixel、close 時の orphan
  HWND 不在。toplevel fallback は証拠にならない。
- `resize` / `close` / `focus` / `input` — docked surface 上の
  `SetGuiSize`/`CloseGui`/`SetGuiFocus`/`SendGuiKey` の defined
  reply、plugin view geometry receipt、pixel diff、OS focus
  receipt、fixture 記録の key 到達、host UI queue への入力結合
  症状（Issue #115 の失敗形）がないこと。
- `rt_noninterference` — GUI verbs 実行中の audio processing が
  matched-clean を維持し、RT callback blocking が GUI ops に
  帰属しないこと（既存 L1 audio oracle の counter/passthrough
  証拠）。

現時点の全 lane verdict は `NotRun` — attach が存在しないため
測定対象がなく、`Unsupported`（契約拒否）とも区別される。
capability contract 自体の fail-closed verdict は unit/E2E test
（`editor_session_l1.rs` の 2 pin、`l1_runner_e2e.rs` の defined
rejection、generic artifact runner の `GUI_DOCKED` bit 非広告
assert、`l1/mod.rs` の gate unit test）が固定する。

## unblock 条件

実 attach lane が走るには次の両方が要る。

1. **承認済み topology**: cross-process window を host dock に
   見せる代替機構（compositing/proxy 等）の別 ADR 承認 —
   input-queue coupling・UIPI/integrity・lifetime/race・
   focus/input 所有・RT 非干渉・crash/hang 分離を壊さないことが
   条件（issue-872 addendum の再掲）。その ADR で child が
   `GUI_DOCKED` を広告する runner が定義される。
2. **real evidence**: VST3/CLAP test editor artifact での
   same-instance routing + docked open、上記 per-lane 証拠項目を
   満たす interactive Windows lane の実行記録。

in-process `create_sendable` 経路は本 Issue の boundary 外
（factory semantics は変更しない）。それが証明されれば L0 の
実 docked attach が same-instance routing と両立する別 lane と
して評価できるが、L1 の cross-process docked とは別の証拠である。

## 本 slice の変更

- runner: `dispatch_gui` に `OpenGui{Docked}` の pre-marshal
  `Err(Unsupported)` を追加（doc が既に謳っていた「UI mechanism
  を要しない defined rejection」を実装に一致させ、doomed verb が
  lazy UI thread を spawn しないようにする）。`run_verb` に同一
  verdict の明示 arm を backstop として保持。
- docs: `L1EditorOps`/`negotiated_gui_capabilities`/`OpenGuiMode`
  の記述を wire v15 の 2-bit 交渉 reality に合わせて更新
  （`Docked` は「常に refused」ではなく「未広告なら refused」）。
- tests: `editor_session_l1.rs` に Windows E2E 2 本 — composite
  gate → ops → session の fail-closed verdict と、明示
  `open_or_degrade` の `Degraded{Floating}` 経路。
- evidence: boundary JSON を v2 schema に拡張し、lane 別の
  required evidence と unblock 条件を機械可読化。

## Out of Scope

- cross-process docked attach の実装（別 ADR + real evidence が前提）
- `create_sendable`/audio routing activation semantics
- consumer 側（synvelis/audio-lens）の dock UI
- CI workflow
