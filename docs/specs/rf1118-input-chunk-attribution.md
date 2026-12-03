---
id: "SPEC-Rf1118InputChunkAttr01"
type: "spec"
status: "proposed"
title: "rf#1118 input chunk timestamp measured attribution"
created: "2026-12-03"
updated: "2026-12-03"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  changes:
    added:
      - type: "file"
        path: "docs/specs/rf1118-input-chunk-attribution.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "./chunk-timestamp-synthesis.md"
    - "./rf1118-output-callback-timestamp-fix.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "./rf1118-adapter-chunk-attribution.md"
    - "../designs/rf1118-input-chunk-attribution.md"
    - "../test-specs/rf1118-input-chunk-attribution.md"
  refines: []
  refined-by: []
  derives-from:
    - "./chunk-timestamp-synthesis.md"
    - "./rf1118-output-callback-timestamp-fix.md"
  derived-by: []
  verifies: []
  verified-by:
    - "../test-specs/rf1118-input-chunk-attribution.md"
  references:
    - "../../evidence/rf1118/input-chunk-attribution.md"
  defers:
    - "input production semantics correction"
  deferred-by: []
---

# rf#1118 input chunk timestamp measured attribution

## What Should Be Built

この slice は production 修正ではなく、input path の split chunk timestamp synthesis に対する measured attribution を固定する。`crates/ruviform-audio-device` が backend input buffer を `frames_capacity` 以下の consumer chunk に分割するとき、現行契約では `callback` と `capture` の両方へ chunk 先頭 frame の時間 offset を加算する。backend raw timestamp が単調でも、この合成によって consumer-visible `callback` が逆行し得ることを deterministic fixture で確認する。

`capture` と `frame_position` は media timing / position を表し、chunk 内 frame 範囲に応じて進む。一方、`callback` は host-observed delivery instant であり、consumer chunk ごとに新しい backend invocation が発生するわけではない。したがって、`callback` に media position の offset を加える現行合成は、公開契約上の意味を混同する。本書はその事実を attribution evidence として固定し、production 契約の修正自体は後続 slice に残す。Refs #1118。

## Why Now

rf#1118 の output 側では、同じ構造が production 修正済みである。PR #1143 以降、output split chunk は backend invocation instant を共有し、`playback` だけが進む。input path には同型の分割構造があるが、output と同じ実害が input でも起きるという measured evidence はなかった。この差を曖昧なまま production input path を変更すると、`capture` の media timing としての意味まで誤って output と同じ扱いにする危険がある。

確定したい問いは二つである。第一に、input adapter 単独で consumer-visible timestamp の逆行を作り得るか。第二に、逆行が起きるとして、それは `callback` ordering の問題か、capture media timing の問題か。答えは同じではない。deterministic fixture では、連続した capture position を仮定した backend raw input に対し、`callback` だけが逆行し、`capture` と `frame_position` は単調に進んだ。

## Users and Value

- adapter 保守担当者: output 修正を input へ機械的に写さず、どの instant を直すべきか判断できる
- Synvelis input production 担当者: capture stamp validation と frame position placement のどちらが影響を受けるかを切り分けられる
- 検証担当者: deterministic unit evidence と未実施の live input evidence を混同しない

## Scope

### In Scope

- input split chunk timestamp synthesis の現行契約をコード・公開契約・docs から固定する
- output PR #1142 と同型の deterministic fixture を input path に追加する
- backend raw input が単調でも adapter 後の consumer-visible `callback` が逆行し得るかを分類する
- first broken layer、cause、propagated effect、trigger candidate を記録する
- 必要な production 契約修正の方向を設計提案として残す
- Synvelis input production の capture stamp fallback/validation への静的影響を図示する

### Out of Scope

- input production semantics の修正
- `InputTimestamp`、`InputCallbackInfo`、`TimestampProvenance` など公開型・公開契約の変更
- timestamp clamping、smoothing、monotonicize、fresh-QPC 置換
- driver、CPAL、vendor 実装の修正
- EXT-L3 workflow 変更、upstream SysVAD 比較、Issue close
- live capture device / provisioned audio path における input regression の測定

## Fixed Current Contract

`InputTimestamp.callback` は host が input callback を観測した delivery instant であり、recorded sample の ADC capture instant ではない。`InputTimestamp.capture` は backend が報告した frame 0 の capture instant と provenance であり、利用不能な backend では `None` が正直な値である。`InputCallbackInfo.frame_position` は backend が capture-clock position を報告する場合の frame 0 の位置である。

CPAL adapter path では、backend input timestamp は `map_input_timestamp` で補正なしに `InputTimestamp` へ写像され、`frame_position` は `None` になる。WASAPI native path では、backend が報告する capture QPC と device position が入り、`frame_position` は `Some` になる。どちらの path も、その後は共通の `InputCallbackState::handle` と `read_interleaved` を通る。

`read_interleaved` は backend input buffer が `frames_capacity` を超えると複数 chunk に分割し、chunk ごとに consumer callback を呼ぶ。frame offset が 0 より大きい chunk では `chunk_input_timestamp_info` が `callback` と `capture` の両方に `frame / sample_rate` の offset を加算し、`frame_position` にも同じ frame 数を加算する。provenance と clock domain は変えない。

## Measured Classification

deterministic fixture の raw input では、1056 frames / 48 kHz / capacity 480 frames の backend input callback と、それに続く 480-frame backend input callback を与える。raw `callback` 差は +10.2198 ms、raw `capture` 差は +22 ms で、どちらも単調である。

adapter 後の consumer `callback` は +0 ms / +10 ms / +20 ms / +10.2198 ms となり、3 件目から 4 件目で −9.7802 ms 逆行する。first broken layer は ruviform adapter の `chunk_input_timestamp_info` であり、CPAL、driver、WASAPI、QPC の raw regression ではない。trigger candidate は、大きな backend input buffer の分割に続いて、分割最終 chunk の合成 offset より小さい間隔で次 backend callback が来ることである。

同じ fixture では consumer `capture` は +0 ms / +10 ms / +20 ms / +22 ms、consumer `frame_position` は 1000 / 1480 / 1960 / 2056 で、どちらも単調である。この結果は「capture は常に逆行しない」を意味しない。capture 系列の逆行条件は raw capture 差が分割最終 chunk の合成 offset より小さいことであり、連続 capture position を正確に反映する backend なら通常は満たされない。ただし、backend timestamp jitter や clock correlation error が残り frame 分の margin を超える場合は逆行し得る。live backend でその条件が起きるかは未測定であり、本 slice では No measured regression として扱う。

## Evidence Boundaries

- Fact: 現行 input adapter は offset chunk の `callback` と `capture` を同じ量だけ進め、provenance を変えない。
- Fact: deterministic unit fixture で backend raw `callback`/`capture` が単調でも consumer `callback` が −9.7802 ms 逆行した。
- Fact: 同じ fixture では consumer `capture` と `frame_position` は逆行しなかった。
- Inference: `callback` 逆行は backend invocation instant へ media position offset を混ぜたことに起因する。
- Inference: `capture` の合成方向自体は media timing として妥当だが、backend measured frame 0 から派生した値を `Carried` のまま返す点は provenance 契約と緊張する。
- Unresolved: live input backend で consumer `capture` 逆行が起きるか。未測定であり、No measured regression と記録する。
- Unresolved: CPAL no-position path で実害がどの程度出るか。静的には capture stamp validation への影響が主経路だが、live evidence はない。

## Required Direction, Not Implementation

production 修正が必要な最小方向は、split chunk で `callback` を backend invocation instant のまま共有し、media timing である `capture` と `frame_position` だけを進めることである。同時に、nonzero frame offset の `capture` を backend measured `Carried` のままにしない扱いを検討する。具体契約と互換性判断は後続 slice で行い、この slice では実装しない。

## Non-goals

- adapter 後の timestamp を clamp して逆行を見えなくすること
- `capture` を `callback` と同じく固定値化すること
- backend raw timestamp が既に逆行する入力を adapter で補正すること
- output 側修正の再検証や再実装
