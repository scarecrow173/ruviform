---
id: "TSPEC-Rf1118AdapterChunkAttribution01"
type: "test-spec"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
  references:
    - "docs/test-specs/rf1118-cpal-raw-probe.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution テスト仕様

## 目的と判定の位置づけ

本書は Issue `scarecrow173/ruviform#1118` の adapter chunk timestamp attribution diagnostic slice における決定的単体テスト、artifact analyzer の出力、Pass/Fail/NotRun 規則を固定する。対象は production 修正ではなく、現行診断挙動を再現し、帰属証拠の読み方を固定することである。

ここで定める Pass は、現在の chunk timestamp synthesis が反例を生成しうることを pin できたこと、および artifact analyzer が帰属判断に必要な証拠列を完全に抽出できたことを意味する。production timestamp 契約が正しいこと、Issue を close できること、consumer oracle を変更してよいことを意味しない。

## 決定的単体テスト契約

対象テストは `crates/ruviform-audio-device/src/stream.rs::tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps` とする。

固定条件は次のとおりである。

- channels: 2
- scratch/frame capacity: 480 frames
- sample rate: 48,000 Hz
- backend callback 入力は 2 回で、raw callback instant は単調増加する
- 1 回目の backend buffer: 1056 frames、callback/playback = 764,718,593,000 ns
- 2 回目の backend buffer: 480 frames、callback = 764,728,812,800 ns、playback = 764,750,812,800 ns

consumer 観測の期待値は次のとおりである。

| consumer callback index | frames | callback timestamp ns |
| ---: | ---: | ---: |
| 0 | 480 | 764,718,593,000 |
| 1 | 480 | 764,728,593,000 |
| 2 | 96 | 764,738,593,000 |
| 3 | 480 | 764,728,812,800 |

期待する backward delta は `callbacks[3] - callbacks[2] = -9,780,200 ns` である。テストは backend raw callback の単調性を明示しつつ、adapter が合成する chunk timestamp が逆行しうる現行挙動を pin する。backward jump を禁止するテストではなく、production semantics を変更するテストでもない。

## artifact analyzer 出力契約

analyzer は `evidence/rf1118/analyze_adapter_chunk_attribution.py` とする。標準 Python library のみを使い、download 済み artifact を読み取り、artifact を変更しない。出力は `evidence/rf1118/adapter-chunk-attribution/` 配下の次の 3 ファイルである。

- `adapter-chunk-attribution.json`: schema `rf1118-adapter-chunk-attribution/v1` の machine-readable 証拠
- `run46988650530-correlation.md`: CPAL raw / adapter callback の対応表
- `old-run-correlation.md`: 旧 regression event の chunk-split/close-callback pattern 照合表

JSON には少なくとも次を保持する。

- run provenance: run id、artifact id、artifact digest、head SHA
- CPAL case ごとの fixed conditions、metric regression counts、supply-frame correlation counts、focus regressions、selected rows
- 旧 run event ごとの split delta、split host interval、next-base interval、backstep、supply continuity、direct write-window evidence の有無、pattern match

## 固定 artifact provenance

| run | artifact id | artifact digest | head SHA |
| ---: | ---: | --- | --- |
| 46988650530 | 15663388268 | sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016 | 00df0933ac1c60b84d361c015a4fe043965a3d37 |
| 46712402863 | 15521628871 | sha256:eeb2ee6c0b1bf9090984c63487f64985786cfad04654178022f6810da9dc622e | 6f77f3df55caae62a4175ba47562dfe613411e7c |
| 45952355037 | 15177014850 | sha256:2043f3653ba95c76e6af4c28a8ab7acb38d61f745bb2256cc23df0ecbfc44931 | d2b7397494880c4bbfae14dac0b85278de456408 |

## Pass 規則

### 単体テスト

次をすべて満たす場合のみ Pass とする。

1. `mise run test ruviform-audio-device` が exit 0 で終了する。
2. 対象テストが実行され pass する。
3. consumer frames が `[480, 480, 96, 480]` と一致する。
4. consumer callback timestamps が `[764718593000, 764728593000, 764738593000, 764728812800]` ns と一致する。
5. backward delta が `-9780200` ns と一致する。

### artifact analysis

次をすべて満たす場合のみ、この diagnostic slice の artifact analysis を Pass とする。

1. analyzer 出力 3 ファイルが存在し、schema と provenance が上表へ一致する。
2. run 46988650530 r01-control で、CPAL raw callback / CPAL playback / raw QPC / stream position / device position regression が 0、adapter playback regression が 0、adapter callback regression が 1 である。
3. run 46988650530 r03-post8_47ms で、同じ raw/device 系 regression が 0、adapter playback regression が 0、adapter callback regression が 2 である。
4. r01-control の supply frame correlation が complete 120、r03-post8_47ms が complete 118 で、frame mismatch / cursor mismatch / missing / unconsumed がすべて 0 である。
5. focus rows が、1056-frame write window 内の +0/+10/+20ms chunk、続く 480-frame write window の +0ms callback、および対応する backward deltaを示す。
6. 旧 run rows が `direct_cpal_write_window_evidence=false` のまま pattern correlation として記録される。

## Fail 規則

次のいずれかの場合、該当検証は Fail とする。

- 単体テストが失敗する、または backend raw input が monotonic であることを確認できない。
- analyzer が parse error / missing artifact で異常終了する。
- 出力 schema、run id、artifact id、digest、head SHA が固定値と一致しない。
- 帰属判断に必要な write-window/cursor correlation に mismatch、missing、unconsumed が残る。
- CPAL raw/device 系 regression または adapter playback regression が 0 ではなく、対象 event を adapter callback synthesis だけへ帰属する証拠列が成立しない。
- 旧 artifact の pattern rows を direct CPAL write-window evidence と誤記する。

Fail は production defect の最終判定ではなく、この diagnostic slice の帰属証拠が成立しないことを示す。

## NotRun / Unsupported 規則

- 単体テストを実行していない場合は NotRun。
- download 済み artifact がなく analyzer を実行していない場合は NotRun。
- provisioned endpoint 実走そのものが未実施の場合、その実走 evidence は NotRun。既存 artifact の再解析で補完しない。
- analyzer が対応しない schema または将来の artifact 形式を入力された場合は Unsupported とし、欠測を正常値へ置き換えない。

## 除外

本 test-spec は次を判定しない。

- production timestamp 意味論の正しさ、または将来設計案の採択
- 公開 Clock API、consumer oracle、driver、CPAL/vendor 実装の適合性
- input path の regression。類似合成の存在は scope note に留め、 measured evidence がない限り Pass/Fail に入れない
- 旧 regression event の直接証明。旧 evidence は pattern correlation に限定する
- Issue close、oracle 緩和、修正完了宣言
