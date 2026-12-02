---
id: "TSPEC-Rf1129ProcessOutcome01"
type: "test-spec"
status: "proposed"
title: "Issue #1129 ProcessResult outcome observability テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/issue-1129-process-result-observability.md"
  references:
    - "https://github.com/scarecrow173/ruviform/issues/1129"
metadata:
  issue: 1129
---

# Issue #1129 ProcessResult outcome observability テスト仕様

## 目的

production bridge の RT 経路で返された `ProcessResult.status` / `tail_frames` / provenance を、non-RT control surface が欠落を明示して観測できることを固定する。fallback の `Continue + tail 0` を plugin 成功と誤読しないこと、`Err(HostError)` と `Observed + ProcessStatus::Error` を混同しないこと、RT callback に allocation/blocking を追加しないことを保証する。

実行結果は本書に書かず、`evidence/rf1129/summary.md` に記録する。未実行は `NotRun`、実行して失敗したものは `Fail`、根拠ある技術的非対応だけを `Unsupported` とする。

## 機能: endpoint provenance

### 規則 EP-01: `Observed` だけが plugin/child の応答

- 例: child completion に matched した L1 endpoint は `EndpointProcessOutcome { result, provenance: Observed }` を返し、`result` は child の status/tail をそのまま保持する。
- 例: production bridge の L0 fixture が返す Continue/Sleep/Error と finite/infinite tail は、`ProcessOutcomeReport.provenance == Observed` で観測される。

### 規則 EP-02: 非 `Observed` は fallback であり成功ではない

- 例: L1 warm-up は `Substituted(LatencyWarmup)` であり、`ProcessResult::CONTINUE` が返っても plugin 成功とみなさない。
- 例: `Failed` mirror convergence は `Substituted(FailedConvergence)` であり、silence fallback と区別なく provenance が残る。
- 例: submit 未完・完了未到着・rejection marker・sequence mismatch は、それぞれ `SubmitDropped` / `Missing` / `Rejected` / `Mismatch` の語彙で分類される。値が `Continue + tail 0` でも成功として扱わない。

### 規則 EP-03: `Err(HostError)` は別 domain

- 例: lifecycle/config/endpoint busy などの host-contract error は `Err(HostError)` に残り、provenance enum に折り畳まない。
- 例: `ProcessStatus::Error` は plugin/child の defined outcome であり、`Observed` であれば `Err(HostError)` でも `Rejected` でもない。

### 規則 EP-04: L1 outcome の block 帰属を偽装しない

- 例: L1 の `Observed` outcome は endpoint call site で得られるが、lookahead だけ前の完了 block に属する。`ProcessOutcomeReport.start` / `frames` は観測した physical call の位置であり、元 block sequence の公開情報ではない。

## 機能: production bridge outcome channel

### 規則 BR-01: 1 physical call ごとに最大 1 件の outcome

- 例: endpoint が `Ok(outcome)` を返した物理 call で、RT node は `ProcessOutcomeReport { start, frames, result, provenance }` を専用 outcome channelへ最大 1 回 `try_push` する。
- 例: endpoint が `Err(HostError)` を返した call では outcome を emit せず、従来の `NodeReport::EndpointError`、出力 silence、`endpoint_errors` counter を維持する。

### 規則 BR-02: drain は non-RT で、欠落を明示できる

- 例: `drain_process_outcomes` は pending outcome を `Vec` で返す簡便 API であり、loss bracket を落とす。
- 例: `drain_process_outcomes_with_loss` は `ProcessOutcomeBatch` を返し、drain 前後の cumulative `outcome_overflows` を保持する。`loss_while_draining` は drain 中の差分であり、全履歴の因果帰属ではない。
- 例: `NodeStatusSnapshot.outcome_overflows` は batch の counter と矛盾しない。

### 規則 BR-03: overflow は成功欠損として見えない

- 例: drain せずに capacity を超える outcome を生成すると、drain 件数は channel capacity に止まり、超過分は `outcome_overflows` に計数される。consumer は outcome 不在を成功または fault なしと解釈しない。
- 例: 既存 report channel でも `drain_reports_with_loss` / `NodeReportBatch` が同じ bracket 形で report overflow を返す。`drain_reports` は従来の loss bracket を落とす簡便 API のままである。

### 規則 BR-04: RT contract を維持する

- 例: RT 側は固定長 `Copy` payload、bounded SPSC `try_push`、`Relaxed` counter increment のみを使い、allocation・blocking・retry・文字列化を行わない。
- 例: channel 構築、drain、`Vec` への収容は non-RT で行う。

## 実装済み headless coverage

### `process_result_observability.rs`

対象: `crates/ruviform-audio-plugin-bridge/tests/process_result_observability.rs`

| test | oracle |
| --- | --- |
| `production_bridge_observes_status_tail_and_provenance` | production `attach` / typed graph / `GraphRuntime` の source→plugin→sink 経路で、Continue+finite tail、Sleep+finite tail、Error+zero tail、Continue+`u32::MAX` tail を切り替える。各 outcome が `frames == 128`、期待 status/tail、`Observed` provenance を持ち、`outcome_overflows_after == 0`。 |
| `process_outcome_loss_is_explicit_not_success` | `REPORT_CHANNEL_CAPACITY + 8` 物理 call を drain せず駆動する。drain 件数が `REPORT_CHANNEL_CAPACITY`、overflow が少なくとも 8、`snapshot().outcome_overflows` が batch の after counter と一致する。 |

この fixture は L0 in-process plugin だが、graph/attach/runtime は production 経路である。real ABI や L1 の代用とはみなさない。

### host endpoint unit coverage

対象: `crates/ruviform-plugin-host/src/endpoint.rs`

| test | oracle |
| --- | --- |
| `l1_endpoint_warmup_is_substituted_not_observed_success` | warm-up fallback が `Substituted(LatencyWarmup)`。 |
| `l1_endpoint_matched_result_is_observed` | matched child completion が `Observed`。 |
| `l1_endpoint_failed_converges` | `Failed` convergence が silence + `Substituted(FailedConvergence)`。 |
| `rt_l1_endpoint_process_no_alloc` / `rt_endpoint_l1_process_no_alloc` | 既存 RT lane が endpoint process 経路の allocation なしを継続して pin する。 |

## real ABI fault coverage

対象は `mise run test-l1-real-plugin` が build・選択する ignored E2E であり、通常の `cargo test --workspace` では実行されない。実行した OS/ABI だけを証拠にし、未実施 OS/ABI を `Pass` にしない。

| ABI / test | oracle |
| --- | --- |
| VST3 `real_test_fault_l1_bridge_error_outcomes_are_observed` | real fixture child を `attach()` し、production transport plan で `error` mode を armed にする。production bridge drain で 2 回以上 `Observed + ProcessStatus::Error` を観測する。 |
| VST3 `real_test_fault_l1_bridge_bad_time_outcomes_are_observed` | 同じ production bridge rig で `bad_time` mode を armed にし、2 回以上 `Observed + Continue + tail_frames == u32::MAX` を観測する。 |
| CLAP `real_test_fault_l1_bridge_error_outcomes_are_observed` | 同じ production bridge rig で `error` mode を armed にし、2 回以上 `Observed + ProcessStatus::Error` を観測する。 |

共通 oracle:

- fault event は direct `PluginHost::process` ではなく production transport plan から配送する。
- 早期の L1 warm-up substitution は証拠に数えない。
- outcome/report overflow、batch の before/after/loss はすべてゼロ。
- defined process fault で instance は `Processing` に留まり、`Failed` へ収束しない。

## 検証入口

canonical 入口は mise とする。少なくとも次の lane を evidence と照合する。

| lane | command |
| --- | --- |
| format | `mise run fmt-check` |
| host type check / lint / test | `mise run check ruviform-plugin-host`、`mise run lint ruviform-plugin-host`、`mise run test ruviform-plugin-host` |
| bridge type check / lint / test | `mise run check ruviform-audio-plugin-bridge`、`mise run lint ruviform-audio-plugin-bridge`、`mise run test ruviform-audio-plugin-bridge` |
| RT contract | `mise run test-rt` |
| real ABI type check / lint / E2E | `mise run check-l1-real-plugin`、`mise run lint-l1-real-plugin`、`mise run test-l1-real-plugin` |

## 非目標

- process error 後の Synvelis 製品挙動や TIM-03 matrix 更新。
- CLAP 固有 output event による bad-time 観測を中立 process outcome coverage と同一視すること。
- L1 outcome の元 block sequence 公開。
- GUI、物理機材、市販 plugin。

## リスク

- drain を呼ばない consumer は bounded channel の overflow で outcome を失う。overflow counter を読まない簡便 drain では欠落を検出できないため、completeness-sensitive consumer は `_with_loss` API を使う。
- outcome channel と既存 report channel は独立であり、channel 間の ordering は consumer の因果再構成根拠にしない。
- L1 の observed outcome は lookahead の影響で遅れて見える。fault arm/disarm の即時性ではなく、複数回の observed outcomeと lifecycle を oracle にする。
