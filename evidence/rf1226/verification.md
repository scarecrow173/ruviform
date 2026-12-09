# rf#1226 frame ring diagnostics verification

対象: ruviform `wip/1226` / Windows。長い実行ログは `final-verification.txt`、detach rerun は `detach-receipt-rerun.txt`、spawn failure の切り分けは `detach-receipt-analysis.txt` にある。

## 正規検証

| lane | result | evidence |
| --- | --- | --- |
| `mise run fmt-check` | Pass | `final-verification.txt` の `fmt-check-final2` |
| `mise run check ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run lint ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run test ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run check ruviform-plugin-host` | Pass | `final-verification.txt` の `check-host-final2` |
| `mise run lint ruviform-plugin-host` | Pass | `final-verification.txt` の `lint-host-final2` |
| `mise run test ruviform-plugin-host` | Pass。unit test 302 passed を含む | `final-verification.txt` の `test-host-final2` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass。frame-indexed integration 12 passed を含む | `final-verification.txt` |
| `mise run test-rt` | Pass | `final-verification.txt` の `test-rt-final` |

`ruviform-plugin-host` の integration test は cross-package fixture `ruviform-plugin-l1-runner` を実行する。先に `cargo build --locked -p ruviform-plugin-export --bins` を一度実行し、fixture binary を用意した。これは検証 lane ではなく、test harness の前提準備である。

core/bridge lane の後に追加された変更は host の test-only evidence と video test harness の fixture timeoutだけであり、core/bridge の product/test 入力は変わっていない。host に影響する laneと `test-rt` は最終変更後に再実行した。

## diagnostics evidence

canonical state matrix は `docs/specs/rf1226-frame-ring-diagnostics.md` の verification matrix にある。host unit test は independent span algebra / test-local ring oracle と coverage/completion/transpose/output classification を照合し、bridge integration test は production control plane drain、identity、queue-full loss、resume accountingを確認する。

代表 test は pending/held completion、late invalidation、stale/newer wrapped occupant、overwrite conflict、submit drop、shape mismatch、normal positive span、warmup、missing completionを含む。queue-full drop counter は `frame_ring_diagnostics_queue_full_reports_loss_and_resumes_with_total`、observer on/off RT no-alloc は `rt_frame_ring_diagnostics_enabled_process_no_alloc` / `rt_frame_indexed_metadata_process_no_alloc` がカバーする。

## 検証中に観測した flaky failure

初回の package verification で `detach_receipt` が一度だけ `SpawnFailed { cause: Internal, diagnostics_id: 1 }` に失敗した。失敗時 diagnostics は残らなかったため、test に diagnostics record 出力を追加して 5 回連続 rerun したが再現しなかった。候補は host-internal thread/process管理レイヤに限定されるが、first failure を一点へ確定できないため、製品 race を完全には排除しない。詳細は `detach-receipt-analysis.txt`。

最終 host test の一度目では `render_malformed_output_converges_instance` が失敗した。原因は test fixture の render timeout が 50 ms で、feeder thread の遅延が timeout removal に競合し得ることだった。この test は timeout 契約を測っていないため、fixture timeoutを 5 s に修正した。製品の video render 実装は変更していない。修正後の focused test と最終 `mise run test ruviform-plugin-host` は Pass した。

## NotRun

- macOS/Linux OS-L1 package lanes: NotRun。実行環境は Windows worker のみ。人手確認手順: 対象 SHAで macOS/Linux それぞれ `mise run fmt-check`、3 package の `mise run check/lint/test <package>`、`mise run test-rt` を実行するか、対象 SHAの manual/full CI で同等 laneを確認する。
- GUI-L2/EXT-L3 real ABI lanes: NotRun。本変更は GUI と real ABI adapter を変更しない。人手確認手順: frame-indexed PCM v1 pluginを attachし、diagnosticsを有効化、音声を process、非 RT thread から `drain_frame_ring_diagnostics_with_loss` で cursor/coverage/loss counter を確認する。
