---
id: "DESIGN-Rf1118AdapterChunkAttribution01"
type: "design"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution 設計メモ"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
  references:
    - "docs/designs/chunk-timestamp-design.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "docs/specs/issue-1034-render-timestamp-contract.md"
    - "docs/adr/select-audio-device-backend.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution 設計メモ

## 設計メモの位置づけ

本書は Issue `scarecrow173/ruviform#1118` の diagnostic/attribution slice における将来設計の検討空間を記録する。現行契約矛盾の解消案を列挙し、互換性・影響・禁止事項を整理するが、**どの案も採択せず、実装もしない**。本書の記載は production 変更の承認ではない。

現行では、chunk timestamp synthesis 契約は `callback`/`playback` の双方に chunk-start offset を加算する一方、rf1034 timestamp 契約と `OutputTimestamp` rustdoc は `callback` を backend invocation/callback-fired instant と定義し、その単調性を oracle に使う。adapter が backend callback を複数 chunk へ分割すると、chunk 1 以降の `callback` は invocation instant ではなく synthesized chunk-start instant になるため、契約間で意味が衝突する。

## 将来の設計選択肢

### A. chunk 間で同一 callback invocation instant を共有し、playback のみを進める

backend invocation instant を全 chunk で同一に保ち、chunk-start offset は `playback` など media timing 側だけへ適用する案。

| 観点 | 影響 |
| --- | --- |
| 互換性 | rf1034 の invocation/callback-fired 意味と単調性 oracle には整合しやすい。一方で、承認済み chunk timestamp synthesis 契約の「callback/playback の両方へ同量適用」を変更する契約 revision が必要 |
| consumer 影響 | callback を invocation ordering/diagnostics に使う consumer は保護される。callback を chunk media position として使っていた consumer は playback または別値へ移行が必要 |
| 精度 | playback は引き続きバッファ内位置に基づく推定であり、backend-measured per-chunk instant ではない |
| 実装影響 | adapter 内部の合成分担を見直すだけで済む可能性があるが、公開契約の意味整理が先決 |

### B. callback を synthesized chunk-start instant と再定義する

現行挙動を追認し、`callback` を backend invocation ではなく chunk-start/media timing 値と定義し直す案。

| 観点 | 影響 |
| --- | --- |
| 互換性 | rf1034 契約と `OutputTimestamp` rustdoc の意味を破壊的に変更する。同一 stream epoch 内単調性 oracle も再設計が必要 |
| consumer 影響 | callback を backend 通知時刻として使う consumer は意味を失う。既存 regression oracle の解釈を全改訂する必要がある |
| 精度 | media position としては説明しやすいが、backend scheduling/invocation diagnostics は別経路が必要になる |
| 実装影響 | コード変更は小さくても、公開契約・docs・oracle・consumer migration は大きい |

### C. invocation instant と chunk-start/media timing を公開型で分離する

公開 timestamp 型に backend invocation instant と chunk-start/media timing を別フィールドまたは別型で持たせる案。

| 観点 | 影響 |
| --- | --- |
| 互換性 | 意味分離としては最も明示的だが、公開 API 変更であり、既存 consumer の migration と後方互換方針が必要 |
| consumer 影響 | invocation ordering、media placement、diagnostics を混用せず選択できる。ただしどの値が必須/optional か、provenance をどう表すかを確定する必要がある |
| 精度 | backend 実測値とバッファ位置推定値を provenance 付きで区別できる可能性がある |
| 実装影響 | `OutputTimestamp`/`OutputCallbackInfo`、input 側の対称性、MasterClock wiring、consumer oracle、docs/test を跨ぐ設計変更になる |

### D. consumer oracle の役割を分離する

`playback` を media timing oracle、`callback` を backend invocation diagnostics oracle として、consumer 側の判定役割を分ける案。

| 観点 | 影響 |
| --- | --- |
| 互換性 | 公開型を即時変更せずに oracle 解釈を整理できる可能性がある。ただし rf1034 の正式 oracle 変更であり、無条件緩和にはできない |
| consumer 影響 | playback を media timing に使う consumerには有利。一方、`playback` は backend 依存・optional で、hardware latency 見込みを含むため、 invocation ordering の代替として万能ではない |
| 精度 | media timing と callback diagnostics を混ぜずに評価できるが、playback 不在時の契約を別途必要とする |
| 実装影響 | adapter 本体より consumer harness、oracle docs、evidence 分類の変更比率が高い |

### E. chunk 分割を禁止する

backend callback frames を 1 回の consumer callback で処理できるよう、scratch/capacity を常に backend 最大へ合わせる、または大きな backend callback を拒否する案。**非推奨**とする。

| 観点 | 影響 |
| --- | --- |
| 互換性 | timestamp 意味の衝突は回避できるように見えるが、現行の bounded chunking 設計を根本変更する |
| consumer 影響 | 巨大 callback による RT 負荷、latency、メモリ確保、処理時間の上限悪化を consumer へ移す |
| 精度 | backend から大きな frame count が来る条件自体は残る |
| 実装影響 | 事前確保 scratch は backend 報告上限や hard cap 超過を吸収するために存在する。無制限バッファを許す設計は RT/メモリ契約と衝突するため推奨しない |

## 比較上の注意

- playback を進めること自体は、chunk 先頭フレームの予想 DAC 到達時刻を表す近似として意味を持ちうる。問題の中心は、同じ offset を invocation instant であるはずの `callback` にも適用していることである。
- chunk-start timestamp は backend が測定した per-chunk instant ではなく、buffer position からの合成値である。将来どの案を選ぶ場合も、この provenance を隠さない。
- input path にも類似の chunk timestamp synthesis がある。output の測定結果から構造的な類似性は推論できるが、本 slice に input の measured evidence はないため、input 契約変更を確定しない。
- status quo を明示的な恒久仕様とみなすことは B と同じ公開契約変更を必要とする。何も文書化しないまま現行挙動を残すことは、契約矛盾を解消したことにならない。

## 禁止する症状隠蔽

将来どの案を採る場合でも、次は原因解決として扱わない。

- timestamp の clamp、smoothing、monotonicize による逆行の隠蔽
- backend raw timestamp を fresh QPC へ置き換え、layer 間の provenance を失わせること
- consumer oracle や test を弱めて Fail/backward jump を見えなくすること
- 旧 regression event の説明・分類を残さないまま Issue を close すること

## 本 slice で行わないこと

- A〜E の採択、実装、公開 API 変更
- production semantics、consumer oracle、driver、CPAL/vendor の変更
- docs index の更新
- input path の measured attribution または修正
- Issue `scarecrow173/ruviform#1118` の close
