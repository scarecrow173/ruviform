---
id: "DESIGN-Rf1118InputChunkAttr01"
type: "design"
status: "proposed"
title: "rf#1118 input chunk attribution と最小修正方向"
created: "2026-12-03"
updated: "2026-12-03"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  changes:
    added:
      - type: "file"
        path: "docs/designs/rf1118-input-chunk-attribution.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "../specs/rf1118-input-chunk-attribution.md"
    - "./chunk-timestamp-design.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../../evidence/rf1118/input-chunk-consumer-impact.svg"
  refines: []
  refined-by: []
  derives-from:
    - "../specs/rf1118-input-chunk-attribution.md"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "../../evidence/rf1118/input-chunk-attribution.md"
  defers:
    - "production input contract correction"
  deferred-by: []
---

# rf#1118 input chunk attribution と最小修正方向

## Context

input adapter は backend が 1 回に渡した大きな input buffer を consumer の `frames_capacity` 以下に分割する。分割自体は必要な adaptation である。問題は、分割後の各 chunk に渡す metadata の作り方にある。現行の `chunk_input_timestamp_info` は `callback` と `capture` の両方へ同じ frame-time offset を加算し、provenance をそのまま残す。

`callback` と `capture` は意味が違う。`callback` は host-observed delivery instant、`capture` は capture media timing である。split chunk は backend invocation を複製するものではないため、`callback` を進める根拠はない。逆に、chunk 先頭 frame が元 buffer 内で後ろにある以上、`capture` 相当の media timing は進むのが自然である。この非対称性を分けずに output 修正を写すと、input の意味を壊す。

## First Broken Layer

first broken layer は ruviform adapter の timestamp synthesis である。deterministic fixture では、backend raw `callback` と raw `capture` を単調に与えても、consumer-visible `callback` が逆行した。CPAL、driver、WASAPI、QPC、device position を fail させる入力は使っていない。したがって、この fixture が示す broken invariant は adapter 内部のものである。

破られた invariant は、「backend raw invocation ordering が単調なら、adapter が複製した invocation ordering も逆行しない」である。同一 backend callback から複数 consumer chunk を作るとき、chunk 間で同じ `callback` を繰り返しても ordering は逆行しない。繰り返しは regression ではない。問題になるのは、offset を加えた最終 chunk が次 backend invocation より後ろの時刻を名乗ることである。

## Cause, Trigger, Propagated Effect

cause は invocation instant と media timing の混同である。`frame / sample_rate` は frame 範囲の media offset であり、host が callback を観測した時刻の変化ではない。現行契約はこれを `callback` に加えるため、consumer には存在しない backend invocation が後ろの時刻にあったかのように見える。

trigger candidate は二つの条件の重なりである。第一に backend input buffer が `frames_capacity` を超えて分割される。第二に、分割最終 chunk に加算される offset より、次 backend callback の raw `callback` 差が小さい。fixture では最終 chunk offset が +20 ms、次 callback 差が +10.2198 ms で、consumer-visible delta が −9.7802 ms になった。

propagated effect は主に invocation ordering diagnostics と、それに依存する consumer oracle の誤検出である。sample placement が `capture` または `frame_position` に基づく限り、この `callback` 逆行だけでは sample の media position が後ろへ動くわけではない。ただし、consumer が `callback` を media position として誤用している場合は別の不整合が起き得る。公開契約はその用途を既に禁止している。

## Capture and Provenance Boundary

`capture` は output の `playback` に近い media timing である。連続した capture stream では、1056-frame packet の内部で +0 / +10 / +20 ms に進み、次 packet が frame position 1000 + 1056 = 2056 から始まるなら +22 ms になる。fixture はこの連続性を仮定し、consumer `capture` は逆行しなかった。

ここで注意すべきなのは、逆行可能性と provenance の正直さを混同しないことである。nonzero frame offset の capture instant は backend が直接測った frame 0 instant ではなく、adapter が frame offset と sample rate から合成した値である。現行実装は provenance を変えないため、backend が `Carried` と報告した instant から派生した値も `Carried` のまま consumer に渡る。timestamp 値として media timing を進めることと、その値を backend measured evidence と同じ信頼度で名乗ることは別の問題である。

`capture` の逆行は構造的に必須ではない。raw capture 差が最終 chunk の合成 offset を下回る場合にだけ起きる。連続 capture position では margin は最終 chunk 長であり、fixture では 96 frames = 2 ms である。backend timestamp jitter や clock correlation error がこの margin を超えれば逆行し得るが、live input backend での測定は本 slice にない。したがって capture 逆行は Not observed / No measured regression と記録し、未解決に残す。

## Minimum Production Correction Direction

後続 slice で検討すべき最小方向は次の三つである。

1. split chunk の `callback` は backend invocation instant を共有する。
2. `capture` と `frame_position` は chunk 先頭 frame に対応する media timing / position として進める。
3. nonzero frame offset の合成 `capture` を、backend measured `Carried` と同じ provenance で返さない。

第一の変更だけなら output と同じ見た目になるが、第二の変更まで含めることが input 固有の契約である。`capture` を固定してしまうと、chunk 先頭 frame の capture media timing が失われる。第三の provenance は公開意味に関わるため、単に `Derived` へ置き換えるか、より細かい provenance が必要かは consumer compatibility を含めて後続で決める。fixture が扱うのは現行契約の attribution であり、この設計案の実装ではない。

## Rejected Alternatives

- 現行契約を維持する: deterministic fixture が backend raw monotonic input から consumer `callback` 逆行を作るため、採用できない。
- `callback` と `capture` の両方を固定する: invocation ordering は保てるが、chunk 先頭の capture media timing が失われる。
- output と同じく `playback` だけを進める: input には `playback` 相当の独立 field がなく、この案は現行 type では実現できない。
- adapter 後で clamp する: backend の真の異常と合成 artifact を区別できなくなり、rf#1118 で禁止された hiding と同じ問題を持つ。
- 分割をやめる: consumer capacity contract を破るか backend buffer サイズへ consumer を引きずるため、現実的でない。

## Consumer Impact: Synvelis Input Production

Synvelis input production は `frame_position` を優先し、利用できない場合だけ capture stamp を placement seed / continuity validation に使う。静的には、`callback` 逆行は sample placement の主経路に入らない。WASAPI native path では `frame_position` があるため直接影響は限定的で、CPAL path や position 非報告 backend では capture stamp validation が主経路になる。

capture stamp fallback では、逆行 stamp は continuity violation として扱われ、jitter tolerance を超える逆行は fail-stop 側に進む。fixture が確認した `callback` 逆行はこの validation に直接入らないが、capture synthesis の provenance が不正確なままだと、consumer は派生値を backend measured stamp と同じ信頼度で扱う。live capture 逆行が起きる条件は未測定である。図: [input-chunk-consumer-impact.svg](../../evidence/rf1118/input-chunk-consumer-impact.svg)。

## Verification Notes

- [x] backend raw `callback`/`capture` が単調でも consumer `callback` が逆行する deterministic unit evidence
- [x] 同一 fixture で consumer `capture`/`frame_position` が単調であることの確認
- [x] first broken layer を adapter timestamp synthesis に限定する記録
- [ ] production input contract correction — Deferred、後続 slice
- [ ] live input backend / EXT-L3 evidence — NotRun、本 slice の範囲外

## Deferred Design Concerns

- nonzero offset chunk の capture provenance を `Derived` にするか、現行 enum で足りないなら provenance model を拡張するか
- `frame_position` の synthetic advancement を position contract 上どう説明するか。frame count の厳密な加算だが backend direct measurement ではない
- capture stamp jitter tolerance と split 最終 chunk margin の関係を live backend evidence で測るか
- CPAL no-position input での consumer-visible impact を integration evidence で確認するか
