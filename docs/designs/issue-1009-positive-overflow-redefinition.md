---
id: "DESIGN-1009PosXrunRedefA3qZ"
type: "design"
status: "draft"
title: "positive capture overflow の正式 Unsupported 再定義（Issue #1009）"
created: "2026-12-02"
updated: "2026-12-02"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1009"
  changes:
    added:
      - type: "file"
        path: "docs/designs/issue-1009-positive-overflow-redefinition.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
    - "docs/designs/issue-1009-non-notification-capture-xrun.md"
    - "docs/designs/issue-1009-output-render-underrun.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "POLICIES.md"
    - "docs/designs/issue-629-provisioning-runbook.md"
    - "evidence/rf1009/positive-overflow-redefinition.md"
    - "evidence/rf1009/content-gap-zero-fill-implementation.md"
    - "evidence/rf1009/non-notification-capture-xrun-investigation.md"
  refines:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
    - "docs/designs/issue-1009-non-notification-capture-xrun.md"
  refined-by: []
  derives-from:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
    - "docs/designs/issue-1009-non-notification-capture-xrun.md"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "POLICIES.md"
  defers: []
  deferred-by: []
---

# positive capture overflow の正式 Unsupported 再定義（Issue #1009）

## Context

Issue #1009 の positive `capture-overflow-drop-input` は、notification completion の抑止で capture overrun を作り、adapter が forward frame-position gap と typed `DeviceError::Xrun` を観測する case として設計された。しかし run `46377993502` で、対象の shared-mode capture stream は non-notification `AllocateAudioBuffer` で動き、notification registration と packet completion interface が使えないことが確定した。`docs/designs/issue-1009-non-notification-capture-xrun.md` の NN3 は、この契約の内側では position・ring buffer・timestamp correlation を壊さずに missing frame/drop を表現できないと判断した。

本書は、その判断に対する remediation direction を確定する。positive case を non-notification shared-mode capture では正式な **Unsupported** に再分類し、AC3 の解釈変更、adapter mapping 層だけを対象にする property-based 検証、残余の OS 挙動の未知を記録する。stream contract 変更、exclusive-mode capture、driver 注入機構の追加、adapter public contract の変更は行わない。

## 確定事項

| ID | 決定 | 結論 |
| --- | --- | --- |
| PR1 | positive case の再分類 | non-notification shared-mode capture の positive `capture-overflow-drop-input` は、契約上 deterministic injection が成立しないため正式な Unsupported とする。一時的な Fail や未調査の NotRun ではない |
| PR2 | 再分類の根拠 | NN3 の反証表と run `46441303988` attempt 1 の実測を根拠にする。実測では typed `DeviceError::Xrun`=0、`ClockDiscontinuity`=0、forward frame-position gap=0 であり、workflow success を Pass とみなさない |
| PR3 | AC3 の解釈変更 | AC3 の「drop/gap/underrun の evidence」は、すべての種類が typed Pass evidence を持つことではなく、実行可能な case の Pass/Fail evidence と、契約上成立しない case の Unsupported 根拠を区別して記録することと解釈する。この解釈変更は Issue 上に明示する。本書は AC3 の充足や Issue close を宣言しない |
| PR4 | production 契約 | adapter public contract、driver、harness、controller、schema、workflow の production 挙動は変えない。観測のためだけに stream contract を変えない |
| PR5 | adapter mapping 層 | `PositionTracker::classify_and_reanchor` と `handle_packet` の position 系列から error 種別・通知順序・epoch re-anchor への写像は、WASAPI の下にある adapter 内部契約として property-based 検証を持つ。この検証は driver→OS→adapter の実経路や shared-mode OS 配送層の観測可能性を示さない |
| PR6 | 残余の未知 | production で自然に起こり得る shared-mode capture overrun が、forward device-position gap または `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` として WASAPI から観測できるかは未検証の OS 挙動である。決定的注入が不能なため、この slice では検証できない |
| PR7 | negative control | `capture-content-gap-input-negative` の Pass は content gap negative control の evidence であり、positive overflow evidence へ転用しない。sample gap、zero-fill diagnostic、registry readback、cleanup は typed Xrun oracle に昇格しない |
| PR8 | 再評価条件 | Microsoft/WASAPI が shared-mode capture overrun の user-mode 観測契約を公開する、ruviform が exclusive-mode capture を製品機能として採用する、または別の信頼できる backend fact が示された場合にだけ再評価する。統計的 soak や非決定的負荷試験を AC3 の根拠にしない |

## AC3 の解釈変更

AC3 の条文は、仮想 endpoint で決定的に注入した drop/gap/underrun が確定した oracle で観測できる provisioned 実走 evidence を要求する。字義どおりには、positive capture drop と output render underrun に typed adapter evidence が必要である。現行の公開契約では、その evidence は input positive でも output render underrun でも作れない。

本書で採る解釈は次のとおりである。AC3 は、drop/gap/underrun のすべてを Pass に見せることを要求しない。実行可能な注入では case JSON・artifact・run id を伴う Pass/Fail evidence を要求し、契約上成立しない注入では Unsupported とその反証根拠を要求する。したがって negative `capture-content-gap-input-negative` は Pass 済みの evidence であり、positive `capture-overflow-drop-input` と output render underrun は調査済み Unsupported の evidence である。

これは受入条件の縮小である。黙って capability matrix だけを書き換えると、未達の typed evidence を Unsupported へ隠すことになる。そのため、evidence には Issue へ投稿するための解釈変更コメント文案を残し、投稿と最終判定は Coordinator に委ねる。本 slice は Issue を close しない。

## positive case を Unsupported とする根拠

NN3 の反証表は、non-notification shared-mode capture に残る公開 surface を検討している。zero-fill は内容欠損であって drop ではない。position stall は `KSPROPERTY_AUDIO_POSITION` の報告を真の record position とずらす。forward jump は ring buffer 内容または timestamp correlation と矛盾する。backward jump と duplicate は loss ではない。consumer の自然な遅延は driver が制御できない。したがって、公開契約を保ったまま missing frame/drop を表現する方式がない。

この結論は設計上の反証であり、run `46441303988` attempt 1 の実測と一致する。positive case では workflow job と driver build が成功しても、typed `DeviceError::Xrun`、 `ClockDiscontinuity`、forward frame-position gap はすべて 0 だった。negative case は同じ run で `sample_gap_detected=true`、typed Xrun=0、`ClockDiscontinuity`=0、forward gap=0 の Pass だった。両者の差は、negative content gap が notification-independent な frame quantum で成立する一方、positive drop が non-notification shared-mode capture では成立しないことを示す。

## adapter mapping 層の property-based 検証

adapter mapping 層は、OS が position 系列と flag をすでに adapter へ渡した後の写像を担う。対象は `crates/ruviform-audio-device/src/wasapi_input.rs` の private seam で、`PositionTracker::classify_and_reanchor` と `handle_packet` である。property-based 検証は、contiguous、forward gap、backward jump、reset、random、zero-width、`u64` 境界を含む position 系列を生成し、少なくとも次の性質を確認する。

1. 分類は、パケット到着前の expected position と観測 position の大小関係に一致する。
2. forward gap では `DeviceError::Xrun` が `DeviceError::ClockDiscontinuity` より先に通知される。
3. tracker 起因と flag 起因の `ClockDiscontinuity` は重複しない。
4. mismatch 後は観測 position へ re-anchor され、後続の contiguous packet を新しい epoch に対して判定する。
5. 任意入力で panic せず、expected position の更新は `u64` 境界で saturating する。

この検証が示すのは adapter 内部写像の性質だけである。virtual driver が作った drop が WaveRT、Windows audio engine、WASAPI を通って同じ position 系列として届くことは示さない。shared-mode OS 配送層で overrun が可観測に surface するかも示さない。この境界はテストコメントにも明記し、property test の Pass を EXT-L3 positive evidence と混同しない。

## 残余の未知と黙って Pass にしない運用

production の shared-mode capture で overrun が起きたとき、WASAPI が forward device-position gap または `DATA_DISCONTINUITY` を返すかは未検証である。rf#1002 run `45575005948` の `xrun_probe` では、active stream callbacks=423 に bounded user-mode starvation を与えても typed xrun、clock discontinuity、stream invalidation、その他 error はすべて 0 だった。この実測は overrun の発生そのものを証明しないが、user-mode 側の負荷だけでは観測可能な signal を作れないことを示す。

したがって capability matrix には、positive deterministic injection を Unsupported と記録するだけでなく、自然 overrun の WASAPI surface が未検証であることを残す。adapter mapping property test と negative control Pass から、positive end-to-end が観測可能であるかのような印象を与える記述は避ける。

## stream contract 変更を採らない理由

exclusive-mode capture では notification allocation を得られる可能性がある。しかし、その経路で evidence を採っても、製品が使う shared-mode capture の観測可能性は検証できない。device sharing、latency、format negotiation、adapter public contract も変わる。output render underrun の設計は、観測のためだけに exclusive mode へ移ることをすでに採用していない。

exclusive-mode capture を低遅延製品機能として採るかは独立した製品判断である。その判断が行われた場合に限り、notification allocation の測定 spike と positive end-to-end evidence を別 slice で再評価できる。本 slice ではその spike も行わない。

## 責務分担の確定

| layer | 担うこと | 担わないこと |
| --- | --- | --- |
| driver | negative content gap の frame quantum zero-fill と diagnostic。positive notification suppression は notification-capable contract に限定される歴史的実装として残る | non-notification shared-mode capture で drop を表現する責務。position-ring-timestamp correlation を破る注入 |
| adapter | 受け取った position/flag を `DeviceError` へ写像し、epoch re-anchor と dedup を保つ | overrun の推測。padding、timing、zero-fill、driver trace から typed Xrun を作ること |
| test harness | negative control の観測、case JSON、counters、Unsupported の正直な記録 | contract 上不成立の positive case を Pass/Fail 判定対象として扱うこと |
| provisioning/workflow | scenario write/cleanup、artifact provenance、case 実行の前提整理 | workflow success や registry write を adapter observation の代用にすること |
| docs/evidence | AC3 解釈変更、Unsupported 根拠、mapping 検証の境界、残余の未知を記録する | typed positive evidence がないことを隠すこと |

## realtime path の制約

本 slice は driver production コードを変更しない。したがって realtime path の allocation-free・bounded・DISPATCH_LEVEL で floating point を使わないという実装条件に新しい証拠は発生しない。NN6 の制約は negative content gap implementation と将来の注入実装に対する契約として残る。positive case を Unsupported に再分類しても、この制約を緩めない。

## 後続 gate の境界

1. `docs/designs/issue-629-provisioning-runbook.md` の input capture overflow 行を正式 Unsupported へ更新し、run `46441303988` attempt 1、NN3、残余の未知を参照する。
2. `evidence/rf1009/positive-overflow-redefinition.md` に検証結果と Issue コメント文案を記録する。Issue への投稿は Coordinator が行う。
3. docs index は Coordinator が統合時に整備する。本 slice の Worker は index を編集しない。
4. positive overflow の typed provisioned evidence は採取しない。branch-ref `virtual-audio-driver-probe.yml` の新規実走も行わない。

## Issue 受入条件との対応

| 受入条件 | 本 slice の結果 |
| --- | --- |
| oracle 種類と adapter mapping 差分 | 既存設計を維持し、positive Unsupported でも typed Xrun/forward gap/`ClockDiscontinuity` の oracle を緩めないことを確定した |
| driver 注入面と adapter 観測契約の責務分担 | 本書の責務表で確定した。driver は contract 上不成立の drop を表現せず、adapter は推測を typed Xrun にしない |
| deterministic injection の provisioned 実走 evidence | positive capture drop は正式 Unsupported。negative content gap の Pass は採取済み。AC3 の解釈変更を記録するが、充足宣言はしない |
| realtime path | production 実装変更なし。既存 invariant を維持する |
| capability matrix/runbook | input capture overflow 行を Unsupported へ更新する。未対応部分を NotRun と混同しない |
| `mise run` の対象 lane | 対象 crate と docs hygiene lane の結果を evidence と PR に記録する |

## 残リスク

第一に、本書の Unsupported は公開契約に基づく設計判断であり、Windows audio engine の内部挙動が変われば再評価できる。ただし undocumented 挙動を偶然観測できたとしても、公開契約として採用する判断は別に必要である。

第二に、adapter mapping property test は製品コードの回帰を抑えるが、OS 配送層の欠損を補わない。読み手が property test の存在を end-to-end evidence と誤読しないよう、matrix、evidence、テストコメントで同じ境界を繰り返す。

第三に、positive case の Unsupported は Issue 受入条件の解釈変更を伴う。Coordinator が Issue に記録するまでは、capability matrix の更新だけをもって受入条件が合意されたとみなさない。
