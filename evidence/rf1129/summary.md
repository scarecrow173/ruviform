# rf1129 検証証跡

## 実行環境

- OS: Windows 11（`MINGW64_NT-10.0-26300`、x86_64）
- Rust host: `x86_64-pc-windows-msvc`、rustc 1.99.1
- 実施 ABI/隔離層: native L0 headless、VST3 L1 real fixture、CLAP L1 real fixture
- 検証基底: `origin/main` = `b8d8b9942e9c5bb6767f145e9504349bf906eae0`（最終検証時に差分なし）

## canonical verification

すべて Windows ローカルで実行した。ローカル検証は変更範囲の検証であり、merge 後 CI の統合検証とは区別する。

| command | exit code | verdict | note |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | 最終コードで再実行 |
| `mise run check ruviform-plugin-host` | 0 | Pass | 最終コードで再検証 |
| `mise run lint ruviform-plugin-host` | 0 | Pass | 最終コードで再検証 |
| `mise run test ruviform-plugin-host` | 0 | Pass | endpoint provenance と RT no-alloc coverage を含む |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | 最終コードで再検証 |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | 最終コードで再検証 |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | `process_result_observability` を含む |
| `mise run test-rt` | 0 | Pass | 直列再実行で通過 |
| `mise run check-l1-real-plugin` | 0 | Pass | VST3/CLAP fixture lane |
| `mise run lint-l1-real-plugin` | 0 | Pass | VST3/CLAP fixture lane |
| `mise run test-l1-real-plugin` | 0 | Pass | Windows で VST3/CLAP L1 real fixture laneを実行 |

補足: `test-rt` の初回並列実行では fixture DLL file lock による `LNK1104` が出たが、並列 cargo/test runner を止めた直列再実行では exit 0 だった。test assertion の失敗ではなかった。

## 補助証拠（canonical = mise）

| command | exit code | verdict | note |
| --- | ---: | --- | --- |
| `cargo test --locked -p ruviform-audio-plugin-bridge --test process_result_observability` | 0 | Pass | Continue/Sleep/Error/finite/infinite tail と overflow lossを確認 |
| `cargo test --locked -p ruviform-plugin-host --lib endpoint::tests::l1_endpoint -- --nocapture` | 0 | Pass | warm-up/failed/matched provenanceを確認 |
| `git diff --check` | 0 | Pass | whitespace error なし |

## 受入条件との対応

| 受入条件 | 証拠 | verdict |
| --- | --- | --- |
| production bridge / non-RT control surface から `status` / `tail_frames` を観測できる | `PluginNodeControl::drain_process_outcomes_with_loss`、bridge integration test、real ABI lane | Pass |
| Continue/Sleep/Error、finite tail、`TAIL_INFINITE` を区別できる headless 検証 | `production_bridge_observes_status_tail_and_provenance` | Pass |
| VST3 `test_fault` `bad_time` が production bridge で infinite tail | `real_test_fault_l1_bridge_bad_time_outcomes_are_observed` | Pass |
| CLAP/VST3 `error` が production bridge で Error | 両 ABI の `real_test_fault_l1_bridge_error_outcomes_are_observed` | Pass |
| RT callback が allocation/blocking しない根拠 | bounded SPSC fixed `Copy` payload、RT側 `try_push` 一回、`mise run test-rt` Pass | Pass |
| report/drain の満杯・欠落が成功と誤読できない | `process_outcome_loss_is_explicit_not_success`、cumulative overflow counter | Pass |
| Synvelis TIM-03 が Unsupported 理由を更新できる API/evidence | crate root 公開 API、本書、`docs/specs` / `docs/test-specs` | Pass |

## 観測面の根拠

- outcome transport は capacity 256 の bounded SPSC。ring 構築は attach 時の non-RT allocationで、RT 側は固定長 `Copy` payload を最大 1 回 `try_push` する。
- channel 満杯時は retry/block せず、その outcome を落として cumulative `outcome_overflows` を increment する。drain APIの `ProcessOutcomeBatch` は drain 前後 counter を返し、`loss_while_draining` を差分として公開する。
- `NodeStatusSnapshot.outcome_overflows` は batch counter と整合する。counter が非ゼロなら outcome 不在を成功や fault なしの証拠にできない。
- provenance は host の生成分岐で作られ、`Continue + tail 0` との値比較では推論しない。`Substituted` / `Unobservable` は fallback であり、成功や fault なしの証拠ではない。
- `Err(HostError)` は outcome report に折り畳まず、既存の `NodeReport::EndpointError` / `endpoint_errors` 経路に残る。`Observed + ProcessStatus::Error` は plugin/child の応答であり、host-contract error と別分類である。

## real ABI lane の観測

`mise run test-l1-real-plugin` 内で次を確認した。

- VST3 `real_test_fault_l1_bridge_error_outcomes_are_observed`: production transport plan 経由で `error` modeを armed にし、bridge drain 上で 2 回以上 `Observed + ProcessStatus::Error`。
- VST3 `real_test_fault_l1_bridge_bad_time_outcomes_are_observed`: production transport plan 経由で `bad_time` modeを armed にし、bridge drain 上で 2 回以上 `Observed + Continue + tail_frames == u32::MAX`。
- CLAP `real_test_fault_l1_bridge_error_outcomes_are_observed`: production transport plan 経由で `error` modeを armed にし、bridge drain 上で 2 回以上 `Observed + ProcessStatus::Error`。

共通 oracle として outcome/report overflow がゼロ、instance lifecycle が `Processing` に留まることを確認した。早期 warm-up substitution は証拠に数えていない。

## 判断根拠と残リスク

- L1 の `Observed` は endpoint 境界で child から返った `ProcessResult` を意味し、wire が child 内部の全過程を証明するわけではない。
- L1 observed outcome は lookahead だけ前の完了 block に属する。bridge report の `start` / `frames` は観測した physical call の位置であり、元 block sequence の公開情報ではない。sequence 公開は本 slice の非目標。
- outcome channel と既存 report channel は独立で、channel 間 ordering は因果再構成根拠にしない。
- drain を呼ばない consumer は bounded loss を受ける。簡便 drainは loss bracket を落とすため、completeness-sensitive consumer は `_with_loss` APIを使う必要がある。
- docs index は Worker が編集せず、Coordinator が統合時に整備する。
