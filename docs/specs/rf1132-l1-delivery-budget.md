---
id: "SPEC-Rf1132DeliveryBudget01"
type: "spec"
status: "proposed"
title: "rf#1132 L1 delivery budget oracle"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1132"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1132"
  verified-by:
    - "docs/test-specs/rf1132-l1-delivery-budget.md"
  references:
    - "docs/specs/issue-1129-process-result-observability.md"
    - "docs/specs/rf1131-l1-detach-receipt.md"
metadata:
  issue: 1132
---

# rf#1132 L1 delivery budget oracle

## 位置づけとスコープ

本書は、L1 pipeline の block delivery を判定する test oracle の語彙と判定契約を定義する。対象は production scheduler の保証強化ではなく、観測済みの outcome provenance を、正常な bounded loss と starvation に分類する判定である。

本 slice は `ruviform-plugin-host` の test-local oracle、`l1-test-worker` fixture、rf#1125 origin case の語彙移行、docs/evidence を提供する。production RT host、bridge の report channel、Synvelis TIM-03/TIM-04 matrix、全 ad hoc threshold の移行は対象外である。

## 語彙

| 語彙 | 定義 |
| --- | --- |
| activation/re-arm warmup | activate 後、または endpoint re-arm 後に lookahead pipeline が source block を返せない先頭区間。固定 lookahead `L` の固定サイズ engine では先頭 `L` call。 |
| lookahead blocks | host が RT callback を block せず受け付けるために確保する先読み block 数。現行 L1 endpoint の既定は 2。 |
| measurement window | budget を数える物理 call ordinal の半開区間 `[start, end)`。window は warmup 以降に置く。window 内の各 ordinal を 1 delivery opportunity とする。 |
| delivery opportunity | window 内の 1 物理 call。output が defined であっても、それだけでは delivered ではない。 |
| delivered | `ProcessOutcomeProvenance::Observed` の matched result だけ。`Substituted` の pass-through/replay、`Missing`、`Rejected`、`Mismatch` は delivered に数えない。 |
| deficit | window 内 opportunity のうち delivered でないもの。原因別に `SubmitDropped`、`Missing`、`Rejected`、`Mismatch` に分類する。 |
| allowed deficit | window 内で許容する deficit 数。test budget ごとに明示する。暗黙の zero tolerance や経験則だけの threshold にしない。 |
| NotRun | 負荷または観測 coverage が不足し、window の全 opportunity を 1 回ずつ分類できなかった。Pass に畳み込まない。 |
| Unsupported | provenance が oracle の分類契約外、重複観測、可変長 block で source sequence 補正 ledger がないなど、判定入力が成立しない。Pass に畳み込まない。 |

## `ProcessOutcomeReport.start` の補正

`ProcessOutcomeReport.start` は lookahead 補正前の物理 call position である。したがって report 時刻をそのまま source block sequence とみなしてはいけない。固定サイズ engine では次のように補正する。

```text
physical_call = start / frames
source_call   = physical_call - lookahead_blocks
source_start  = source_call * frames
```

`physical_call < lookahead_blocks` は warmup であり source block を持たない。可変サイズ engine では frame 位置だけから source call を復元できないため、engine 側に call-index ledger が必要である。ledger がない場合は Unsupported であり、近似で Pass にしない。

## 欠損分類と因果 attribution

| provenance/観測 | deficit class | 意味 |
| --- | --- | --- |
| `Substituted(SubmitDropped)` | `SubmitDropped` | bounded submit-side flow control が、この call の input block を child へ送らなかった。 |
| `Unobservable(Missing)` | `Missing` | submit は受け付けられたが、lookahead horizon 内に trustworthy completion が観測されなかった。 |
| `Unobservable(Rejected)` | `Rejected` | child/plugin が process result ではなく rejection/failure を返した。 |
| `Unobservable(Mismatch)` | `Mismatch` | completion はあるが期待した staged sequence と一致しない。 |
| `Substituted(LatencyWarmup)` | deficit ではない | warmup の defined substitution。measurement window 外で扱う。 |

attribution は Pass/Fail とは別の因果ラベルである。

| attribution | 判定 |
| --- | --- |
| `Backpressure` | deficit が `SubmitDropped` に集中する。submit-side bounded loss であり、starvation ではない。allowed deficit を超えれば budget は Fail になり得るが、因果は normal backpressure である。 |
| `LateDiscard` | `Missing` が allowed deficit 以内に収まる。late completion/discard を bounded pipeline が吸収した正常範囲である。 |
| `Starvation` | `Missing` が allowed deficit を超える。child へ到達した work が horizon 内に戻らない欠損が支配的であり、単なる submit-side backpressure と区別する。starvation が slot を占有し続けると後続に `SubmitDropped` が伴うのが普通なので、この同時存在だけでは `Mixed` にしない。 |
| `Rejected` / `Mismatch` | rejection/failure または sequence mismatch だけが存在する。これらは starvation ではなく correctness/observability defect として扱う。 |
| `Mixed` | `Rejected`/`Mismatch` が複数存在する、またはそれらが flow deficit と共存する。flow deficit だけの組み合わせで `Missing` が allowed deficit 以内なら bounded loss の `Mixed` とする。 |

この契約では `delivered` の絶対数だけを見て「barely delivered」と判断しない。delivered、deficit class、window coverage、allowed deficit、attribution をセットで記録する。

## 判定規則

1. window 内の全 opportunity がちょうど 1 回ずつ分類されなければ `NotRun`。
2. duplicate observation、分類不能な provenance、window 内 warmup、補正不能な position は `Unsupported`。
3. `Unsupported` が 1 件でもあれば verdict は `Unsupported`。
4. coverage が完全で classification 可能なら、deficit 総数が allowed deficit 以下のときだけ `Pass`。
5. deficit 総数が allowed deficit を超えれば `Fail`。attribution は上表に従って独立に記録する。
6. substitution/pass-through output は defined audio であっても delivered に数えない。
7. この oracle は delivery を保証しない。production RT contract、lookahead、bounded channel、non-blocking submit の既存契約を変更しない。

## 独立 oracle

`l1-test-worker` の deterministic transform `out = in * 0.5` を PCM oracle とする。positive fixture では pipeline barrier 後の物理 call `c` が source call `c - lookahead` を返すことを bit-exact に確認する。PCM が正しくても provenance が `Observed` でなければ delivered にしない。逆に provenance が `Observed` でも PCM oracle に一致しなければ test failure である。

## 却下した判断

- output が defined/nonzero であることを delivered とみなす案: substituted replay を fresh child work と区別できないため却下。
- 総 block 数に対する経験 threshold だけを残す案: backpressure と starvation を区別できないため却下。
- window 欠損を部分 coverage のまま Pass にする案: 負荷不足を成功へ畳み込むため却下。
- production scheduler へ timing assumption を追加する案: RT contract と scope を侵すため却下。

## 検証入口

canonical 入口は mise とする。少なくとも `mise run fmt-check`、`mise run check ruviform-plugin-host`、`mise run lint ruviform-plugin-host`、`mise run test ruviform-plugin-host` を `evidence/rf1132/summary.md` と照合する。real ABI lane を変更した場合は `mise run test-l1-real-plugin` も対象である。

ローカル検証は変更範囲の検証であり、merge 後 main SHA の必須 CI が統合検証である。
