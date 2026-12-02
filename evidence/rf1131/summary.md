# rf1131 検証証跡

## 実行環境

- OS: Windows 11（`MINGW64_NT-10.0-26300`、x86_64）
- Rust host: `x86_64-pc-windows-msvc`、rustc 1.99.1
- 実施 ABI/隔離層: L1 child-process fixture（headless）、production bridge attach、RT contract lane
- 検証基底: `origin/main` = `a1dec6e1bcc9a30afa3c9137d803f598b9cf41db` を branch へ merge した最終 tree

## canonical verification

すべて Windows ローカルで実行した。ローカル検証は変更範囲の検証であり、merge 後 CI の統合検証とは区別する。

| command | exit code | verdict | note |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | 最新 main 取り込み後の最終 tree で再実行 |
| `mise run check ruviform-plugin-host` | 0 | Pass | 最終 tree |
| `mise run lint ruviform-plugin-host` | 0 | Pass | 最終 tree |
| `mise run test ruviform-plugin-host` | 0 | Pass | `l1_detach_receipt` oracle matrix を含む |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | 最終 tree |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | 最終 tree |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | production bridge attach oracle を含む |
| `mise run test-rt` | 0 | Pass | workspace `rt_` filter。既存 endpoint no-alloc regression を含む |
| `mise run test-l1-real-plugin` | — | NotRun | 今回は ABI adapter / plugin format 固有の意味を変更していないため対象外。L1 child-process fixture と production bridge で upstream API slice を検証した |

補足: host の既存 `editor_session_l1` harness は cross-package の `ruviform-plugin-l1-runner` binary を必要とする。最終 lane実行前に補助 setup として `mise run test ruviform-plugin-export --no-run`（exit 0）で binary を build した。これは rf#1131 が導入した制約ではなく、runner を必要とする既存 test harness の前提である。

## 補助証拠（canonical = mise）

| command | exit code | verdict | note |
| --- | ---: | --- | --- |
| `cargo test --locked -p ruviform-plugin-host --test l1_detach_receipt` | 0 | Pass | 6/6 Pass。success/failure/re-attach/finalize/expired/negative token を確認 |
| `cargo test --locked -p ruviform-audio-plugin-bridge --test detach_receipt` | 0 | Pass | production `attach()` から token取得、node drop、host receipt `Success` を確認 |
| `git diff --check origin/main...HEAD` | 0 | Pass | whitespace error なし。編集範囲外・docs index 差分なし |

## 受入条件との対応

| 受入条件 | 証拠 | verdict |
| --- | --- | --- |
| 対象 instance/generation、成功・失敗・未観測を区別する型付き receipt または公開 API がある | `EndpointDetachToken` / `EndpointDetachReceipt` / `EndpointDetachStatus`、`PluginHost::endpoint_detach_receipt` / `finalize_endpoint_detach_receipt` | Pass |
| wrong-instance/wrong-generation の成功と誤読できない | receipt は exact token にだけ記録され、`wrong_instance_wrong_generation_foreign_and_forged_tokens_are_not_success` が両者を `Unknown` で確認 | Pass |
| detach が観測できない場合は成功ではなく Unsupported/NotRun/unknown 系で表される | `Unobserved(ReturnPending/FinalizedBeforeReturn)` と `Unknown(ForeignToken/UnknownToken/Expired)` を型で分離 | Pass |
| RT callback で allocation/blocking を追加しない | endpoint Drop は従来の bounded `try_push` のまま、ledger/drain/finalize は non-RT `&mut PluginHost`。`mise run test-rt` Pass | Pass |
| headless unit/integration test で success/failure/wrong-generation/unknown を独立 oracle で検証する | `crates/ruviform-plugin-host/tests/l1_detach_receipt.rs` の 6 oracle と bridge integration test | Pass |
| Synvelis TIM-03 が detach の Unsupported 理由を更新できる公開 API/evidence がある | crate root 公開 API、`docs/specs/rf1131-l1-detach-receipt.md`、`docs/test-specs/rf1131-l1-detach-receipt.md`、本書。Synvelis 側更新は別 slice | Pass |

## oracle matrix の観測

- success: `success_requires_exact_leg_return_before_destroy` が pending → endpoint drop → query drain → `Success`、destroy 後の terminal 不変を確認。
- failure: `destroy_before_return_is_failure_and_post_destroy_return_is_not_success` が endpoint 生存中の destroy を `Failure(DestroyedBeforeReturn)` とし、post-destroy drop で success に書き換わらないことを確認。
- same-generation re-attach: `same_generation_reattach_has_distinct_receipts` が同じ slot/generation でも attach sequence が異なり、旧 token の success を再 attach 後も独立に観測できることを確認。
- explicit finalize: `finalize_before_return_closes_the_observation_window` が `Unobserved(FinalizedBeforeReturn)` で観測窓を閉じ、後の return が success に書き換わらないことを確認。
- negative token: wrong instance、wrong generation、foreign token、forged token がそれぞれ `Unknown` 系であり success にならないことを確認。
- expired: `bounded_retention_evicts_to_expired` が public attach/drop 経路で capacity+1 件の receipt を作り、evict 済み実発行 tokenが `Unknown(Expired)` になることを確認。
- bridge production attach: `production_attach_exposes_l1_detach_token_and_node_drop_completes_it` が production `attach()` の control surface から tokenを読み、node drop 後に host receipt `Success` になることを確認。

## RT 境界の根拠

- RT側に追加した状態は endpoint 上の固定長 `Copy` tokenだけである。
- endpoint Drop は既存どおり capacity 1 return channel への bounded `try_push` に留まる。ledger 更新、drain完了、receipt query、finalize、retention eviction は non-RT host APIで行う。
- query は endpoint object の生存を待たない。まだ detach 中または drain 未到着なら `Unobserved(ReturnPending)` を返す。
- `ProcessOutcomeReport` / `NodeReport` の channel と語彙には触れていない。

## 判断根拠と残リスク

- success は endpoint object の Drop 発生ではなく、同じ token の leg が destroy 前に host 側 drain で受け入れられた事実である。drop 後まだ drain していない状態は pending である。
- finalize は failure の証明ではなく、consumer が観測を打ち切った境界である。後で真に return しても receipt は success に戻らない。
- receipt retention は FIFO 64 件に bounded。長期保留した tokenは `Expired` になるため、consumer は evict 後の completeness を主張できない。
- bridge integration test は package boundary 上 `CARGO_BIN_EXE_l1-test-worker` を使えないため、fixture child の起動に `cargo run --locked -p ruviform-plugin-host --bin l1-test-worker` を使う。これは test fixture の起動方法であり、production API の要件ではない。
- L0 endpoint には L1 leg-return boundary がなく、token は `None`。`None` は success/failure ではなく観測対象外を意味する。
- docs index は Worker が編集せず、Coordinator が統合時に整備する。
