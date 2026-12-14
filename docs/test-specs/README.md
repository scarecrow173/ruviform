# Architecture Decision Records

<!-- doc-suite:generated-index -->

Directory: `docs/test-specs`

| ID | Title | Status | File |
| --- | --- | --- | --- |
| TSPEC-034MLRB5YDVNIaDpjhYknO | 規格アダプタ host bridge 契約（descriptor/param 合成・lifecycle 写像・defined rejection・intern-once）テスト仕様 | approved | [adapter-host-bridge-contract-tests.md](./adapter-host-bridge-contract-tests.md) |
| TSPEC-034Kq8IMaEOJAfVjWYgJwq | ruviform-audio-analysis テスト仕様 | approved | [audio-analysis-tests.md](./audio-analysis-tests.md) |
| TSPEC-034JRQpjZtjsWuJOB1WYN0 | 音声エンジン テスト仕様 | draft | [audio-engine-tests.md](./audio-engine-tests.md) |
| TSPEC-034Jeo1j5l7fBhYc8iYsTN | ベンチ・検証タスクと CI スモーク挙動の契約保証 | approved | [bench-tasks-and-ci-smoke.md](./bench-tasks-and-ci-smoke.md) |
| TSPEC-034JOtlBoKc1LUny4Iu67z | chunk timestamp 合成の契約テスト | approved | [chunk-timestamp-contracts.md](./chunk-timestamp-contracts.md) |
| TSPEC-034IdHsItEuo0TZWTPOJUu | ci プロファイルのビルド挙動と成果物分離 | proposed | [ci-profile-build-behavior.md](./ci-profile-build-behavior.md) |
| TSPEC-034LFChh51ZlHnSWXsKqDw | video-proc 色変換・working space カーネル テスト仕様 | approved | [color-working-space-kernel-tests.md](./color-working-space-kernel-tests.md) |
| TSPEC-034KSVh4JNdOEJMzGYbZic | video-proc コンポジット/遷移カーネル テスト仕様 | approved | [composite-transition-kernels-tests.md](./composite-transition-kernels-tests.md) |
| TSPEC-034QdTKuBv9EDEBUuGxUT9 | Consumer 影響判定・証拠テンプレート必須欄（PR/Issue template） | draft | [consumer-pr-issue-template.md](./consumer-pr-issue-template.md) |
| TSPEC-034QdTJK0E2ZE5tkSjRLwr | consumer-verify workflow の gate 意味論（not run≠pass・preflight gating・単一SHA guard・秘密非露出） | draft | [consumer-verify-workflow-gate-not-run-pass-preflight-gating-sha-guard.md](./consumer-verify-workflow-gate-not-run-pass-preflight-gating-sha-guard.md) |
| TSPEC-034JZDNRML000000000005 | denormal flush テスト仕様 | approved | [denormal-flush-tests.md](./denormal-flush-tests.md) |
| TSPEC-034KPgCJjA5nOIvEtscQj8 | ruviform-edit 編集データモデル テスト仕様 | approved | [edit-data-model-tests.md](./edit-data-model-tests.md) |
| TSPEC-034J6OIFK83GJIsST60Jck | 公開 enum 拡張性と時間演算精度の契約保証 | approved | [followup-enum-compat-and-time-arithmetic.md](./followup-enum-compat-and-time-arithmetic.md) |
| TSPEC-034LFCoZvNuuSaGpSTrbp0 | IccTransform ICC 経路 契約テスト仕様 | approved | [icc-transform-contract-tests.md](./icc-transform-contract-tests.md) |
| TSPEC-hCescNtTTgZy1xetgEJlap | IO-06 Gate matrix 実走証拠の記録 | approved | [io-06-gate-run.md](./io-06-gate-run.md) |
| TSPEC-034NOX3x1mfWrROBAq4Wqu | L1 supervisor core tests（Issue #116 — watch/poll state machine・backoff・GaveUp・host binding・checkpoint bound） | approved | [issue-116-supervisor-core-tests.md](./issue-116-supervisor-core-tests.md) |
| TSPEC-034NOXcdTo4m1tfmRleM0V | L1 supervisor E2E tests（Issue #116 — 実子 restart・bundle burst・crash-loop GaveUp・restore 分類・lingering） | approved | [issue-116-supervisor-e2e-tests.md](./issue-116-supervisor-e2e-tests.md) |
| TSPEC-034NlQ8vmaETbrprsDYNkH | L1 bundle Failed 粒度 tests（Issue #117 — child/instance scope 判定表・fan-out・Destroying doorbell） | approved | [issue-117-bundle-failed-granularity-tests.md](./issue-117-bundle-failed-granularity-tests.md) |
| TSPEC-034NXpUzrEtLN4lNJSzI77 | L1 video E2E tests（Issue #118 — video() façade・frame 輸送・param・cross-kind・Dedicated pin） | approved | [issue-118-video-e2e-tests.md](./issue-118-video-e2e-tests.md) |
| TSPEC-034NXpU1IxxAo36yJ3zGbW | L1 video Failed parity tests（Issue #118 — 子スコープ terminal・帰属可能 per-instance・inert・timeout の video 写像） | approved | [issue-118-video-failed-parity-tests.md](./issue-118-video-failed-parity-tests.md) |
| TSPEC-034NXpKKMs4FptRr5mjttQ | L1 wire v3 video codec tests（Issue #118 — video 動詞・Reply・video 型 codec・WIRE_MAX_VIDEO_*・InvalidValue） | approved | [issue-118-wire-v3-codec-tests.md](./issue-118-wire-v3-codec-tests.md) |
| TSPEC-034OpmKTAHuW8dcRI9Rv2Y | L1 audio diagnostics counters（Issue #121 — dropped/passthrough/failed/dropped-results 計数・寿命・RT 制約） | approved | [issue-121-l1-audio-counters-tests.md](./issue-121-l1-audio-counters-tests.md) |
| TSPEC-034OpmMkivhvwJxelIXIxZ | L1 diagnostics retention・diagnostics ID（Issue #121 — bounded retention・登録時採番・found/evicted/not-found・pre-mint phase） | approved | [issue-121-l1-diagnostics-retention-tests.md](./issue-121-l1-diagnostics-retention-tests.md) |
| TSPEC-034OpmNe3vUnEprFdOIHb6 | L1 FailureCause・通知互換（Issue #121 — 7 variant 分類・first-observed・InstanceFailed.cause・wire 不変） | approved | [issue-121-l1-failure-cause-notification-tests.md](./issue-121-l1-failure-cause-notification-tests.md) |
| TSPEC-034OpmNQsPNOBT99IHbrQz | L1 diagnostics parity・無退行（Issue #121 — video parity・supervisor pass-through・L0/wire/supervisor 契約維持） | approved | [issue-121-l1-parity-nonregression-tests.md](./issue-121-l1-parity-nonregression-tests.md) |
| TSPEC-034OpmLKqqBA5YuKQkRrIU | L1 child stderr drain（Issue #121 — piped stderr・64KiB tail ring・snapshot 不変・500ms grace・heir bounded teardown） | approved | [issue-121-l1-stderr-drain-tests.md](./issue-121-l1-stderr-drain-tests.md) |
| TSPEC-034udQraULNWJKR6z8GYjq | Issue #127 Linux 実配布方式 設計文書の検証仕様 — Matrix 完全性・判定語彙・分離・Owner 境界 | proposed | [issue-127-linux-dist-design.md](./issue-127-linux-dist-design.md) |
| TSPEC-034QfbY0KiEUPgYkq50kJl | Issue #189 M3 Rational Beat/PPQN golden + RT tests | approved | [issue-189-m3-rational-beat-ppqn-tests.md](./issue-189-m3-rational-beat-ppqn-tests.md) |
| TSPEC-034Qh4wErTyUiOpAsD | Issue #190 Transport Span Scheduler テスト仕様 | approved | [issue-190-transport-span-scheduler-tests.md](./issue-190-transport-span-scheduler-tests.md) |
| TSPEC-034UC88veX939aXOGHd2sw | Issue #192 Synvelis-driven Target Architecture & Migration — umbrella migration 設計正本 | approved | [issue-192-synvelis-driven-target-architecture-migration.md](./issue-192-synvelis-driven-target-architecture-migration.md) |
| TSPEC-034WYgclyB5Fcmkva75gsf | Issue #192 TA Invariant Map — 対応表・非循環監査の検証規約 | approved | [issue-192-ta-invariant-map.md](./issue-192-ta-invariant-map.md) |
| TSPEC-rlDmQ7Q1AfhkLpv6bGeSoQ | Issue #192 Virtual-first 受入 Owner remap の検証規則 | approved | [issue-192-virtual-first-owner-remap.md](./issue-192-virtual-first-owner-remap.md) |
| TSPEC-034WZ8iKotT2AuzW4LcRZy | Issue #193 Migration Plan Update Snapshot 検証 | approved | [issue-193-migration-plan-update.md](./issue-193-migration-plan-update.md) |
| TSPEC-034XJskrV3geNvwTcsBdsH | Issue #193 Migration M0〜M7 受入表 Virtual-first Owner 対応付けの検証規則 | approved | [issue-193-virtual-first-owner-remap.md](./issue-193-virtual-first-owner-remap.md) |
| TSPEC-034UdQbwnBMc4dBhcTwfxI | Issue #243 GPUI 実窓 lifecycle 実機検証 試験仕様 | implemented | [issue-243-gpui-realwin-windows.md](./issue-243-gpui-realwin-windows.md) |
| TSPEC-034V4sgGc35MAPIRgG7lmm | Issue #243 — Windows 実 OS multiwindow smoke 検証契約 | implemented | [issue-243-windows-multiwindow-smoke.md](./issue-243-windows-multiwindow-smoke.md) |
| TSPEC-034UjQC8AnQxl52Q8wCT6N | Issue #257 Driver-neutral Reusable UI Contract — 蓄積契約の正本統合 | approved | [issue-257-driver-neutral-ui-contract.md](./issue-257-driver-neutral-ui-contract.md) |
| TSPEC-034XzvJurlMbzQjoWxrwvu | GPUI Native First採用Gate verdict評価検証（Issue #262） | proposed | [issue-262-gpui-verdict.md](./issue-262-gpui-verdict.md) |
| TSPEC-Zub5EkBZ2Fg4lBUvyXezm4 | Issue #275 OBS-01〜11 Owner/API/Feature Matrix 対応付けの検証規則 | approved | [issue-275-obs-owner-map.md](./issue-275-obs-owner-map.md) |
| TSPEC-034JfAS5pKzR24eQWPln8d | Issue #28 UI PoC 検証仕様 | approved | [issue-28-ui-poc.md](./issue-28-ui-poc.md) |
| TSPEC-034UyJjriooXu9EsvaMpgj | Issue #284 IO-02 Structured Formats — Serde境界・Format別契約・Consumer利用面・証拠項目対応 設計 | approved | [issue-284-io-02-structured-formats-serde-boundary.md](./issue-284-io-02-structured-formats-serde-boundary.md) |
| TSPEC-ZpVwcAYhu5UaIR5HfPUNAb | Issue #285 IO-03 Compression — Serde境界・Format/Version契約・Consumer利用面・証拠項目対応 設計 | approved | [issue-285-io-03-compression-serde-boundary.md](./issue-285-io-03-compression-serde-boundary.md) |
| TSPEC-034UAuXWuQzQh1Tt9WnR1N | Issue #286 IO-04 ZIP/TAR Archive — Entry API・安全な展開・終了/公開契約 設計 | approved | [issue-286-io-04-zip-tar-archive.md](./issue-286-io-04-zip-tar-archive.md) |
| TSPEC-034UtKOMzAChsfMRSOpIdg | Issue #288 IO-06 Cross-Consumer/OS-FS/Security/性能/互換性 Gate 設計 | approved | [issue-288-io-06-cross-consumer-os-fs-security-gate.md](./issue-288-io-06-cross-consumer-os-fs-security-gate.md) |
| TSPEC-034UnxESRAtEpUTP5RInqW | Issue #291 OBS-09 Diagnostics/Evidence/Finding/Health/Report 試験仕様 | approved | [issue-291-observability-diagnostics-tests.md](./issue-291-observability-diagnostics-tests.md) |
| TSPEC-a7qCcQ6m0LyKTiq4IswgJo | Issue #292 OBS-10 Debug Inspection/Invariant/Session/Report 試験仕様 | approved | [issue-292-observability-debug-inspection-tests.md](./issue-292-observability-debug-inspection-tests.md) |
| TSPEC-0kY8BSgqOCJHezrud22f3h | Issue #305 Media I/O StagedFile 移行 テスト仕様 | approved | [issue-305-media-io-staged-file-cutover.md](./issue-305-media-io-staged-file-cutover.md) |
| TSPEC-034WXOTmrti91Jpbt5kIxV | Issue #306 G07/G08 fault seam・corpus replay テスト仕様 | approved | [issue-306-fault-seam-fuzz.md](./issue-306-fault-seam-fuzz.md) |
| TSPEC-rviIWrpuHyJUT11Wykzopn | Issue #306 汎用 I/O 合成 E2E テスト仕様 | approved | [issue-306-io-composition-e2e.md](./issue-306-io-composition-e2e.md) |
| TSPEC-nB3vC7xZ0qW5eR8tY1uI4o | Issue #306 IO E2E — OS-L1 CI 証拠と Case 補完 試験仕様 | approved | [issue-306-io-e2e-cases.md](./issue-306-io-e2e-cases.md) |
| TSPEC-034UtBs1z6PAEjR3T4EiV2 | Issue #306 IO E2E slice 2 テスト仕様 | approved | [issue-306-io-e2e-fault-fuzz.md](./issue-306-io-e2e-fault-fuzz.md) |
| TSPEC-7h5x0wTVw48oHC6pAm1VId | Issue #306 IO E2E slice 3 テスト仕様 | approved | [issue-306-io-msrv-dag-rt-audit.md](./issue-306-io-msrv-dag-rt-audit.md) |
| TSPEC-034Uja9CLADV2KHCRHEtFS | Issue #309 — Probe時間整列・欠落比較の検証契約 | approved | [issue-309-probe-time-alignment.md](./issue-309-probe-time-alignment.md) |
| TSPEC-034Rp62M5XwHUCClhVcEPk | Issue #310 Browser GUI Test Harness 検証仕様 | approved | [issue-310-browser-gui-test-harness.md](./issue-310-browser-gui-test-harness.md) |
| TSPEC-e0XfO8Zf3a26iGOk1UyquR | Issue #311 RF-GT-02 test specification — fixture conformance・record/replay determinism・fault matrix | approved | [issue-311-ipc-conformance-replay.md](./issue-311-ipc-conformance-replay.md) |
| TSPEC-034S312gtUiTestTspFF66 | Issue #312 ruviform-ui-test — lifecycle/control/fixture/clock/observation/fail-closed test specification | approved | [issue-312-test-gui-host-lifecycle.md](./issue-312-test-gui-host-lifecycle.md) |
| TSPEC-34VOSINPDRV4REAL0SIN4 | Issue #313 — `RealOsPointerOrKeyboard` capability 検証契約 | approved | [issue-313-real-os-input-driver.md](./issue-313-real-os-input-driver.md) |
| TSPEC-nB4WC4Q4CYMJmm6HVksOwr | Issue #326 ci.yml dispatch 専用化 test specification — trigger 非存在契約・dispatch 契約維持・PR 起動ゼロ実証 | approved | [issue-326-ci-manual-only.md](./issue-326-ci-manual-only.md) |
| TSPEC-oHAlZzKO4OjFLCg0SpIiws | Issue #328 テスト仕様 — CI concurrency の不変条件と証拠 | approved | [issue-328-ci-pr-concurrency.md](./issue-328-ci-pr-concurrency.md) |
| TSPEC-8FPRKgybhQfr9n7cWGNJoz | Issue #329 テスト仕様 — sccache 導入の不変条件・ケース・証拠 | approved | [issue-329-sccache-compile-cache.md](./issue-329-sccache-compile-cache.md) |
| TSPEC-034RBIMbJjTnaygGjWGrGx | Issue #330 CI-OPT-03 test specification — install 重複排除・dist 依存順・互換性 | approved | [issue-330-ui-npm-ci-dedup.md](./issue-330-ui-npm-ci-dedup.md) |
| TSPEC-034RJ01zO4VjU2gWOLQXgi | Issue #331 テスト仕様 — check/ci 統合の不変条件・注入実験・実測 | approved | [issue-331-check-clippy-test-dedup.md](./issue-331-check-clippy-test-dedup.md) |
| TSPEC-EXjezAr9qVRhcJq18LPw8U | Issue #332 CI-OPT-05 test specification — browser cache・fallback・分離計測 | approved | [issue-332-playwright-browser-cache.md](./issue-332-playwright-browser-cache.md) |
| TSPEC-zbT71fmv3NCZBzB3xof25n | Issue #333 CI-OPT-06 test specification — classifier 分類契約・gate 判定規則 | approved | [issue-333-impact-based-ci.md](./issue-333-impact-based-ci.md) |
| TSPEC-7kQ2mWcR9dLx4VfT1hZa8N | Issue #385 — DTCG 解釈器・ResolvedTheme の golden / 分類エラー検証契約 | approved | [issue-385-dtcg-resolved-theme.md](./issue-385-dtcg-resolved-theme.md) |
| TESTSPEC-npkv0TXtBSoMiqPQl8ClVv | Issue #386 Driver-neutral GUI Host 接続試験仕様 | proposed | [issue-386-driver-neutral-gui-host.md](./issue-386-driver-neutral-gui-host.md) |
| TESTSPEC-034T6RWTu4Bx7Ng3hV0dK2 | Issue #387 Component/View + Headless Behavior + GPUI Renderer 試験仕様 | proposed | [issue-387-component-renderer.md](./issue-387-component-renderer.md) |
| TSPEC-0f0PqMFNljVvAz5wOtJEQu | Issue #388/#389 Native Dock 契約テスト仕様（slot/lease/session の headless 検証 + L0-L1 写像） | approved | [issue-388-389-native-dock-contract.md](./issue-388-389-native-dock-contract.md) |
| TSPEC-rf388DockLayoutPoc01 | Issue #388 GPUI Panel/Tab レイアウト内 Editor 埋め込みの実機テスト仕様（Windows / VST3 / L0） | approved | [issue-388-native-dock-layout-poc.md](./issue-388-native-dock-layout-poc.md) |
| TSPEC-034XAY5OnZ3JrUirJ49Rqh | Issue #389 CLAP/L0 実外部 Editor attach テスト仕様（adapter headless 契約 + 実 binary manual lane） | approved | [issue-389-clap-l0-editor-attach.md](./issue-389-clap-l0-editor-attach.md) |
| TSPEC-034YtAq6r0vJ8IFSxWqurc | Issue #389 editor-session real-session-terminate テスト仕様 | approved | [issue-389-editor-session.md](./issue-389-editor-session.md) |
| TSPEC-rf389-real-session-lifecycle-01 | Issue #389 real session lifecycle remainder テスト仕様 | approved | [issue-389-real-session-lifecycle.md](./issue-389-real-session-lifecycle.md) |
| TSPEC-034UnAjuxNxMXzDMasVYeO | Issue #389 Plugin Editor Session hardening テスト仕様（fake-clock timeout・degrade・GraphicsLost contract） | approved | [issue-389-session-hardening.md](./issue-389-session-hardening.md) |
| TESTSPEC-bnIEkLgoxp7oIJxODUlJnj | Issue #389 VST3/L0 実外部 Editor attach テスト仕様（adapter headless 契約 + 実 binary manual lane） | approved | [issue-389-vst3-l0-editor-attach.md](./issue-389-vst3-l0-editor-attach.md) |
| TSPEC-034TaI7Luee0T88mH1IYv2 | Issue #390 Driver Boundary/Lab 検証 | draft | [issue-390-driver-boundary-lab.md](./issue-390-driver-boundary-lab.md) |
| TSPEC-034UmKFzwIT1TdxeUWwDrp | Issue #410 — view command ledger retention & correlation guarantees | approved | [issue-410-view-command-ledger-retention-correlation-guarantees.md](./issue-410-view-command-ledger-retention-correlation-guarantees.md) |
| TSPEC-CeWNpGq9NFmtzCCp3dkysw | Issue #411 — cargo_metadata MSRV 修復の検証契約 | approved | [issue-411-msrv-cargo-metadata-pin.md](./issue-411-msrv-cargo-metadata-pin.md) |
| TSPEC-034XPQypgsINSAsr2QivQO | Issue #419 後継ADR verdict逆反映 検証（docs-only slice） | proposed | [issue-419-adr-backreflection.md](./issue-419-adr-backreflection.md) |
| TSPEC-Vm4QrJc7LsBk2NwYg9DeHa | Issue #429 — Consumer 観測 seam の検証契約 | proposed | [issue-429-consumer-observation-seam.md](./issue-429-consumer-observation-seam.md) |
| TSPEC-034UcapDuO3SYzYw2r2tHz | Issue #464 — Consumer-neutral GUI Scenario Contract | approved | [issue-464-consumer-neutral-gui-scenario-contract.md](./issue-464-consumer-neutral-gui-scenario-contract.md) |
| TSPEC-034UewQGei6BGVolWZlKjI | Issue #478 Fader/Knob 縦寸法契約の検証 | approved | [issue-478-fader-knob-height-contract.md](./issue-478-fader-knob-height-contract.md) |
| TSPEC-034WZEsNYIpYAIB3snCErj | Issue #532 DComp 監査文書チェーン検証 | approved | [issue-532-dcomp-audit.md](./issue-532-dcomp-audit.md) |
| TSPEC-034XB25A57vEBAhqcyKdIM | Issue #532 GPUI DComp public-surface 監査 検証仕様 | approved | [issue-532-gpui-dcomp-surface.md](./issue-532-gpui-dcomp-surface.md) |
| TSPEC-cFTjIZpnYGLaA5BcC74ahh | Consumer-neutral Workflow/CLI orchestration契約検証（Issue #553 RF-AUTX-01） | proposed | [issue-553-workflow-orchestration.md](./issue-553-workflow-orchestration.md) |
| TSPEC-034XecRP3Wpuq0BscTS283 | Multi-backend Script/Analyzer契約検証（Issue #558 RF-SCRIPT-00） | proposed | [issue-558-script-contract.md](./issue-558-script-contract.md) |
| TSPEC-034XeilXUvNJ8cB4hX1e45 | Issue #562 — Alternate Evaluation Context headless PoC テスト仕様 | approved | [issue-562-cb-poc.md](./issue-562-cb-poc.md) |
| TSPEC-034Wv7Ke6jN2sUWj85BnMi | Issue #583 テスト仕様 — mise install 回帰・preflight 成功・検証意図の維持 | approved | [issue-583-consumer-verify-mise.md](./issue-583-consumer-verify-mise.md) |
| TSPEC-qGTnI0yoN6l104dWZX2Oqx | Issue #586 テスト仕様 — index 生成可能性・front matter 不変性・audit 非回帰 | approved | [issue-586-impl-index-generation.md](./issue-586-impl-index-generation.md) |
| TSPEC-034WuVVSQeKKcnzXki6miZ | Issue #590 テスト仕様 — missing-section 0・本文品質・front matter/filename 不変・audit 非回帰 | approved | [issue-590-ir-missing-sections.md](./issue-590-ir-missing-sections.md) |
| TSPEC-034XAEUQyTZ4N0vdNcRAlI | Issue #627 仮想優先検証契約のテスト仕様 | approved | [issue-627-virtual-first-verification-contract.md](./issue-627-virtual-first-verification-contract.md) |
| TESTSPEC-RF628sBscripted0005 | Issue #628 テスト仕様 — scripted port-trait backend | approved | [issue-628-scripted-backend.md](./issue-628-scripted-backend.md) |
| TSPEC-byCAXVcNUJp9U972Dd16XL | Issue #629 provisioning runbook test spec | approved | [issue-629-provisioning-runbook.md](./issue-629-provisioning-runbook.md) |
| TSPEC-034YnAGpr2IBccDJo26Mx9 | Issue #629 virtual endpoint lane registration test spec | approved | [issue-629-virtual-endpoint-lane.md](./issue-629-virtual-endpoint-lane.md) |
| TSPEC-034XCdLA9CKhCyJHi0wtK9 | Issue #629 virtual endpoint probe test spec | approved | [issue-629-virtual-endpoint-survey.md](./issue-629-virtual-endpoint-survey.md) |
| TSPEC-034XVt9RlIlSHn2EWXDisA | Issue #630 L1 runner — テスト仕様 | approved | [issue-630-l1-runner.md](./issue-630-l1-runner.md) |
| TSPEC-1jGomS13d3GgO1MNrOleAi | Issue #630 test_fault slice — test specification | approved | [issue-630-test-fault.md](./issue-630-test-fault.md) |
| TSPEC-630acInventory06 | Issue #630 umbrella AC disposition census — AC×証拠 突合 test spec | approved | [issue-630-ac-inventory.md](./issue-630-ac-inventory.md) |
| TSPEC-631acInventory06 | Issue #631 umbrella AC disposition census — AC×証拠 突合 test spec | approved | [issue-631-ac-inventory.md](./issue-631-ac-inventory.md) |
| TSPEC-8ba0217gpp3jck5Mf0Pw1y | Issue #650 bench-smoke lane coverage テスト仕様 | approved | [issue-650-bench-smoke-coverage.md](./issue-650-bench-smoke-coverage.md) |
| TSPEC-zDBgJ4WsZM8yS7zwjSIrwW | Issue #716 runtime ScriptBackend — テスト仕様 | approved | [issue-716-runtime-backend.md](./issue-716-runtime-backend.md) |
| TSPEC-034YYs26BK9ql96HKlJEJQ | Issue #721 post-seal temp 境界・bench-smoke 配線 テスト仕様 | approved | [issue-721-post-seal-temp.md](./issue-721-post-seal-temp.md) |
| TSPEC-034Z0uy4qJcLIsiQTm3jM5 | Issue #727 bounded 非 RT job executor 責務判断・API 契約 テスト仕様 | approved | [issue-727-job-executor.md](./issue-727-job-executor.md) |
| TSPEC-034Z78HXuZljkt8u95PZgA | Issue #744 JobExecutor 実装 テスト仕様 | approved | [issue-744-job-executor.md](./issue-744-job-executor.md) |
| TSPEC-034kf807dspFrozenBenchG4te | Issue #807 frozen DSP SIMD ベンチと ratio regression gate の契約 | approved | [issue-807-frozen-dsp-bench.md](./issue-807-frozen-dsp-bench.md) |
| TSPEC-034kf807e2ePipelineBenchG4te | Issue #807 frozen E2E pipeline ベンチと normalized-wall / digest regression gate の契約 | approved | [issue-807-e2e-pipeline-bench.md](./issue-807-e2e-pipeline-bench.md) |
| TSPEC-034MLRCbJ8DILg5vtGVsQB | 実プラグイン L1 opt-in lane（mise task・`#[ignore]` ゲート・fixture 欠落 fail・CI `l1-real-verify` job）テスト仕様 | approved | [l1-real-plugin-lane-tests.md](./l1-real-plugin-lane-tests.md) |
| TSPEC-034X9FNp2hKXlrw3sQ5AOt | Linux 配布設計（CI 照合確定版）の検証 | proposed | [linux-distribution.md](./linux-distribution.md) |
| TSPEC-034IdHmKPCUPXNnJh1Y7f7 | lockfile による再現セットアップ | proposed | [lockfile-reproducible-setup.md](./lockfile-reproducible-setup.md) |
| TSPEC-034IdHt7P0ega4N0bbNANg | 手動ディスパッチ専用の CI ワークフロー | proposed | [manual-ci-workflow.md](./manual-ci-workflow.md) |
| TSPEC-034J5K0lC6EBv1PrsliYd2 | メディアデータモデル API の契約保証 | approved | [media-data-model-api.md](./media-data-model-api.md) |
| TSPEC-034Jg7SJdGz3QogvORe8QT | メディア I/O 抽象境界とバックエンド PoC の契約保証 | approved | [media-io-abstraction-and-backend-poc.md](./media-io-abstraction-and-backend-poc.md) |
| TSPEC-034IdHshzpNiPTqyyvwL6J | mise タスクによるローカル・CI 共通検証 | proposed | [mise-verification-tasks.md](./mise-verification-tasks.md) |
| TSPEC-034KoNprsmdPREx6TtcMB6 | 音楽時間モデル（media-core::music）テスト仕様 | approved | [music-time-media-core-tests.md](./music-time-media-core-tests.md) |
| TSPEC-034KpKr9gVqJJNxYSJVaQF | 音楽時間 ABI 拡張テスト仕様 | approved | [musical-transport-abi-tests.md](./musical-transport-abi-tests.md) |
| TSPEC-034JRcGrYYZnirStTwM7Z9 | オフライン実行ドライバ テスト仕様 | draft | [offline-execution-driver-tests.md](./offline-execution-driver-tests.md) |
| TSPEC-034L6w60ZWfGC89xBPgw4L | OFX Host Native Contract Tests | proposed | [ofx-host-native-contract-tests.md](./ofx-host-native-contract-tests.md) |
| TSPEC-034MrsawZsMkT7wzC5cbuK | plugin endpoint 契約（prepare/bounds・Shared セル・arm 経路・leg 返却・Send 証拠）テスト仕様 | approved | [plugin-endpoint-contract-tests.md](./plugin-endpoint-contract-tests.md) |
| TSPEC-034Jg6YSP6CLjJHnFGG5oL | プラグイン基盤 API の契約保証 | approved | [plugin-foundation.md](./plugin-foundation.md) |
| TSPEC-034MrshMb3JSLSRiyAbWcK | plugin グラフ E2E（L0/L1 endpoint → FnMut AudioNode → pull グラフ → mock device）テスト仕様 | approved | [plugin-graph-e2e-tests.md](./plugin-graph-e2e-tests.md) |
| TSPEC-034JZPGUI0000000000004 | プラグイン GUI PoC 判定規則 | approved | [plugin-gui-poc.md](./plugin-gui-poc.md) |
| TSPEC-5ibPChaXqhbfYjL713aqKw | plugin-host L0 テスト仕様 | approved | [plugin-host-l0-tests.md](./plugin-host-l0-tests.md) |
| TSPEC-034LNXHpBkMIVTg6nAQUVh | plugin L1 プロキシ契約（コマンド parity・クラッシュ Failed・pass-through・RT 脚）テスト仕様 | approved | [plugin-l1-proxy-contract-tests.md](./plugin-l1-proxy-contract-tests.md) |
| TSPEC-034LNXHUv8qjXSdWNUU2Ps | plugin L1 runner（ruviform-plugin-export）E2E テスト仕様 | approved | [plugin-l1-runner-e2e-tests.md](./plugin-l1-runner-e2e-tests.md) |
| TSPEC-034LNXxXa2vencBWSvgemD | plugin L1 ワイヤ codec・ライフサイクル Failed 拡張 テスト仕様 | approved | [plugin-l1-wire-codec-tests.md](./plugin-l1-wire-codec-tests.md) |
| TSPEC-034Mrsijk0b3tEOMrMG0MN | plugin/audio RT 契約 + 退役（assert_no_alloc・arm_apply・leg 返却・plan 退役 drain）テスト仕様 | approved | [plugin-rt-retirement-tests.md](./plugin-rt-retirement-tests.md) |
| TSPEC-034MLRBDZVBiSYnXZ5dTrr | 実規格アダプタ L1 E2E（spawn/handshake/lifecycle/shm block/state defined 応答/destroy + 異常系継承）テスト仕様 | approved | [real-adapter-l1-e2e-tests.md](./real-adapter-l1-e2e-tests.md) |
| TSPEC-wJA20tmm9AN7JyNH6uMDQ6 | ruviform-io-file Rooted Read Capability テスト仕様 | approved | [rooted-read-capability.md](./rooted-read-capability.md) |
| TSPEC-034KV6hs4k3mZ6jVBgDaKf | RT 観測コスト計測 PoC ハーネスの計測保証 | approved | [rt-observability-poc-tests.md](./rt-observability-poc-tests.md) |
| TSPEC-034JP1iphLdAZkyRbPkol1 | RT 検証レーン契約 | approved | [rt-verification-contracts.md](./rt-verification-contracts.md) |
| TSPEC-Sn3LD1xCxNBxTN3FHLJUFa | ruviform-dsp テスト仕様 | approved | [ruviform-dsp-tests.md](./ruviform-dsp-tests.md) |
| TSPEC-034JQFftbYwM1JhPvmCvI1 | SIMD dispatch 層の等価性・RT 検証 | approved | [simd-dispatch-layer-tests.md](./simd-dispatch-layer-tests.md) |
| TSPEC-034JenWCuRngWvxWm00Ls3 | SIMD 等価性 matrix の契約保証 | approved | [simd-equivalence-matrix-contract.md](./simd-equivalence-matrix-contract.md) |
| TSPEC-034JNskaqcN34Ki4layRNK | FrameRate 型・Timecode シグネチャ・時間変換精度の契約保証 | approved | [time-type-extension-contracts.md](./time-type-extension-contracts.md) |
| TSPEC-034JZVID00000000000050 | 動画エンジン テスト仕様 | approved | [video-engine-tests.md](./video-engine-tests.md) |
| TSPEC-034JcCwISRw7E9Q8XoNvD8 | 動画基盤 API の契約保証（所有権・RT・色変換カーネル） | approved | [video-foundation-api.md](./video-foundation-api.md) |
| TSPEC-034L6w5zHELr4fPxPNpBsk | Video Plugin Plain Contract Tests | proposed | [video-plugin-plain-contract-tests.md](./video-plugin-plain-contract-tests.md) |
| TSPEC-42XLbuUif4jmek9sQGVA3S | ViewLink authoritative generation テスト仕様 | approved | [viewlink-authoritative-generation-tests.md](./viewlink-authoritative-generation-tests.md) |
| TSPEC-Wm6ujGxaqkur53e1zm0Xak | Issue #465 WebView 移行台帳現行化 — 分類検証契約 | approved | [wv-removal-inventory.md](./wv-removal-inventory.md) |
| TSPEC-630consumerOracle01 | Issue #630 AC7 consumer-oracle slice — test specification | approved | [issue-630-consumer-oracle.md](./issue-630-consumer-oracle.md) |
| TSPEC-034ZaaBandEscapeProbe01 | Issue #532 band-escape probe test spec | approved | [issue-532-band-escape.md](./issue-532-band-escape.md) |
| TSPEC-034ZaaChildInventory01 | Issue #532 child-inventory probe — test spec | approved | [issue-532-child-inventory.md](./issue-532-child-inventory.md) |

| TSPEC-QDyOClFY1wwiWZy0cw946w | rf#1071 OfflineRenderSupport scoped attestation foundation test spec | proposed | [rf1071-offline-render-support.md](./rf1071-offline-render-support.md) |
| TSPEC-rf1072coordinatedcapture | rf#1072 coordinated state capture agreement foundation test spec | proposed | [rf1072-coordinated-state-capture.md](./rf1072-coordinated-state-capture.md) |
| TSPEC-Rf1113WmsAppLocal01 | WMS app-local probe の検証仕様 | proposed | [issue-1113-wms-applocal-probe.md](./issue-1113-wms-applocal-probe.md) |

| TSPEC-Rf1118CloseoutReassessment01 | rf#1118 closeout evidence reassessment テスト仕様 | proposed | [rf1118-closeout-reassessment.md](./rf1118-closeout-reassessment.md) |
| TSPEC-Rf1118CloseoutReassessment02 | rf#1118 closeout 再評価 2 の検証仕様 | proposed | [rf1118-closeout-reassessment-2.md](./rf1118-closeout-reassessment-2.md) |
| TSPEC-Rf1118CloseoutReassessment03 | rf#1118 closeout 再評価 3 テスト仕様 | proposed | [rf1118-closeout-reassessment-3.md](./rf1118-closeout-reassessment-3.md) |
| TSPEC-Rf1034CloseoutReassessment01 | rf#1034 closeout evidence reassessment テスト仕様 | proposed | [rf1034-closeout-reassessment.md](./rf1034-closeout-reassessment.md) |
| TSPEC-Rf1118RemovalPositivePath01 | rf#1118 removal positive path harness テスト仕様 | proposed | [rf1118-removal-positive-path.md](./rf1118-removal-positive-path.md) |
| TSPEC-RqP6mKiHI5UyCsGe2ERMAA | rf#1206 frame-indexed PCM v1 impl-s0 fail-closed scaffold テスト仕様 | proposed | [rf1206-frame-indexed-pcm.md](./rf1206-frame-indexed-pcm.md) |
| TSPEC-rf1217-dynamic-transport-oracle | rf#1217 dynamic interior scheduled transport oracle テスト仕様 | proposed | [rf1217-dynamic-transport-oracle.md](./rf1217-dynamic-transport-oracle.md) |

## Settled <!-- doc-suite:settled-index -->

| ID | Title | Status | File |
| --- | --- | --- | --- |
| TSPEC-034WvK9mNqR2sTxYcAbEfG | consumer-impact-check workflow の PR 分類機械検査（記入検査・unknown 解消先・draft 除外） | superseded | [consumer-impact-check-pr-classification.md](./consumer-impact-check-pr-classification.md) |
| TSPEC-034ZbbClipPart000001 | Issue #839 GPUI fork clip-partition fix — test spec | approved | [issue-839-gpui-dcomp.md](./issue-839-gpui-dcomp.md) |
| TSPEC-034ZccDcompResidual01 | Issue #532 DComp residual — pinned-dep verdict 集合と AC 各行の突合 | approved | [issue-532-dcomp-residual.md](./issue-532-dcomp-residual.md) |
| TSPEC-034ZccDcompBandEsc01 | Issue #532 dcomp-band-escape — residual class 確定記録（WS_EX_LAYERED 適用不能の確定診断） | approved | [issue-532-dcomp-band-escape.md](./issue-532-dcomp-band-escape.md) |
| TSPEC-034ZccDcompChildInv01 | Issue #532 dcomp-child-inventory — residual class 確定記録（WS_EX_LAYERED 適用不能の確定診断） | approved | [issue-532-dcomp-child-inventory.md](./issue-532-dcomp-child-inventory.md) |
| TSPEC-rf388-virtual-first-ac-01 | Issue #388 Virtual-first AC 照合 — canonical real-dock verdict 集合と AC 各行の突合 | approved | [issue-388-virtual-first-ac.md](./issue-388-virtual-first-ac.md) |
| TSPEC-Rf1040Musical01 | Issue #1040 musical transport handoff — test specification | approved | [issue-1040-musical-transport-handoff.md](./issue-1040-musical-transport-handoff.md) |
| TSPEC-281OBS006 | Issue #281 OBS consumer oracle lanes — test specification | approved | [issue-281-obs-consumer-oracle-lanes.md](./issue-281-obs-consumer-oracle-lanes.md) |
| TSPEC-rf1090postattachparam | rf#1090 post-attach parameter re-enumeration/removal host contract test spec | proposed | [rf1090-postattach-param-contract.md](./rf1090-postattach-param-contract.md) |
| TSPEC-Rf1118AdapterChunkAttribution01 | rf#1118 adapter chunk timestamp attribution テスト仕様 | proposed | [rf1118-adapter-chunk-attribution.md](./rf1118-adapter-chunk-attribution.md) |
| TSPEC-Rf1118CloseoutEvaluation01 | rf#1118 closeout evidence evaluation テスト仕様 | proposed | [rf1118-closeout-evaluation.md](./rf1118-closeout-evaluation.md) |
