---
id: "EVIDENCE-Rf1118CloseoutEvaluation01"
type: "evidence"
status: "proposed"
title: "rf#1118 closeout evidence evaluation"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  references:
    - "evidence/rf1118/output-callback-timestamp-fix.md"
    - "evidence/rf1118/adapter-chunk-attribution.md"
    - "evidence/rf1118/native-wasapi-scheduling-probe.md"
    - "evidence/rf1118/cpal-wasapi-raw-probe.md"
    - "docs/specs/rf1118-closeout-evaluation.md"
    - "docs/designs/rf1118-closeout-evaluation.md"
    - "docs/test-specs/rf1118-closeout-evaluation.md"
metadata:
  issue: 1118
  evaluation-kind: closeout-evidence-audit
---

# rf#1118 closeout evidence evaluation

## 1. 目的と境界

本 evidence は Issue #1118 の closeout 判定材料である。新しい production 修正や追加 EXT-L3 run は行わず、既存 PR #1140〜#1143、workflow artifact、merge 後 run の独立照合、consumer repository の静的調査結果を整理する。Issue close はしない。

Verdict は POLICIES.md の語彙を使う。`Pass` は bounded evidence が受入条件を満たすこと、`NotRun` は必要な検証を実行していないこと、`Deferred` は明示的な後続扱い、`Unsupported` は現行観測手段では技術的に成立しないことを意味する。`Partial` は正式 verdict にしない。

## 2. 一次 evidence の provenance

| evidence | run / PR | SHA / artifact | 役割 |
| --- | --- | --- | --- |
| Native WASAPI probe | run `46975986918` / PR #1140 | workflow head SHA `829eeded149434244d157b42f4a86502ceeaf4bf` を対象とした 14 case | backend scheduling、raw QPC/stream/device position、model residual |
| CPAL raw probe + adapter attribution | run `46988650530` / PR #1141/#1142 | artifact `15663388268`, digest `sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`, SHA `00df0933ac1c60b84d361c015a4fe043965a3d37` | raw layer と adapter layer の同一 event 対応付け |
| 旧自然 event 再集計 | runs `46712402863`, `45952355037` | digests は `adapter-chunk-attribution.json` に記録 | 旧 `-1.5ms` event の間接 pattern correlation |
| output callback timestamp fix | PR #1143 | merge commit `68d89b6a9278003658c12850b59a25dabbd99424` (`2026-12-03T02:53:12Z`) | split chunk は同一 callback instant、playback だけを media timing として進める修正 |
| post-fix verification 1 | run `47023326737` | artifact `5867674341`, digest `sha256:dd0f8313d74ea1e47454e5ad9e3d952d64123f4b0f55cf4584c91641f973c5c7`, SHA `68d89b6a` | merge 後 EXT-L3 連続 run 1 |
| post-fix verification 2 | run `47024616213` | artifact `5868039895`, digest `sha256:7147f39be79a7358c80b0b6989e48571cdfe1e4af16ec17a5af285f76d4ad0a1`, SHA `68d89b6a` | merge 後 EXT-L3 連続 run 2 |

## 3. 独立照合した merge 後 artifact

run `47023326737` / `47024616213` は同一 merge SHA `68d89b6a` で連続 success だった。job green だけでなく artifact と workflow log を照合した結果は次の通り。

| 観測 | run 47023326737 | run 47024616213 | 解釈 |
| --- | ---: | ---: | --- |
| rf1034 render baseline callbacks | 332 | 333 | bounded series 取得成功 |
| baseline raw regressions | 0 | 0 | backend-supplied timing series で逆行なし |
| baseline effective regressions | 0 | 0 | consumer-visible callback series で逆行なし |
| baseline playback regressions | 0 | 0 | media timing 系列で逆行なし |
| roundtrip output callbacks | 331 | 332 | bounded series 取得成功 |
| roundtrip raw regressions | 0 | 0 | backend-supplied timing series で逆行なし |
| roundtrip effective regressions | 0 | 0 | consumer-visible callback series で逆行なし |
| roundtrip playback regressions | 0 | 0 | media timing 系列で逆行なし |
| roundtrip input/output xruns, errors, discontinuities | 0 | 0 | bounded run 内で非回帰 |
| lifecycle events | 10 | 10 | lifecycle observation 取得成功 |
| driver raw QPC negative steps | 0 / 0 | 0 / 0 | baseline / roundtrip とも zero |
| driver linear/presentation negative steps | 0 / 0 | 0 / 0 | raw position defect evidence なし |
| driver play/write modulo negative steps | 0 / 2 | 0 / 0 | modulo-buffer cursor reset であり defect evidence ではない |
| CPAL 14 case raw regressions 合計 | 0 | 0 | scheduling probe の CPAL raw series で逆行なし |
| CPAL 14 case adapter regressions 合計 | 0 | 0 | 修正後 adapter series で逆行なし |
| fault `permission_denial_audio` | Pass | Pass | 既存 fault case 非回帰 |
| fault `midi_device_loss_observation` | Pass | Pass | bounded observation 成功 |
| fault `xrun_probe` | Unsupported | Unsupported | starvation で xrun を発生させられず現行 adapter contract では観測不可 |
| fault `device_loss_audio` | Unsupported | Unsupported | typed invalidation が surface せず現行観測では unsupported |

run `47023326737` の roundtrip event log は、修正後契約の実働例を直接示す。index 0/1/2 は frames `480/480/96`、supply frame cursor `0/480/960`、同一 `callback_ns=432130973500` を持ち、`playback_ns` は `432130973500/432140973500/432150973500` へ +10ms/+20ms と進む。index 3 では新しい backend callback `callback_ns=432140602700` へ正方向へ進み、`regression_backstep_ns=none` だった。これは clamp/monotonicize ではなく、split chunk が同一 invocation instant を共有する契約通りの series である。

## 4. 原因帰属の確定範囲

PR #1142 の direct attribution では、pre-fix run `46988650530` で `r01-control` の adapter regression `-9,780,200ns`、`r03-post8_47ms` の adapter regression `-10,954,000ns` を観測した。同じ event で CPAL raw callback/playback、raw QPC、stream position、device position は単調であり、write window と adapter supply cursor の対応は完全だった。adapter は大きな backend callback を consumer chunk へ分割し、`OutputTimestamp.callback` へ chunk offset を加算していたため、最後の synthetic future instant より早く次の real backend callback が来ると consumer-visible callback series が逆行した。

旧 run `46712402863` index 155/285 と run `45952355037` index 145/201 の `-1.5ms` event は、同一 artifact 内に write window がないため direct proof ではない。ただし exact +10ms split delta、sub-100µs split host interval、continuous supply cursor、次 base interval <10ms は pre-fix adapter mechanism と一致する。これは pattern correlation であり、同一 event direct attribution と区別する。

## 5. Issue #1118 受入条件の照合表

要求状態は Issue 本文のまま全件 `Required` とみなす。ここでの verdict は証拠の実行結果であり、受入条件の緩和ではない。

| # | 受入条件の要約 | verdict | 根拠と残件 |
| --- | --- | --- | --- |
| 1 | 旧 5 run と最新 baseline 再集計、R01〜R04/R08 の追加入力、反証/残差を evidence 化 | **Pass** | 旧 run digest、R01〜R04/R08 を含む 14 case、Native/CPAL probe、model residual、非再現を原因証明に使わない注記が repository evidence に残る。最新 baseline は merge 後 run でも独立照合済み。自然発生条件の完全な決定論的再現は未確立だが、その限界も記録済み。 |
| 2 | Native/CPAL raw diagnostics、timestamp/padding/supply/API status/callback/playback の追跡可能性、IAudioClock2、driver/ETW 観測の有無明記 | **Pass** | Native probe は 14 case pass/ext-l3 で raw QPC/stream/device regressions 0。CPAL probe は backend callback/playback/raw series を保持する。IAudioClock2 は利用可能で結果記録済み。driver WMI probe と ETW capture/decode limitation、atomic snapshot 非保証、position event/miniport lifecycle 未取得も明記済み。 |
| 3 | RVF/Upstream SysVAD × CPAL/Native 比較 evidence、不能なら NotRun/理由/代替切り分け、原因帰属に必要な欠測は未達 | **NotRun** | upstream SysVAD build と固定条件比較は未実行。adapter 層の direct attribution により原因帰属上の必要度は低いが、Issue が明示した比較 evidence 自体は残っていない。代替切り分けとして adapter/raw layer の直接対応付けはあるが、upstream evidence の NotRun を消さない。 |
| 4 | 自然発生 mid-stream regression の再現条件、試行分母、観測時間、誘導探索結果を記録。決定論的再現不可なら限界明示。非再現を原因/修正証明に使わない | **Pass** | mechanism level の発火条件（large backend callback split + close next real callback）、14 case の bounded observation/injection、失敗 injection の分類、自然発生未確立の限界が記録済み。post-fix 非再現も単独証拠にはしていない。 |
| 5 | 同一 regression event correlation で最初に backward jump する layer を特定し、cause/propagated effect/trigger candidate を区別 | **Pass** | pre-fix CPAL probe の同一 event で raw layers は単調、adapter callback のみ逆行。write window/supply cursor 対応は trigger、chunk offset を callback instant へ加算する adapter mapping が cause、consumer visible backward jump は propagated effect と区別済み。旧 event は pattern correlation であり direct proof ではない点を残す。 |
| 6 | 修正後、固定再現条件/同等観測で rf1034 baseline 複数連続 run effective regressions 0。事前基準、raw/startup grace/before-after を含め、非再現だけにしない | **Pass** | merge SHA `68d89b6a` に対し run `47023326737`/`47024616213` が連続 success。両 runで baseline/roundtrip の raw/effective/playback regressions は 0。startup/epoch reset は epoch boundary grace で扱い、roundtrip `epoch_resets=1` を逆行と混同していない。修正前 direct attribution と deterministic unit/property evidence、修正後 runtime series を併記した。 |
| 7 | 修正が timestamp 隠蔽でないことを raw observation、原因 property regression test、Windows EXT-L3 で示し、render/capture roundtrip、format/PCM、lifecycle、xrun/fault の非回帰を範囲に応じ検証 | **Unsupported** | 主要部は成立: raw regressions 0、split chunk 同一 callback/playback advancing の deterministic regression test、Windows EXT-L3 2 run、roundtrip/format/PCM/lifecycle の bounded pass。しかし `xrun_probe` と `device_loss_audio` は両 runとも `Unsupported` であり、xrun/fault 契約の非回帰を Pass と言えない。複合条件全体は正直に Unsupported とする。 |
| 8 | 共通実装を canonical mise 検証・必要な 3OS OS-L1 で確認し、consumer 影響を個別評価。consumer 受入は別 evidence と分離 | **NotRun** | PR #1143 で canonical mise 検証は実施済みだが、merge SHA `68d89b6a` に対する 3OS OS-L1 CI evidence はまだない。consumer 影響は本 evidence で静的評価したが、AudioLens/Synvelis 側の独立 OS-L1/EXT-L3 受入 evidence は実行していない。 |

## 6. upstream SysVAD 比較の必要性評価

### 判定

原因帰属のための upstream SysVAD 比較は **現時点では必要度が低い**。ただし Issue #1118 が要求した comparison evidence は未実行であり、受入条件 3 は **NotRun** のままである。この 2 つは矛盾しない。前者は causal inference の価値評価、後者は acceptance evidence の有無である。

### 論拠

1. backward jump の first broken invariant は adapter output timestamp mapping であり、driver/CPAL raw observation は単調だった。
2. 同一 backend callback から split された chunk に future invocation instant を与える mechanism は driver-independent である。driver が完全でも、large write window と close callback があれば pre-fix adapter は同じ series を作りうる。
3. upstream SysVAD で再現しても、それは adapter defect が driver-independent であることを再確認するだけで、RVF driver の raw defect を否定する追加分離にはならない。
4. upstream SysVAD で非再現でも、trigger となる large write window / close callback が出なかっただけかもしれず、RVF driver 原因説を強める direct evidence にはならない。

### 残る不確実性

- 旧自然 event には write window direct evidence がなく、pattern correlation に留まる。
- driver/OS scheduling は defect の cause ではなく trigger frequency（large write window の出やすさ）へ影響しうる。
- driver source probe は sampling/bounded capture であり、ETW perf clock と host Instant の calibration は未解決、atomic snapshot も保証されない。
- upstream 比較は trigger epidemiology の研究価値は残るが、観測された backward jump の first broken layer を決める必須 evidence ではない。

### 条件付きの最小比較案（もし acceptance 上どうしても必要な場合）

close 判定者が upstream evidence を必須と判断する場合の最小 bounded plan は、R07 を 1 本に限定し、upstream SysVAD + CPAL render-only、同一 adapter/test harness、R01-control・R03-post8_47ms・R08-idle-recovery の 3 case、各 1.2s bounded observation とする。比較項目は write-window 発生率、raw callback/playback regressions、adapter regressions、driver raw position regressions で、upstream 非再現を RVF driver 原因の証明とみなさない。実装・driver build は本 slice では行わない。

## 7. R05〜R07 の扱い

| case | verdict | 扱い |
| --- | --- | --- |
| R05 driver-position jump | **Deferred** | raw driver position defect hypothesis は direct attribution 後は close-blocking ではない。trigger epidemiology としてのみ残る。 |
| R06 callback pacing | **Deferred** | CPAL/Native probe の scheduling observation で adapter cause を説明するには十分だった。さらなる pacing 変因は trigger 研究であり close-blocking と判断しない。 |
| R07 upstream comparison | **NotRun** | upstream SysVAD comparison evidence 自体は未実行。受入条件 3 の strict evidence gap として残す。 |

## 8. input path の評価

| 項目 | verdict | 内容 |
| --- | --- | --- |
| 構造上の同型リスク | **Pass**（評価完了） | `crates/ruviform-audio-device/src/convert.rs::chunk_input_timestamp_info` は split input chunk の `callback` と `capture` へ frame offset を加算する。`callback` は host-observed delivery instant と定義されるため、media frame offset を加える構造は output と同型の契約緊張を持つ。 |
| `capture` の media timing 意味 | **Pass**（評価完了） | `capture` は frame 0 の capture instant であり、chunk 先頭へ進めることは media timing として意味を持つ。output `callback` 修正をそのまま input `capture` に適用するのは不適切。 |
| provenance の過剰表示リスク | **Deferred** | WASAPI-native path では backend-measured なのは chunk 0 だけなのに、synthesized chunk が同じ `Carried` provenance を共有しうる。測定害は未確認であり production 変更は行わない。 |
| measured user-visible regression | **NotRun** | input path で rf#1118 同型の measured regression event は未取得。既存 input regression gates はあるが、roundtrip pass は event-level attribution の代替ではない。 |
| production 修正 | **Deferred** | 契約再設計と measured attribution を先に行うべきであり、本 slice では変更しない。後続 slice/別 Issue で、input split chunk の callback/capture provenance と regressions を bounded 観測することを推奨する。 |

## 9. consumer 影響の評価

修正後 semantics は `callback` = backend invocation instant、`playback` = media timing である。split chunk では同一 `callback` が repeat し得るため、consumer は `callback` を media position や strictly increasing clock として使ってはならない。

| consumer / path | verdict | 影響 |
| --- | --- | --- |
| AudioLens production | **Pass**（直ちに必要な移行なし） | `ruviform-audio-core`/`analysis`/`test` は使うが、`ruviform-audio-device` timestamp や live output callback の production 利用は見つからなかった。直ちに必要な移行はない。 |
| Synvelis output production | **Pass**（直ちに必要な移行なし） | `ruviform-audio` `Session` output callback は `OutputCallbackInfo` を `_info` として無視し、graph rendering は timestamp 契約修正の影響を受けない。直ちに必要な移行はない。 |
| Synvelis input production | **Deferred** | Windows input placement は `frame_position` を優先し、capture stamp は fallback/validation。今回の output fix の direct impact ではない。input chunk timestamp の潜在問題は consumer 影響調査付きの後続件。 |
| consumer tests/oracles | **Pass**（静的評価） | 調査した範囲の regression oracle は `<` のみを regression とし、同一 timestamp repeat を許容する。新しい repeat semantics と矛盾しない。 |
| independent consumer OS-L1/EXT-L3 evidence | **NotRun** | consumer repository は変更していないが、consumer repo の test/EXT-L3 も実行していない。consumer 個別受入は consumer issue/evidence で扱う。 |

## 10. strict close 可否の判定材料

### 結論

現時点では **strict close 不可** と評価する。adapter 層の原因特定と PR #1143 の修正効果 evidence は強いが、Issue 本文の受入条件を緩和せず適用すると、少なくとも次の evidence gap が残る。

1. 受入条件 3: upstream SysVAD comparison evidence は **NotRun**。原因帰属上の必要度は低いが、Issue が求めた comparison evidence は存在しない。
2. 受入条件 7: xrun/device-loss fault 子証拠は **Unsupported**。複合受入条件全体を Pass にはできない。
3. 受入条件 8: merge SHA `68d89b6a` に対する 3OS OS-L1 evidence と independent consumer evidence は **NotRun**。

### close 判断者が追加で必要とするもの

- upstream SysVAD comparison を本当に必要とするかの明示的な受入判断。必要なら条件付き最小比較を後続 slice で実行する。不要と判断する場合も、受入条件を黙って緩和せず、Issue 上で alternative evidence を受け入れる理由を記録する必要がある。
- xrun/device-loss fault の `Unsupported` が技術的観測限界として受け入れられるかの判断。受け入れられないなら fault 観測手段の拡張が必要である。
- merge 後 main SHA に対する 3OS OS-L1 CI（daily/manual Full CI または同等 lane）の証拠。
- consumer 個別受入が必要なら、AudioLens/Synvelis 側 evidence。静的評価では直ちに必要な移行は見つからなかった。
- input path の measured attribution と provenance 契約の後続 slice。これは output fix の完成を否定しないが、rf#1118 の同型残件として追跡すべきである。
- docs index は生成物であり、本 slice では編集しない。Coordinator が統合時に整備する。

## 11. 本 audit で行わなかったこと

- upstream SysVAD build/run: NotRun
- 追加 EXT-L3 run: NotRun
- input path production 変更: Deferred / not performed
- consumer repository 変更・consumer test 実行: NotRun
- Issue close: NotRun（Coordinator 判断）
- docs index 更新: NotRun（Coordinator が統合時に整備）
