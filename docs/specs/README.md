# Architecture Decision Records

<!-- doc-suite:generated-index -->

Directory: `docs/specs`

| ID | Title | Status | File |
| --- | --- | --- | --- |
| SPEC-034INYy2aDLxse9dy8MgGZ | Ruviform 設計ベースライン文書群の作成（アーキテクチャ・クレート構成・RT/オフライン実行モデル） | approved | [architecture-design-baseline-deliverables.md](./architecture-design-baseline-deliverables.md) |
| SPEC-034Kq7ipiNwhFkBrHtwlII | ruviform-audio-analysis 実装 spec | approved | [audio-analysis.md](./audio-analysis.md) |
| SPEC-034JROd7c0jBSZ1hnPEAg5 | 音声エンジン（pull グラフ・デバイスアダプタ統合・RT パス） | approved | [audio-engine.md](./audio-engine.md) |
| SPEC-034JOoOaExdxXgKrQ80l7x | chunk 分割時の OutputCallbackInfo timestamp 合成 | approved | [chunk-timestamp-synthesis.md](./chunk-timestamp-synthesis.md) |
| SPEC-034WJCD5J0DyrDlQtauRjA | Issue #594 daily-dispatch ci.yml に MSRV lane を追加しローカル必須検証から除外する | approved | [ci-msrv-daily-lane.md](./ci-msrv-daily-lane.md) |
| SPEC-gE5E1nt62r02iDSRRElIQc | Issue #598 GPUI macOS Feature lane 追加と 3OS Native Build/Link の Daily CI 証拠補完 | approved | [ci-os-l1-gpui-macos.md](./ci-os-l1-gpui-macos.md) |
| SPEC-034LEXC13iAgtRjaqGTPoF | ruviform-video-proc 色変換カーネル追加（linear working space + ICC 入出力経路） | proposed | [color-conversion-kernels.md](./color-conversion-kernels.md) |
| SPEC-034KScJM81H7da9TxzL0H5 | ruviform-video-proc コンポジット/遷移カーネル追加（blend/affine 初期セット） | approved | [composite-transition-kernels.md](./composite-transition-kernels.md) |
| SPEC-034JZDNRML000000000001 | denormal 対策（エンジン層: ソフトウェア flush 方針） | approved | [denormal-mitigation.md](./denormal-mitigation.md) |
| SPEC-034JPubrypO0IylcWkuqlz | fearless_dispatched 軽量カーネル劣後の原因分離（低負荷再計測） | approved | [dispatched-overhead-analysis.md](./dispatched-overhead-analysis.md) |
| SPEC-034KNvB6d6rMoH8b8xST22 | ruviform-edit 新設（NLE 非破壊編集データモデル + 評価射影） | approved | [edit-data-model.md](./edit-data-model.md) |
| SPEC-034MbMNCaEATFCOgSdtwkA | エンジン/利用側へのプラグイン統合（plugin-host ノード化 + L1 選択配線） | proposed | [engine-plugin-host-integration.md](./engine-plugin-host-integration.md) |
| SPEC-034IcwhwIFSNUNKtX7KK0Q | Rust 開発基盤の確立（mise/APM lockfile・最小ワークスペース・手動CI） | approved | [establish-rust-dev-foundation.md](./establish-rust-dev-foundation.md) |
| SPEC-034VtOJn6cykr1CPohlDAX | RF-GT-05 CI offscreen lanes — GPUI lane CI 収載 + Linux offscreen golden | approved | [gt-05-ci-offscreen-lanes.md](./gt-05-ci-offscreen-lanes.md) |
| SPEC-034JcicHlRidBgcK1wPtj2 | 動画基盤 API の確定（video-core / video-proc・色変換・HDR 対応範囲） | approved | [implement-video-foundation-api.md](./implement-video-foundation-api.md) |
| SPEC-A8NXYmNb4ydatXQlOH1ptr | IO-06 Gate matrix 実走と証拠記録（Issue #288 slice） | approved | [io-06-gate-run.md](./io-06-gate-run.md) |
| SPEC-034O7hTzfdwtNrUQom8ISw | Issue #121 L1 診断・可観測性（underrun メトリクス・子 stderr 配管・失敗原因 payload） | approved | [issue-121-diagnostics.md](./issue-121-diagnostics.md) |
| SPEC-034N3QmyfzJRPM3AVpKQTn | Issue #124 OFX フォローアップ（catalog_open cross-window h 露出修正 + instance clip props clone） | approved | [issue-124-ofx-cross-window-h-exposure.md](./issue-124-ofx-cross-window-h-exposure.md) |
| SPEC-034udQra6CS6JQJJN4e0hG | Issue #127 Linux 実配布方式の設計 — GPUI 標準 Driver の runtime 依存・Capability Matrix・パッケージ形式適合条件 | proposed | [issue-127-linux-dist-design.md](./issue-127-linux-dist-design.md) |
| SPEC-034N9oLnrGISolGjoiaTx2 | Issue #131 OFX UAF residuals — non-catalog window leases + lifecycle hardening | approved | [issue-131-ofx-uaf-residuals-non-catalog-window-leases-lifecycle-hardening.md](./issue-131-ofx-uaf-residuals-non-catalog-window-leases-lifecycle-hardening.md) |
| SPEC-IM5TwWbpq1rrgX81HVk3bN | Issue #181 Multi-Window Host — per-Window event & lifecycle contract | proposed | [issue-181-multi-window.md](./issue-181-multi-window.md) |
| SPEC-BkHWcVnZOw9qbxHXdfNUzH | Issue #182 Dock Tree / View Move / Layout Restore — reusable multi-window docking foundation | proposed | [issue-182-dock-tree.md](./issue-182-dock-tree.md) |
| SPEC-034QdNpdBY3gkeQraIPKwP | Issue #184 Typed multi-bus Port/Connection Graph IR contract (Migration M1) | approved | [issue-184-typed-multi-bus-port-connection-graph-ir-contract-migration-m1.md](./issue-184-typed-multi-bus-port-connection-graph-ir-contract-migration-m1.md) |
| SPEC-034QhNRt6XTihijW6B8pOy | Issue #185 Generic Probe: Node/Port observation capability, Off/Monitor/Capture states, bounded RT-safe PCM capture, time/identity metadata, non-RT delivery contract | approved | [issue-185-generic-probe-rt-capture.md](./issue-185-generic-probe-rt-capture.md) |
| SPEC-034QkwrLNvylpSOCZVs2bC | Issue #186 Parameter Control Events — capability, delivery and observability contract | proposed | [issue-186-param-control-events.md](./issue-186-param-control-events.md) |
| SPEC-034QwZG7xkTZz51niLYsTZ | Issue #187 Audio Input/Duplex Port: input enumeration/open, capture timestamp/clock-domain/frame-position contract, latency report, RT-safe handoff | approved | [issue-187-audio-input-port-capture-clock.md](./issue-187-audio-input-port-capture-clock.md) |
| SPEC-bg9fb3WGAfULNZMmr9jTMc | Issue #188 Timed MIDI — input, timestamp and plugin delivery contract | proposed | [issue-188-timed-midi.md](./issue-188-timed-midi.md) |
| SPEC-034Qf9Ze8jsyjHppvPkQup | Issue #189 Rational Beat Position + Variable PPQN (Migration M3) | approved | [issue-189-rational-beat-variable-ppqn-m3.md](./issue-189-rational-beat-variable-ppqn-m3.md) |
| SPEC-034Qg9hT0w1z3B9vJkLmNo | Issue #190 Generic Transport Span Scheduler / Applied Receipt / Clock-Plan Generation contract | approved | [issue-190-transport-span-scheduler.md](./issue-190-transport-span-scheduler.md) |
| SPEC-034QhrD80l0ZtpqNTqFvHa | Issue #191 PCM WAV encode/mux output backend | approved | [issue-191-pcm-wav-output-backend.md](./issue-191-pcm-wav-output-backend.md) |
| SPEC-034UBU16WQsh5QzC5ak17G | Issue #192 Synvelis-driven Target Architecture & Migration — umbrella migration 設計正本 | approved | [issue-192-synvelis-driven-target-architecture-migration.md](./issue-192-synvelis-driven-target-architecture-migration.md) |
| SPEC-034WYfwcdnbMdpGzQQzRKN | Issue #192 TA Invariant ↔ 現行API/Issue/L1テスト対応表 + 依存非循環性監査 | approved | [issue-192-ta-invariant-map.md](./issue-192-ta-invariant-map.md) |
| SPEC-C2oZ7zQDj9Mj2XANYlamgo | Issue #192 TA DAG L2/L3 受入 Owner 欄の Virtual-first 再指向 | approved | [issue-192-virtual-first-owner-remap.md](./issue-192-virtual-first-owner-remap.md) |
| SPEC-034UCI2A3NOXf96MhNKdmi | Issue #193 Migration Execution Plan v1.0 — M0–M7・依存DAG・受入Gate・互換移行 仕様 | approved | [issue-193-migration-execution-plan.md](./issue-193-migration-execution-plan.md) |
| SPEC-034WZ7XezzT5NZf0iyG6Wn | Issue #193 Migration Plan Update — 版付き Snapshot・M0〜M7 Owner/Gate 確定 仕様 | approved | [issue-193-migration-plan-update.md](./issue-193-migration-plan-update.md) |
| SPEC-034XJoQgBaxNYdomvY52Po | Issue #193 Migration M0〜M7 受入表の Virtual-first Owner 対応付け | approved | [issue-193-virtual-first-owner-remap.md](./issue-193-virtual-first-owner-remap.md) |
| SPEC-034QfjN7Wt7AJBbhXeK60o | Issue #195 Typed Graph Audio Compiler・Prepared Plan・Buffer/PDC・Stateful RT Ownership・Plan Activation (Migration M2) | approved | [issue-195-typed-graph-audio-compiler-buffer-pdc-stateful-ownership-activation-m2.md](./issue-195-typed-graph-audio-compiler-buffer-pdc-stateful-ownership-activation-m2.md) |
| SPEC-hmdguU023dLBLtBKCM9kfH | Issue #196 M4 Typed Graph Plugin Adapter — multi-bus/stateful lifecycle/process offset precision | approved | [issue-196-typed-graph-plugin-adapter-multi-bus-lifecycle-process-offset.md](./issue-196-typed-graph-plugin-adapter-multi-bus-lifecycle-process-offset.md) |
| SPEC-jhXBM8Vy5edyp0fsJ6Nqbb | Issue #197 Generic Media Reader / Decoder・Prefetch・RT Playback Consumer 境界 | approved | [issue-197-media-reader-prefetch-rt-consumer.md](./issue-197-media-reader-prefetch-rt-consumer.md) |
| SPEC-Yr26o4c8Q0cCi56S9vjvsF | Issue #198 Stateful Sequential Offline Render・Frame/Preroll/PDC/Tail・Safe Output Receipt | approved | [issue-198-sequential-offline-render.md](./issue-198-sequential-offline-render.md) |
| SPEC-034QdDDqIQgpFoBr9E1Z1T | Issue #219 両 Consumer 互換契約・影響判定・証拠要件と Cross-Repo CI Gate 仕様 | proposed | [issue-219-consumer-compat-contract.md](./issue-219-consumer-compat-contract.md) |
| SPEC-034QoidM48Z7Yl3Xtw57h2 | Issue #233 media-reader prefetch fill/seek/pump contract clarifications + additive discard/reopen features | approved | [issue-233-media-reader-prefetch-contract-improvements.md](./issue-233-media-reader-prefetch-contract-improvements.md) |
| SPEC-Kn4byTEKolEb9bRq7eawMU | Issue #238 l1_proxy_e2e Windows flake — 壁時計 sleep 同期を有界 readiness/barrier 待機へ置換する | approved | [issue-238-l1-proxy-e2e-flake.md](./issue-238-l1-proxy-e2e-flake.md) |
| SPEC-034Qx7sstYyddu4xbj5Q7d | Issue #244 media-reader prefetch contract residual wart fixes — boundary-first fault emission, reopen-failure dead generation, End commit-once | approved | [issue-244-media-reader-prefetch-contract-warts.md](./issue-244-media-reader-prefetch-contract-warts.md) |
| SPEC-U5ytIWyq22nGIRlXTz2LIN | Issue #251 Stage W closeout — 実機 lane 証拠化と残存受入項目の検証・記録 | approved | [issue-251-stage-w-real-device-closeout.md](./issue-251-stage-w-real-device-closeout.md) |
| SPEC-034Vj1oEP5t1a8EwNeZV4L | Issue #253 plugin→host report の host-graph consumer 配線 slice | approved | [issue-253-hostgraph-reports.md](./issue-253-hostgraph-reports.md) |
| SPEC-034XCLrvoEmreSmTn3sL4E | Issue #253 MIDI event contract fixes — merge truncation / ledger 一本化 / anchor republish | approved | [issue-253-midi-event-contract.md](./issue-253-midi-event-contract.md) |
| SPEC-rf253osmidibackend001 | Issue #253 OS MIDI input backend slice（Windows 実装 + macOS/Linux Unsupported 境界） | approved | [issue-253-os-midi-backend.md](./issue-253-os-midi-backend.md) |
| SPEC-034VEOYg1GvMKRp6MWAh4D | Issue #253 bridge unsupported 計数透過 + opt-in 実機 MIDI lane scaffold | approved | [issue-253-unsupported-transparency.md](./issue-253-unsupported-transparency.md) |
| SPEC-034Yo3qBLOF8ei9OW6Nx7M | Issue #253 virtual-first OS-endpoint MIDI e2e verifier | approved | [issue-253-virtual-midi-e2e.md](./issue-253-virtual-midi-e2e.md) |
| SPEC-rf253vst3midicanonpath001 | Issue #253 VST3 MIDI 正規経路 slice（IMidiMapping CC→param 配送 + plugin→host reporting） | approved | [issue-253-vst3-midi-canonical-path.md](./issue-253-vst3-midi-canonical-path.md) |
| SPEC-034UjQv2KPJWujHxiCffIK | Issue #257 Driver-neutral Reusable UI Contract — 蓄積契約の正本統合 | approved | [issue-257-driver-neutral-ui-contract.md](./issue-257-driver-neutral-ui-contract.md) |
| SPEC-034Xzvx8VyUUbiqyFokB52 | GPUI Native First採用Gate verdict記録・OS/性能/互換性評価（Issue #262） | proposed | [issue-262-gpui-verdict.md](./issue-262-gpui-verdict.md) |
| SPEC-034WZzsCw7LraB3uPLZvMl | Issue #275 OBS-01〜11 Owner/API/Feature Matrix 対応付けと Deferred 範囲の Owner/Trigger 明記 | approved | [issue-275-obs-owner-map.md](./issue-275-obs-owner-map.md) |
| SPEC-8EJ4gM4rl1pb5GPij5Nm0l | Issue #275 Observability統合設計正本 — 単一クレート・OBS-01〜11・両Consumer 設計 | approved | [issue-275-observability-integration-design.md](./issue-275-observability-integration-design.md) |
| SPEC-034RoXidyTvNC4Cd998l35 | Issue #276 汎用 Logging Adapter(observability::logging) | approved | [issue-276-generic-logging-adapter.md](./issue-276-generic-logging-adapter.md) |
| SPEC-034Rp1Lwq5BGjy5ucoWJ4s | Issue #277 OBS-02 軽量Primitive・Observation Source型・登録/寿命契約 | approved | [issue-277-observability-core-source-contract.md](./issue-277-observability-core-source-contract.md) |
| SPEC-034UBnaDfEZMAipNtQoTeu | Issue #278 OBS-03 tracing_export slice 2 — EventRecord export + Correlation unlinked + W3C Trace Context | approved | [issue-278-observability-tracing-export-records.md](./issue-278-observability-tracing-export-records.md) |
| SPEC-034UpqR38pxxqJjjHLaFBG | Issue #278 OBS-03 tracing_export — ObservationBatch Exporter + FindingSink adapter slice | approved | [issue-278-observability-tracing-export.md](./issue-278-observability-tracing-export.md) |
| SPEC-034RToefGzxcXIANSfMf7U | Issue #279 OBS-04 Plugin Host既存4 CounterのSource登録・統合 | approved | [issue-279-plugin-host-counter-source-registration.md](./issue-279-plugin-host-counter-source-registration.md) |
| SPEC-ML6zMi4szNWY33LanXM0JL | Issue #280 OBS-05 RT固定長Record Bridge・Clock・欠落・Correlation統合 | approved | [issue-280-rt-record-bridge-clock-correlation.md](./issue-280-rt-record-bridge-clock-correlation.md) |
| SPEC-034XzzKfK6lkw9tuLNCGSv | Issue #281 OBS G0 — ruviform-observability feature compile matrix lane | approved | [issue-281-obs-feature-matrix.md](./issue-281-obs-feature-matrix.md) |
| SPEC-034Uyb75wxxSWrPfyvFEgh | Issue #284 IO-02 Structured Formats — Serde境界・Format別契約・Consumer利用面・証拠項目対応 設計 | approved | [issue-284-io-02-structured-formats-serde-boundary.md](./issue-284-io-02-structured-formats-serde-boundary.md) |
| SPEC-7TCHVfCUzxmF7YWrv1aS4M | Issue #285 IO-03 Compression — 設計正本照合・契約試験棚卸し slice | approved | [issue-285-io-03-compression-contract-audit.md](./issue-285-io-03-compression-contract-audit.md) |
| SPEC-7BYANBc86b8qnIn77CPmoE | Issue #285 IO-03 Compression — Serde境界・Format/Version契約・Consumer利用面・証拠項目対応 設計 | approved | [issue-285-io-03-compression-serde-boundary.md](./issue-285-io-03-compression-serde-boundary.md) |
| SPEC-034UAmZTk0TIdPDXB52i1O | Issue #286 IO-04 ZIP/TAR Archive — Entry API・安全な展開・終了/公開契約 設計 | approved | [issue-286-io-04-zip-tar-archive.md](./issue-286-io-04-zip-tar-archive.md) |
| SPEC-034UtEnxrMMCVpVRENHQ19 | Issue #288 IO-06 Cross-Consumer/OS-FS/Security/性能/互換性 Gate 設計 | approved | [issue-288-io-06-cross-consumer-os-fs-security-gate.md](./issue-288-io-06-cross-consumer-os-fs-security-gate.md) |
| SPEC-034T2dgEk6l5QpkecJOJYo | Issue #289 OBS-07 Collector・Metrics・履歴・Snapshot（単一クレート） | approved | [issue-289-observability-collector-metrics.md](./issue-289-observability-collector-metrics.md) |
| SPEC-034UoMuIhsjFGaAbbUs8x0 | Issue #290 OBS-08 Profiling — CountingAllocator/AllocationScope（allocation-probe slice） | approved | [issue-290-observability-allocation-probe.md](./issue-290-observability-allocation-probe.md) |
| SPEC-f0JtG8wUPC8ziWo3EERrZ2 | Issue #290 OBS-08 RT Timing — 事前準備・選択的記録の実行時間観測 slice | approved | [issue-290-observability-rt-timing.md](./issue-290-observability-rt-timing.md) |
| SPEC-034UnxeRRp2vX35gnordF9 | Issue #291 OBS-09 Diagnostics・Evidence・Finding・Health・Report | approved | [issue-291-observability-diagnostics.md](./issue-291-observability-diagnostics.md) |
| SPEC-tBdATMZtqYxn8MbVgZquYA | Issue #292 OBS-10 Debug Inspection・Invariant・Session・Probe連携（observability 内完結 slice） | approved | [issue-292-observability-debug-inspection.md](./issue-292-observability-debug-inspection.md) |
| SPEC-4IC1B6yvvsvwdDR85TSYNI | Issue #293 OBS-11 Host統合 Config + ObservationRunner 生命周期 slice（observability 内完結） | approved | [issue-293-observability-integration-runner.md](./issue-293-observability-integration-runner.md) |
| SPEC-MIToHOPFHSbRZ0H5kHB121 | Issue #294 consumer oracle lanes — consumer-verify 両 verify job への rf628 oracle lane 配線 | approved | [issue-294-consumer-oracle-lanes.md](./issue-294-consumer-oracle-lanes.md) |
| SPEC-ko4Wl9fIvU1e2cmiVYFmwp | Issue #294 consumer-verify → ci-issue-tracker 配線 — 失敗の Issue 追跡を既存 tracker scope で実現 | proposed | [issue-294-consumer-verify-tracker-wiring.md](./issue-294-consumer-verify-tracker-wiring.md) |
| SPEC-034S9nR4tW7xZ2cF5hJ8kM | Issue #294 Cross-Consumer候補tuple Gate — consumer-verify.yml 証拠契約・UI lane 段階拡張・候補連携接続点 | proposed | [issue-294-cross-consumer-candidate-gate.md](./issue-294-cross-consumer-candidate-gate.md) |
| SPEC-034Ul9sCnKK1pa64jCWkdO | Issue #294 daily candidate-tuple trigger — consumer-verify tuple 判定の daily-ci 組込み（tuple-aware decide・証拠 artifact 回復・bounded retry） | proposed | [issue-294-daily-tuple-trigger.md](./issue-294-daily-tuple-trigger.md) |
| SPEC-7DGwosr0bGXXRsfeRfhe1v | Issue #294 GUI-CONTRACT lane 接続 — ruviform 候補 tree 上の boundary guard / Fake driver semantic を consumer-verify へ | approved | [issue-294-gui-contract-lane-wiring.md](./issue-294-gui-contract-lane-wiring.md) |
| SPEC-034XBX7XEtiZrtlQez9DxN | Issue #294 first slice — consumer-verify 証拠の virtual-first Case schema v2 拡張 | proposed | [issue-294-virtual-first-evidence-schema.md](./issue-294-virtual-first-evidence-schema.md) |
| SPEC-034RoR8tcezgggBLlNk7od | Issue #295 ruviform-io-file — StagedFile 型状態・公開契約・Mock Publish (IO-IMP-01) | approved | [issue-295-io-file-staged-publish-contract.md](./issue-295-io-file-staged-publish-contract.md) |
| SPEC-034RBEkXlCcpgzIaiikzso | Issue #296 ruviform-io-file — 実 OS Atomic Publish・Durability・Recovery (IO-IMP-02) | approved | [issue-296-io-file-os-backend.md](./issue-296-io-file-os-backend.md) |
| SPEC-034RTbxCxbL7YmxxkxrMmt | Issue #297 ruviform-io-structured — JSON/YAML/TOML Serde型付き Reader/Writer・Strict EOF (IO-IMP-03) | approved | [issue-297-io-structured-json-yaml-toml.md](./issue-297-io-structured-json-yaml-toml.md) |
| SPEC-0340TuOY8fzYFyCTHKGsWs | Issue #298 ruviform-io-structured — CSV Record Streaming・Dialect・Typed Serde (IO-IMP-04) | approved | [issue-298-io-structured-csv.md](./issue-298-io-structured-csv.md) |
| SPEC-034S6JgQsu8LENsvnVQR6J | Issue #299 ruviform-io-structured — XML Event Streaming・Namespace・Secure Default (IO-IMP-05) | approved | [issue-299-io-structured-xml.md](./issue-299-io-structured-xml.md) |
| SPEC-iRf6rX6sS5vJpc9b5uOxEk | Issue #300 ruviform-io-compression — Gzip・Raw Deflate Stream 変換・Finish・Checksum (IO-IMP-06) | approved | [issue-300-io-compression-gzip-deflate.md](./issue-300-io-compression-gzip-deflate.md) |
| SPEC-GvsblrwUriPJe6B9kCJ118 | Issue #301 ruviform-io-compression — Zstd Frame 境界・Window/Skippable・Verification Receipt (IO-IMP-07) | approved | [issue-301-io-compression-zstd.md](./issue-301-io-compression-zstd.md) |
| SPEC-034RT7qvjzmpx6kytmM8O0 | Issue #302 ruviform-io-archive — ZIP Indexed Entry Reader/Writer・CRC/中央Directory検証 (IO-IMP-08) | approved | [issue-302-io-archive-zip.md](./issue-302-io-archive-zip.md) |
| SPEC-h6TZICrhpaneHHENSs2SP8 | Issue #303 ruviform-io-archive — TAR Streaming Entry/Pending・PAX/GNU・EOF検証 (IO-IMP-09) | approved | [issue-303-io-archive-tar.md](./issue-303-io-archive-tar.md) |
| SPEC-6UnMiBIsE4whNsJmSW8SQX | Issue #304 ruviform-io-archive — Secure Extraction・Root Capability・Path Policy・Staging Recovery (IO-IMP-10) | approved | [issue-304-io-archive-extract.md](./issue-304-io-archive-extract.md) |
| SPEC-034UvWaV1HSJ4d8QLZI8fF | Issue #305 IO E2E slice — WAV→StagedFile Byte Golden・Fault fixture | approved | [issue-305-io-e2e-wav-golden-fault.md](./issue-305-io-e2e-wav-golden-fault.md) |
| SPEC-P6IzbXqAJ2cgiMm8llJIIO | Issue #305 Media I/O 旧 StagedOutput 完全削除・WAV→StagedFile 移行 (IO-IMP-11) | approved | [issue-305-media-io-staged-file-cutover.md](./issue-305-media-io-staged-file-cutover.md) |
| SPEC-lYVG6Gr07aTIBC8BSS0WKW | Issue #306 汎用 I/O 合成 E2E — StagedFile/Structured/Compression/Archive/WAV 境界試験 (IO-IMP-12) | approved | [issue-306-io-composition-e2e.md](./issue-306-io-composition-e2e.md) |
| SPEC-kT8mQ2wX9pL4nR7vC1zB5e | Issue #306 IO E2E — OS-L1 既存 CI 証拠検査と不足 Case 補完（Slice V+T） | approved | [issue-306-io-e2e-cases.md](./issue-306-io-e2e-cases.md) |
| SPEC-034UtxqBI7DX73fpCfjAok | Issue #306 IO E2E slice 2 — Fault/Fuzz fixture・OS/FS 実測・CI handoff | approved | [issue-306-io-e2e-fault-fuzz.md](./issue-306-io-e2e-fault-fuzz.md) |
| SPEC-akGFe19N27efIRTF1LTQdg | Issue #306 IO E2E slice 3 — IO MSRV lane・DAG/RT 境界 audit 証跡 | approved | [issue-306-io-msrv-dag-rt-audit.md](./issue-306-io-msrv-dag-rt-audit.md) |
| SPEC-P7W4Dz6p2EQIQNPclAQG2U | Issue #307 PluginNode attach 時 frame_base の非 RT 型付き検証（verified clock context） | approved | [issue-307-attach-frame-base-verified-context.md](./issue-307-attach-frame-base-verified-context.md) |
| SPEC-034Ui3cZpzwuwGdf2aHCCv | Issue #308 — Generation切替時のProbe再Bindingを全件整合・部分失敗可観測にする | approved | [issue-308-probe-rebind-atomic.md](./issue-308-probe-rebind-atomic.md) |
| SPEC-034Uwjri6KbgwOU8k9kjh0 | Issue #309 PROBE-TIME slice — 複数Probe時間アライメント fixture 検証 | approved | [issue-309-probe-time-align-fixture.md](./issue-309-probe-time-align-fixture.md) |
| SPEC-034Uj8oH3kcr44vuCWxYrC | Issue #309 — 複数Probeの汎用Frame/Clock/Epoch/Latency整列可能性・欠落比較契約（PROBE-TIME） | approved | [issue-309-probe-time-frame-clock-epoch-alignment.md](./issue-309-probe-time-frame-clock-epoch-alignment.md) |
| SPEC-034Rp1AEJDKiDTpPq3H4Yz | Issue #310 framework-neutral Browser GUI Test Harness (Playwright・Showcase実DOM検証) | approved | [issue-310-browser-gui-test-harness.md](./issue-310-browser-gui-test-harness.md) |
| SPEC-3S6R25rgxNv9VL9etjWsH9 | Issue #311 RF-GT-02 Rust↔TypeScript IPC Schema Conformance・Deterministic Record/Replay・Fault Matrix | approved | [issue-311-ipc-conformance-replay.md](./issue-311-ipc-conformance-replay.md) |
| SPEC-034S312gtUiTestSpecBB22 | Issue #312 test-only GUI host lifecycle・secure control adapter・fixture/clock/observation 仕様 | approved | [issue-312-test-gui-host-lifecycle.md](./issue-312-test-gui-host-lifecycle.md) |
| SPEC-034VOSINPDRV4REAL0SIN1 | Issue #313 — `RealOsPointerOrKeyboard` capability 実装（real-window scenario adapter 経由の OS 注入 E2E） | approved | [issue-313-real-os-input-driver.md](./issue-313-real-os-input-driver.md) |
| SPEC-034WIND0WEDTESTI0S2SP | Issue #313 — windowed `TestIo` / `rvf.uitest.v1` 配線（GPUI backend、slice S2） | approved | [issue-313-windowed-testio.md](./issue-313-windowed-testio.md) |
| SPEC-034UkPTR1W1N5M0K3P01 | Issue #313 — Windows 実 OS SendInput ポインタ smoke（部分スコープ・後続スライス） | approved | [issue-313-windows-pointer-smoke.md](./issue-313-windows-pointer-smoke.md) |
| SPEC-034UjKJM3JWo1yfqUTlRka | Issue #313 — Windows 実 OS SendInput キーボード smoke と OS Capability Matrix（部分スコープ） | approved | [issue-313-windows-realos-smoke.md](./issue-313-windows-realos-smoke.md) |
| SPEC-034Ug8RuRab8De5zcQCjTB | Issue #314 slice 3 — GPUI/OS capture backend と能力の正直な配線 | proposed | [issue-314-golden-capture.md](./issue-314-golden-capture.md) |
| SPEC-0k38sOnYLZQngydDDLygHu | Issue #314 slice 1 — headless Pixel Golden Utility コア | proposed | [issue-314-golden-core.md](./issue-314-golden-core.md) |
| SPEC-2v1KGNSaMXtSGSr7czOhiR | Issue #314 slice 5 — Golden 環境正規化・fixture registry 結合・Scenario runner 統合・証拠 lane | proposed | [issue-314-golden-evidence.md](./issue-314-golden-evidence.md) |
| SPEC-034UevQgR6YDvj7j5Urcrc | Issue #314 slice 2 — Golden Utility と Scenario Contract の能力契約接続 | proposed | [issue-314-golden-scenario.md](./issue-314-golden-scenario.md) |
| SPEC-034Vg7TrJqZWl7EeaAK5yu | Issue #314 slice 4 follow-up — canonical real-scenario lane + story matrix residual cells | approved | [issue-314-real-scenario-lane.md](./issue-314-real-scenario-lane.md) |
| SPEC-314rwAd4pX9kLmN2vQ8sT | Issue #314 slice 4 residual — real-window VisualGuiTest adapter + manifest/証拠 link | approved | [issue-314-real-window-adapter.md](./issue-314-real-window-adapter.md) |
| SPEC-034V2gKIAk9L49Yej6EXsG | Issue #314 slice 6 — Consumer-shaped semantic oracle fixtures (AudioLens/Synvelis) | proposed | [issue-314-semantic-oracle.md](./issue-314-semantic-oracle.md) |
| SPEC-LVITTCzVKzuRSkMzcYwUmc | Issue #326 ci.yml を workflow_dispatch 専用化 — PR/push trigger 撤去（Daily Full CI 移行・RF Stage 4） | approved | [issue-326-ci-manual-only.md](./issue-326-ci-manual-only.md) |
| SPEC-034RBJKNinKQbKocpnqqM9 | Issue #327 3リポジトリ横断CI計測Baseline・非回帰基準 仕様 | approved | [issue-327-cross-repo-ci-baseline.md](./issue-327-cross-repo-ci-baseline.md) |
| SPEC-BbANBkZi3v9ZHthJOmnDCy | Issue #328 CI-OPT-01 PR Concurrency 制御・旧 revision CI キャンセル | approved | [issue-328-ci-pr-concurrency.md](./issue-328-ci-pr-concurrency.md) |
| SPEC-FuYJCOjgHlGKlqRskoLQGq | Issue #329 CI-OPT-02 sccache 先行導入・3OS Rustコンパイルキャッシュ効果検証 | approved | [issue-329-sccache-compile-cache.md](./issue-329-sccache-compile-cache.md) |
| SPEC-034RBIrH4H2hFNw7gfmgDa | Issue #330 CI-OPT-03 UI npm ci 重複排除・TypeScript検証パイプライン集約 | approved | [issue-330-ui-npm-ci-dedup.md](./issue-330-ui-npm-ci-dedup.md) |
| SPEC-034RIZZEiovcu0sAxuAPkX | Issue #331 CI-OPT-04 check/clippy/test 重複評価・再コンパイル削減 | approved | [issue-331-check-clippy-test-dedup.md](./issue-331-check-clippy-test-dedup.md) |
| SPEC-x9aakFSwqMZzdqGoq2uyc3 | Issue #332 CI-OPT-05 Playwright Chromium 準備・ブラウザキャッシュと実行時間の最適化 | approved | [issue-332-playwright-browser-cache.md](./issue-332-playwright-browser-cache.md) |
| SPEC-nZdlFyflADPeFBthK8sEBB | Issue #333 CI-OPT-06 変更影響ベース検証 DAG・Fail-Closed Required Gate | approved | [issue-333-impact-based-ci.md](./issue-333-impact-based-ci.md) |
| SPEC-AJKrUcOGJ76vbIWIZ065rr | Issue #336 SinkDegraded への Clone derive 追加 | approved | [issue-336-sink-degraded-clone.md](./issue-336-sink-degraded-clone.md) |
| SPEC-034SmylRtM9crIdjdInbvd | Issue #360 l1_proxy_e2e heir flake — mint 窓内 exit を post-mint へ因果順序付け | approved | [issue-360-l1-proxy-e2e-heir-flake.md](./issue-360-l1-proxy-e2e-heir-flake.md) |
| SPEC-034Smu6fnzDQaoN4box3qk | Issue #366+#364 Full CI 化 Stage 1 — 常時全 lane 実行・ci-summary fail-closed 集約・io-structured lane 新設 | approved | [issue-366-full-ci-stage1.md](./issue-366-full-ci-stage1.md) |
| SPEC-ElrrvM1k7RbACtLgfzKaxs | Issue #367 共通 Daily Scheduler — `daily-ci.yml` 軽量判定 + `ci.yml` 条件付き dispatch | approved | [issue-367-daily-scheduler.md](./issue-367-daily-scheduler.md) |
| SPEC-4KMssIOpNuvh9jGgKKfp7R | Issue #368 CI failure Issue Tracker — workflow_run 完了監視で main×ci の未解決障害を 1 Issue に集約 | approved | [issue-368-ci-issue-tracker.md](./issue-368-ci-issue-tracker.md) |
| SPEC-9R6tNeU4aiEuUseUczer9o | Issue #368 Tracker reconcile 入口 — GITHUB_TOKEN dispatch 完了の通知 gap を default-branch 定期/手動 reconcile で埋める | approved | [issue-368-tracker-reconcile.md](./issue-368-tracker-reconcile.md) |
| SPEC-jXnvZdJj5kDVqJywcaAgiy | Issue #377 — live ViewLink の新規 QueryBinding epoch 契約整合 | approved | [issue-377-query-binding-epoch.md](./issue-377-query-binding-epoch.md) |
| SPEC-034UhhQycxrrbYudGthyQi | Issue #378 oracle late-create binding epoch 整合 | approved | [issue-378-oracle-late-create-epoch.md](./issue-378-oracle-late-create-epoch.md) |
| SPEC-034T6RWP3Vz7KWTjv6TILE | Driver-neutral GUI Architecture — GPUI標準Driver方針と3repo移行正本（Issue #384） | approved | [issue-384-driver-neutral-gui-architecture.md](./issue-384-driver-neutral-gui-architecture.md) |
| SPEC-034T6SaLC8Kz85jG9rbdsJ | DTCG Design Token Interpreter — backend-neutral ResolvedTheme/Theme Registry（Issue #385） | approved | [issue-385-dtcg-resolved-theme.md](./issue-385-dtcg-resolved-theme.md) |
| SPEC-0cG0IEArkb6RGWXH0jtA3e | Issue #386 Driver-neutral GUI Host 契約・GPUI 標準 Driver adapter・最小 Window fixture | proposed | [issue-386-driver-neutral-gui-host.md](./issue-386-driver-neutral-gui-host.md) |
| SPEC-034T6RWQv8Hm2Lj4pD9sT6 | Issue #387 Driver-neutral Component/View Specs・Headless Behavior・GPUI Controls/Viz Renderer | proposed | [issue-387-component-view-specs.md](./issue-387-component-view-specs.md) |
| SPEC-rf388DockWindowing01 | Issue #388 NativeSurfaceSlot slice 3 — Windows/VST3/L0 ancestor clip・keyboard/focus routing・re-dock/float 2-phase の実測仕様 | approved | [issue-388-native-dock-windowing-slice3.md](./issue-388-native-dock-windowing-slice3.md) |
| SPEC-zrIXGa6QONDm4o1DVVUwaz | Issue #388 Driver-neutral NativeSurfaceSlot 契約（早期 Gate 設計・契約実装） | approved | [issue-388-native-surface-slot.md](./issue-388-native-surface-slot.md) |
| SPEC-034YtuGM7OKrg9UOnR4L7V | Issue #389 editor-session real-session-terminate（real-window session lifecycle L2 case） | approved | [issue-389-editor-session.md](./issue-389-editor-session.md) |
| SPEC-rf389-ime-verbs-01 | Issue #389 adapter editor verbs（InProcessEditorOps set_size/set_visibility/reattach production chain + rf631 lane verb 行 flip） | approved | [issue-389-ime-verbs.md](./issue-389-ime-verbs.md) |
| SPEC-034WXSykXHx9U87oel8vLy | Issue #389 GuiParentToken → 型付き Parent Lease 公開 API 移行 | approved | [issue-389-parent-lease.md](./issue-389-parent-lease.md) |
| SPEC-ynejrtwiz2jIJrf3DwFtAK | Issue #389 Driver-neutral PluginEditorSession（state / typed HostPort / L0-L1 接続設計） | approved | [issue-389-plugin-editor-session.md](./issue-389-plugin-editor-session.md) |
| SPEC-rf389-real-session-lifecycle-01 | Issue #389 real session lifecycle remainder（real-window session lifecycle L2 cases） | approved | [issue-389-real-session-lifecycle.md](./issue-389-real-session-lifecycle.md) |
| SPEC-034UnwHc80Nd7iT5pKN2Eg | Issue #389 Plugin Editor Session hardening — bounded timeout・明示 degrade・GPU cause・DComp 正直記録 | approved | [issue-389-session-hardening.md](./issue-389-session-hardening.md) |
| SPEC-034XGr9WuDhnEjKHHcee0S | Issue #389 dock-test session-lifecycle cases（ruviform-plugin-dock-test に session lifecycle/host-terminate/open-or-degrade case 追加・issue-389 設計書 verification-status reconcile） | approved | [issue-389-session-lifecycle.md](./issue-389-session-lifecycle.md) |
| SPEC-034T9TZQ7ztGDAPvFaz9IT | Issue #390 Driver Contract Lab — UI-DVR fixture registry・境界 Guard・GPUI なし Fake・Native Component Lab harness | proposed | [issue-390-driver-contract-lab.md](./issue-390-driver-contract-lab.md) |
| SPEC-xCsjb8OsiMswabSn30uVVs | Issue #404/#405 NativeSurfaceSlot host 境界修復（clip 解除/再投影 + owner window teardown 伝播） | draft | [issue-404-405-native-surface-host-boundary.md](./issue-404-405-native-surface-host-boundary.md) |
| SPEC-034UwbURsJwbo65nV81E1T | Issue #410 P2 — view command ledger retention 検証と projection correlation floor | approved | [issue-410-p2-view-ledger-correlation-hardening.md](./issue-410-p2-view-ledger-correlation-hardening.md) |
| SPEC-034UmGsNtxrfkDz2KxieUt | Issue #410 — view command ledger の bounded retention と correlation semantics | approved | [issue-410-view-command-ledger-bounded-retention-correlation-semantics.md](./issue-410-view-command-ledger-bounded-retention-correlation-semantics.md) |
| SPEC-Y6JWBZ3CHy6qvkcyHzSK5H | Issue #411 — ruviform-ui-test の cargo_metadata 推移依存 MSRV 1.89 不整合を修復する | approved | [issue-411-msrv-cargo-metadata-pin.md](./issue-411-msrv-cargo-metadata-pin.md) |
| SPEC-kR4mNxQwY8vLpTzH2jFd6A | Issue #414 — authoritative projection を controlled display へ到達させる | approved | [issue-414-projection-controlled-display.md](./issue-414-projection-controlled-display.md) |
| SPEC-034Uoh0rqjKI3fjlaRV6Fj | Issue #418 — DTCG token から ResolvedTheme 相当の静的 Rust 型を生成する codegen | approved | [issue-418-theme-codegen.md](./issue-418-theme-codegen.md) |
| SPEC-034XPQgOgKyGN5Ydw7c93D | Issue #419 後継ADR verdict逆反映 — 決裁済み CONDITIONAL 判定の ADR 記録（docs-only slice） | proposed | [issue-419-adr-backreflection.md](./issue-419-adr-backreflection.md) |
| SPEC-Yq7KpWx3RtNm8LbVd2HaJe | Issue #421 — Meter/TimeAxis GPUI 描画と Knob/Toggle/Meter/TimeAxis の Fake/GPUI parity | proposed | [issue-421-meter-timeaxis-gpui-parity.md](./issue-421-meter-timeaxis-gpui-parity.md) |
| SPEC-Qm7RvT2kXc9LpW4dHs8NfA | Issue #423 WebView 側写像・GPUI Dock 実窓検証・focus capability 精緻化（#386 残 DoD） | proposed | [issue-423-webview-dock-verify.md](./issue-423-webview-dock-verify.md) |
| SPEC-bO4Bjvhj9IWEhVO0Vo3ghA | Issue #426 GPUI lab binding・Story 2 scale × 2 theme fixture・Pixel Golden 境界・Consumer GPUI 型不使用検査 | proposed | [issue-426-gpui-lab-binding.md](./issue-426-gpui-lab-binding.md) |
| SPEC-Wb3KqT8nLf2RvXc6HmPd9Y | Issue #429 — Consumer 観測 seam・残 Fake/GPUI 検証の公開 | proposed | [issue-429-consumer-observation-seam.md](./issue-429-consumer-observation-seam.md) |
| SPEC-Rk4Vw9TqLb2XcJ7NhPd5Ya | Issue #431 WebView 実機 e2e・GPUI 実窓 close veto/Dock 検証・legacy trait Phase 2 判断 | proposed | [issue-431-webview-gpui-real-verify.md](./issue-431-webview-gpui-real-verify.md) |
| SPEC-Vn3Qa7Lk2RwXe9TdYc5MbHg | Issue #434 — Spectrogram ViewSpec kind（解決済み bounded payload） | proposed | [issue-434-spectrogram-kind.md](./issue-434-spectrogram-kind.md) |
| SPEC-Qm4Wd7Lz1RbNc8Xk3TgHs5 | Issue #436 — GpuiObserver の描画 plan（drawn）公開 | proposed | [issue-436-observer-drawn.md](./issue-436-observer-drawn.md) |
| SPEC-Vd7Qk2LmRt9WxYc4NbHa3F | Issue #448 — 読み取り専用 Table の行選択と command 起動の ViewSpec 契約 | approved | [issue-448-table-selection-command.md](./issue-448-table-selection-command.md) |
| SPEC-LOaygozld2Yp16xXhm1Yx5 | Issue #450 — Seek/Fader の canvas が実窓で 0 サイズになり描画されない問題の是正 | approved | [issue-450-control-canvas-size.md](./issue-450-control-canvas-size.md) |
| SPEC-034Ue3khxUUmbPdFCx4Mbh | Issue #451 FU-1b — Tab/Shift-Tab によるフォーカス巡回の配線 | approved | [issue-451-focus-next-wiring.md](./issue-451-focus-next-wiring.md) |
| SPEC-Kb7Tn3QwRx9LpVc2Hy5Ud8 | Issue #451 FU-1 — Tabs のキーボード切替 | approved | [issue-451-keyboard-tab-nav.md](./issue-451-keyboard-tab-nav.md) |
| SPEC-Gt5Rw2KqZm8LxNv3TcYb7H | Issue #451 — Tabs ヘッダの pointer 切替と ViewSpec descriptor の mount 後更新契約 | approved | [issue-451-tabs-pointer-descriptor.md](./issue-451-tabs-pointer-descriptor.md) |
| SPEC-7snPYyix2JlpoyXvP0zKwf | Issue #453 — 残 canvas 要素（Waveform/Meter/Spectrogram/TimeAxis/NativeSlot）のサイズ規則監査と是正 | approved | [issue-453-canvas-size-audit.md](./issue-453-canvas-size-audit.md) |
| SPEC-Rk5Wq2TnBx8LmYc3VdHa9E | Issue #456 — job を伴う command の receipt を job 終端まで route する | approved | [issue-456-job-command-receipt.md](./issue-456-job-command-receipt.md) |
| SPEC-034TXb9sMUqVVNvWbTUXkU | Issue #461 — spec サイズ比例の canvas painter の O(n²) paint を paint_layer で解消 | approved | [issue-461-canvas-paint-layer.md](./issue-461-canvas-paint-layer.md) |
| SPEC-034U1Mw5EZAfhDMxQUUpbi | Issue #461 残課題 — TimeAxis label の O(n²) text paint を canvas 内の共有 layer で解消 | approved | [issue-461-timeaxis-label-cost.md](./issue-461-timeaxis-label-cost.md) |
| SPEC-034U0yFY8Tr771Gyy5U4yy | Issue #463 — Spectrogram cell の intensity(alpha)が実窓で反映されない | approved | [issue-463-spectrogram-intensity.md](./issue-463-spectrogram-intensity.md) |
| SPEC-034Uc80WBRvRmOb7dt2yeU | Issue #464 — Consumer-neutral GUI Scenario Contract | approved | [issue-464-consumer-neutral-gui-scenario-contract.md](./issue-464-consumer-neutral-gui-scenario-contract.md) |
| SPEC-Ghn42uyLNbGNp71h5dfWyP | Issue #464 slice — Scenario Runner・Report 組み立て契約（ruviform-ui-test） | approved | [issue-464-scenario-runner.md](./issue-464-scenario-runner.md) |
| SPEC-HvasimHE9mJVFN1ay6D68D | Issue #465 Legacy WebView 基盤の段階的廃止 P0/P1 — 文書歴史化と棚卸し | proposed | [issue-465-legacy-webview-p0p1.md](./issue-465-legacy-webview-p0p1.md) |
| SPEC-034Uay7qlGIC70AEeDcn7u | Issue #468 RootedDir containment の canonical 前提の設計判断 | proposed | [issue-468-rooteddir-canonical-premise.md](./issue-468-rooteddir-canonical-premise.md) |
| SPEC-z3dzJJAH4RMnLrkQfhkR0m | Issue #479 — Seek/Fader/Knob のキーボード操作（共通 key 規約） | approved | [issue-479-keyboard-value-controls.md](./issue-479-keyboard-value-controls.md) |
| SPEC-034UiRf9jEzvH2FbreqPsA | Issue #480 — Tabs strip の FocusHandle unmount 解放 | approved | [issue-480-tab-focus-release.md](./issue-480-tab-focus-release.md) |
| SPEC-1ZxAql6tPbxsqXhvmGvphr | Issue #490 oracle late-create query epoch 整合 | approved | [issue-490-oracle-addquery-epoch.md](./issue-490-oracle-addquery-epoch.md) |
| SPEC-034WZDrkNL8aP1DM6LjaVq | Issue #532 DComp 合成制約 — 監査・再開条件・調査手順の文書化 | approved | [issue-532-dcomp-audit.md](./issue-532-dcomp-audit.md) |
| SPEC-034YnxIOAi2baOZkdyPKlx | Issue #532 DComp 遮蔽層診断 slice（query-only exstyle/z-order/WindowFromPoint による根因二分） | approved | [issue-532-dcomp-occlusion.md](./issue-532-dcomp-occlusion.md) |
| SPEC-034YeZkAuQGMGoBAAKoHTL | Issue #532 DComp 画素 regression 固定 slice（test_editor docked 画素 case + GPUI_DISABLE_DIRECT_COMPOSITION 実機観測） | approved | [issue-532-dcomp-pixel.md](./issue-532-dcomp-pixel.md) |
| SPEC-034YxCZzURRuUuQPn2Wdgk | Issue #532 foreground/z-order 変異 probe slice（compositor-internal vs 外部 HWND stacking の二分） | approved | [issue-532-foreground-probe.md](./issue-532-foreground-probe.md) |
| SPEC-034XAXSMzbLxf6doTfUBYY | Issue #532 GPUI DComp public-surface 監査スライス | approved | [issue-532-gpui-dcomp-surface.md](./issue-532-gpui-dcomp-surface.md) |
| SPEC-kIDA2z7xvjXFGeni2wVkwU | Issue #532 presentation-mechanism 判別 probe slice（cover inventory・capture path variant・presentation attributes） | approved | [issue-532-presentation-probe.md](./issue-532-presentation-probe.md) |
| SPEC-rf532sltcmp0stn1t3rp | Issue #532 スロット合成 PoC — fork-free 介入の評価と Option-A 判定 | proposed | [issue-532-slot-compositing.md](./issue-532-slot-compositing.md) |
| SPEC-034ZaaUncoveredBaseline001 | Issue #532 uncovered-baseline bisect slice（settle 付き topmost 再観測と遮蔽なし baseline で compositor-internal occlusion を確定） | approved | [issue-532-uncovered-baseline.md](./issue-532-uncovered-baseline.md) |
| SPEC-034VeaErc3izqznL8Ycsk6 | Issue #552 — real-OS input lane SendInput preflight（注入→実効 read-back で EnvironmentBlocked と GUI Fail を区別） | approved | [issue-552-sendinput-preflight.md](./issue-552-sendinput-preflight.md) |
| SPEC-thW5o4Z4OMp1n1quFRk4uh | Consumer-neutral Workflow/CLI orchestration契約・両Consumer適用性レビュー（Issue #553 RF-AUTX-01） | proposed | [issue-553-workflow-orchestration.md](./issue-553-workflow-orchestration.md) |
| SPEC-034Xe8fKEL6vpFX9pkgPU0 | Multi-backend Script/Analyzer言語非依存契約（Issue #558） | proposed | [issue-558-script-contract.md](./issue-558-script-contract.md) |
| SPEC-034Xei1fO0DkKhCsfrRdzI | Issue #562 — Generic Alternate Evaluation Context headless 2候補比較 PoC（RF-CB-01） | approved | [issue-562-cb-poc.md](./issue-562-cb-poc.md) |
| SPEC-4LwDFLWjvbGeZQSqW0Y93X | Issue #565 WASAPI input frame_position: IAudioClock::GetPosition の device position を port に乗せる | approved | [issue-565-wasapi-input-frame-position.md](./issue-565-wasapi-input-frame-position.md) |
| SPEC-QDhe8xTiwyoX9UufhbVtoS | Issue #582 ci 3 lane 失敗(gpui-verify 冷キャッシュ / libc pin 喪失 / moxcms 0.9.2 drift)を修正する | approved | [issue-582-ci-lane-failures.md](./issue-582-ci-lane-failures.md) |
| SPEC-034Wv5sDkKQHAHjQDgLKG3 | Issue #583 consumer-verify preflight の mise mr_boxington 失敗を調査・検証する | approved | [issue-583-consumer-verify-mise.md](./issue-583-consumer-verify-mise.md) |
| SPEC-Ede97f0t7vgWfr5wdww2Ib | Issue #586 docs/impl/ir・exp の管理 index を doc-maintenance で生成可能にする | approved | [issue-586-impl-index-generation.md](./issue-586-impl-index-generation.md) |
| SPEC-034WuVytWK4glbu9CinZwq | Issue #590 docs/impl/ir の missing-section 本文補完 | approved | [issue-590-ir-missing-sections.md](./issue-590-ir-missing-sections.md) |
| SPEC-034XqAdHQcP0noGrfdbRqY | Issue #625 verify(ubuntu-latest) test-full 失敗 — e2e_process handshake refusal の error 分類 race を修正する | approved | [issue-625-ci-e2e-handshake-race.md](./issue-625-ci-e2e-handshake-race.md) |
| SPEC-034XAreKCCKojmpwC7OvJR | Issue #627 仮想優先の3repo検証契約・物理Gate置換・POLICIES整合と独立Oracle | approved | [issue-627-virtual-first-verification-contract.md](./issue-627-virtual-first-verification-contract.md) |
| SPEC-034Y3ehWbCBEZwEl47ROsE | Issue #628 close-out — RunMetadata JSON・cancellation fault・docs 整合・AC 棚卸し | approved | [issue-628-close-out.md](./issue-628-close-out.md) |
| SPEC-034XBGBcah0yYseU6Ypekr | Issue #628 Deterministic Audio/MIDI Test Runtime first slice — deterministic core | approved | [issue-628-deterministic-test-runtime.md](./issue-628-deterministic-test-runtime.md) |
| SPEC-RF628pwpipeline0000001 | Issue #628 pipeline wiring — scripted backend into production consumers | approved | [issue-628-pipeline-wiring.md](./issue-628-pipeline-wiring.md) |
| SPEC-RF628sBscripted0000001 | Issue #628 scripted port-trait backend — deterministic device boundary slice | approved | [issue-628-scripted-backend.md](./issue-628-scripted-backend.md) |
| SPEC-034XVlYdozn65zqMmYFFb5 | Issue #629 MIDI loopback round-trip verifier and probe refresh (3rd slice) | approved | [issue-629-midi-loopback.md](./issue-629-midi-loopback.md) |
| SPEC-034XTfa1sD2K4NXS4eKDfn | Issue #629 MIDI output path — WinMM midiOut* backend (2nd slice) | approved | [issue-629-midi-output.md](./issue-629-midi-output.md) |
| SPEC-034ZeZCKCdRoly8j8VOIc9 | Issue #629 os endpoint wiring lane registration (AC6 residual) | approved | [issue-629-os-endpoint-lane.md](./issue-629-os-endpoint-lane.md) |
| SPEC-9bPUGYlLtIw7dXbS3LAyex | Issue #629 provisioning runbook and MIDI virtual lane separation (closeout-prep slice) | approved | [issue-629-provisioning-runbook.md](./issue-629-provisioning-runbook.md) |
| SPEC-e9Hp1wpFJhAUcwotfrV2Sh | Issue #629 AC3 Test Runtime complete wiring — verdict to RunMetadata and deterministic signal/Event supply (headless slice) | approved | [issue-629-test-runtime-wiring.md](./issue-629-test-runtime-wiring.md) |
| SPEC-034YnyKRDisxQAnJdC2wTj | Issue #629 virtual endpoint lane registration and Test Runtime wiring check (5th slice) | approved | [issue-629-virtual-endpoint-lane.md](./issue-629-virtual-endpoint-lane.md) |
| SPEC-034XCi8anHlk3T9rYA7ysb | Issue #629 first slice — Windows virtual endpoint survey and capability probe | approved | [issue-629-virtual-endpoint-survey.md](./issue-629-virtual-endpoint-survey.md) |
| SPEC-034YaVh88vUiMap5dBbjln | Issue #629 WASAPI streaming verifier and endpoint probe extension (4th slice) | approved | [issue-629-wasapi-endpoint.md](./issue-629-wasapi-endpoint.md) |
| SPEC-630abiValidatorRerun02 | Issue #630 外部 ABI validator 再実走 slice — post-#735 declared-expectation + run.json/evidence 更新 — spec | approved | [issue-630-abi-validator-rerun.md](./issue-630-abi-validator-rerun.md) |
| SPEC-630abiValidator02 | Issue #630 外部 ABI validator slice — clap-validator 実走 + VST3 SDK validator + opt-in runner | approved | [issue-630-abi-validator.md](./issue-630-abi-validator.md) |
| SPEC-034Y13Y73IFhhGtTmihC8f | Issue #630 adapter-state-bridge slice — VST3 IBStream + CLAP clap.state host bridge | approved | [issue-630-adapter-state-bridge.md](./issue-630-adapter-state-bridge.md) |
| SPEC-630clapEditorVerbs02 | Issue #630 CLAP editor verb 実バイナリ coverage slice — spec | approved | [issue-630-clap-editor-verbs.md](./issue-630-clap-editor-verbs.md) |
| SPEC-034ZCLAPED2sl2ceM3kQ2x | Issue #630 CLAP slice — test_editor plugin（clap.ext.gui plugin 側 fixture） | approved | [issue-630-clap-test-editor.md](./issue-630-clap-test-editor.md) |
| SPEC-034XTAfC3ThbkSW16xLQ7k | Issue #630 CLAP slice — test-only crate ruviform-plugin-test-clap (CLAP test_gain) | approved | [issue-630-clap-test-plugin.md](./issue-630-clap-test-plugin.md) |
| SPEC-034XVqPg6BgUwKye5dwTPA | Issue #630 L1 runner slice — test plugin L1 out-of-process path (ruviform-plugin-test-{vst3,clap}) | approved | [issue-630-l1-runner.md](./issue-630-l1-runner.md) |
| SPEC-630presetDiscoveryReeval02 | Issue #630 preset-discovery 外部検証再評価 slice — spec | approved | [issue-630-preset-discovery-reeval.md](./issue-630-preset-discovery-reeval.md) |
| SPEC-630presetSpawnFault02 | Issue #630 test_stateful preset surface + spawn/pre-Hello fault slice — spec | approved | [issue-630-preset-spawn-fault.md](./issue-630-preset-spawn-fault.md) |
| SPEC-034Y10F0GbD81g2dJSmyyY | Issue #630 test_editor slice — VST3 plugin-side IPlugView (AC-4 real child HWND fixture) | approved | [issue-630-test-editor.md](./issue-630-test-editor.md) |
| SPEC-GhY5geFlPWhmRfRdTwHkzA | Issue #630 test_fault slice — in-band armed fault plugin + L1 Crash/Hang/Timeout/Isolation E2E | approved | [issue-630-test-fault.md](./issue-630-test-fault.md) |
| SPEC-034Z9kQm4xVtW2sLpNbRcA | Issue #630 test_instrument slice — deterministic MIDI/transport synth fixture + L1 real-ABI oracle | approved | [issue-630-test-instrument.md](./issue-630-test-instrument.md) |
| SPEC-034XC2yDsqDluVXBOAyKnC | Issue #630 Ruviform製VST3/CLAP Test Plugin Suite — first slice: VST3 test_gain plugin | approved | [issue-630-test-plugin-suite.md](./issue-630-test-plugin-suite.md) |
| SPEC-034Y4czy8Gzr9POTbUQdKh | Issue #630 test_stateful slice — real state blob plugin class + L1 save/mutate/restore/save round-trip E2E | approved | [issue-630-test-stateful.md](./issue-630-test-stateful.md) |
| SPEC-630acInventory02 | Issue #630 umbrella AC disposition census — AC 行別 disposition と残件分類 | approved | [issue-630-ac-inventory.md](./issue-630-ac-inventory.md) |
| SPEC-Nb71vRwYkP8sHd4mQt2xLc | Issue #631 real-command-receipt case | approved | [issue-631-command-receipt.md](./issue-631-command-receipt.md) |
| SPEC-m4Qz8wVn2Xk7pLc9dRt3Yb | Issue #631 AC4 evidence-fields 完成 | approved | [issue-631-evidence-fields.md](./issue-631-evidence-fields.md) |
| SPEC-r7Tn2mQv9Kw4xLb8cJd5Hs | Issue #631 AC4 'OS and GPU' display-adapter field | approved | [issue-631-gpu-field.md](./issue-631-gpu-field.md) |
| SPEC-Qa82xTzLmV5nWp7rYh3dGf | Issue #631 headless-command-receipt case | approved | [issue-631-headless-command-receipt.md](./issue-631-headless-command-receipt.md) |
| SPEC-034XEa3KZlRiONK0C4tHgr | Issue #631 Plugin-dock scenario skeleton（test-only crate ruviform-plugin-dock-test・正直な verdict・plugin artifact evidence） | approved | [issue-631-plugin-dock-scenario.md](./issue-631-plugin-dock-scenario.md) |
| SPEC-034Y3nW74RKYWUkLfv81MG | Issue #631 real-editor-attach（test_editor 実 IPlugView による real-editor-attach Pass 化 — 実 child HWND の OS 観測・detach 収束・thread-affinity 記録） | approved | [issue-631-real-editor-attach.md](./issue-631-real-editor-attach.md) |
| SPEC-034YqGGPYfozoUitsF1nl3 | Issue #631 real-row 拡充（AC1 残り能力の catalog 化 + AC3 非画素 editor case + headless fail-closed 実証） | approved | [issue-631-real-row.md](./issue-631-real-row.md) |
| SPEC-f5oEE57iTJs4gZ26iTRyvD | Issue #631 real-window-close/dpi catalog flip | approved | [issue-631-real-window-catalog-flip.md](./issue-631-real-window-catalog-flip.md) |
| SPEC-034XTOYvrNP8RQ01gP2AGt | Issue #631 Real-window native-slot dock lane（RealOsGuiTest 実 OS window 上の NativeSlot → container HWND lease → ParentSlotLease → InProcessEditorOps redeem → session.open(Docked) 実走記録） | approved | [issue-631-real-window-dock.md](./issue-631-real-window-dock.md) |
| SPEC-034XVTiZqMMaDcOo7LyHws | Issue #631 Plugin-dock scenario catalog + driver projection（driver 非依存 ScenarioEntry カタログ + run_scenario projection） | approved | [issue-631-scenario-catalog.md](./issue-631-scenario-catalog.md) |
| SPEC-034XWNER8Uft0DiZcXZEtb | Issue #631 Headless Scenario Console（plugin-dock-console bin — merge 済 catalog の headless consumer） | approved | [issue-631-scenario-console.md](./issue-631-scenario-console.md) |
| SPEC-034YaXUTzcBvabDver3uDY | Issue #631 GPUI Test Lab / Scenario Console GUI v1 + mise lane 簿記 | approved | [issue-631-test-lab.md](./issue-631-test-lab.md) |
| SPEC-034YJ09qxi0m5ujyYTjO3u | Issue #631 RealOsGuiTest window-close/DPI 観測面 | approved | [issue-631-window-surface.md](./issue-631-window-surface.md) |
| SPEC-01M7WJTWYSWBE3NTHK5GMTCT74 | Issue #631 editor input/focus verbs — EditorSessionOps set_focus/send_key、L0-only HostCommand、fixture event log による real-editor-input/focus Pass 化 | approved | [issue-631-editor-input.md](./issue-631-editor-input.md) |
| SPEC-631acInventory02 | Issue #631 umbrella AC disposition census — AC 行別 disposition と残件分類 | approved | [issue-631-ac-inventory.md](./issue-631-ac-inventory.md) |
| SPEC-034XEUi9KFfbJmIcNkynUU | Issue #646 ruviform-numeric lib test bench profile compile fix | approved | [issue-646-numeric-bench-profile.md](./issue-646-numeric-bench-profile.md) |
| SPEC-oY0DT4RkgQbMmPjZfQUKr0 | Issue #650 bench-smoke lane coverage 拡張（numeric / io-e2e）+ dev-env residual 同期 | approved | [issue-650-bench-smoke-coverage.md](./issue-650-bench-smoke-coverage.md) |
| SPEC-WUXVb2PmGVTsr91ylmdD5J | Issue #692 s2 Luau analyzer backend — 仕様 | approved | [issue-692-luau-backend.md](./issue-692-luau-backend.md) |
| SPEC-034ZkLmNpQrStUvWxYzAb1 | Issue #692 RF-SCRIPT-00 script port crate first slice — 中立契約型一式 + registry/analyzer port + canonical digest | approved | [issue-692-script-port.md](./issue-692-script-port.md) |
| SPEC-034YJhpMyzjNwAu0RkAPam | Issue #707 — MIDI input path への cancellation fault 拡張 | approved | [issue-707-midi-cancellation.md](./issue-707-midi-cancellation.md) |
| SPEC-ankzjfsDvEl62A6zPVHgnx | Issue #716 runtime ScriptBackend — 仕様 | approved | [issue-716-runtime-backend.md](./issue-716-runtime-backend.md) |
| SPEC-720tupleV202 | Issue #720 consumer-verify-tuple contract v1→v2 bump — spec | approved | [issue-720-consumer-tuple-v2.md](./issue-720-consumer-tuple-v2.md) |
| SPEC-034YXxVwj3nAIfWDF2rZcG | Issue #721 post-seal temp 改竄境界 — bench-smoke 配線照合と現行契約維持の設計判断 | approved | [issue-721-post-seal-temp.md](./issue-721-post-seal-temp.md) |
| SPEC-722vst3LifecycleAudit02 | Issue #722 production VST3 adapter lifecycle 契約監査と同型欠陥修正 | approved | [issue-722-vst3-lifecycle-audit.md](./issue-722-vst3-lifecycle-audit.md) |
| SPEC-034YZVNYlydMg2rp3mE6v7 | Issue #725 EnvironmentKind serde 語彙 gap 解消 Phase A — deserialize alias 受容 | approved | [issue-725-serde-vocab-phase-a.md](./issue-725-serde-vocab-phase-a.md) |
| SPEC-034Z7dKIl2FnoV81lYbnhI | Issue #725 EnvironmentKind serde 語彙 gap 解消 Phase B — emit flip（test-plugin 統一） | approved | [issue-725-serde-vocab-phase-b.md](./issue-725-serde-vocab-phase-b.md) |
| SPEC-726clapValidatorPanic02 | Issue #726 clap-validator 0.4.1 param-fuzz panic — 根因判断と leg 扱い確定 | approved | [issue-726-clap-validator-panic.md](./issue-726-clap-validator-panic.md) |
| SPEC-034Z0tP43L1BILteVZhtDI | Issue #727 bounded 非 RT job executor primitive の責務判断と配置 | approved | [issue-727-job-executor.md](./issue-727-job-executor.md) |
| SPEC-732clapLifecycleAudit02 | Issue #732 production CLAP adapter lifecycle 契約監査と同型欠陥修正 | approved | [issue-732-clap-lifecycle-audit.md](./issue-732-clap-lifecycle-audit.md) |
| SPEC-034Z78vorbxe5h4YnZofGo | Issue #744 bounded 非 RT JobExecutor 実装（ruviform-exec executor module） | approved | [issue-744-job-executor.md](./issue-744-job-executor.md) |
| SPEC-034N3OsgUWx7hzkr8aicqq | Issue #76 フォローアップ: L1 内部クリーンアップ（frame-I/O dedup・runner_program 解決・gui_open 除去・audio-core doc 修正） | approved | [issue-76-followup-l1-internal-cleanup.md](./issue-76-followup-l1-internal-cleanup.md) |
| SPEC-rf806frmlvrf0slice1 | Ruviform Formal Verification Specification — Wire Codec / Archive / Structured Documents / PCM WAV | approved | [formal-verification.md](./formal-verification.md) |
| SPEC-034X9FvLNoXvw7vU7G3fvH | Linux 配布設計の既存 CI 照合と文書確定（Issue #127） | proposed | [linux-distribution.md](./linux-distribution.md) |
| SPEC-034JNYkUPfvyc1GQ5hXtHN | workspace MSRV 引上げ（fearless_simd 本番昇格前提） | approved | [msrv-raise-for-fearless-simd.md](./msrv-raise-for-fearless-simd.md) |
| SPEC-ey1gakUyUmWw9lBalMOE79 | 音楽時間設計（小節/拍/PPQN・テンポマップ） | approved | [music-time-design.md](./music-time-design.md) |
| SPEC-034JRarfc0pLFZoZeGMVhn | オフライン実行ドライバ（チャンク駆動・進捗/キャンセル・決定論モード） | approved | [offline-execution-driver.md](./offline-execution-driver.md) |
| SPEC-034L2CiqIfMljZ5oNFbkx0 | OFX ホストアダプタ（Issue #98） | approved | [ofx-host-adapter.md](./ofx-host-adapter.md) |
| SPEC-034JZPGUI0000000000001 | プラグイン GUI PoC（規格準拠ネイティブビューへの WebView 埋め込み検証） | approved | [plugin-gui-poc.md](./plugin-gui-poc.md) |
| SPEC-aNDyfHu1ZkBojTHEltDl94 | ruviform-plugin-host 新設（L0 インプロセス・ハンドル/コマンド境界） | approved | [plugin-host-l0.md](./plugin-host-l0.md) |
| SPEC-034JZLISO0000000000001 | プラグイン分離方式設計（サンドボックス・プロセス分離） | approved | [plugin-isolation-design.md](./plugin-isolation-design.md) |
| SPEC-034LNeyep4t7pIzFlpPyTK | プラグイン L1 アウトプロセス分離（plugin-host L1 プロキシ + plugin-export 薄ランナー） | proposed | [plugin-l1-out-of-process.md](./plugin-l1-out-of-process.md) |
| SPEC-034Ivc5nj1AE6P2PcZU6Ki | テンプレート由来のドキュメント・識別子をRuviform向けに置き換える | approved | [replace-template-derived-docs-with-ruviform.md](./replace-template-derived-docs-with-ruviform.md) |
| SPEC-034VnJfOmabJjA6HmkX45O | Issue #253 L1 wire report verb（drain_output_reports の L1 実装）slice | approved | [rf-midi-l1-report-verb.md](./rf-midi-l1-report-verb.md) |
| SPEC-Rf1118UpstreamSysvadComparison01 | rf#1118 upstream SysVAD bounded comparison | proposed | [rf1118-upstream-sysvad-comparison.md](./rf1118-upstream-sysvad-comparison.md) |
| SPEC-OSFxdu6zk2jDbA6edHhE38 | ruviform-io-file Rooted Read Capability — dirfd/handle 相対 traversal・FollowWithinRoot/NoFollow・pin/identity | approved | [rooted-read-capability.md](./rooted-read-capability.md) |
| SPEC-034JOU6EjinMh0rhxE6yM9 | RT 検証基盤（allocation 検出・thread-check・検証文書） | approved | [rt-verification-lane.md](./rt-verification-lane.md) |
| SPEC-X9YOosDAuB8PX2Qv31thuB | ruviform-dsp 新設（上位 DSP カーネル層 — prepare/process 分離・RT 適合） | approved | [ruviform-dsp.md](./ruviform-dsp.md) |
| SPEC-5eEaW8lLmoyVPgocJnooYD | 第 2 ターゲット設計（NLE 範囲・OFX 等映像プラグイン規格・広範色管理） | approved | [second-target-design.md](./second-target-design.md) |
| SPEC-034JQubfZRC7nRmTsYvLiq | SIMD dispatch 層（prepare 固定 + カーネル/サイズ別ルーティング + 本番精度契約） | approved | [simd-dispatch-layer.md](./simd-dispatch-layer.md) |
| SPEC-034JZVID00000000000010 | 動画エンジン（フレームパイプライン・A/V 同期・シーク） | approved | [video-engine.md](./video-engine.md) |
| SPEC-BXaMmK5e7X2mLZAG4xFeZv | ViewLink authoritative generation 採用 — backend attach応答epochのSDK seam | approved | [viewlink-authoritative-generation.md](./viewlink-authoritative-generation.md) |
| SPEC-WXP3Ux78gYSf2Aj16emS6p | Issue #465 WebView 移行台帳の現行化 — 現行 main 基準の分類検証（P2 物理撤去は対象外） | approved | [wv-removal-inventory.md](./wv-removal-inventory.md) |
| SPEC-630singleComponent01 | Issue #630 single-component slice — VST3 `test_stateful_single` spec | approved | [issue-630-single-component.md](./issue-630-single-component.md) |
| SPEC-630faultModes01 | Issue #630 fault-modes slice — test_fault 非致命 fault mode 拡張 + test_stateful codec v2 + editor popup spec | approved | [issue-630-fault-modes.md](./issue-630-fault-modes.md) |
| SPEC-630consumerOracle01 | Issue #630 AC7 consumer-oracle slice — fixture contract manifest + consumer oracle 対応表 + dep 非汚染 evidence spec | approved | [issue-630-consumer-oracle.md](./issue-630-consumer-oracle.md) |
| SPEC-630clapOutputDrain01 | Issue #842 CLAP output-drain slice — plugin→host 出力イベント drain（Issue #630 残りスコープ） | approved | [issue-630-clap-output-drain.md](./issue-630-clap-output-drain.md) |
| SPEC-034ZaaBandEscapeProbe001 | Issue #532 band-escape probe slice（container の layered/reparent presentation 変異で child pixel 脱出可否を判別） | approved | [issue-532-band-escape.md](./issue-532-band-escape.md) |
| SPEC-034ZaaChildInventory001 | Issue #532 child-inventory slice（child HWND inventory + capture-plane 分離 + env arm 検証 + child-level layered retry） | approved | [issue-532-child-inventory.md](./issue-532-child-inventory.md) |
| SPEC-034ZaaRasterfix000001 | Issue #532 raster-fix slice（private container class + paint drain + reparent/layered treatment arms + pixel-based fix oracle） | approved | [issue-532-rasterfix.md](./issue-532-rasterfix.md) |

| SPEC-OwR1rj9GBJ1Hbwm0XVIIQg | rf#1071 OfflineRenderSupport Verified scoped attestation foundation spec | proposed | [rf1071-offline-render-support.md](./rf1071-offline-render-support.md) |
| SPEC-rf1072coordinatedcapture | rf#1072 coordinated state capture agreement foundation spec | proposed | [rf1072-coordinated-state-capture.md](./rf1072-coordinated-state-capture.md) |
| SPEC-Rf1113WmsAppLocal01 | WMS app-local probe の観測仕様 | proposed | [issue-1113-wms-applocal-probe.md](./issue-1113-wms-applocal-probe.md) |

| SPEC-Rf1118CloseoutReassessment01 | rf#1118 closeout evidence reassessment | proposed | [rf1118-closeout-reassessment.md](./rf1118-closeout-reassessment.md) |
| SPEC-Rf1118CloseoutReassessment02 | rf#1118 closeout 再評価 2 | proposed | [rf1118-closeout-reassessment-2.md](./rf1118-closeout-reassessment-2.md) |
| SPEC-Rf1118CloseoutReassessment03 | rf#1118 closeout 再評価 3 要件 | proposed | [rf1118-closeout-reassessment-3.md](./rf1118-closeout-reassessment-3.md) |
| SPEC-Rf1034CloseoutReassessment01 | rf#1034 closeout evidence reassessment | proposed | [rf1034-closeout-reassessment.md](./rf1034-closeout-reassessment.md) |
| SPEC-Rf1118RemovalPositivePath01 | rf#1118 removal positive path harness evidence | proposed | [rf1118-removal-positive-path.md](./rf1118-removal-positive-path.md) |
| SPEC-Rf1200ScheduledControl01 | rf#1200 scheduled control contract | proposed | [rf1200-scheduled-control-contract.md](./rf1200-scheduled-control-contract.md) |
| SPEC-mCFvdoXhkWkD95ESwRuuu1 | rf#1206 frame-indexed PCM delivery contract v1（impl-s0 freeze） | proposed | [rf1206-frame-indexed-pcm.md](./rf1206-frame-indexed-pcm.md) |

## Settled <!-- doc-suite:settled-index -->

| ID | Title | Status | File |
| --- | --- | --- | --- |
| SPEC-R6DgKRt3JJqwgUhZfDMOhr | AGENTS.md の #350 過剰縮小の是正 — `### 検証入口` 等の参照詳細を Progressive Disclosure で docs/ へ分離 | implemented | [agents-verification-entry-split.md](./agents-verification-entry-split.md) |
| SPEC-034Jc9QEqYLVfg1CXXTiPV | オーディオデバイス境界 trait と ruviform-audio-device PoC（バックエンド評価・採否） | implemented | [audio-device-backend-evaluation-poc.md](./audio-device-backend-evaluation-poc.md) |
| SPEC-034Jci19siJZexLs53Xh5d | DSP/SIMD 比較ベンチマーク PoC と採否 ADR | implemented | [dsp-simd-poc-adr.md](./dsp-simd-poc-adr.md) |
| SPEC-034J5FYaYfeL5zkzb4sIV4 | メディアデータモデル API の実装（media-core / audio-core / video-core） | implemented | [implement-media-data-model-api.md](./implement-media-data-model-api.md) |
| SPEC-034JcaMXubILS7j1FX5qob | メディア I/O 抽象境界と第一バックエンド PoC の実装 | implemented | [implement-media-io-abstraction-and-first-backend-poc.md](./implement-media-io-abstraction-and-first-backend-poc.md) |
| SPEC-034JcgdAKPNeh1YCFyprzh | プラグイン基盤の実装（ruviform-plugin-core + CLAP/VST3 アダプタ・binding 方式 PoC） | implemented | [implement-plugin-foundation.md](./implement-plugin-foundation.md) |
| SPEC-034Jcr3dOT5Uxp4znj42II | RT 基盤の実装（ruviform-rt プリミティブ・スレッド優先度機構・スナップショット交換） | implemented | [implement-rt-foundation.md](./implement-rt-foundation.md) |
| SPEC-034MHDt79C7KINncq66sE3 | L1 規格アダプタの子プロセス組込み・実プラグイン E2E（CLAP/VST3） | implemented | [issue-114-real-adapter-l1-e2e.md](./issue-114-real-adapter-l1-e2e.md) |
| SPEC-034NMZAKKGWufQ5vWwZNYe | Issue #116 L1 自動再起動・supervisor ポリシー | implemented | [issue-116-supervisor.md](./issue-116-supervisor.md) |
| SPEC-034NiVkp0Q1fpkaBoUGNY0 | Issue #117 L1 bundle 子プロセス（1 子プロセス N インスタンス） | implemented | [issue-117-bundle-child-process.md](./issue-117-bundle-child-process.md) |
| SPEC-034NV8AWA7qua5MfPc7q6i | Issue #118 video/NONRT プラグインの L1 経路 | implemented | [issue-118-video-l1.md](./issue-118-video-l1.md) |
| SPEC-034NhJTrJ1kCCldVF5XZKB | Issue #119 L1 wire バージョン方針（単一最新バージョン・交渉機構なし） | implemented | [issue-119-l1-wire-version-policy.md](./issue-119-l1-wire-version-policy.md) |
| SPEC-034N3OBemoWwFEpqzWlf7r | Issue #125 ICC LUT fixture coverage（intent 区別 pair + mft1/mft2/mAB 経路） | implemented | [issue-125-icc-lut-fixture-coverage.md](./issue-125-icc-lut-fixture-coverage.md) |
| SPEC-034N9j2YKqyKxZZZyUPKFe | Issue #130 media-core/dsp/audio-analysis assert_no_alloc レーン武装（AllocDisabler 宣言） | implemented | [issue-130-arm-assert-no-alloc-lane.md](./issue-130-arm-assert-no-alloc-lane.md) |
| SPEC-034TRm8kN4vWqZxYsJpCe | Issue #151 メディア観測情報・非破壊 PCM 取得契約の拡張 | implemented | [issue-151-media-observation-contract.md](./issue-151-media-observation-contract.md) |
| SPEC-034J6OCXHiP1izKRzbMmgz | Issue #18 フォローアップ（公開 enum 方針適用・時間演算修正・改善トリアージ） | implemented | [issue-18-followup-enum-and-time-fix.md](./issue-18-followup-enum-and-time-fix.md) |
| SPEC-034UdM9XszyXZB0hZ8wvnc | Issue #243 GPUI 実機 GUI 検証 — Windows 実窓ライフサイクル証拠（部分スコープ） | implemented | [issue-243-gpui-realwin-windows.md](./issue-243-gpui-realwin-windows.md) |
| SPEC-034WZG9kaa77G2ljsalr6Q | Issue #243 — Window/Job 不変条件の Fake/Headless Scenario 検証（部分スコープ・後続スライス） | implemented | [issue-243-window-job-headless.md](./issue-243-window-job-headless.md) |
| SPEC-034V4nfv1RJmI8TqYPEWcY | Issue #243 — Windows 実 OS multiwindow smoke（部分スコープ・後続スライス） | implemented | [issue-243-windows-multiwindow-smoke.md](./issue-243-windows-multiwindow-smoke.md) |
| SPEC-034Jc9BJlI7ULEBWoIlMP2 | Issue #28 UI 技術検証 PoC（wry・描画バックエンド・フロントエンド FW・配布） | implemented | [issue-28-ui-poc.md](./issue-28-ui-poc.md) |
| SPEC-034WXOCYjbhvL8XtAwcQYk | Issue #306 G07/G08 — fault seam 判定・契約試験 + bounded corpus-replay 入口 | implemented | [issue-306-fault-seam-fuzz.md](./issue-306-fault-seam-fuzz.md) |
| SPEC-034XCP64zCIaWAnqXYkbFt | Issue #306 G01/G05 — 実4GiB opt-in lane + 性能 baseline lane | implemented | [issue-306-io-lane-completion.md](./issue-306-io-lane-completion.md) |
| SPEC-0kIy1SFw7ffSK1AAi4BXHu | Issue #400 借用 sealed readback を独立 decoder へ bounded に接続する共通API | implemented | [issue-400-borrowed-readback-decoder-bridge.md](./issue-400-borrowed-readback-decoder-bridge.md) |
| SPEC-034Tnjp8f4gexhi9BsQuq1 | Issue #409 Rooted capability の再 root 化と停止可能な bounded directory 列挙 | implemented | [issue-409-scoped-enumeration.md](./issue-409-scoped-enumeration.md) |
| SPEC-Lk3RvQ8mTxWn5HcZb2GdYu | Issue #435 — Label/Table ViewSpec kind と Fake/GPUI parity | implemented | [issue-435-label-table-kinds.md](./issue-435-label-table-kinds.md) |
| SPEC-Hs7Kd2Mv9QpXc4Nw1ZrTb6 | Issue #442 — GpuiObserver の描画 plan に Spectrogram / Label / Table を追加 | implemented | [issue-442-observer-drawn-spectrogram-label-table.md](./issue-442-observer-drawn-spectrogram-label-table.md) |
| SPEC-Qm7Lr2TxVb9KdWn4HcYe8S | Issue #443 — Tile から SpectrogramColumn への写し替え規則の上流契約 | implemented | [issue-443-tile-column-contract.md](./issue-443-tile-column-contract.md) |
| SPEC-034UetYOiYEThOr1lvUH8t | Issue #478 Fader/Knob 縦寸法契約 — h_full 兄弟押し出しのレイアウト判断 | implemented | [issue-478-fader-knob-height-contract.md](./issue-478-fader-knob-height-contract.md) |
| SPEC-034JceNZQvAawWwMH4ct91 | 時間型拡張（FrameRate/TimeBase 意味分離・Timecode 拡張・丸め誤差累積方針） | implemented | [time-type-extension-framerate-timecode-rounding.md](./time-type-extension-framerate-timecode-rounding.md) |
| SPEC-034N3JBtBP4dPi8ob9HwDV | video-proc RT 検証レーンへの assert_no_alloc 適用（Issue #126） | implemented | [video-proc-rt-verification-lane.md](./video-proc-rt-verification-lane.md) |
| SPEC-034ZbbClipPart0000001 | Issue #839 GPUI fork clip-partition fix — child HWND raster を DComp 経路に載せる根本 fix | approved | [issue-839-gpui-dcomp.md](./issue-839-gpui-dcomp.md) |
| SPEC-034ZccDcompResidual01 | Issue #532 DComp residual — 残存 Fail の class 切り分けと処遇決定（docs-only disposition） | approved | [issue-532-dcomp-residual.md](./issue-532-dcomp-residual.md) |
| SPEC-rf857PixelOcclusion | Issue #857 pixel-occlusion — real-dcomp-pixel lane 自身 top-level window 遮蔽（class B）処遇設計 | approved | [issue-857-pixel-occlusion.md](./issue-857-pixel-occlusion.md) |
| SPEC-01M7Y96P5ACBJBBKRPMWVQJNQC | Issue #631 real-editor-popup real-HWND harness — 設計 | approved | [issue-631-real-popup-harness.md](./issue-631-real-popup-harness.md) |
| SPEC-rf388-virtual-first-ac-01 | Issue #388 Virtual-first AC 照合 — AC 各行の disposition 決定・検証 Scope・採否決裁形態の提案（docs-only disposition） | approved | [issue-388-virtual-first-ac.md](./issue-388-virtual-first-ac.md) |
| SPEC-01KBZWINDOWIME0SPECDOC0000A1 | Issue #389 real-window-ime — ScenarioCapability::Ime claim + OS-level IMM32 composition drive + WM_IME_* 配達 oracle + 正直な fallback | approved | [issue-389-window-ime.md](./issue-389-window-ime.md) |
| SPEC-Rf767SbmtDrpKm3hXwNq7Yt4 | Issue #767 — L1 submit 経路の drop(queue shedding)契約 | proposed | [issue-767-submit-drop.md](./issue-767-submit-drop.md) |
| SPEC-rf873pluginGuiRequest | Issue #873 plugin→host GUI 要求チャンネル — spec | approved | [issue-873-plugin-gui-request.md](./issue-873-plugin-gui-request.md) |
| SPEC-rf874rtOracle | Issue #874 実 Window RT 非干渉 oracle | approved | [issue-874-rt-oracle.md](./issue-874-rt-oracle.md) |
| SPEC-891dirtyNoteCtrctPul1 | Issue #891 plugin→host state dirty 通知経路 — 中立語彙・pull 配送・形式別応答契約 | approved | [issue-891-dirty-notification.md](./issue-891-dirty-notification.md) |
| SPEC-Rf895DrpSbtCse3mQ8xKw2Y7 | Issue #895 dropped_submits の条件別分離 — 原因別 counter の永続的帰属 | approved | [issue-895-dropped-submits.md](./issue-895-dropped-submits.md) |
| SPEC-Rf999InputWidget01 | Issue #999 — ComponentSpec 任意値 text/number 入力 widget の wire 契約 | approved | [rf999-input-widget.md](./rf999-input-widget.md) |
| SPEC-Rf1040Musical01 | Issue #1040 production PluginNode musical transport handoff | approved | [issue-1040-musical-transport-handoff.md](./issue-1040-musical-transport-handoff.md) |
| SPEC-281OBS002 | Issue #281 OBS consumer oracle lanes — spec | approved | [issue-281-obs-consumer-oracle-lanes.md](./issue-281-obs-consumer-oracle-lanes.md) |
| SPEC-rf1090postattachparam | rf#1090 post-attach parameter re-enumeration/removal host contract spec | proposed | [rf1090-postattach-param-contract.md](./rf1090-postattach-param-contract.md) |
| SPEC-rf1089readonlyparam | rf#1089 read-only parameter fixture spec | proposed | [rf1089-readonly-param-fixture.md](./rf1089-readonly-param-fixture.md) |
| SPEC-Rf1129ProcessOutcome01 | Issue #1129 ProcessResult outcome observability | proposed | [issue-1129-process-result-observability.md](./issue-1129-process-result-observability.md) |
| SPEC-Rf1132DeliveryBudget01 | rf#1132 L1 delivery budget oracle | proposed | [rf1132-l1-delivery-budget.md](./rf1132-l1-delivery-budget.md) |
| SPEC-Rf1118NativeSchedulingProbe01 | rf#1118 Native WASAPI scheduling-controlled timestamp probe | proposed | [rf1118-native-scheduling-probe.md](./rf1118-native-scheduling-probe.md) |
| SPEC-Rf1118CpalRawProbe01 | rf#1118 CPAL raw scheduling probe | proposed | [rf1118-cpal-raw-probe.md](./rf1118-cpal-raw-probe.md) |
| SPEC-Rf1118AdapterChunkAttribution01 | rf#1118 adapter chunk timestamp attribution | proposed | [rf1118-adapter-chunk-attribution.md](./rf1118-adapter-chunk-attribution.md) |
| SPEC-Rf1118OutputCallbackTimestampFix01 | rf#1118 output callback timestamp contract fix | proposed | [rf1118-output-callback-timestamp-fix.md](./rf1118-output-callback-timestamp-fix.md) |
| SPEC-Rf1118CloseoutEvaluation01 | rf#1118 closeout evidence evaluation | proposed | [rf1118-closeout-evaluation.md](./rf1118-closeout-evaluation.md) |
| SPEC-Rf1118InputChunkAttr01 | rf#1118 input chunk timestamp measured attribution | proposed | [rf1118-input-chunk-attribution.md](./rf1118-input-chunk-attribution.md) |
| SPEC-Rf1118InputCallbackTimestampFix01 | rf#1118 input callback timestamp contract fix | proposed | [rf1118-input-callback-timestamp-fix.md](./rf1118-input-callback-timestamp-fix.md) |
| SPEC-Rf1118InputLiveAttribution01 | rf#1118 input live attribution evidence | proposed | [rf1118-input-live-attribution.md](./rf1118-input-live-attribution.md) |
| SPEC-rf1220-ppqn-musical-transport-precision | rf#1220 PPQN musical transport precision 仕様 | draft | [rf1220-ppqn-musical-transport-precision.md](./rf1220-ppqn-musical-transport-precision.md) |
