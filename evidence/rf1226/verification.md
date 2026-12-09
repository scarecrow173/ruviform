# rf#1226 frame ring diagnostics verification

対象: ruviform `wip/1226` / Windows。長い実行ログは `final-verification.txt`（curated）と `final-verification-raw.txt`（full raw）、detach rerun は `detach-receipt-rerun.txt`、spawn failure の切り分けは `detach-receipt-analysis.txt` にある。

## durable binding

- verification target head SHA: `8be229c54780a7489edc56d0320c362bdbab55bb`（`merge: main generic L1 artifact runner into wip/1226`。main `d0c685ab` の PR #1246 `l1_artifact` / artifact runner contract と rf1226 diagnostics additive contract を両方残した merge commit）
- 下表の全 lane はこの SHA の tree に対して実行した。evidence ファイル自身は commit が自分の hash を内包できないため、この検証対象 commit の直上に evidence-only の follow-up commit として追加される。両 commit 間で `crates/`・`docs/`・`mise.toml`・`Cargo.lock` 等の code/build input は同一であり、差分は `evidence/rf1226/` のみ。
- OS/arch: Windows 11 10.0.26300 AMD64 (x86_64)
- 実行日時 (UTC): 2026-12-09T19:09:37Z 開始、2026-12-09T19:13:58Z 終了

## 正規検証（全 lane 同一 target SHA）

| lane command | result | evidence |
| --- | --- | --- |
| `cargo build --locked -p ruviform-plugin-export`（host integration test が spawn する l1-runner / l1-video-runner fixture binary の setup） | Pass | `final-verification.txt` |
| `mise run fmt-check` | Pass | `final-verification.txt` |
| `mise run check ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run lint ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run test ruviform-plugin-core` | Pass | `final-verification.txt` |
| `mise run check ruviform-plugin-host` | Pass | `final-verification.txt` |
| `mise run lint ruviform-plugin-host` | Pass | `final-verification.txt` |
| `mise run test ruviform-plugin-host` | Pass。unit test 310 passed を含む | `final-verification.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | `final-verification.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass。frame-indexed integration 14 passed を含む | `final-verification.txt` |
| `mise run test-rt` | Pass | `final-verification.txt` |

## diagnostics evidence

canonical state matrix は `docs/specs/rf1226-frame-ring-diagnostics.md` の verification matrix にある。host unit test は independent span algebra / test-local ring oracle と coverage/completion/transpose/output classification を照合し、bridge integration test は production control plane drain、identity、queue-full loss、resume accounting を確認する。

今回の rework（warmup straddle）で追加した direct evidence:

- `frame_ring_diagnostics_warmup_straddle_scans_real_portion`（host unit）: variable-length split で output source span `[-4,4)` が negative stream time と実在 frame にまたがるとき、`warmup_frames = 4` は negative portion のみ、実在 portion `[0,4)` は absolute frame 0 から scan され `validated_frames = 4`、`classified_frames() == frames` を維持する。output は full-warmup ではないため `Warmup` ではなく precedence table どおり `Mixed`。
- `frame_ring_diagnostics_live_drain_splits_warmup_straddle_coverage`（bridge integration、実 child の production path）: output start 200 / 100-frame call / fixed latency 256 で source `[-56,44)`。drain record が `warmup_frames = 56` + `validated_frames = 44`、missing 0、`Mixed` を露出する。
- `frame_ring_diagnostics_output_priority_truth_table` に warmup 行を追加: 全 frame warmup は `Warmup`、warmup/real straddle は `Warmup` に倒さず `Mixed`。spec の exact precedence table（`Warmup` は source span が空でなく全 frame negative の場合のみ）と一致する。

前回までの direct evidence は維持されている: `process_audio_config_rejection_clears_frame_ring_observation`、`frame_ring_diagnostics_production_scan_reports_mismatched_newer_occupant` / `_mixed_validated_missing_span`、`frame_ring_drain_records_preserve_mismatched_and_mixed_coverage`、`frame_ring_diagnostics_live_drain_reports_mixed_validated_missing_span`、attach-scoped lifecycle の `frame_ring_diagnostics_session_is_attach_scoped_across_leg_reuse`、`#[non_exhaustive]` versioning、queue-full loss accounting。

## consumer documentation

`crates/ruviform-audio-plugin-bridge/README.md` に enable/drain/loss/reattach/versioning/non-promotion の最小手順がある。`crates/ruviform-plugin-core/README.md` と `crates/ruviform-plugin-host/README.md` は canonical spec `docs/specs/rf1226-frame-ring-diagnostics.md` へリンクする。spec は warmup straddle の per-frame coverage semantics と exact precedence を正本として定義する。

## detach_receipt の flaky failure 調査

初回の package verification で `detach_receipt` が一度だけ `SpawnFailed { cause: Internal, diagnostics_id: 1 }` に失敗した。失敗時 diagnostics は残らなかったため、test に diagnostics record 出力を追加して rerun した。最終記録: 対象 SHA `8be229c54780a7489edc56d0320c362bdbab55bb`、コマンド `cargo test --locked -p ruviform-audio-plugin-bridge --test detach_receipt production_attach_exposes_l1_detach_token_and_node_drop_completes_it`、5 回連続 rerun で 5 pass / 0 fail（`detach-receipt-rerun.txt` の `summary: pass=5 fail=0`）。候補は host-internal thread/process 管理レイヤに限定されるが、first failure を一点へ確定できないため製品 race を完全には排除しない。詳細は `detach-receipt-analysis.txt`。

前回検証では `render_malformed_output_converges_instance` の timeout-sensitive fixture race を修正済みである。今回の最終 host test では再発しなかった。

## NotRun

- macOS/Linux OS-L1 package lanes: NotRun。実行環境は Windows worker のみ。人手確認手順: 対象 SHA `8be229c54780a7489edc56d0320c362bdbab55bb` で macOS/Linux それぞれ `mise run fmt-check`、3 package の `mise run check/lint/test <package>`、`mise run test-rt` を実行するか、対象 SHA の manual/full CI で同等 lane を確認する。
- GUI-L2/EXT-L3 real ABI lanes: NotRun。本変更は GUI と real ABI adapter を変更しない。人手確認手順: frame-indexed PCM v1 plugin を attach し、diagnostics を有効化、音声を process、非 RT thread から `drain_frame_ring_diagnostics_with_loss` で cursor/coverage/loss counter を確認する。
