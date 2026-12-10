# rf#1226 residual slice verification

対象: ruviform `scarecrow173/rf1226-residual` / Windows。PR #1239 merge 後の Issue #1226 acceptance 監査で特定した residual gap — drained record 層の normal-positive / missing-completion oracle、全 `FrameRingOutputObservation` variant の drain 保存、drained record の non-promotion 明示 — を埋める slice の検証記録。全 lane ログは `residual-verification-raw.txt`。

## durable binding

- verification target head SHA: `4a88686259a41c64e20c6768af30dff12eaa5dbf`（`test(rf1226): make missing-completion oracle deterministic and monotonicity real`。本 slice の code commit: `9fa043a9` live drain oracle tests、`b2bb4b6e` drain preservation test + spec matrix、`de7aef02` clippy fix、`4a886862` judge rework — missing-completion oracle の `--hang-blocks-after=0` 決定的化と validated record の cumulative counter 単調性 assert 強化）
- 下表の全 lane はこの SHA の tree に対して実行した。evidence ファイル自身は commit が自分の hash を内包できないため、この検証対象 commit の直上に evidence-only の follow-up commit として追加される。両 commit 間で `crates/`・`docs/`・`mise.toml`・`Cargo.lock` 等の code/build input は同一であり、差分は `evidence/rf1226/` のみ。
- OS/arch: Windows 11 10.0.26300 AMD64 (x86_64)
- 実行日時 (UTC): 2026-12-10T10:41:04Z 開始、2026-12-10T10:43:13Z 終了、bridge test lane の rerun は 10:43:27Z〜10:43:36Z（`residual-verification-raw.txt` の start/end/rerun start/rerun end 行が正本）

## setup と host test lane の fixture override

host integration test が spawn する fixture binary のために `cargo build --locked -p ruviform-plugin-export` を先に実行し、`ruviform-plugin-l1-runner` / `ruviform-plugin-l1-video-runner` を mbx の ownerless-output GC で退避されない `%TEMP%/rf1226-runner-fixtures/` へコピーした。test code が正式経路として認める `RUVIFORM_L1_RUNNER` / `RUVIFORM_L1_VIDEO_RUNNER` override にこの配置を指定して `mise run test ruviform-plugin-host` を実行した（binary 自体は同一 build 産物）。今回は override 付きで初回から Pass した。

## 正規検証（全 lane 同一 target SHA）

| lane command | result | evidence |
| --- | --- | --- |
| `mise run fmt-check` | Pass | `residual-verification-raw.txt` |
| `mise run check ruviform-plugin-core` | Pass | `residual-verification-raw.txt` |
| `mise run lint ruviform-plugin-core` | Pass | `residual-verification-raw.txt` |
| `mise run test ruviform-plugin-core` | Pass | `residual-verification-raw.txt` |
| `mise run check ruviform-plugin-host` | Pass | `residual-verification-raw.txt` |
| `mise run lint ruviform-plugin-host` | Pass | `residual-verification-raw.txt` |
| `mise run test ruviform-plugin-host` | Pass（fixture override 付き。unit 311 + 全 integration target 緑、`heir_stderr_inside_grace_lands_in_record` 含む） | `residual-verification-raw.txt` |
| `mise run check ruviform-audio-plugin-bridge` | Pass | `residual-verification-raw.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | `residual-verification-raw.txt` |
| `mise run test ruviform-audio-plugin-bridge` | Pass（初回 attempt は `detach_receipt` SpawnFailed flake で exit=101、RERUN 全 target 緑） | `residual-verification-raw.txt` RERUN 節 |
| `mise run test-rt` | Pass | `residual-verification-raw.txt` |

## flaky failure の記録

`mise run test ruviform-audio-plugin-bridge` の初回 attempt で `tests/detach_receipt.rs` の `production_attach_exposes_l1_detach_token_and_node_drop_completes_it` が `Err(SpawnFailed { cause: Transport, diagnostics_id: 1 })` で 1 度だけ fail した（raw の `----- exit=101 -----` 節）。同一 lane を再実行すると全 target Pass（RERUN 節、`detach_receipt` 1 passed・`frame_indexed_pcm` 16 passed を含む）。前回 slice で記録した `detach_receipt` SpawnFailed flake と同種の timing-sensitive fixture であり、本 slice の変更（`frame_indexed_pcm.rs` の test のみ、`detach_receipt.rs` とは別 test target で共有コードなし）とは因果関係を持たない。root cause は未確定のまま。前回 run で観測した `l1_proxy_e2e` の `heir_stderr_inside_grace_lands_in_record` flake は今回の host lane では再現せず Pass した（raw の `... ok` 行）。

## 追加した direct evidence

Issue #1226 acceptance の監査結果: PR #1239 merge 時点で record 型/version/lifecycle/RT 制約/drop-loss 契約、observer off/on no-alloc/no-block、queue-full loss、reattach lifecycle、synvelis#127 向け consumer 手順（spec §consumer procedure + bridge README）は充足済み。残っていた gap と本 slice の対応:

- `frame_ring_diagnostics_live_drain_reports_validated_positive_span`（bridge integration、実 child の production path）: paced call で warm pipeline が `FrameRingOutputObservation::Validated` の drain record を反復生成することを確認し、各 record を独立 span algebra（`output_source_start == stream_cursor_before - fixed_latency_frames`、`coverage.validated_frames == classified_frames() == physical_frames`、`completion/drained_completion == Completed`、`transpose == Published`）と照合する。cumulative counter については `promotions_total >= 1` / `fallbacks_total >= 2` の下限に加え、validated record 間で `promotions_total` / `invalidations_total` / `submit_drops_total` / `fallbacks_total` が非減少であること（単調性）と `stream_cursor_before` の厳密増加を assert する。record 取得後も `pcm_delivery_contract` は `FrameIndexedPcmV1` 宣言のまま、`attestation` は `None`、`runtime_verified` は `false` であり、drained validated coverage が positive output/capability/attestation 昇格へ繋がらないことを同 test が明示する（non-promotion rule の test 側根拠）。
- `frame_ring_diagnostics_live_drain_reports_missing_completion_coverage`（bridge integration、`--hang-blocks-after=0` で child が全 `BlockIn` doorbell を決定的に未回答。control command は応答し teardown も正常）: warmup 2 call の後、post-warmup 3 call が `completion == Pending`、`coverage.missing_frames == physical_frames`、`output == Missing`、`transpose == NotApplicable` を報告し、submit slot gate の cumulative `submit_drops_total` が 0→1→2 と増えること、`output_source_start` が独立 span algebra（index × 128）と一致することを確認する。child completion が構造的に到達不能なため、host 側の停滞があっても期待列は wall-clock に依存しない。
- `frame_ring_drain_records_preserve_every_output_observation`（bridge unit）: 全 10 `FrameRingOutputObservation` variant を production record projection → queue → `drain_frame_ring_diagnostics_with_loss` に通し、`FrameRingCallObservation` 全体が verbatim で保存されることを確認する。host unit test が各代表状態を deterministic に生成し（spec verification matrix の canonical 割当）、本 test が drain 層での保存を保証するため、pending/held/late/stale/wrapped/shape-mismatch を含む全分類が drained record oracle と一致する連鎖が完結する。

spec `docs/specs/rf1226-frame-ring-diagnostics.md` の verification matrix を更新し、上記 test を normal-positive / missing-completion / drain projection / non-promotion 各行へ追加した。consumer 手順・record 契約・RT 制約・wire/shm layout・legacy default・rf#1220 `TransportInfo` seam・Synvelis wiring は変更していない。

## NotRun

- macOS/Linux OS-L1 package lanes: NotRun。実行環境は Windows worker のみ。人手確認手順: 対象 SHA `4a88686259a41c64e20c6768af30dff12eaa5dbf` で macOS/Linux それぞれ `mise run fmt-check`、3 package の `mise run check/lint/test <package>`、`mise run test-rt` を実行するか、対象 SHA の manual/full CI で同等 lane を確認する。
- GUI-L2/EXT-L3 real ABI lanes: NotRun。本変更は GUI と real ABI adapter を変更しない。人手確認手順: frame-indexed PCM v1 plugin を attach し、`set_frame_ring_diagnostics_enabled(true)` 後に音声を process し、非 RT thread から `drain_frame_ring_diagnostics_with_loss` で `Validated`/`Missing` を含む coverage record と loss counter を確認する。
