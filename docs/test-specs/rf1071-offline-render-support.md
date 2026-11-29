---
id: "TSPEC-QDyOClFY1wwiWZy0cw946w"
type: "test-spec"
status: "proposed"
title: "rf#1071 OfflineRenderSupport scoped attestation foundation test spec"
created: "2026-11-29"
updated: "2026-11-29"
owners: []
relations:
  source:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  changes:
    added:
      - "crates/ruviform-audio-plugin-bridge/tests/offline_attestation.rs"
    modified:
      - "crates/ruviform-audio-plugin-bridge/src/cap.rs"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "docs/test-specs/issue-198-sequential-offline-render.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related: []
  refines: []
  refined-by: []
  derives-from:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  derived-by: []
  verifies:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  verified-by: []
  references: []
  defers:
    - "real ABI harness tests"
    - "positive oracle tests"
    - "L1 execution evidence"
  deferred-by: []
---

# rf#1071 — offline attestation foundation test spec

## 検証原則

この slice の test は structural/plumbing 検証である。mock または Ruviform native fixture を使う negative/projection test を real ABI evidence、positive Verified issuance、L1 execution evidence と混同しない。positive `Verified` 入力が test 内に登場する場合も、投影ロジックを検査する合成 attestationであって、plugin が実際に verified である証拠ではない。

## ケース

### rf1071-t01_no_attestation_is_unknown

- Given: production `PluginHost` + native fixture plugin を activate/start し、`attach` を attestation なしで呼ぶ。
- Then: `PluginNode::offline_support()` は `Unknown`、`offline_attestation()` は `None`。
- Covers: AC2 negative / FR-3。

### rf1071-t02_matching_verified_projection_is_plumbing_only

- Given: attach geometry と一致する synthetic `Verified` attestation。
- When: `attach_with_offline_attestation` を呼ぶ。
- Then: `PluginNode::offline_support()` は `Verified`、attestationが保持される。
- Honesty boundary: この結果は projection plumbing のみ。real ABI execution evidence ではない。
- Covers: AC2 positive projection mechanism（issuance ではない）。

### rf1071-t03_scope_mismatch_never_projects_verified

- Given: live-input presence が attach config と一致しない synthetic `Verified` attestation。
- Then: `PluginNode::offline_support()` は `Unknown`。
- Covers: AC2 scope mismatch negative。

### rf1071-t04_unverified_statuses_never_project_verified

- Given: 同じ scope の `Declared`/`NotRun`/`Unsupported`/`Failed` attestation。
- Then: いずれも `Verified` にならない。`Declared` は `Declared`、それ以外は `Unknown`。
- Covers: AC2 unverified input negative、FR-3。

### rf1071-t05_verified_constructor_requires_scope_and_evidence_shape

- Given: 必須 scope field または positive evidence field が空。
- Then: `OfflineRenderAttestation::verified` は construction error を返す。
- Boundary: 形式検査だけであり、evidence artifact の実在や oracle 実行を保証しない。
- Covers: FR-2 の入口検査。

### rf1071-t06_capability_matrix_offline_dimension_is_independent

- Given: capability matrix の全 backend row。
- Then: `offline_render` は foundation slice 時点で `Unknown`。`state_save_restore = Verified` の row であっても `offline_render = Verified` に自動連動しない。
- Covers: AC3 / FR-5。

### rf1071-t07_production_plugin_node_without_attestation_is_rejected

- Given: attestation なしで attach した production `PluginNode` を含む `PreparedRender`。
- When: authoritative offline capability preflight を検査する。
- Then: `RenderError::Preflight(PreflightError::OfflineUnsupported { support: Unknown, .. })`。
- Covers: AC9 foundation regression / FR-4。

### rf1071-t08_existing_generic_preflight_regression

- Given: 既存 `crates/ruviform-audio/tests/render.rs` の `Unknown`/`Declared` mock processor。
- Then: render preflight が reject し、destination/temp を残さない既存 test が継続する。
- Covers: FR-4 non-regression。本 slice では test 追加不要な既存 coverage。

## residual tests（後続 slice）

以下は本 slice の Pass根拠にしない。

1. real ABI VST3/CLAP test plugin を production scan/load/instantiate/activate/start/attach 経路で使う positive harness。
2. deterministic stateful case の initial state、parameter/event timing、transport position、latency/PDC、tail を含む independent reference oracle。
3. non-default block split/callback chunk equivalence または non-Verified 判定。
4. L1 out-of-process real ABI evidence。
5. verification failure、missing artifact、plugin crash/timeout、scope mismatch の Fail/Unsupported/NotRun 機械可読 evidence matrix。
6. render program digest と attestation scopeの実行時照合。
