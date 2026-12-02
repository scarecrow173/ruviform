---
id: "SPEC-Rf1129ProcessOutcome01"
type: "spec"
status: "proposed"
title: "Issue #1129 ProcessResult outcome observability"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1129"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1129"
  verified-by:
    - "docs/test-specs/issue-1129-process-result-observability.md"
  references:
    - "https://github.com/scarecrow173/ruviform/issues/1129"
metadata:
  issue: 1129
---

# Issue #1129 ProcessResult outcome observability

## 位置づけとスコープ

本書は、`ruviform-plugin-host` の endpoint が返す `ProcessResult` を、production bridge の non-RT control surface から欠落を明示して観測するために実装された API と設計を記録する。目的は観測可能性であって、`ProcessStatus::Error` を受け取った後の製品挙動、fault の自動遮断、Synvelis の fault matrix 更新ではない。

対象は次の 2 層である。

- `ruviform-plugin-host`: `ProcessResult` が plugin/child 自身の応答なのか、endpoint の bounded fallback なのかを区別する provenance 契約。
- `ruviform-audio-plugin-bridge`: endpoint outcome を RT callback から non-RT consumer へ bounded に運ぶ専用 channel、drain API、欠落 counter。

本書は実装済みの公開契約を記録するが、実行証拠を兼ねない。各検証 lane の `Pass` / `Fail` / `NotRun` / `Unsupported` は `evidence/rf1129/summary.md` を正本とする。

## `ruviform-plugin-host` の公開契約

### 公開型

クレート root から次を公開する。

- `EndpointProcessOutcome { result, provenance }`
- `ProcessOutcomeProvenance`
- `ProcessOutcomeSubstitution`
- `ProcessOutcomeUnobservability`

`EndpointProcessOutcome` は固定長の `Copy` 値であり、`result` に従来の `ProcessResult`、`provenance` にその由来を保持する。`new` / `observed` / `into_result` は `const` の純粋な値操作である。公開 enum は repository policy に従い `#[non_exhaustive]` である。

`ProcessOutcomeProvenance` の意味は次のとおり。

| variant | 意味 |
| --- | --- |
| `Observed` | plugin または L1 child がその block について返した `ProcessResult` そのもの。`result.status` と `result.tail_frames` を plugin/child の応答として解釈できる唯一の provenance。 |
| `Substituted(reason)` | plugin outcome が存在しないと endpoint が証明できるため、defined fallback を合成した。 |
| `Unobservable(reason)` | plugin outcome の有無を確定的に否定できないが、今回の RT horizon 内では信頼できる outcome を観測できなかった。 |

`ProcessOutcomeSubstitution` の意味は次のとおり。

| variant | 発生条件 |
| --- | --- |
| `FailedConvergence` | `Failed` mirror、poisoned shared cell、plugin panic などにより、endpoint が defined fallback へ収束した。 |
| `InvalidActivation` | activation arm が endpoint の attach bound に反した。control 側 gate が成立する protocol 内では到達しない内部 backstop。 |
| `LatencyWarmup` | L1 lookahead horizon に、まだ出力できる完了 block が存在しない。 |
| `SubmitDropped` | slot busy または submit channel full のため、その block は child へ submit されなかった。 |

`ProcessOutcomeUnobservability` の意味は次のとおり。

| variant | 発生条件 |
| --- | --- |
| `Missing` | 期待する block の completion が RT lookahead horizon 内に観測されなかった。child が後で完了する可能性は残る。 |
| `Rejected` | 期待する block の completion は rejection/failure marker であり、`ProcessResult` ではなかった。 |
| `Mismatch` | completion は到着したが、staged outcome の sequence が期待値と一致せず、status/tail を信頼できない。 |

### provenance の解釈

`Substituted` と `Unobservable` に伴う `ProcessResult` は、RT 出力を継続するための fallback 値である。通常は `ProcessResult::CONTINUE`、つまり `Continue + tail_frames == 0` に見えるが、これは plugin が正常に render したこと、tail が実際にゼロであること、fault がないことのいずれも意味しない。consumer は値の一致ではなく provenance を根拠に分類する。

`ProcessStatus::Error` は host error ではなく、plugin/child が返しうる defined process outcome である。したがって `Observed + ProcessStatus::Error` は plugin/child の応答として観測された error であり、`Err(HostError)` や `Unobservable(Rejected)` と混同しない。

### `process_with_provenance` と legacy API

`PluginEndpoint::process_with_provenance` は追加 APIで、`Result<EndpointProcessOutcome, HostError>` を返す。`PluginEndpoint::process` は従来どおり `Result<ProcessResult, HostError>` を返す legacy surface であり、内部的には provenance 付き経路の `result` だけを返す。`process_audio` も従来の `ProcessResult` surface を維持する。

`Err(HostError)` は outcome provenance の一部にしない。lifecycle 違反、prepare/config 違反、endpoint unavailable などの host-contract domain は従来の `Err` 語彙に残り、`outputs` を変更しない。plugin/child の `ProcessStatus::Error` とは別の分類である。

### L1 lookahead の時間的意味

L1 endpoint の 1 回の call は現在の block を submit しつつ、出力側では lookahead だけ前に submit された block の完了を消費する。したがって `Observed` outcome は endpoint call site で観測されるが、その `ProcessResult` は現在 submit した block ではなく、lookahead だけ前の完了 block に属する。

bridge の `ProcessOutcomeReport.start` / `frames` は outcome を観測した physical call の位置である。L1 元 block の sequence や因果的な投入位置を再構成する情報ではない。lookahead 補正が必要な consumer は、endpoint/bridge の latency 契約を別途考慮する。bridge は本契約で sequence 対応表を公開しない。

fallback の音声出力種別（L0 の silence、L1 の last-output pass-through または初期 silence）と provenance は別概念である。provenance は音声内容ではなく `ProcessResult` の由来だけを表す。

## `ruviform-audio-plugin-bridge` の公開契約

### outcome report と drain API

クレート root から次を公開する。

- `ProcessOutcomeReport { start, frames, result, provenance }`
- `ProcessOutcomeBatch { outcomes, outcome_overflows_before, outcome_overflows_after }`
- `PluginNodeControl::drain_process_outcomes`
- `PluginNodeControl::drain_process_outcomes_with_loss`
- `NodeStatusSnapshot.outcome_overflows`
- `REPORT_CHANNEL_CAPACITY`

`start` は node の engine-frame 空間における physical call start、`frames` はその call 長である。`result` は legacy `ProcessResult` 値、`provenance` は host endpoint が付けた由来である。`ProcessOutcomeReport` は固定長の `Copy` 値である。

`drain_process_outcomes` は pending outcome を `Vec<ProcessOutcomeReport>` として返す簡便 APIで、loss bracket を落とす。欠落を成功と誤読できない consumer は `drain_process_outcomes_with_loss` を使う。後者は drain 前後の cumulative `outcome_overflows` を返し、`loss_while_draining` はその差分を返す。差分は drain 呼出し中の bounded concurrency window の観測であり、過去の欠落を含む完全な因果帰属ではない。

`NodeStatusSnapshot.outcome_overflows` は cumulative counterである。非ゼロであれば outcome 欠落が node の履歴に存在し、outcome の不在を成功や fault なしの証拠として読んではならない。ゼロでも、個々の non-`Observed` outcome の意味は変わらない。

### channel 構成と既存 report との分離

outcome は既存 `NodeReport` channel とは別の、専用 bounded SPSC channel を使う。capacity は `REPORT_CHANNEL_CAPACITY`（256）で固定であり、attach 時に non-RT で構築する。通常の process outcome traffic を fault/audit 系 report から分離し、一方の滞留が他方を直接止めないようにする。

endpoint が `Ok(outcome)` を返した physical call ごとに、RT node は最大 1 回だけ `try_push` する。channel が満杯なら retry せず、その outcome を落として `outcome_overflows` を増やす。push された outcome は FIFO で drain されるが、欠落分は復元されない。

`Err(HostError)` の場合は `ProcessOutcomeReport` を emit しない。従来どおり出力領域を silence にし、`endpoint_errors` counter を増やし、既存 `NodeReport::EndpointError { kind }` を best-effort report する。この意味論は変更しない。`ProcessStatus::Error` の observed outcome と host-contract error は、channel 上でも別の表面に残る。

既存 report channel にも `NodeReportBatch` と `drain_reports_with_loss` を追加する。`drain_reports` は従来の簡便 APIとして残り、loss bracket を落とす。`NodeReportBatch` の counter 解釈は outcome batch と同じく cumulative であり、`loss_while_draining` は drain 中の差分に限る。

## RT 設計根拠

RT callback 内で allocation、blocking、retry、文字列化、consumer 側 backpressure を追加しない。根拠は次のとおり。

- outcome channel は `ruviform_rt::channel` の bounded SPSC で、ring 構築だけが attach 時の non-RT allocation。
- `ProcessOutcomeReport` は固定長 `Copy` payload であり、RT 側で可変長データや所有権付き buffer を作らない。
- RT 側の送信は 1 回の `try_push` に限られ、満杯時は待機も再試行もしない。
- consumer 側の受信は `try_pop` の繰り返しで、drain API と `Vec` への収容は non-RT only。
- `NodeStatus` の counter は observational value であり ordering carrier ではないため `Relaxed` atomic を使う。payload の publish/subscribe ordering は SPSC channel が担う。
- endpoint 側の分類は既存の RT path に載る。L0 は従来の `try_lock` と bounded gate、L1 は従来の atomic staging、`try_push` / `try_pop`、bounded drain を使い、provenance 計算のための heap allocation や block を追加しない。

## 検証境界と残件

`crates/ruviform-audio-plugin-bridge/tests/process_result_observability.rs` は、production `attach` / typed graph / `GraphRuntime` 経路で Continue/Sleep/Error、finite tail、`TAIL_INFINITE`、overflow loss を検証する。real ABI fault coverage は VST3 の `error`・`bad_time`、CLAP の `error` を `l1_fault_test_plugin_e2e.rs` の production bridge rig で行う。実行結果は evidence に記録し、未実行 lane を `Pass` にしない。

本契約に含めないものは次のとおり。

- process error 後の Synvelis 製品挙動（fail-closed、degrade、silence など）。
- Synvelis TIM-03 fault matrix aggregate の更新そのもの。
- ABI 固有 output event の代替的な bad-time 観測を中立 outcome と同一視すること。
- L1 outcome の元 block sequence を public report に追加すること。
- GUI 表示。
