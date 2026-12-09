# rf#1226 frame ring diagnostics verification

対象: ruviform `wip/1226` / Windows。長い実行ログは `final-verification.txt`、detach rerun は `detach-receipt-rerun.txt`、spawn failure の切り分けは `detach-receipt-analysis.txt` にある。

## 正規検証

| lane | result | evidence |
| --- | --- | --- |
| `mise run fmt-check` | Pass | `final-verification.txt` |
| `mise run check ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run lint ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run test ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run check ruviform-plugin-host` | Pass | `final-verification.txt` |
| `mise run lint ruviform-plugin-host` | Pass | `final-verification.txt` |
| `mise run test ruviform-plugin-host` | Pass。unit test 303 passed を含む | `final-verification.txt` の `test-host-rerun` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass。frame-indexed integration 12 passed を含む | `final-verification.txt` |
| `mise run test-rt` | Pass | `final-verification.txt` |

初回の host package test は、cross-package fixture `ruviform-plugin-l1-runner` が `target/debug` から消えていたため test harness setup で失敗した。`cargo build --locked -p ruviform-plugin-export --bins` で fixture を再構築し、同一 source tree のまま `test-host-rerun` と後続 lane を実行して Pass した。この setup failure は製品 test failure ではない。

## diagnostics evidence

canonical state matrix は `docs/specs/rf1226-frame-ring-diagnostics.md` の verification matrix にある。host unit test は independent span algebra / test-local ring oracle と coverage/completion/transpose/output classification を照合し、bridge integration test は production control plane drain、identity、queue-full loss、resume accounting を確認する。

代表 test は pending/held completion、late invalidation、stale/newer wrapped occupant、overwrite conflict、submit drop、shape mismatch、normal positive span、warmup、missing completion を含む。queue-full drop counter は `frame_ring_diagnostics_queue_full_reports_loss_and_resumes_with_total`、observer on/off RT no-alloc は `rt_frame_ring_diagnostics_enabled_process_no_alloc` / `rt_frame_indexed_metadata_process_no_alloc` がカバーする。

lifecycle rework では `frame_ring_diagnostics_session_is_attach_scoped_across_leg_reuse` が、reused RT leg の reattach で旧 control clone が新 attach identity を有効化できないこと、新 attach が disabled で始まること、旧 observation が残らないことを直接確認する。versioning rework では v1 additive diagnostics data struct を `#[non_exhaustive]` にし、host/bridge producer が `Default` + explicit field assignment で構築することを sibling-crate compile/lint laneで確認した。

## 検証中に観測した flaky failure

初回の package verification で `detach_receipt` が一度だけ `SpawnFailed { cause: Internal, diagnostics_id: 1 }` に失敗した。失敗時 diagnostics は残らなかったため、test に diagnostics record 出力を追加して 5 回連続 rerun したが再現しなかった。候補は host-internal thread/process 管理レイヤに限定されるが、first failure を一点へ確定できないため、製品 race を完全には排除しない。詳細は `detach-receipt-analysis.txt`。

前回検証では `render_malformed_output_converges_instance` の timeout-sensitive fixture race を修正済みである。今回の最終 host test では再発しなかった。

## NotRun

- macOS/Linux OS-L1 package lanes: NotRun。実行環境は Windows worker のみ。人手確認手順: 対象 SHA で macOS/Linux それぞれ `mise run fmt-check`、3 package の `mise run check/lint/test <package>`、`mise run test-rt` を実行するか、対象 SHA の manual/full CI で同等 lane を確認する。
- GUI-L2/EXT-L3 real ABI lanes: NotRun。本変更は GUI と real ABI adapter を変更しない。人手確認手順: frame-indexed PCM v1 plugin を attach し、diagnostics を有効化、音声を process、非 RT thread から `drain_frame_ring_diagnostics_with_loss` で cursor/coverage/loss counter を確認する。
