---
id: "SPEC-Rf1118AdapterChunkAttribution01"
type: "spec"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-adapter-chunk-attribution.md"
  references:
    - "docs/specs/rf1118-cpal-raw-probe.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "docs/specs/issue-1034-render-timestamp-contract.md"
    - "docs/designs/chunk-timestamp-design.md"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の adapter chunk timestamp attribution diagnostic slice の契約を定める。目的は、consumer に観測された output callback timestamp regression について、CPAL/WASAPI raw 系列・adapter 観測系列・決定的単体テスト・旧 artifact の pattern 照合を同じ語彙で結び付け、原因層の直接証拠と推論の境界を固定することである。

本 slice は診断・帰属 slice であり、production 修正ではない。production semantics、公開 Clock API、consumer oracle、driver、CPAL/vendor 実装、docs index は変更しない。clamp、smoothing、monotonicize、backend raw timestamp の fresh-QPC 置換などの症状隠蔽も行わない。将来の設計選択肢は `docs/designs/rf1118-adapter-chunk-attribution.md` に記録するが、ここでは採択も実装もしない。

## 現行経路の事実

現行の output path は次の構成を持つ。

1. vendored CPAL WASAPI output は、1 回の backend data callback で requested buffer frames を超える大きな frame count を渡しうる。run 46988650530 では `padding_frames=0` / `available_frames=1056` の callback が観測された。
2. `DataCallbackState::handle` は CPAL timestamp を受け取り、`map_output_timestamp` は backend 報告順序を補正せず `OutputTimestamp` へ写像する。この層は backward step を clamp しない。
3. `write_interleaved` は backend callback の frame count が scratch capacity を超える場合、capacity ごとの複数 chunk に分割して consumer callback を呼ぶ。
4. `chunk_timestamp_info` は chunk 先頭 frame offset に対して `frame_offset * 1e9 / sample_rate` ns の整数オフセットを計算し、`callback` と `playback` の両方へ同量加算する。48 kHz / capacity 480 frames では 480 frames ごとに正確に +10 ms である。
5. したがって 1056 frames / capacity 480 frames の backend callback は consumer から frames `[480, 480, 96]` の 3 callback として見え、合成 callback offset は +0 ms / +10 ms / +20 ms になる。

input path にも `read_interleaved` / `chunk_input_timestamp_info` による類似の合成がある。ただし本 slice の測定証拠は output path に限定され、input path の regression を実測的に帰属したものではない。

## 現行契約と矛盾

承認済みの chunk timestamp synthesis 契約（`docs/specs/chunk-timestamp-synthesis.md` と `docs/designs/chunk-timestamp-design.md`）は、chunk 先頭フレームのバッファ内オフセットを `callback` と `playback` の両方へ同量加算することを要求する。

一方、承認済みの rf1034 timestamp 契約（`docs/specs/issue-1034-render-timestamp-contract.md`）と `OutputTimestamp` rustdoc は、`callback` を backend に通知された / callback fired の instant と定義し、同一 stream epoch 内の単調性を consumer oracle として使う。chunk 1 以降に現在 adapter が渡す値は、backend invocation instant ではなく、バッファ内位置から合成した chunk-start instant である。

したがって現行実装は 2 つの承認済み契約を同時には満たせない。chunk timestamp synthesis 契約どおりに `callback` を進めると、その値は invocation instant ではなくなり、次の backend invocation が最終 chunk の合成 chunk-start instant より早いとき単調性 oracle 上の backward jump を生じる。逆に invocation instant を保つなら、現行の chunk synthesis 契約が要求する callback 加算を外す必要がある。本 slice はこの矛盾を記録するが、解決案を採択しない。

## backward jump の成立条件と式

backend invocation の base callback instant を `T0`、その callback が渡す frame count を `N`、scratch capacity を `C`、sample rate を `R` Hz とする。chunk 先頭 frame は `0, C, 2C, ...` で、最終 chunk 先頭は次式である。

```text
F_last = floor((N - 1) / C) * C
O_last = floor(F_last * 1_000_000_000 / R) ns
L_last = T0 + O_last
```

次の backend invocation instant を `T1` とすると、consumer-visible callback series は `T1 < L_last` のとき backward jump する。観測 delta は次式である。

```text
delta = T1 - L_last = (T1 - T0) - O_last
```

48 kHz / capacity 480 frames / `N=1056` では chunk offset は +0 ms / +10 ms / +20 ms である。run 46988650530 r01-control では `T1 - T0 = 10,219,800 ns` なので、`delta = 10,219,800 - 20,000,000 = -9,780,200 ns` となる。split chunk callback 自体は同一 backend callback 内で数十 µs 間隔で発火しうるが、合成 timestamp は media frame position に基づき 10 ms 刻みで進む。次の backend callback が最終合成 chunk-start より早く到来すると、host 時系列では正順でも consumer-visible callback timestamp は逆行する。

旧 artifact に見られる約 -1.5 ms の backward jump は、split 後の +10 ms chunk に対して次 backend callback が base から約 8.5 ms 後に到来する形と一致する。run 46988650530 の -9.8 ms / -10.9 ms は、1056 frames 分割の最終 +20 ms chunk に対し、次 backend callback がそれより近い時刻に到来する形である。旧 artifact には CPAL write window がないため、この一致は直接証明ではなく pattern correlation として扱う。

## 帰属ルール

本 slice では事実・推論・未解決を分ける。

### 事実として扱ってよいこと

- run 46988650530 の対象 case で、CPAL raw callback、CPAL playback、raw QPC、stream position、device position の regression は 0 である。
- adapter playback regression も 0 であり、regression は adapter callback timestamp に限定される。
- CPAL write window と adapter supply-frame cursor / frame count の対応付けは、r01-control で complete 120、r03-post8_47ms で complete 118、frame mismatch / cursor mismatch / missing / unconsumed はいずれも 0 である。
- 大きな backend write window 内の adapter chunk は +0 ms / +10 ms / +20 ms で、次 write window の adapter callback は CPAL raw callback と一致する。
- 決定的単体テストは、monotonic な backend raw callback 入力から consumer-visible callback timestamp が逆行しうることを再現する。

### 推論として扱うこと

- 上記の直接証拠は、対象 event について ruviform adapter の chunk timestamp synthesis が原因層であることを支持する。
- initial callback、drain、delayed wake などが `padding_frames=0` / `available_frames=1056` の大きな backend callback を生じる条件は inducing condition であり、原因層そのものではない。trigger と cause を混同しない。
- 旧 artifact の event は、正確な +10ms split、100µs 未満の host 間隔、連続 supply cursor、+10ms 未満の次 base、backstep 量の一致から同型 pattern と相関する。ただし CPAL write window がないため直接証明ではない。

### 未解決として残すこと

- 旧 artifact の全 regression event が同じ原因層だったかの最終確定。
- input path の類似合成が実害を持つかどうか。本 slice に measured evidence はない。
- 契約矛盾をどう解消するか（公開 API 意味論、consumer oracle、chunk media timing の分離）。
- production 修正後に regression を消すこと。本 slice は修正しない。

## 証拠要件

帰属証拠は少なくとも次を含む。

1. 決定的単体テスト `stream.rs::tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps` の入力、期待 frames、期待 callback timestamp、delta を固定すること。
2. analyzer `evidence/rf1118/analyze_adapter_chunk_attribution.py` が生成する machine-readable JSON、run 46988650530 の CPAL/adapter 対応表、旧 run pattern 照合表を provenance 付きで残すこと。
3. artifact provenance として run id、artifact id、artifact digest、head SHA を記録すること。
4. CPAL raw regression、adapter regression、write-window/cursor correlation、host interval、padding/available frames を分けて報告し、1 個の合成 verdict に潰さないこと。
5. 旧 evidence を直接証明と pattern correlation に混同せず、旧 event を説明しないまま Issue close の根拠にしないこと。

詳細な Pass/Fail/NotRun 規則は `docs/test-specs/rf1118-adapter-chunk-attribution.md` に従う。
