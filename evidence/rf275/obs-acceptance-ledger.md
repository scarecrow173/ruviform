# Issue #275 OBS-01〜11 受入照合台帳（公開 API/Feature/Owner・OS-L1 Fixture・未対応 Case）と Consumer Gate 割当

- 監査日: 2026-11-14
- 対象 Revision（監査基準）: `20d8e7c23bc365e26060a4ef82d463bb7eed38bc`
  （監査時点の origin/main HEAD = worktree HEAD、clean tree。
  merge 後 SHA の統合検証は Daily/手動 Full CI の対象 SHA 証拠が正本）
- 前提正本: PR #521（`1d12dfef`、統合設計正本）・PR #547
  （`8ff39973`、契約 Fixture・実装照合）・`issue-275-obs-owner-map`
  slice（`574a9dc0`/`ad586423`、Owner/API/Feature/CI lane 対応表）。
  実測根拠の補助 snapshot: `evidence/rf275/obs-owner-map-audit.md`。
- 方法: `gh issue view`（Issue #275/#281・AL #127・SV #28）、
  `gh pr view`/`gh run list`/`gh run view --job --log`
  （CI run・job・test 件数）、`git diff`（SHA 間 crate 同一性）、
  `crates/` 走査（module/feature/test target）、
  `mise run test <package>`（ローカル補助証拠。canonical = mise、
  ローカル実行は統合受入と区別）。
- 語彙（POLICIES §2/§3）: 要件状態 `Required`/`Deferred`/
  `NotApplicable`、実行結果 `Pass`/`Fail`/`NotRun`/`Unsupported`。
  job 定義・green・skipped・fake/headless 成功から個別 Case の
  Pass を推論しない。検証レベルは OS-L1 / GUI-L2 / EXT-L3。

## 0. 証拠一覧（本台帳が引用する実測）

| ID | 種別 | 対象 | 内容 |
| --- | --- | --- | --- |
| E-CI-1 | CI run | ruviform `365c74ac`（run [43439434737](https://github.com/scarecrow173/ruviform/actions/runs/43439434737)、2026-11-13T14:05Z） | `verify`（ubuntu-latest job 131932892523・windows-latest job 131932892775）・`verify-macos`（job 131932892563）・`rt-verify`（job 131932892476）・`msrv-verify`（job 131932892455）全て success。job log で observability の実行件数を確認（§2） |
| E-CI-2 | consumer-verify run | ruviform `3692c6fa`（run [43347745016](https://github.com/scarecrow173/ruviform/actions/runs/43347745016)、2026-11-13T01:49Z） | tuple = ruviform `3692c6fa` + audio-lens `d6bf7221` + synvelis `802c6bf6`。`verify-audiolens`/`verify-synvelis`/`summary` 全て success（job-level pass。lane 別 pass/not_run/unsupported は artifact が正本） |
| E-LOCAL-1 | ローカル実行 | 対象 Revision `20d8e7c2`・Windows 11 x64・rust 1.99.1（dev toolchain） | `mise run test ruviform-observability --all-features`（= `cargo test --locked -p ruviform-observability --all-features`）exit 0。lib 298・tests/integration.rs 15・tests/logging.rs 28・tests/rt_boundary.rs 3・doctest 15+1 ignored、全 Pass |
| E-LOCAL-2 | ローカル実行 | 同上 | `mise run test ruviform-plugin-host`（= `cargo test --locked -p ruviform-plugin-host`）— lib 226・tests 各 binary 計 254 件 Pass。初回 `l1_proxy_e2e` の 2 件失敗は `ruviform-plugin-l1-runner` bin 未 build の環境起因で、`cargo build -p ruviform-plugin-export --bins` 後の再実行で Pass（OBS-04 とは無関係の runner_bin fixture） |
| E-DIFF | git diff | `365c74ac..20d8e7c2` | `ruviform-observability`/`ruviform-rt`/`ruviform-media-core`/`ruviform-audio-core`/`ruviform-video-core` は diff ゼロ。`ruviform-plugin-host`/`ruviform-plugin-core` は diff あり（OBS-04 の plugin-host 側証拠は `365c74ac` 時点で stale） |
| E-NONE | — | `20d8e7c2` | `gh run list --commit 20d8e7c2` で run 0 件。daily-ci 最終 run は `3692c6fa`（2026-11-13）。対象 Revision の CI・consumer-verify 証拠は未発生（次回 daily-ci が対象 SHA を dispatch するまで `NotRun`） |
| E-LOCAL-3 | ローカル実行 | branch `feat/281-obs-feature-matrix`・Windows 11 x64・rust dev toolchain（§6 追記時点） | `mise run check-observability` / `lint-observability` / `test-observability` 全て exit 0。6 組合せ（default・`logging`・`tracing-export`・`allocation-probe`・`integration`・`--all-features`）の `cargo check/clippy --all-targets`/`cargo test` が Pass。`--all-features` では lib 298・integration.rs 15・logging.rs 28・rt_boundary.rs 3・doctest 15+1 ignored。crate の Rust コードは `20d8e7c2` から diff ゼロ（lane 定義のみの追加）。ローカル補助証拠であり CI 証拠ではない |

## 1. OBS-01〜11 受入照合表

各 OBS 1 行。Fixture の詳細・lane/OS 別結果は §2、
Consumer Gate 割当は §3。`状態` 列は要件状態（Required/
Deferred/NotApplicable）を示し、実行結果は `結果` 列に
対象 Revision 付きで記す。

| OBS | Owner Issue | Module / crate | Feature | 公開 API（代表） | OS-L1 Fixture（test target・必要 feature） | Case | 結果 @`20d8e7c2` | 未対応 Case |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| OBS-01 | [#276](https://github.com/scarecrow173/ruviform/issues/276) CLOSED（実装）。検証 #281 | `ruviform-observability::logging` | `logging` | `LoggingConfig`/`SinkConfig`/`SinkDestination`/`LogFormat`/`RotationPeriod`/`SinkFailureMode`/`build_logging`/`build_logging_layers`/`LoggingHealth`/`SinkHealthSnapshot`/`HealthSnapshot` | `tests/logging.rs` 28 test + `src/logging/*` unit 9 + example `logging_host`（compile）。全て `logging` feature 必須 | OBS-LOG（host subscriber・sink・rotation・health・failure mode）・G1/G7 | Required。Linux: `msrv-verify`/`test-observability-msrv`（rust@1.89.0 `--all-features`）で 28+9 Pass @`365c74ac`（E-CI-1、crate diff 空）。Windows: E-LOCAL-1 で 28+9 Pass @HEAD（ローカル補助証拠）。Win/macOS native の feature 付き CI lane: `NotRun`（lane なし）。HEAD CI: `NotRun`（E-NONE） | feature compile matrix 単独組合せ（#281 G0）`NotRun`。AL Logging parity/Privacy の独立 Oracle → AL #127 `NotRun`。実 sink/外部 Provider 故障の実機再現 → Deferred（owner-map Deferred 表） |
| OBS-02 | [#277](https://github.com/scarecrow173/ruviform/issues/277) CLOSED | `ruviform-observability::{core, source}` | なし（default） | `counter()`/`Counter`/`CounterReader`、`gauge()`/`Gauge`/`GaugeReader`、`histogram()`/`Histogram`/`HistogramReader`/`HistogramError`；`MetricDescriptor`/`SourceId`/`SourceGeneration`/`ObservationRegistrar`/`RegistrationLease`/`SourceLifecycle`/`ObservationScope`/`MetricSource`/`MetricReader` | `src/core/*` unit 15 + `src/source/*` unit 20（lib binary 内、`rt_*` no-alloc 含む） | OBS-RT（no-alloc）・OBS-SRC（lease/generation/lifecycle/drain）・G-2/G-4 | Required。Win/Linux/macOS: `verify`/`verify-macos` `test-full` で Pass @`365c74ac`（E-CI-1、crate diff 空）。Linux: `rt-verify`/`test-rt` で `rt_counter_ops_allocate_nothing` 他 Pass @`365c74ac`。Windows: E-LOCAL-1 で Pass @HEAD（ローカル）。HEAD CI: `NotRun`（E-NONE） | feature matrix `NotRun`（#281 G0）。実機負荷 RT → #281 実機 Gate `NotRun`/Deferred |
| OBS-03 | [#278](https://github.com/scarecrow173/ruviform/issues/278) CLOSED | `ruviform-observability::tracing_export` | `tracing-export` | `TracingExporter`/`TracingRecordExporter`/`TracingFindingSink`/`TraceContext`/`EmitStats`/`RecordEmitStats`/`DEFAULT_MAX_EMISSIONS_PER_POLL`/`DEFAULT_MAX_EVENTS_PER_DRAIN` | `src/tracing_export/tests.rs` 26 + `src/tracing_export/trace_context.rs` 8 + `tests/rt_boundary.rs` 3（`tracing-export` 必須・RT 非発行契約の共有 fixture） | G1 Tracing（Source Generation/Severity/Window/Clock/Loss/Correlation/Context）・G-2 tracing 非発行半面 | Required。Linux: `msrv-verify` で 34+3 Pass @`365c74ac`（E-CI-1）。Windows: E-LOCAL-1 で 34+3 Pass @HEAD（ローカル）。Win/macOS feature 付き CI: `NotRun`。HEAD CI: `NotRun` | W3C Context の実環境伝播・外部 backend 実接続 → Deferred。AL/SV 側 tracing 利用 Oracle → #281/#294 経由 `NotRun` |
| OBS-04 | [#279](https://github.com/scarecrow173/ruviform/issues/279) CLOSED | `ruviform-plugin-host`（`l1`/`composite` — observability 側 feature なし） | なし | `ObservationRegistrar` port 実装・`set_observation_registrar`・4 Counter（`dropped_submits`/`passthrough_submits`/`results_failed_observed`/`results_dropped`）の Source 登録 | plugin-host lib unit（`l1::sources::tests` 7・`composite::tests` registrar 系・`l1::tests::audio_counters_*`/`create_instance_without_registrar_*`）+ `tests/l1_proxy_e2e.rs` の `audio_counters_track_*` 3 件。default features | OBS-SRC（plugin host counter source 登録・lease・identity） | Required。Windows: E-LOCAL-2 で全 test Pass @HEAD（ローカル・crate diff ありのため `365c74ac` 証拠は stale）。Win/Linux/macOS CI @HEAD: `NotRun`（E-NONE）。`365c74ac` の verify 3 OS Pass は plugin-host/plugin-core diff により現行コードへ引き継がない | plugin-host の feature/OS 別 fault Case（crash/timeout 経路の counter 観測）は test-spec 範囲内だが consumer 文脈の故障注入 → #281 G4 `NotRun`。実 Plugin 環境 → EXT-L3 Deferred |
| OBS-05 | [#280](https://github.com/scarecrow173/ruviform/issues/280) CLOSED | `ruviform-observability::{record, rt_bridge}`（leaf deps: `ruviform-rt`・`ruviform-media-core` — ADR obs-05） | なし | `rt_bridge::bridge`/`RtRecorder`/`RecordSink`/`ReceivedRecord`；`ClockContext`/`CorrelationBook`/`CorrelationToken`/`CorrelationLink`/`CorrelationStatus`/`EventRecord`/`RecordHeader`/`EventId` | `src/record/*` unit 14 + `src/rt_bridge.rs` unit 11（`rt_*` no-alloc 含む） | OBS-RT（record/bridge no-alloc・clock・correlation・欠落非偽装）・G-2/G-4 | Required。Win/Linux/macOS: `test-full` Pass @`365c74ac`（E-CI-1、crate+leaf deps diff 空）。Linux `rt-verify`: `rt_try_record_and_counters_allocate_nothing`・`rt_record_ops_allocate_nothing`・`rt_clock_context_ops_allocate_nothing` Pass @`365c74ac`。Windows: E-LOCAL-1 Pass @HEAD（ローカル）。HEAD CI: `NotRun` | 実機負荷下 latency/欠落計測 → #281 実機 Gate `NotRun`（EXT-L3 Deferred）。SV 側 Record/Plugin/Project Oracle → SV #28 `NotRun` |
| OBS-06 | [#281](https://github.com/scarecrow173/ruviform/issues/281) OPEN（gate Owner）+ [#219](https://github.com/scarecrow173/ruviform/issues/219)・[#294](https://github.com/scarecrow173/ruviform/issues/294)（cross-repo 機構） | なし（gate — module を持たない） | — | —（gate 証拠の収集・判定を所有。Case 組: OBS-RT/OBS-LOG/OBS-SRC/OBS-PRIV/OBS-PROF/OBS-AL/OBS-SV、G0〜G4） | gate 自体に test fixture なし。証拠源 lane: `consumer-verify.yml`（`verify-audiolens`/`verify-synvelis`/`summary`）・`rt-verify`・`msrv-verify`・Daily/手動 Full CI | 全 Case 組（§3 の割当表が正本） | Required（継続中）。対象 Revision での gate 実施: `NotRun`（E-NONE・E-CI-2 は `3692c6fa` の stale tuple）。個別 Case の Pass は本台帳から推論しない | 全 Case 組が未実施のまま — Owner/Trigger は §3・owner-map Deferred 表どおり |
| OBS-07 | [#289](https://github.com/scarecrow173/ruviform/issues/289) CLOSED | `ruviform-observability::{collector, metrics}` | なし | `Collector`/`CollectorRegistrar`/`CollectorHandle`/`PollRunner`/`ObservationBatch`/`MetricsSnapshot`/`CollectorHealth`/`CollectorState`/`CollectorConfig`/`PollError`/`ObservationWindow`；`Measurement`/`MeasurementValidity`/`MeasurementIssue`/`MetricValue` | `src/collector/tests.rs` 51（PR #547 追加の `abandoned_leases_racing_shutdown_still_drain_partial` 含む）+ `src/metrics` unit 0 | OBS-SRC（quiescence→final drain→unregister 競合安全・loss/stale/clock/epoch 非偽装）・G-3/G-4 | Required。Win/Linux/macOS: `test-full` Pass @`365c74ac`（E-CI-1、crate diff 空）。Windows: E-LOCAL-1 Pass @HEAD（ローカル）。HEAD CI: `NotRun` | feature matrix `NotRun`。外部 Provider/Exporter 故障の実環境再現 → Deferred（G7 の一部は in-repo 契約で被覆済み） |
| OBS-08 | [#290](https://github.com/scarecrow173/ruviform/issues/290) CLOSED | `ruviform-observability::rt_timing`（default）+ `ruviform-observability::profiling`（`allocation-probe`） | なし / `allocation-probe` | rt_timing: `timing_bridge`/`TimingRecorder`/`TimingSink`/`TimingWindow`/`TimingSnapshot`/`TimingClock`/`TimingRecord`/`TimingSample`/`QuantileEstimate`/`TIMING_SCHEMA_VERSION`；profiling: `CountingAllocator`/`AllocationScope`/`AllocationWindow`/`AllocationStats`/`OpStats` | rt_timing: `src/rt_timing/tests.rs` 15 + inline（lib 内 `rt_*` 含む）。profiling: `src/profiling/*` unit 34。profiling は `allocation-probe` 必須 | OBS-PROF（RT timing・allocator scope/stats・dev-only）・G-2/G-3 | Required。rt_timing: Win/Linux/macOS `test-full` + Linux `rt-verify` Pass @`365c74ac`（E-CI-1）。profiling: Linux `msrv-verify` `--all-features` で 34 Pass @`365c74ac`。Windows: E-LOCAL-1 で rt_timing+profiling Pass @HEAD（ローカル・`--all-features`）。Win/macOS の `allocation-probe` feature CI lane: `NotRun`。HEAD CI: `NotRun` | 長時間 profiler（samply 等）→ Deferred（owner-map 表）。TLS scope の他スレッド非観測・実負荷計測 → #281 `NotRun` |
| OBS-09 | [#291](https://github.com/scarecrow173/ruviform/issues/291) CLOSED | `ruviform-observability::diagnostics` | なし | `Diagnostics`/`DiagnosticsHealth`/`Evidence*`/`DiagnosticFinding`/`FindingSeverity`/`FindingCertainty`/`FindingStatus`/`HealthState`/`HealthEvaluator`/`HealthRule`/`Hysteresis`/`DiagnosticSnapshot`/`DiagnosticReport`/`FindingSink`/`SinkPolicy`/`DiagnosticsEvent` | `src/diagnostics/tests.rs` 32（lib binary 内） | OBS-PRIV（secret/PII redaction・Evidence 区分）・G-3/G-4/G-7 | Required。Win/Linux/macOS: `test-full` Pass @`365c74ac`（E-CI-1、crate diff 空）。Windows: E-LOCAL-1 Pass @HEAD（ローカル）。HEAD CI: `NotRun` | Report Export の実認可経路（Host 側）→ #293/#292 境界・consumer Oracle `NotRun`。実 sink panic の実環境再現 → G7 `NotRun` |
| OBS-10 | [#292](https://github.com/scarecrow173/ruviform/issues/292) CLOSED | `ruviform-observability::debug` | なし | `DebugInspector`/`DebugConfig`/`DebugHealth`/`InspectionBudget`/`InspectionRequest`/`InspectionSnapshot`/`InvariantCheck`/`InvariantOutcome`/`InvariantVerdict`/`ProbeSource`/`DebugSessionState`/`DebugReport`/`ExportLimits`/`DEBUG_REPORT_SCHEMA_VERSION` | `src/debug/tests.rs` 45 + `rt_debug_value_types_allocate_nothing`（rt lane） | G-3（Inspection/Invariant/Session/Probe・budget・権限） | Required。Win/Linux/macOS: `test-full` Pass @`365c74ac`（E-CI-1）。Linux `rt-verify`: rt 関連 test Pass @`365c74ac`。Windows: E-LOCAL-1 Pass @HEAD（ローカル）。HEAD CI: `NotRun` | 実 OS GUI 上の debug 表示・実機 Probe → GUI-L2/EXT-L3 Deferred（owner-map 表: RF #293 + AL #127/SV #28 Windows L2 + RF #313/#314 lane） |
| OBS-11 | [#293](https://github.com/scarecrow173/ruviform/issues/293) CLOSED | `ruviform-observability::integration` | `integration` | `ObservabilityConfig`/`ObservationRunner`/`RunnerState`/`RunnerHealth`/`PollOutcome`/`DrainCompleteness`/`ShutdownReport`/`ReconfigureReport`/`ConfigError`/`ExportPolicy`/`DebugSettings`/`NonMigrated`/`RunnerError`/`ExportTotals` | `src/integration/tests.rs` 12 + `tests/integration.rs` 15（`--all-features`）/ 9（default+`integration` unify — `test-full` 実効値）。`integration` feature 必須 | G-3/G-7（lifecycle・drain・dynamic config・health・error isolation）・GUI 購読境界（API のみ） | Required。Win/Linux/macOS: `test-full`（feature unify で `integration` 有効）Pass @`365c74ac`（E-CI-1）。Linux `msrv-verify`: 15 test Pass @`365c74ac`。Windows: E-LOCAL-1 で 12+15 Pass @HEAD（ローカル・`--all-features`）。HEAD CI: `NotRun` | GUI 購読の実画面検証 → GUI-L2 Deferred。real Provider/Exporter 接続 → Deferred。feature 組合せ matrix → #281 G0 `NotRun` |

## 2. Fixture × lane 証拠行列

凡例: `✓` = 当該 lane/OS で実行され Pass を観測、`—` = compile/
実行されない、`NR` = lane は存在するが対象 Revision で未実走、
`local` = ローカル補助実行（統合受入ではない）。

| Fixture（test target / test 群） | 必要 feature | `verify` ubuntu | `verify` windows | `verify-macos` | `rt-verify` ubuntu | `msrv-verify` ubuntu (rust@1.89 `--all-features`) | ローカル Windows @HEAD |
| --- | --- | --- | --- | --- | --- | --- | --- |
| lib unittests default+integration（core/source/collector/diagnostics/debug/record/rt_bridge/rt_timing/metrics = 221 test @365c74ac Win 観測） | default+`integration`（unify） | ✓ @365c74ac | ✓ @365c74ac | ✓ @365c74ac | ✓ @365c74ac（`rt_` substring 選択で 57 test） | ✓ @365c74ac（298 test — 全 module） | ✓ @HEAD（298 test・`--all-features`、E-LOCAL-1） |
| `tests/integration.rs` | `integration` | ✓ 9 test @365c74ac | ✓ 9 test @365c74ac | ✓ @365c74ac | —（`rt_` 非該当） | ✓ 15 test @365c74ac | ✓ 15 test @HEAD（E-LOCAL-1） |
| `tests/logging.rs` 28 | `logging` | — | — | — | — | ✓ @365c74ac | ✓ @HEAD（E-LOCAL-1） |
| `src/logging/*` unit 9 | `logging` | — | — | — | — | ✓ @365c74ac（lib 298 に含む） | ✓ @HEAD（E-LOCAL-1） |
| `tests/rt_boundary.rs` 3 | `tracing-export` | — | — | — | — | ✓ @365c74ac | ✓ @HEAD（E-LOCAL-1） |
| `src/tracing_export/*` unit 34 | `tracing-export` | — | — | — | — | ✓ @365c74ac | ✓ @HEAD（E-LOCAL-1） |
| `src/profiling/*` unit 34 | `allocation-probe` | — | — | — | — | ✓ @365c74ac | ✓ @HEAD（E-LOCAL-1） |
| `examples/logging_host.rs` | `logging` | — | — | — | — | ✓ compile @365c74ac | ✓ compile @HEAD（E-LOCAL-1 の `--all-features` で build） |
| plugin-host OBS-04 fixtures（lib unit + `tests/l1_proxy_e2e.rs` audio_counters 系） | なし | NR @HEAD（`365c74ac` は Pass だが crate diff ありで stale） | NR @HEAD（同左） | NR @HEAD（同左） | —（`rt_` 非該当） | —（対象外 package） | ✓ @HEAD（E-LOCAL-2、全 test Pass） |
| doctest 15+1 ignored | default+feature 組合せ | ✓ @365c74ac | ✓ @365c74ac | ✓ @365c74ac | — | ✓ @365c74ac | ✓ @HEAD（E-LOCAL-1） |

- `test-full` の observability lib 件数は feature unify により
  default+`integration`（Win 観測 221 test）。`--all-features`
  では feature 付き module の test が加わり 298 test。
- `rt_boundary.rs` の `rt_*` 名 test は `tracing-export`
  必須のため `test-rt`（feature 無し）では compile されず、
  `msrv-verify`/`--all-features` 系でのみ実行される。
- `ci.yml` は dispatch-only。E-CI-1 は daily-ci または手動
  dispatch による `365c74ac` 実行であり、`20d8e7c2` の run は
  未発生（E-NONE）。上表 `✓ @365c74ac` は「同一コードへの
  証拠」（E-DIFF で crate diff 空を確認した範囲）であり、
  対象 Revision での CI 実施を意味しない。
- `365c74ac..20d8e7c2` の `ci.yml` 差分は lint 系 step の
  Linux 限定化と Windows/macOS への `check-full`/
  `build-full` 追加であり、`test-full`（verify/
  verify-macos 全 OS）・`rt-verify`・`msrv-verify` の
  observability fixture 実行経路は不変。`mise.toml` は
  task 追加のみで既存 task 定義は不変。`Cargo.toml`/
  `Cargo.lock` も diff ゼロ。

## 3. Consumer Gate 割当表

Issue #275・#281 現行正本（2026-11-13 Stage 2/3・Windows
L2/L3 条件付き必須）に基づく割当。`状態 @20d8e7c2` は
監査時点の実行結果。

| Gate | Case 組（#281） | RF 側 Owner | Consumer Owner | 実行経路 | 状態 @`20d8e7c2` |
| --- | --- | --- | --- | --- | --- |
| AL Logging/Privacy/f64 独立 Consumer Gate | OBS-LOG（Logging parity: 既定 OFF/`AL_LOG`/stderr・json/inspect stdout/daily 7 世代/失敗 degrade）・OBS-PRIV（機密漏出）・OBS-AL（f64/NaN/gap/PTS/長尺/Dataset/CLI/Export 精度） | #281（gate 判定・PASS 証跡書式）・#294（candidate tuple 集約・fail-closed summary）・#219（Cross-Repo 運用契約） | AL #127（継続追従 Owner。AL #138 は CLOSED 履歴で再 Open しない） | consumer-verify `verify-audiolens` lanes: `check-ruviform-lock`/`check-full`/`smoke`/`check-cli-headless`/`test-full`/`sync-ui-deps`/`setup-ui`/`check-ui`/`test-ui`/`extra tasks`/GUI-CONTRACT/GUI-SEMANTIC + AL repo 側独立 Oracle（f64/CLI/Job/Dataset/GUI semantic） | `NotRun`（最終 tuple 証拠 E-CI-2 @`3692c6fa` は job-level pass だが stale。AL #127 側の OBS 固有 Oracle 実施記録は consumer repo が正本） |
| SV RT/DAW/GUI 独立 Consumer Gate | OBS-RT（callback noalloc/no block/no unexpected drop）・OBS-SV（Record/Plugin/Project/Undo/Save/RT）・GUI（DAW 画面・利用機能の L2） | 同上（#281/#294/#219） | SV #28（継続追従 Owner。SV #81 は CLOSED 履歴で再 Open しない） | consumer-verify `verify-synvelis` lanes: `check-ruviform-rev`/`check-full`/`test-full`/`test-rt`/`check-headless-deps`/`sync-ui-deps`/`setup-ui`/`check-ui`/`test-ui`/`build-ui`/GUI-CONTRACT/GUI-SEMANTIC/extra + SV repo 側独立 Oracle（Project/PCM/RT/Gateway/Plugin） | `NotRun`（E-CI-2 @`3692c6fa` stale。SV #28 側の OBS 固有 Oracle 実施記録は consumer repo が正本） |
| Windows 利用機能 L2/L3 故障・RT/Privacy Gate | OBS-LOG/OBS-PRIV/OBS-RT のうち Windows で**実際に提供・利用する**機能に限定（Logging/Tracing/Privacy/RT 非干渉・故障後継続） | #281/#294（集約・判定）・#293（Host 統合/API 境界）・#313/#314 系 real-window/real-scenario lane 設計 | AL #127・SV #28（各製品機能の Owner Issue） | 各 Consumer repo の Windows L2/L3 Case（実 Window/実 Plugin/実 Device 結合時）+ RF real-window lanes。headless RT/Privacy は必須だが実 Host 受入の代用にしない | `NotRun`/`Deferred`（利用機能が確定するまで Required にしない。POLICIES: Windows 利用機能のみ Required、macOS/Linux L2/L3 は Deferred） |
| Feature compile matrix（`--no-default-features`・各 feature 単独・full consumer 組合せ） | G-1/G-0 | #281 G0 | — | `mise run check/lint/test-observability`（6 組合せ）+ CI `observability-verify`/`observability-verify-macos`（branch `feat/281-obs-feature-matrix` で追加、§6） | `NotRun` @`20d8e7c2`（監査時点では lane なし — §6 で lane 追加を追記。target-SHA CI 実走は依然 `NotRun`。Required のまま維持。Deferred ではない） |
| Cross-repo tuple 集約 | 全 Case 組の candidate SHA 照合 | #294（tuple/Result/Owner routing）・#219（runbook） | 両 Consumer repo | consumer-verify `summary`（fail-closed: not_run/unsupported を pass にしない）+ Daily/手動 dispatch | `NotRun` @HEAD（E-CI-2 @`3692c6fa` が直近証拠） |

補足:

- AL #138・SV #81 は CLOSED の導入履歴 Issue であり継続受入
  Owner ではない。本台帳・後続 gate で再 Open しない。
- 一方の Consumer の Pass を他方へ転用しない。AL/SV それぞれの
  repo 側 task・fixture・Oracle が受入の正本。
- consumer-verify の job-level `success`/`pass` は個別 OBS
  Case の Pass を意味しない。lane 記録（pass/not_run/
  unsupported 区別）と `consumer-evidence-*.json` artifact が
  正本（POLICIES §3）。

## 4. SHA 証拠引き継ぎ規則と NotRun 棚卸し

### 4.1 引き継ぎ規則（本台帳で適用した判定）

- `git diff 365c74ac..20d8e7c2 -- <paths>` が空の crate に
  ついてのみ、E-CI-1（`365c74ac` の Full CI 成功）の証拠を
  「同一コードへの証拠」として引用する。
- diff 結果（E-DIFF）: `ruviform-observability`・
  `ruviform-rt`・`ruviform-media-core`・`ruviform-audio-core`・
  `ruviform-video-core` = diff ゼロ → OBS-01/02/03/05/07/08
  (rt_timing)/09/10/11 の in-repo fixture 証拠は `365c74ac`
  から引き継ぐ。`ruviform-plugin-host`・`ruviform-plugin-core`
  = diff あり → OBS-04 の `365c74ac` 証拠は stale。
- 対象 Revision `20d8e7c2` 自体の CI/consumer-verify run は
  未発生（E-NONE）のため、HEAD での統合検証は全て `NotRun`
  （Pending ではなく監査時点の事実）。merge 後 SHA の
  Daily/手動 Full CI が統合受入の証拠となる。

### 4.2 未対応 Case 棚卸し（既存 lane/fixture がない、または対象 Revision 未実走）

| 未対応 Case | 要件状態 | Owner | 現行の扱い |
| --- | --- | --- | --- |
| 対象 Revision での CI 実走（verify/rt-verify/msrv-verify/test-full 全 lane） | Required | Daily/手動 Full CI（#294 dispatch 経路） | `NotRun` — E-NONE。次回 daily-ci が `20d8e7c2` 以降の main SHA を対象に dispatch |
| 対象 Revision での consumer-verify tuple 実走 | Required | #294/#219 | `NotRun` — 直近 E-CI-2 @`3692c6fa` は stale |
| OBS-04 plugin-host の HEAD CI 証拠 | Required | Daily/手動 Full CI | `NotRun` — crate diff ありで `365c74ac` 証拠は stale。ローカル E-LOCAL-2 のみ |
| Feature compile matrix（`--no-default-features`・各 feature 単独・full consumer 組合せ） | Required | #281 G0 | `NotRun` — 監査時点では既存 lane なし。§6 で `check/lint/test-observability` + `observability-verify`/`observability-verify-macos` の追加を追記（lane 定義済み・target-SHA CI 未実走） |
| Win/macOS native の feature 付き build/link/test（`logging`/`tracing-export`/`allocation-probe`） | Required（OS-L1: feature 有効時） | #281 G0 + CI lane 補完 | `NotRun` — 監査時点では CI lane なし。§6 で 3 OS lane 追加を追記。Windows ローカル matrix 実行（E-LOCAL-3）は補助証拠であって CI 証拠ではない |
| AL Logging/Privacy/f64 独立 Oracle | Required | AL #127（#281/#294 経由） | `NotRun` — consumer repo 側実施記録が正本 |
| SV RT/DAW/GUI 独立 Oracle | Required | SV #28（#281/#294 経由） | `NotRun` — 同上 |
| Windows 利用機能 L2/L3（故障・RT/Privacy） | Deferred→利用決定時 Required | AL #127・SV #28・RF #293/#313/#314 | `NotRun`/`Deferred` — 利用機能未確定 |
| 実 OS GUI（Observability 購読/表示） | Deferred | RF #293 + AL #127/SV #28 Windows L2 | `NotRun`（GUI-L2、利用要件未発生） |
| 実 Device・実機負荷 RT | Deferred | #281 + device 利用機能 Owner | `NotRun`（EXT-L3、利用要件未発生） |
| 実外部 Provider/Exporter | Deferred | 新規 Issue（利用決定時）+ #281 | `NotRun`/`Unsupported` ではなく Deferred — in-repo 契約のみ検証済み |
| 長時間 Profiler | Deferred | #281 + 新規 Issue（必要時） | `NotRun` — 有界計測のみ |

## 5. 判定メモ

- 本台帳の `✓ @365c74ac` は E-DIFF で crate diff 空を確認した
  範囲の「同一コードへの CI 証拠」であり、対象 Revision
  `20d8e7c2` での実行済みを意味しない。対象 Revision の
  統合検証は merge 後 main SHA の Daily/手動 Full CI・
  consumer-verify の結果が証拠となる。
- ローカル実行（E-LOCAL-1/2）は Windows・dev toolchain での
  補助証拠であり、CI lane の Pass・統合受入の Pass を
  意味しない。`--all-features` 単独実行は feature compile
  matrix（分離組合せ）の代替にもならない。
- `NotRun`/`Fail`/`Unsupported`/`Deferred` を `Pass` に
  置き換えない。Deferred 項目の Owner/Trigger は
  `docs/designs/issue-275-observability-integration-design.md`
  の「Deferred 範囲の Owner/Trigger」節が正本。
- per-module の詳細契約・test 規則は per-issue 正本
  （`docs/designs/issue-2NN-*.md`・`docs/test-specs/
  issue-2NN-*.md`）が所有し、本台帳は索引・照合・状態
  記録のみを所有する。

## 6. 追記: G0 feature matrix lane 追加（Issue #281 slice、2026-11-14）

branch `feat/281-obs-feature-matrix`（PR 未 merge）で G0 の
feature compile matrix lane を新設した。本節は §1〜§5 の
`20d8e7c2` 監査記録を改変せず、lane の現況のみを追記する。

- 追加物: `mise.toml` の `check-observability`/
  `lint-observability`/`test-observability`（default・
  `logging`・`tracing-export`・`allocation-probe`・
  `integration`・`--all-features` の 6 組合せを `&&` 連結）、
  `.github/workflows/ci.yml` の `observability-verify`
  （ubuntu-latest/windows-latest matrix・`fail-fast: false`）と
  `observability-verify-macos`（macos-latest 別 job）。
  両 job は checkout SHA 証跡・`ci-summary` `needs` 登録を
  既存 lane と同一規約で実装し、`ci/summary/summary.mjs` の
  `REQUIRED_JOBS`（15→17）/`REQUIRED_CHECKOUT_LEGS`（19→22）を
  同期更新した。`docs/development-environment.md` の lane
  inventory も更新済み。正本文書:
  `docs/specs|designs|plans|tasks|test-specs|
  impl/ir/issue-281-obs-feature-matrix.md`。
- ローカル実行（E-LOCAL-3）: Windows 11 x64・dev toolchain で
  3 タスク全て exit 0。6 組合せの check/lint/test が Pass。
  これは lane 定義のローカル補助証拠であり、CI lane の Pass・
  統合受入の Pass を意味しない。
- CI 実走: `NotRun`。ci.yml は `workflow_dispatch` 専用のため
  push/PR では起動しない。対象 SHA（merge 後 main）での
  `observability-verify`/`observability-verify-macos` の実走と
  `ci-summary` verdict が G0 の CI 証拠となる。それまでは
  §3「Feature compile matrix」行・§4.2 の 2 行は `NotRun`
  のまま維持する（lane 定義の存在は `Pass` の根拠にしない）。
- 範囲外（本 slice で扱わない）: pairwise 2 feature 組合せ、
  `--no-default-features` 明示（`default = []` で default と
  等価のため省略）、AL #127/SV #28 の独立 Oracle、#294 tuple
  への結果投入、Windows 利用機能 L2/L3、実機・実 Provider。
  これらは §3 の各 Gate 行・§4.2 の棚卸しどおり `NotRun`/
  `Deferred` のまま。

## 7. 追記: Virtual-first Owner/受入整合の再指向（Issue #275 slice、2026-11-15）

branch `scarecrow173/rf275-virtualfirst`（docs-only slice）で、
Issue #275 残受入 item「現行 Virtual-first の Owner/受入整合」
を処理した。本節は §1〜§6 の監査記録を改変せず追記のみとする
（§6 と同一規則）。

### 7.1 対象と方法

- 対象: `docs/designs/issue-275-observability-integration-
  design.md` の「Deferred 範囲の Owner/Trigger」表（実 OS
  GUI・実 Device 行）と「Consumer Gate 割当（要約）」の
  Windows 利用機能 L2/L3 行が、旧方針 `#313/#314 系
  real-window lane` を参照したまま残っていた。
- 方法: `gh issue view` による参照 Issue の実在・状態照合、
  POLICIES.md §2.1（2026-11-15 決定）・Issue #275 本文
  「2026-11-15 Virtual-first正式受入Owner整理」との突合、
  文書差分の追記・参照差し替え。
- 内部 doc chain・検証記録: `evidence/rf275/
  obs-virtualfirst-{spec,design,plan,task,evidence}.md`。

### 7.2 参照 Issue の実在照合結果（`gh issue view`、2026-11-15）

| Issue | 状態 | 役割（Virtual-first 方針での位置づけ） |
| --- | --- | --- |
| RF #627 | CLOSED | 仮想優先の 3 repo 検証契約・POLICIES 整合の設計正本（方針基盤。Issue 状態は closed、POLICIES §2.1 の根拠文書） |
| RF #628 | OPEN | deterministic core — VirtualClock/PCM fixture/MIDI trace/独立 Oracle/run metadata（OS-L1 契約試験基盤） |
| RF #629 | OPEN | Windows 実 OS 仮想 Audio/MIDI Endpoint・Provisioning・本番 API 通過 Gate（EXT-L3 の OS API 経路） |
| RF #630 | OPEN | VST3/CLAP Test Plugin Suite — 実 ABI/State/RT/Native Editor（正規 ABI Test Plugin fixture） |
| RF #631 | OPEN | GPUI 実 Window Scenario Runner・Test GUI Dogfooding・Pixel/Receipt/Evidence（GUI-L2/Native Dock runner） |
| RF #281 | OPEN | OBS-06 Cross-Consumer 互換/RT/精度検証 Gate（継続 Owner・変更なし） |
| RF #294 | OPEN | consumer-verify UI/Golden/RT 横断 Gate（candidate SHA・OS 証拠。継続 Owner・変更なし） |
| RF #313 | CLOSED（2026-11-13） | 旧 real-GUI Smoke/Window Driver lane — Virtual-first 方針で #631 系へ再編されたため参照失効 |
| RF #314 | CLOSED（2026-11-11） | 旧 Semantic/Visual Golden lane — 同上 |
| AL #127 | OPEN | AudioLens 継続追従 Owner（製品機能 Owner・変更なし） |
| SV #28 | OPEN | Synvelis 継続追従 Owner（製品機能 Owner・変更なし） |

### 7.3 充足済み item の照合根拠（本 slice が確認した事実）

- **OBS-01〜11 API/Feature/Owner/OS-L1 fixture matching**:
  §1 照合表・§2 Fixture×lane 証拠行列・§4.2 未対応 Case
  棚卸しで充足済み。本 slice での再照合で変更なし。
- **AL/SV consumer-gate assignment（#281/#294/AL#127/
  SV#28）**: §3 Consumer Gate 割当表で充足済み。AL/SV
  Oracle・Windows L2/L3 の Consumer Owner 委譲は維持。
- **Virtual-first 再指向の内容**: 設計正本の Deferred 表
  実 OS GUI 行は再開 Owner を `RF #293 + #631 + #630 +
  AL#127/SV#28`（方針基盤 #627）へ、実 Device 行を
  `RF #281 + #629 + #628 + device 利用機能 Owner` へ更新。
  Consumer Gate 割当の Windows L2/L3 行は RF 側 Owner を
  `#281・#294・#293・#628〜631 共通 Harness（方針基盤
  #627）`、実行経路を「RF Virtual-first Harness lanes」へ
  更新。dated note（2026-11-15）を両節に追加し、front-
  matter `updated` を 2026-11-15 に更新した。
- **本 slice が変更しないもの**: §3「Windows 利用機能
  L2/L3」行・§4.2 の `RF #293/#313/#314`・「real-window
  lanes」記述は 2026-11-14 監査時点の記録として保持する。
  現行 Owner の正本は本節 §7.2/§7.3 と設計正本の dated
  note であり、台帳 §1〜§6 の書き換えは行わない
  （追記専用規則）。

### 7.4 正直さの記録

- #628〜631 は全て OPEN であり、Harness の実装・lane は
  未完。参照の整合は Owner/Trigger の指し先を現行方針へ
  合わせるものであり、当該 L2/L3 Case の実行済みを
  意味しない。未検証は `NotRun` のまま。
- 物理機材・市販 Plugin の一括 Required 化は課さない
  （POLICIES §2.1）。design-Close と impl 受入は分離し、
  本 slice の merge は Issue #275 全体の完了を宣言しない
  （PR 本文は `Refs #275`）。
- Issue #275 の checkbox 更新は Coordinator 側の
  bookkeeping であり、本 ledger では「充足済みの照合根拠」
  の記録に留める。

## 8. 追記: OBS-06 fixed tuple の case-level 照合（Issue #281 slice、2026-12-09）

branch `wip/281-ledger` で、新しい cross-consumer 実測を行わず、fixed tuple（ruviform `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、audio-lens `7e1203765bd9b2f89760f824176c960dc010795d`、synvelis `64116fc51fb1c9dd386b20c26db961ab2792b5ab`）と既存 CI/evidence を照合した。本節は §1〜§7 の記録を改変せず追記のみとする。case 単位の正本表は `evidence/rf281/obs06-case-ledger-8ed7cd7d.md`、#294 へ渡す記録形式は `docs/designs/issue-281-obs-consumer-oracle-lanes.md` の 2026-12-09 追記にある。

### 8.1 照合した証拠

| evidence source | 対象 | 主な結果 | 扱い |
| --- | --- | --- | --- |
| ruviform exact CI run `47470270457` | ruviform `8ed7cd7d` | observability 3OS、rt-verify、msrv-verify success | Ruviform 共通契約 OS-L1 の fixed tuple 証拠 |
| consumer-verify run `47486605668` | ruviform candidate `8ed7cd7d` + AL `7e120376` / SV `64116fc5` | OBS logging/non-interference headless oracle は AL/SV とも pass | Consumer 別 headless OS-L1 oracle の fixed tuple 証拠 |
| AudioLens exact SHA CI search | audio-lens `7e120376` | `ci-issue-tracker-reconcile` のみ。Full CI run なし | AudioLens exact consumer-local Full CI は `NotRun` |
| Synvelis exact SHA CI run `47486602813` | synvelis `64116fc5` | Full CI success。`verify-macos` と `rt-verify` を含む | Synvelis consumer-local CI の fixed tuple 証拠 |
| current ruviform CI run `48007921414` | ruviform `627b2929406210d21d3c0100b5377cf939f08130` | observability 3OS を含む summary verdict pass | current main reference。fixed tuple verdict へ混ぜない |

### 8.2 case verdict の要約

| 領域 | verdict | 根拠と限定 |
| --- | --- | --- |
| Ruviform 共通契約 OS-L1 feature matrix | Pass | 3OS observability lane success。固定 tuple の ruviform 共通契約に限定し、consumer 製品 Oracle や GUI-L2/EXT-L3 を意味しない |
| RT/MSRV supporting lane | Pass | job-level evidence。個別 test case artifact ではないため fine-grained case ingest には使わない |
| AudioLens OBS logging/non-interference oracle | Pass | headless deterministic lane。GUI-L2/EXT-L3、実 Window、macOS consumer-local CI を意味しない |
| Synvelis OBS logging/non-interference oracle | Pass | 同上 |
| Synvelis exact consumer-local Full CI | Pass | exact SHA `64116fc5` の consumer repo CI。ruviform tuple acceptance 全体ではない |
| AudioLens exact consumer-local Full CI | NotRun | exact SHA に対応する Full CI run が見つからない |
| failure/degradation 独立 oracle 分離 | NotRun | logging test 内で failure/degradation は観測されたが、独立 lane/machine-readable case として分離されていない |
| consumer-side GUI fixture | NotRun | AL/SV とも consumer-verify artifact 上 `not_run` |
| Windows GUI-L2 / EXT-L3 | NotRun | artifact lane は ubuntu headless 等の capability で `unsupported`。この evidence slice で Windows interactive lane は実行していない |
| per-case expected/observed ingest | NotRun | schema v2 field はあるが OBS lane の machine-readable expected/observed/fixture ingest は未接続 |
| formal #294 handoff | NotRun | RF #294 と RF #219 は CLOSED。handoff 形式を docs に用意したが、reopen または successor gate 指定まで formal handoff は完了しない |
| OBS-06 overall acceptance | NotRun | Required の Windows L2/L3、AL exact Full CI、ingest、formal handoff、tuple re-pin が残る |

### 8.3 tuple currency

2026-12-09 時点で fixed tuple は current main から古い。ruviform `8ed7cd7d` は `origin/main` `627b2929` の ancestor で 38 commits behind、audio-lens `7e120376` は main `0dd5d1b4` の ancestor で ahead 16、synvelis `64116fc5` は main `ec6aca34` の ancestor で ahead 87 だった。`crates/ruviform-observability`、`crates/ruviform-rt`、`crates/ruviform-audio-test` は `8ed7cd7d..627b2929` で diff ゼロだが、tuple acceptance は candidate repo/SHA、consumer resolved SHA、run、artifact の同一性を要求するため、current main 受入には re-pin が必要である。本 slice では re-pin しない。

### 8.4 正直さの記録

- 本 slice は evidence/docs のみであり、CI workflow、production code、consumer repo を変更していない。
- Windows GUI-L2/EXT-L3、実 device、real ABI plugin/native dock、外部 provider の evidence は新規取得していない。capability absent の `unsupported` や workflow 未実行の `not_run` を Pass へ置き換えていない。
- current main reference artifact は `evidence/rf281/` に保存したが、fixed tuple の verdict 集計からは分離した。
- この追記は Issue #281 の部分対応であり、Issue close や overall acceptance を意味しない。


## 9. 追記: OBS-06 positive real emitter tuple と immutable reference snapshot（Issue #281 slice、2026-12-10）

branch `wip/281-acceptance-ledger-current` で、新しい cross-consumer 実測を行わず、PR #1250 が保存した positive real emitter evidence（consumer-verify run `48384770194` attempt `1`、ruviform candidate `2cd871a5e17f0728cd93f59050b5d004e91231bf`、audio-lens resolved `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`、synvelis resolved `43684a6c2dcfc398f422b19951338224f0b70a43`、contract `consumer-verify-tuple/v2`）を検証時点の contract と照合した。§8 の旧 fixed tuple（`8ed7cd7d` / AL `7e120376` / SV `64116fc5`）の履歴は書き換えず、本節を別 slice として追記する。

case-level 正本は `evidence/rf281/obs06-case-ledger-2cd871a5.md`、formal handoff payload は `evidence/rf281/obs06-acceptance-handoff-2cd871a5.json`（`handoffCases` 54 rows）、人向け handoff は `evidence/rf281/obs06-acceptance-handoff-2cd871a5.md`、snapshot contract transcript は `evidence/rf281/snapshot-contract-validation-run-48384770194.txt`、final-head verification logs は `evidence/rf281/final-head-validation/` とする。

### 9.1 immutable reference snapshot

mutable な `current` を provenance には使わない。reference snapshot は 2026-12-10T07:00:26Z に観測した exact values であり、後続 main/lock 更新で書き換えない。

| item | exact snapshot value |
| --- | --- |
| ruviform main | `e1fea42ac38632cf3ee6bf7286bbe53fa1f4ffb9` |
| audio-lens main | `209264601e027353fcf3c7684e7a7520996237ab` |
| synvelis main | `72beaecd94ad1a2bfb82fe32721d680b3a15619a` |
| audio-lens Cargo.lock ruviform pin | `f72495a52476ce70d12b40291a17817b1de78215` |
| synvelis Cargo.lock ruviform pin | `f72495a52476ce70d12b40291a17817b1de78215` |
| run lookup completed | 2026-12-10T07:01:45Z |

### 9.2 contract との整合

| 照合 item | result | acceptance effect |
| --- | --- | --- |
| 検証時点 `evidence.mjs` aggregate 再生成 | 保存済み AL/SV consumer evidence から 47 lane rows / 30 obsCases を再生成。`generatedAt` を除く stable content は structured JSON comparison で一致 | positive per-case emitter ingest transport は検証時点 contract でも再読可能 |
| `.github/workflows/consumer-verify.yml` / `ci/consumer-verify/` | candidate `2cd871a5` と snapshot ruviform main `e1fea42a` の間で diff なし。両 consumer lock pin `f72495a5` はこの範囲内 | ingest/emitter contract drift は確認されない |
| relevant crates `ruviform-observability` / `ruviform-rt` / `ruviform-audio-test` | 同じ範囲で diff なし | candidate drift による contract 再解釈は不要 |
| strict ingest / schema / negative control | `mise run test-ci-consumer-verify` が 114/114 pass。malformed JSON、identity mismatch、schema mismatch、duplicate case、unknown field、missing expected、artifact absent no-infer を含む | positive fixture provenance と negative control を混ぜず、negative control は fail-closed 維持 |

### 9.3 fixed tuple の case verdict 要約

| case / lane group | verdict | repo / SHA / OS / run | expected / observed | owner routing / 再検証条件 |
| --- | --- | --- | --- | --- |
| consumer-verify lane rows | 47 rows: AL `Pass 18 / Fail 0 / NotRun 2 / Unsupported 2`、SV `Pass 20 / Fail 0 / NotRun 2 / Unsupported 3` | ruviform `2cd871a5`、AL `3d117baf`、SV `43684a6c`、ubuntu-latest/X64/Ubuntu 26.04.1 LTS、[run 48384770194](https://github.com/scarecrow173/ruviform/actions/runs/48384770194) | lane-level `expected` / `observed` / `fixture_version` は 47 行とも explicit null。stdout や lane outcome から推測しない | case ごとの owner routing は handoff payload と case ledger §8 に転記。tuple 変更時は同 tuple で再 dispatch |
| positive OBS emitter ingest transport | Pass（historical fixed tuple に限定） | 同上 | 30 emitter rows に non-null structured `expected` / `observed`。AL 15 rows は non-null fixture、SV 15 rows は explicit null fixture。14 rows は raw shape が異なるが consumer emitter verdict は全件 `pass` | consumer-verify workflow + `ci/consumer-verify/evidence.mjs`。emitter owner は AL #127 / SV #28。ruviform は consumer oracle verdict を再判定しない |
| formal acceptance overall | NotRun | fixed tuple evidence は reference snapshot の lock pin/main ではない。headless transport Pass は overall acceptance に昇格しない | formal handoff payload に gap rows を保持 | RF #281 gate owner。新しい tuple、exact CI、GUI-L2/EXT-L3、formal handoff の完了後に再評価。Issue #281 は close しない |

### 9.4 tuple currency と snapshot run lookup

fixed tuple は snapshot reference から古い。ruviform `2cd871a5` は両 consumer lock pin `f72495a5` から 11 commits behind、snapshot ruviform main `e1fea42a` から 16 commits behind。AudioLens `3d117baf` は snapshot main `20926460` から 15 commits behind、Synvelis `43684a6c` は snapshot main `72beaecd` から 13 commits behind。旧 tuple の Pass を snapshot reference や後続 main に転用しない。

read-only lookup の結果、ruviform exact candidate と lock pin `f72495a5` には Full CI evidence がなく、snapshot ruviform main `e1fea42a` には Full CI ではない ci-issue-tracker-reconcile run [48463131290](https://github.com/scarecrow173/ruviform/actions/runs/48463131290) があった。AudioLens exact evidence SHA には Full CI run がなく、snapshot main `20926460` には Full CI ではない ci-issue-tracker-reconcile run [48463647415](https://github.com/scarecrow173/audio-lens/actions/runs/48463647415) があった。Synvelis snapshot main `72beaecd` には run がなく、exact evidence SHA `43684a6c` では run [48383058495](https://github.com/scarecrow173/synvelis/actions/runs/48383058495) が completed/failure になり、`verify-macos` / `gw10-verify-macos` / `ui-verify-macos` の cancelled を ci-summary が fail-closed で検出した。これを製品 defect と断定せず、consumer-local exact Full CI acceptance row は `Fail` として SV #28 に route する。AL exact consumer-local Full CI は `NotRun`、ruviform exact 3OS OS-L1 も `NotRun` である。

### 9.5 formal acceptance handoff・verification binding・残件

formal handoff payload は routing input であり、handoff completion ではない。RF #219/#294 は CLOSED の歴史的 owner のままとし、reopen や successor gate の決定を evidence から推測しない。残件は reference-snapshot tuple acceptance、ruviform exact 3OS OS-L1、AL/SV consumer-local exact Full CI、Windows GUI-L2 final、SV real ABI plugin/native dock EXT-L3、virtual OS endpoint EXT-L3、formal acceptance overall である。不足分は `NotRun`、capability absent は `Unsupported`、確認された CI failure は `Fail` の語彙を維持する。

final-head verification は provenance 契約に従い verified subject と evidence commit を分離する。`evidence/rf281/final-head-validation/verification-manifest.json`（schemaVersion 3）が verified subject `29b0567963f6bb12d96f96377454f27a92718b74` / tree `389d51cd5d0db1d09e2c69266999be3fe33a345f` / run `rf281-final-29b05679-20261210T203307Z`、command log、exit code、strict ingest input artifact の SHA-256/git blob SHA、scope-equivalence 規則を保持する。subject→head が verification input に触れないことは `evidence/rf281/verify-provenance.mjs` が再計算し、evidence head への ci.yml dispatch が外部 attestation となる。attestation 専用の commit 連鎖は作らない。前回 binding（`e4a82c8b` / run `rf281-final-e4a82c8b-20261210T104900Z` / CI 48497165341 / evidence head `471a8d28`）は merge による verification-input 変更のため superseded であり、その artifact は履歴として残る。Pass の主語を branch 名や可変 reference ではなく exact commit/tree に固定する。
