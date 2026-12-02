# rf#1132 L1 delivery budget oracle evidence

## 実行環境

- OS: Windows 11 (`MINGW64_NT-10.0-26300`, x86_64)
- CPU concurrency: 16
- Rust: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- branch: `test/1132-l1-delivery-budget-oracle`
- base: `origin/main` `629e26a3c18491f22c73436af7cc67bf896b2c79`

performance-sensitive な経路を含むが、本 evidence は単一環境・単一成功 run の記録であり、性能保証ではない。canonical 入口は mise であり、merge 後 main SHA の必須 CI が統合検証である。

## 語彙と physical/source position

`ProcessOutcomeReport.start` は lookahead 補正前の物理 call start frame である。固定 512 frames・lookahead 2 の本 oracle では、物理 call `c` の report が意味する source block は `c - 2` である。したがって物理 position `4 * 512` は source position `2 * 512` へ補正される。physical call `0..2` は warmup であり source block を持たない。

可変長 engine では frame 位置を固定長で割っても source call を復元できない。call-index ledger がない場合は Unsupported であり、近似値を Pass に使わない。

## oracle fixture の意味

### positive fixture

`l1-test-worker` は独立 PCM oracle `out = in * 0.5` を持つ。`delivery_budget_observed_pcm_matches_independent_oracle` は 32 physical calls を実行し、先頭 2 calls を warmup、window `2..32` の 30 opportunities を測る。serial control round-trip 2 回は production pacing ではなく、既存 doorbell completion を result channel へ flush する test ordering barrier である。

この条件では 30/30 opportunities が `Observed` であり、各 PCM は `0.5 × input[physical_call - 2]` に bit-exact で一致した。allowed deficit は 0、deficit は 0、attribution は `None` である。

### starvation negative fixture

`--hang-after-msgs=5` は `StartProcessing` までの lifecycle を通し、その後の `BlockIn` doorbell を読むが返答しない。depth は `lookahead + 1 = 3` なので、calls 0/1/2 の submit は slot を占有し、calls 3 以降の submit は slot busy で drop される。provenance は output 対象の `call - lookahead` に付くため、window `2..12` では calls 2/3/4 が `Missing`、calls 5..=11 が `SubmitDropped` になる。

この fixture は wall-clock の遅さではなく構造で starvation を示す。`Missing = 3` が allowed deficit 2 を超えるため attribution は `Starvation` である。`SubmitDropped = 7` は同時に存在するが、これは child 未到達の bounded flow control であり、starvation attribution の根拠ではない。

### controlled service-time fixture

`--block-service-ms=2` は test-only の child service time であり、production RT host へ blocking/allocation を追加しない。deterministic barrier 下で 8 physical calls を実行し、warmup 後 6 blocks が `Observed`・exact PCM `0.64 × 0.5 = 0.32` を維持した。

## NotRun/Unsupported

合成 oracle は次を確認する。

- window coverage が 1 件不足すると verdict は `NotRun`。
- 分類不能 observation を含むと verdict は `Unsupported`。
- `SubmitDropped` だけの欠損は attribution `Backpressure` であり、starvation ではない。
- allowed deficit 以内の `Missing` は `LateDiscard`。
- allowed deficit 超過の `Missing` は `Starvation`。
- `Rejected`/`Mismatch` は starvation ではなく correctness/observability defect である。

## rf#1125 origin case の移行

`real_test_plugin_l1_instrument_note_lifecycle`（CLAP/VST3 mirror）は、旧 `delivered >= 4` を window `2..12`・10 opportunities・allowed deficit 6 の budget へ移行した。warmup 2 calls は delivery evidence から除外し、post-warmup opportunity を matched/delivered、`SubmitDropped`、`Missing` に分類する。delivered 4 と allowed deficit 6 は同じ bound だが、判定は「とにかく 4 ブロック」ではなく window coverage と deficit 分類を伴う。

real ABI lane の counter 近似では、`passthrough_submits == 0` を matched/delivered、`passthrough_submits > 0 かつ dropped_submits > 0` を `SubmitDropped`、`passthrough_submits > 0 かつ dropped_submits == 0` を `Missing` とみなす。この lane は rf#1129 provenance ほど細かくないが、rf#1125 origin case の移行対象である delivery budget 判定には十分である。

## Synvelis TIM-03/TIM-04 への観測メモ

L1 delivery は realtime safe な bounded pipeline であり、全 submit の完了を保証しない。underrun 時も output は defined だが、defined output は fresh child work ではない。TIM-03/TIM-04 側で非確定性を扱う場合は、output の存在や値ではなく `Observed` provenance、window coverage、deficit class、allowed deficit を見る必要がある。

特に `SubmitDropped` は submit-side backpressure、`Missing` 超過は starvation 候補として分けるべきである。両者を delivered 数だけへ潰すと、正常な bounded loss と child starvation を区別できない。

## 検証記録

| lane | result | 備考 |
| --- | --- | --- |
| `mise run fmt-check` | Pass, exit 0 | 最終 run を PR本文へ記録 |
| `mise run check ruviform-plugin-host` | Pass, exit 0 | type check |
| `mise run lint ruviform-plugin-host` | Pass, exit 0 | `-D warnings` |
| `mise run test ruviform-plugin-export` | Pass, exit 0 | host test 前提の cross-package `ruviform-plugin-l1-runner` artifact を build する setup lane。51 tests + doctests pass |
| `mise run test ruviform-plugin-host` | Pass, exit 0 | `l1_delivery_budget_e2e` 5/5 pass。host 全体 pass |
| `mise run check ruviform-plugin-test-clap` | Pass, exit 0 | default feature の補助検証。`--features l1-runner` check も exit 0 |
| `mise run check ruviform-plugin-test-vst3` | Pass, exit 0 | default feature の補助検証。`--features l1-runner` check も exit 0 |
| `mise run test ruviform-plugin-test-clap` | Pass, exit 0 | default feature tests pass。feature-gated L1 tests は compile-only（0 tests） |
| `mise run test ruviform-plugin-test-vst3` | Pass, exit 0 | default feature tests pass。feature-gated L1 tests は compile-only（0 tests） |
| `mise run test-l1-real-plugin` | Pass, exit 0 | CLAP/VST3 `real_test_plugin_l1_instrument_note_lifecycle` は各 14/14 tests pass。fault/stateful/offline/dynamic params lane も exit 0 |

## 補足

初回の `mise run test ruviform-plugin-host` は、cross-package `ruviform-plugin-l1-runner` が未 build だったため既存 harness 制約の `editor_session_l1` 5件で失敗した。`mise run test ruviform-plugin-export` で前提 artifact を build した後の再実行では全件 Pass である。この初回失敗は本変更のコード failure ではなく、rf#1131 でも記録されていた既存の前提依存である。
