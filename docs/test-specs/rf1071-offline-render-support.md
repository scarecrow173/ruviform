---
id: "TSPEC-QDyOClFY1wwiWZy0cw946w"
type: "test-spec"
status: "proposed"
title: "rf#1071 OfflineRenderSupport scoped attestation and offline verification test spec"
created: "2026-11-29"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  changes:
    added:
      - "crates/ruviform-audio-plugin-bridge/tests/offline_attestation.rs"
      - "crates/ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs"
      - "crates/ruviform-plugin-test-clap/tests/l1_offline_render_test_plugin_e2e.rs"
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
    - "sub-max_frames split positive equivalence"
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

1. sub-`max_frames` split positive equivalence。


## AC4-7 execution cases（implemented）

### rf1071-t09_real_abi_l1_offline_baseline_vst3_clap

- Given: real ABI `test_stateful` cdylibと L1 runner、48 kHz stereo、activation/callback 8192 frames、lookahead 64、range `0..4096`、tail 4096、live inputなし。
- When: provisional measurement renderを実行し、一致時だけ final attestationで fresh confirmation renderを実行する。
- Then: 両 ABIとも stable Activated boundaryの Agreed capture由来 initial state/plain gain 1.0、gain events、transport position、latency/PDC、tailを含む independent oracleと bit-exact一致し、`passthrough_submits == lookahead_blocks`、`dropped_submits/results_failed/results_dropped == 0`。confirmationのみ `verified_issued=true`。
- Covers: AC4/AC5/AC7/FR-7/FR-8/FR-9。

### rf1071-t10_callback_chunk_128_probe_not_promoted

- Given: baselineと同一 input/event/state scope、callback chunk 128。
- When: production renderを実行する。
- Then: bit-exact不変でなければ outcome は `Fail`、`verified_issued=false`。本測定では oracle mismatchと L1 drop/pass-through anomalyがあり、sub-max split scopeは Verifiedにしない。
- Covers: AC6/FR-10。

### rf1071-t11_l1_capability_matrix_scoped_update

- Given: 両 ABIの baseline confirmation pass。
- Then: `Backend::L1.offline_render=Verified` の notesに scopeと non-invariant split境界を記録し、`Backend::Clap`/`Backend::Vst3`/`Backend::L0` は Unknownのまま。
- Covers: AC7/FR-11。


## AC8 execution cases（implemented）

### rf1071-t12_missing_artifact_validation_is_fail_not_skip

- Given: canonical fixture/runnerを削除しない non-destructive probeとして、実 laneと同じ required-artifact validation境界へ存在しない temp pathを入力する。
- Then: 両ABIの `missing_required_fixture_validation` outcomeが `Fail`、`failure_kind=missing_required_input_artifact`、非空detail、artifact `present=false`で記録される。`NotRun`/`Unsupported`/silent skipにしない。
- Covers: AC8 missing artifact classification。

### rf1071-t13_real_scope_mismatch_preflight_rejects_verified_projection

- Given: real ABI `test_stateful`を L1 production routeで起動し、live-input presenceだけが attach configと一致しない scoped `Verified` attestationを用意する。
- When: production attachと `PreparedRender::validate_offline_capabilities`を通す。
- Then: projectionは `Unknown`、preflightはreject、outcomeは `Fail + attestation_scope_mismatch`、`verified_issued=false`、`preflight_rejected=true`。
- Covers: AC8 scope mismatch negative。

### rf1071-t14_fault_abort_and_exit42_in_render_vst3_clap

- Given: 両ABIの real ABI `test_fault`を Dedicated L1 instanceで起動し、transport/event planで frame 1に `Fault` abortまたは exit(42)を配置する。
- When: production graph/renderを実行する。
- Then: 各caseが `Fail`かつ `plugin_crash_abort`/`plugin_crash_exit`、lifecycle `Failed`、notification由来のfailure cause、exit code/signal（exit caseは42）を記録する。`verified_issued=false`。generated output欠損の有無を missing fixture artifactへ転用しない。
- Covers: AC8 crash injection matrix。

### rf1071-t15_fault_hang_timeout_in_render_vst3_clap

- Given: 両ABIの real ABI `test_fault`を Dedicated L1 instance、`command_timeout=500 ms`で起動し、transport/event planで frame 1に `Fault` hangを配置する。
- When: production graph/render後に bounded `SaveState` control probeを実行する。
- Then: probeは `Err(Ipc)`、notification causeは `Timeout`、outcomeは `Fail + plugin_timeout_hang`。timeout値、control probe、event program digest、L1 countersを記録し、substitute/passthroughを成功や `Unsupported`にしない。
- Covers: AC8 timeout injection matrix。

### rf1071-t16_outcome_vocabulary_negative_control

- Given: synthetic classifier control。
- Then: `Pass`/`Fail`/`NotRun`/`Unsupported`が互いに潰れず、特に `Unsupported`が `Fail`や `NotRun`へ写像されない。natural Unsupported caseがないmatrixに Unsupportedを捏造しない。
- Covers: AC8 outcome schema negative/meta test。

### rf1071-t17_capture_provenance_positive_initial_state_vst3_clap

- Given: 両ABIの real ABI `test_stateful`を production L1 routeで activateし、processingへ入る前の `Activated` boundaryに置く。
- When: phaseごとに新しい agreementで `BeginStateCapture`→`CaptureState { mode: Agreed }`を実行し、capture bytesをcanonical initial state digestへ使う。
- Then: provenanceは `VerifiedAgreement`、token echo exactかつsingle-use consume、capture bytesは同一stateの `SaveState` byte oracleとbyte-identical、schema v5 outcomeに capability/mode/provenance/boundary/token結果/byte一致が記録される。measurement/confirmationでraw tokenを使い回さない。
- Covers: capture provenance integration positive。

### rf1071-t18_capture_provenance_negative_matrix_vst3_clap

- Given: capture seamを持たない real ABI `test_fault`、または bridge validation上の byte-only/ad-hoc/token-negative入力。
- Then: `BeginStateCapture`はtyped `Unsupported`、capability unsupported・byte-only save only・`HostStableBoundary`/ad-hoc・token reuse等の入力は positive `Verified` constructorまたはprojectionへ昇格しない。crash/timeout scaffoldは capability unsupportedと `verified_issued=false`を schema v5へ記録する。
- Covers: capture provenance integration negative。

### rf1071-t19_runtime_transport_program_digest_matches_positive_vst3_clap

- Given: 両ABIの baseline measurement/confirmation と callback chunk probe。
- When: render直前に actual `RenderSpec`、driver transport commands、install済み event plan、input parameterから canonical serialization v2 digestを再計算する。
- Then: `transport_program_digest_match=true`、attestation/evidence digestと runtime digestが一致し、positive confirmationだけが `verified_issued=true` となる。input coefficient変更と event timing変更が canonical digestを変える negative controlを同じ harnessで示す。
- Covers: render program digest runtime verification positive / FR-22。

### rf1071-t20_render_program_digest_mismatch_never_issues_verified_vst3_clap

- Given: real ABI `test_stateful`を L1 production routeで起動し、attestation scopeには first gain eventを1 frameずらした program digest、runtimeには baseline programを用意する。
- When: production attach/compile/preflight後の runtime digest gateを通す。
- Then: preflightは digest非観測のため rejectしないが、runtime gateが render前に停止し、outcomeは `Fail + render_program_digest_mismatch`、`transport_program_digest_match=false`、`verified_issued=false`、generated outputなしとなる。
- Covers: render program digest runtime verification negative / FR-23。


## host provenance query execution cases（implemented）

### rf1071-t21_l1_provenance_matches_loaded_fixture_vst3_clap

- Given: 両ABIの real ABI `test_stateful`を production scan/load/instantiate/activate/start/attach経路で起動する。
- When: `HostCommand::QueryProvenance` を L1 production routeで実行し、fixture binary SHA-256と attestation scopeを照合する。
- Then: `query_status=answered`、descriptor/artifact/ABI/host mode/adapter revision/instance bindingがすべて trueであり、schema v5 outcomeへ機械可読に記録される。adapter revisionは adapter crate versionである。
- Covers: FR-24/FR-25/FR-26/FR-29、slice条件9/10。

### rf1071-t22_instance_mismatch_never_projects_verified_vst3_clap

- Given: measurement instanceへ結び付けた positive attestationと、同一binaryの別instance。
- When: 別instanceへ production attachする。
- Then: bridge projectionは `Unknown`（したがって offline preflightの Verified 条件を満たさない）、outcomeは `Fail + provenance_instance_mismatch`、`instance_binding_match=false`、`verified_issued=false`、非空detailを持つ。
- Covers: FR-27/FR-28、slice条件7/8。

### rf1071-t23_binary_mismatch_never_projects_verified_vst3_clap

- Given: measurement instanceへ結び付けたが artifact digestだけが実測fixtureと異なる attestation。
- When: measurement instanceへ production attachする。
- Then: bridge projectionは `Unknown`、outcomeは `Fail + provenance_binary_mismatch`、`artifact_match=false`、`verified_issued=false`、非空detailを持つ。
- Covers: FR-27/FR-28、slice条件8。

### rf1071-t24_provenance_wire_and_authority_fail_closed

- Given: wire v12 codec、unknown verb/malformed/reply-kind mismatch、bridge synthetic provenance authority。
- Then: wire roundtripは lossless、不正入力は error、registration/plugin申告や `Unknown`/`Unsupported` provenanceは bridge `Verified` projectionへ使われない。
- Covers: FR-24/FR-26/FR-27、slice条件5/6。

## rf#1206 frame-indexed scope separation

- rf#1071 offline `Verified` attestationは `L1FrameIndexedPcmV1` positive evidenceではない。
- rf#1206 `RuntimeVerified` は exact PCM delivery scopeだけを意味し、rf#1071 offline render equivalenceや real ABI/capture provenanceを昇格しない。
- 両 scope の test evidenceは outcome/artifact上で別系列として記録し、一方の Passを他方へ転用しない。
