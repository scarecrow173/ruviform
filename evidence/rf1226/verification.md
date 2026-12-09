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
| `mise run test ruviform-plugin-host` | Pass。unit test 307 passed を含む | `final-verification.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass。frame-indexed integration 13 passed を含む | `final-verification.txt` |
| `mise run test-rt` | Pass | `final-verification.txt` |

今回の最終検証では前回観測した cross-package fixture setup failure は再発しなかった。

## diagnostics evidence

canonical state matrix は `docs/specs/rf1226-frame-ring-diagnostics.md` の verification matrix にある。host unit test は independent span algebra / test-local ring oracle と coverage/completion/transpose/output classification を照合し、bridge integration test は production control plane drain、identity、queue-full loss、resume accounting を確認する。

代表 test は pending/held completion、late invalidation、stale/newer wrapped occupant、overwrite conflict、submit drop、shape mismatch、normal positive span、warmup、missing completion を含む。queue-full drop counter は `frame_ring_diagnostics_queue_full_reports_loss_and_resumes_with_total`、observer on/off RT no-alloc は `rt_frame_ring_diagnostics_enabled_process_no_alloc` / `rt_frame_indexed_metadata_process_no_alloc` がカバーする。

今回の rework で追加した direct evidence:

- `process_audio_config_rejection_clears_frame_ring_observation`: public `PluginEndpoint::process_audio` が早期 config rejection で終わるとき、直前の accepted call が残した observation を consumer へ見せない。
- `frame_ring_diagnostics_output_priority_truth_table`: spec に定義した exact precedence どおり、Invalidated > Provisional > StaleOrMismatched > Missing/Mixed の priority interaction を classifier 直結で確認する。
- `frame_ring_diagnostics_production_scan_reports_mismatched_newer_occupant`: test-local oracle ではなく production `scan_frame_ring_coverage` と enabled `frame_ring_observation` が newer/wrapped occupant を `mismatched_frames = 8` と `StaleOrMismatched` として露出する。
- `frame_ring_diagnostics_production_scan_reports_mixed_validated_missing_span`: production scan/observation が validated 4 + missing 4 を `Mixed` として露出する。
- `frame_ring_drain_records_preserve_mismatched_and_mixed_coverage`: bridge の production record projection と public drain batch が adversarial coverage count と output classification を落とさない。newer/wrapped mismatch は正しい geometry の in-order child timing では自然発生しない corruption/adversarial occupant 状態なので、ring occupant の構成は host unit test が担い、bridge test は drain projection の保存性を担う。
- `frame_ring_diagnostics_live_drain_reports_mixed_validated_missing_span`: 実 child / production bridge path で variable-length production span `[0,17)` が validated 1 + missing 16 となり、drain record が `Mixed` を露出する。test worker の `--hang-blocks-after=1` は後続 block completion だけを止め、control command/shutdown は止めない test-only knob である。

lifecycle rework の `frame_ring_diagnostics_session_is_attach_scoped_across_leg_reuse`、versioning rework の `#[non_exhaustive]` additive policy、queue loss evidence は前回どおり維持されている。

## consumer documentation

`crates/ruviform-audio-plugin-bridge/README.md` に enable/drain/loss/reattach/versioning/non-promotion の最小手順を追加した。`crates/ruviform-plugin-core/README.md` と `crates/ruviform-plugin-host/README.md` は canonical spec `docs/specs/rf1226-frame-ring-diagnostics.md` へリンクする。

## 検証中に観測した flaky failure

初回の package verification で `detach_receipt` が一度だけ `SpawnFailed { cause: Internal, diagnostics_id: 1 }` に失敗した。失敗時 diagnostics は残らなかったため、test に diagnostics record 出力を追加して 5 回連続 rerun したが再現しなかった。候補は host-internal thread/process 管理レイヤに限定されるが、first failure を一点へ確定できないため、製品 race を完全には排除しない。詳細は `detach-receipt-analysis.txt`。

前回検証では `render_malformed_output_converges_instance` の timeout-sensitive fixture race を修正済みである。今回の最終 host test では再発しなかった。

## NotRun

- macOS/Linux OS-L1 package lanes: NotRun。実行環境は Windows worker のみ。人手確認手順: 対象 SHA で macOS/Linux それぞれ `mise run fmt-check`、3 package の `mise run check/lint/test <package>`、`mise run test-rt` を実行するか、対象 SHA の manual/full CI で同等 lane を確認する。
- GUI-L2/EXT-L3 real ABI lanes: NotRun。本変更は GUI と real ABI adapter を変更しない。人手確認手順: frame-indexed PCM v1 plugin を attach し、diagnostics を有効化、音声を process、非 RT thread から `drain_frame_ring_diagnostics_with_loss` で cursor/coverage/loss counter を確認する。
