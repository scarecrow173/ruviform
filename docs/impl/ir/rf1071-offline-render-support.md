---
id: "IMPL-patDiERnKYL8uHjx5EKjvR"
type: "impl"
status: "completed"
title: "rf#1071 OfflineRenderSupport scoped attestation and offline verification implementation record"
created: "2026-11-29"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1071"
  implements:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  derives-from:
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1071-offline-render-support.md"
  verified-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1071 — offline attestation foundation implementation record

## Summary

production bridge に scoped offline render attestation を受け取る additive seam を追加し、attestation なし・scope mismatch・未検証入力を `Verified` に昇格しない fail-closed projection を実装した。capability matrix に独立した `offline_render` 次元を追加し、AC4-7で real ABI positive harnessと scoped L1 evidence、AC8 residual sliceで crash/timeout injectionと failure outcome matrix、render program digest runtime照合、rf#1072 capture provenance統合、host provenance queryを実装した。foundation slice当時の structural testを real ABI execution evidenceへ転用しない。

## Context

Issue rf#1071 は `OfflineRenderSupport::Verified` を scoped attestation に基づく能力として定義し、production plugin bridge、capability matrix、real ABI verification harness、deterministic oracle、failure matrix、render preflight regression を要求する。当初の foundation sliceでは active dispatch との lease非重複のため AC1-3と AC9 foundation regressionに限定し、AC4-8を後続 sliceへ残した。その後 AC4-7 positive harness sliceと AC8 residual sliceが同じ implementation recordへ追記されている。

既存 `AttachConfig` は public-field struct であり、必須 field を追加すると plugin-test crate 側の struct literal 更新が必要になる。本 slice ではその lease を侵さないよう、破壊的変更ではなく `attach_with_offline_attestation` を追加した。

## Implementation

### Changes

- `crates/ruviform-audio-plugin-bridge/src/attach.rs`
  - `OfflinePluginAbi` / `OfflineHostMode` / `OfflinePluginArtifact` を追加。
  - `OfflineRenderScope` / `OfflineRenderEvidenceRef` / `OfflineAttestationStatus` / `OfflineRenderAttestation` / construction error を追加。
  - positive constructor は scope/evidence の必須 field、SHA-256 field の形式、non-Verified detail の存在を検査する。evidence artifact の実在や oracle 実行を検証した意味にはしない。
  - additive seam `attach_with_offline_attestation` を追加。既存 `attach` は attestation なしで `Unknown` を維持する。
- `crates/ruviform-audio-plugin-bridge/src/node.rs`
  - `PluginNode` が attestationを監査用に保持し、attach 時に投影した `OfflineRenderSupport` を `GraphProcessor::offline_support` へ返す。
- `crates/ruviform-audio-plugin-bridge/src/cap.rs`
  - `AdapterCapability::offline_render` を追加し、全 backend を `Unknown` に固定。
  - `state_save_restore = Verified` から offline `Verified` を導かないことを regression test で pin。
- `crates/ruviform-audio/src/render.rs`
  - `PreparedRender::validate_offline_capabilities` を公開し、既存 render preflight はこの同じ authoritative gate を呼ぶ。
- `crates/ruviform-audio/src/typed/runtime.rs`
  - `GraphProcessor::offline_support` と `OfflineRenderSupport` の rustdoc に scoped contract、必要証拠、VST3/CLAP 一般への非適用を明記。
- `crates/ruviform-audio-plugin-bridge/tests/offline_attestation.rs`
  - production `PluginHost` / production `PluginNode` を使う structural negative/regression test を追加。

### Decisions During Implementation

1. **additive seam** — `AttachConfig` へ必須 field を追加せず、`attach_with_offline_attestation` を採用した。既存 API と plugin-test crate を破壊しない。
2. **fail-closed projection** — attestation なし、scope mismatch、`NotRun`/`Unsupported`/`Failed` は `Unknown`。一致した `Declared` は `Declared`。いずれも `Verified` に昇格しない。
3. **bridge が照合する範囲** — bus table、port format、bounds、process config、frame base、delivery policy、budget、live-input presence、endpoint latency を attach 時に照合する。
4. **trust boundary** — foundation slice当時は plugin identity/artifact/ABI/host mode/adapter revisionを bridge が独立再証明できなかった。host provenance query slice以降、これらは production queryで照合する。initial state digest、transport/event program digest、tail は query対象外であり、verification harness/issuerと runtime gateが対象 instanceへ結び付ける責務を持つ。in-process constructor は暗号学的真正性保証ではない。
5. **L0/L1 non-transfer** — real ABI positive scope は L1 を前提に設計する。foundation slice当時は L1 execution evidenceを取得していなかったが、AC4-7で取得済みである。L0 native fixture testは plumbing証拠であり real ABI evidenceではない。
6. **matrix の正直な scope** — foundation slice当時は backend一般の `offline_render`を全て `Unknown`とした。AC4-7の scoped evidence後は `Backend::L1.offline_render`だけが scope限定で `Verified`であり、ABI-wide rowsは `Unknown`のままである。

## Related Experiments

### Adopted

なし。

### Rejected

なし。

## Validation

正規 verification matrix と raw log は `evidence/rf1071/verification.md` および `evidence/rf1071/local/` に記録する。ローカル検証は変更範囲の検証であり、merge 後 main SHA に対する必須 CI は Coordinator が確認する統合検証である。

canonical lane matrix は `evidence/rf1071/verification.md` のとおり、指定 13 lane が Windows x86_64 ローカルで exit 0 となった。`mise run test ruviform-plugin-host` は初回のみ `ruviform-plugin-l1-runner.exe` 未 build で exit 101 となったため、`mise run build ruviform-plugin-export` の後に同一 command を再実行して exit 0 を確認した。初回失敗と retry の両方を evidence に残す。

`test-l1-real-plugin` は AC4-7以降、real ABI offline positive Verified issuance harnessを含む canonical laneである。foundation slice当時の bridge/native fixture testは plumbing証拠として扱い、real ABI execution evidenceへ転用しない。AC8では同じlaneが crash/timeout injection matrixのraw evidenceも出力する。

## Risks

- positive attestation constructor は in-process API であり、caller が契約に反して手組みすることを型だけでは防げない。positive issuance は real ABI harnessの責務であり、constructor通過だけを execution evidenceにしない。
- host provenance queryは adapterが観測できる範囲に限定される。statically linked factoryや adapterが artifactを測定できない layerでは `Unsupported`/`Unknown` のままであり、市販 plugin一般や registration宣言へ拡張しない。
- synthetic positive projection test は plumbing を確認するだけであり、real ABI plugin が verified である証拠ではない。

## Follow-ups

- sub-`max_frames` split/callback chunk の positive equivalence。
- consumer repository での artifact eligibility利用。
- docs index は生成物であり、Coordinator が統合時に整備する。


## AC4-7 implementation update（2026-11-29）

### Changes

- `crates/ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs` / CLAP counterpartを追加。real ABI `test_stateful`を L1 production routeで起動し、production `PreparedRender`/`render()`、test-local CaptureEncoder/NullMuxer、独立 gain oracle、two-phase attestationを実装した。
- 両 fixture crate `Cargo.toml`に、Coordinator承認済みの最小 lease拡張として既存 workspace path dev-dependencies `ruviform-exec`/`ruviform-io-file`/`ruviform-media-io`を追加した。外部依存は追加していない。
- `mise.toml`の `test-l1-real-plugin`に offline target選択を追加した。
- `cap.rs`の `Backend::L1.offline_render`を scoped evidenceに基づき `Verified`へ更新し、ABI-wide rowsは `Unknown`のままにした。

### Measurement scope and result shape

baseline scopeは 48 kHz stereo、activation/callback 8192 frames、lookahead 64、latency 524288 frames、range `0..4096`、tail `Known(4096)`、live inputなし。confirmation passでは emitted 8192 framesが independent oracleと bit-exact一致し、`passthrough_submits=64`（warmupのみ）、drop/result failure 0だった。callback chunk 128 probeは bit-exact不変ではなく、drop/pass-through anomalyを伴う Failedである。したがって split scopeは Verifiedに昇格しない。

provisional measurementは attestation循環を解くための test-local inputであり、final evidenceではない。final attestationは measurement pass後にだけ発行し、fresh confirmation renderの passだけを positive evidenceとする。

### Remaining residual

- AC4-7 update時点では render program digest runtime照合、host provenance query、sub-`max_frames` split positive化が後続だった。前2者は後続sliceで実装済みである。
- sub-`max_frames` splitで latency/orderを positiveに保つには scope外の render driver/`PluginNode`/host latency model変更が必要である。


## AC8 implementation update（2026-11-30）

### Changes

- `crates/ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs` / CLAP counterpartを拡張し、positive baselineを後退させずに AC8 negative matrixを同一 ignored harnessへ直列化した。
- `test_fault` fixtureの既存 in-band `Fault` lawを再利用し、frame 1の transport/event programで `abort`・`exit(42)`・`hang`を注入する。fixture fault.rsと plugin-host L1 implementationは変更不要だった。
- outcome schemaを `rf1071-offline-outcome/2`へ更新し、実行結果語彙を POLICIES §3の `Pass`/`Fail`/`NotRun`/`Unsupported`へそろえた。failure種別、artifact別presence/hash/path、oracle verdict、L1 counters、crash/timeout observation、preflight rejectionを機械可読にした。
- missing artifactは canonical artifactを壊さず、required-artifact validation境界への temp missing path probeで `Fail` classificationを両ABIに記録する。scope mismatchは real ABI attach/preflight経路で記録する。
- crash/timeout caseは Dedicated isolationの fresh host/instanceを使い、hangだけ case-local `command_timeout=500 ms`と bounded `SaveState` probeで観測する。production timeout defaultや `DRIVER_POLL_INTERVAL`は変更していない。

### Classification decisions

- crash abort/exitは `Fail` + `plugin_crash_abort`/`plugin_crash_exit`。exit code/signal、lifecycle、notification causeを記録する。first-observed causeが transport EOFとして `Transport`になる場合でも、raw exit statusと lifecycle/notificationを独立に残し、crash種別へ潰さない。
- hangは `Fail` + `plugin_timeout_hang`。`Err(Ipc)` control probe、`FailureCause::Timeout`、使用timeout 500 msを記録する。
- verification failure（callback chunk 128 probe）は `Fail` + oracle mismatch/counter detailのままであり、positive confirmation evidenceへ転用しない。
- scope mismatchは `Fail` + `attestation_scope_mismatch`、`preflight_rejected=true`、`verified_issued=false`。
- missing artifactは `Fail` + `missing_required_input_artifact`。crash/timeout後の generated output状態とは別fieldである。
- natural `Unsupported` caseはなかったため捏造せず、schema/classifier controlで語彙の非縮退だけを固定した。

### Remaining residual

- AC8 update時点では render program digest runtime照合と host provenance queryが後続だった。両者は後続sliceで実装済みである。
- sub-`max_frames` splitを positiveにする render driver/`PluginNode`/host latency model変更はlease外。
- consumer側 artifact eligibility利用は未実装。

## capture provenance integration update（2026-11-30）

### Changes

- `OfflineRenderScope`に capture capability/mode/provenance/lifecycle boundary/initial-state sourceを additiveに追加し、`OfflineRenderEvidenceRef`に agreement token結果分類と `SaveState` byte oracle一致を追加した。raw tokenやnonce/expiryはscope identityへ入れない。
- positive `OfflineRenderAttestation::verified`は `Declared + Agreed + VerifiedAgreement + stable boundary + CoordinatedCapture + ExactEchoConsumed + byte oracle一致`を要求する。capability unsupported、byte-only save only、`HostStableBoundary`/`Unverified`、processing boundary、token/provenance mismatchはconstructorでfail-closedとする。
- negative crash/timeout scaffoldには `verified_negative_scaffold_unchecked`を hidden APIとして分け、positive issuance constructorの厳格性を保った。outcome artifactではcapture unsupported/byte-only sourceと `verified_issued=false`を記録する。
- VST3/CLAP offline harnessは `Activated` boundaryで Agreed captureし、capture bytesが `SaveState` oracleとbyte-identicalであることを確認してから `StartProcessing`へ進む。measurement/confirmationではtokenを使い回さない。
- schemaを `rf1071-offline-outcome/3`へ更新し、capture object、positive/negative judgment、token ephemeral/raw non-recorded metadataを追加した。v2 semanticsは変更していない。

### Validation

canonical lane `mise run test-l1-real-plugin` で VST3/CLAP positive confirmation、capture negative matrix、scope mismatch、missing artifact、crash/timeout matrix、callback chunk 128 probeを実行した。詳細なコマンド・exit code・raw outcome参照は `evidence/rf1071/` に記録する。callback chunk 128 probeは既存どおり `Fail`であり、sub-max positive化は未対応である。

### Remaining residual

capture provenance integration update時点では host provenance query、sub-`max_frames` split positive化、consumer利用、Created boundary real ABI captureが未対応だった。render program digest runtime照合は次節の updateで、host provenance queryは最終節の updateで実装した。

## render program digest runtime verification update（2026-11-30）

### Changes

- `OfflineRenderAttestation::runtime_transport_program_matches` を追加し、runtime再計算digestの形式とscope digest完全一致を fail-closed に判定するbridge APIにした。canonical serialization自体の正しさや artifact provenanceはこのAPIの保証外である。
- VST3/CLAP real ABI harnessの canonical serializationを v2へ更新し、render geometry、callback chunk、input coefficient/bit pattern、driver transport command、node control Play、installする event planの position/sequence/parameter bitsを含めた。入力とoracleは同じ `InputProgram` を使う。
- render直前に actual `RenderSpec`・commands・event plan・inputから runtime digestを再計算し、mismatchまたは digest計算不能なら renderを実行しない gateを追加した。positive measurement/confirmation/split/crash-timeout legsは `transport_program_digest_match=true` を記録する。
- 両ABIに `render_program_digest_mismatch` negative regressionを追加した。attested digestだけを1 frameずらした programへ変え、preflight非reject・render未実行・`Fail`・`verified_issued=false` を確認する。outcome schemaは `rf1071-offline-outcome/4` で runtime digestとmatch結果を保持する。

### Validation

canonical lane `mise run test-l1-real-plugin` の実走で、両ABI baseline confirmationが `Pass` かつ digest一致、digest mismatch caseが `Fail + render_program_digest_mismatch` かつ `verified_issued=false` となった。最終 lane matrixと raw evidenceは `evidence/rf1071/verification.md` に記録する。

### Remaining residual

sub-`max_frames` split positive化、consumer利用、Created boundary real ABI captureは本 sliceでも未対応である。host provenance queryは次節の updateで実装した。docs indexは Coordinatorが統合時に整備する。


## host provenance query implementation update（2026-11-30）

### Changes

- `ruviform-plugin-core` に `ProvenanceAuthority`、`ProvenanceField<T>`、owned descriptor、artifact/ABI/host mode/adapter revision/instance identity、`AdapterLoadProvenance`、`PluginProvenance`、bounded SHA-256 helperを追加した。wire v12へ instance-scoped `QueryProvenance`（tag 34）と `Provenance`（tag 13）、capability bit `0x4`、owned/bounded codec、roundtrip/malformed/reply mismatch testsを追加した。
- `ruviform-plugin-host` の L0/composite hostへ `HostCommand::QueryProvenance`/`HostReply::Provenance` を追加した。L0は static factoryでは artifact/ABI/revisionを `Unsupported` とし、adapter-backed factoryでは adapter観測値を返す。L1 parentは child replyの artifact/ABI/revisionを通し、host modeと public handle instance tokenだけを overlayする。
- `ruviform-plugin-export` の child runnerへ query dispatchを追加し、VST3/CLAP adapterが実際に loadした artifact bytesの lowercase SHA-256、ABI名、adapter crate version（`CARGO_PKG_VERSION`）を `AdapterLoadProvenance` として返すようにした。parent registration宣言や test harnessだけの fixture hashは使っていない。
- bridgeは `attach_with_offline_attestation` で queryし、descriptor authority `ScanVerified`、artifact/ABI/host mode/adapter revision/instance authority `HostObserved`、値一致、instance token一致をすべて要求する。失敗・Unsupported・Unknown・authority/値 mismatchでは `Verified` に投影しない。queryは non-RT attach pathだけであり RT callbackへ allocation/blockingを追加していない。
- VST3/CLAP offline harnessは positive provenance一致、`provenance_instance_mismatch`、`provenance_binary_mismatch` を production L1経路で記録する。outcome schemaは `rf1071-offline-outcome/5`。scope mismatch negativeも instance binding済み attestationで検査する。

### Decisions During Implementation

1. adapter revisionは adapter crate versionとし、workspace git commitや harness helperの `git_revision` を authoritative provenanceに使わない。
2. instance tokenは `l0|l1:<pid>:<host run id>:<slot>:<generation>`。永続IDや暗号学的真正性ではなく、同一binaryの別instanceとslot再利用を host-localに区別する bindingである。
3. statically linked native fixtureには外部binary artifactがないため artifact/ABI/revisionは `Unsupported`。市販 plugin一般への適用や registration宣言による補完はしない。
4. L1 childは自分の process-local host mode/instanceを決めず、parent compositeが authoritative overlayする。

### Validation

canonical lane matrixと raw outcome evidenceは `evidence/rf1071/verification.md` / `evidence/rf1071/offline-outcome.json` に記録する。wire codec、host query、bridge negative、real ABI positive/mismatchは canonical `mise` laneで検証し、補助 direct cargo実行は evidenceへ canonical扱いで記録しない。

### Remaining residual

sub-`max_frames` split positive化、consumer利用、Created boundary real ABI capture、市販 plugin一般への offline equivalence拡張は未対応である。docs indexは Coordinatorが統合時に整備する。
