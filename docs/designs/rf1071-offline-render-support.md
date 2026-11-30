---
id: "DESIGN-IU1lGo1bpX6HshjnfG5CFw"
type: "design"
status: "proposed"
title: "rf#1071 OfflineRenderSupport scoped attestation and real-ABI offline verification harness"
created: "2026-11-29"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1071"
    - "docs/specs/rf1071-offline-render-support.md"
  changes:
    added:
      - "crates/ruviform-audio-plugin-bridge/src/attach.rs"
      - "crates/ruviform-audio-plugin-bridge/src/node.rs"
      - "crates/ruviform-audio-plugin-bridge/src/cap.rs"
      - "crates/ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs"
      - "crates/ruviform-plugin-test-clap/tests/l1_offline_render_test_plugin_e2e.rs"
    modified:
      - "crates/ruviform-audio/src/typed/runtime.rs"
      - "crates/ruviform-audio/src/render.rs"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements:
    - "docs/specs/rf1071-offline-render-support.md"
  implemented-by:
    - "docs/impl/ir/rf1071-offline-render-support.md"
  depends-on:
    - "docs/designs/issue-198-sequential-offline-render.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/designs/engine-plugin-host-integration.md"
    - "docs/designs/ruviform-architecture-design-baseline.md"
  refines:
    - "docs/designs/issue-198-sequential-offline-render.md"
  refined-by: []
  derives-from:
    - "docs/specs/rf1071-offline-render-support.md"
  derived-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
  verifies: []
  verified-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
  references: []
  defers:
    - "sub-max_frames split positive equivalence"
  deferred-by: []
---

# rf#1071 — OfflineRenderSupport scoped attestation foundation design

## 目的

`OfflineRenderSupport::Verified` を、plugin 実装や VST3/CLAP 標準一般の性質ではなく、**1 つの plugin instance に対する scoped verification の結果**として定義する。production bridge は attestation 入力がない限り `Unknown` のままとし、scope が一致しない入力や未検証入力を `Verified` へ昇格しない。

本書は scoped attestation と real ABI offline verification harness の authoritative contract を定める。real ABI harness、positive Verified issuance、fixture oracle、L1 execution evidence は AC4-7 slice で、crash/timeout injection・missing artifact・scope mismatch を含む AC8 outcome matrix は AC8 residual sliceで実装した。render program digest runtime 照合は runtime digest gate sliceで、host provenance query は host provenance query sliceで実装した。sub-`max_frames` split positive 化は後続である。rf#1072 capture provenance語彙統合は capture provenance integration sliceで実装した。

## 用語と責務

- **verification scope**: どの artifact・ABI・host mode・adapter revision・attach geometry・state/transport program・latency/tail・live-input presence を測定したかを固定する範囲。
- **attestation**: verification harness が scope と結果を運ぶ値。bridge が能力を推測する根拠ではない。
- **projection**: bridge が attach 時に観測可能な条件を照合し、attestation を `GraphProcessor::offline_support()` の tri-state へ写像すること。
- **positive evidence reference**: 再実行可能な evidence artifact/run id と、bit-exact oracle または明示的 byte/PCM oracle の識別子。`Verified` には必須。

## Verified の有効範囲

`Verified` は少なくとも以下を含む scope に限定される。

1. plugin identity/version と plugin artifact identity（binary SHA-256 または fixture version/revision）。
2. plugin ABI（VST3、CLAP、または Ruviform native fixture）と host mode（L0/L1）。
3. adapter/host implementation revision。
4. consumer-declared bus table、port format、endpoint bounds。
5. activated `ProcessConfig`（sample rate と `min_frames`/`max_frames` block contract）。
6. engine frame base、transport delivery policy、schedule budget。
7. live MIDI input leg の有無。
8. attach endpoint が報告した latency（frames）。
9. canonical initial state serialization digest。
10. canonical transport/event program serialization digest。event timing、parameter timing、transport position を含む。
11. 検証時の tail 分類と長さ。

この scope 外へ `Verified` を一般化しない。同じ plugin binary であっても、sample rate、block contract、初期 state、transport program、latency/tail、live input、host mode のいずれかが変われば別 scope である。VST3 または CLAP という plugin 標準一般へ適用される能力でもない。

## 必要証拠

positive `Verified` の証拠は、独立 reference 実行との bit-exact 一致、または block 分割と浮動小数点順序を明示した byte/PCM oracle による一致でなければならない。単に error/panic/timeout がなかった記録、smoke render、manual inspection、mock-only pass を positive evidence にしない。

`OfflineRenderEvidenceRef` は evidence artifact/run id と oracle 名・版だけを運ぶ。constructor は必須文字列が空でないことだけを検査し、artifact の実在や oracle 適合を検証しない。実証は real ABI verification harness の責務であり、constructor 通過だけを実行証拠にしない。

## attestation の状態と fail-closed projection

attestation の状態は `Verified` / `Declared` / `NotRun` / `Unsupported` / `Failed` に分類する。機械可読 outcome matrix の実行結果語彙は POLICIES §3 に合わせて `Pass` / `Fail` / `NotRun` / `Unsupported` とし、attestation enum の `Failed` と混同しない。`NotRun`/`Unsupported`/`Failed` には分類理由の detail を必須とし、空の失敗理由で silent skip に潰さない。

- `Verified` かつ attach 時に観測可能な scope が一致 → `OfflineRenderSupport::Verified`。
- `Declared` かつ同条件一致 → `OfflineRenderSupport::Declared`。
- それ以外（attestation なし、scope mismatch、`NotRun`、`Unsupported`、`Failed`）→ `OfflineRenderSupport::Unknown`。

`Unknown` と `Declared` はいずれも supported ではない。`PreparedRender` の Exact offline preflight は従来どおり `Verified` 以外を reject する。`Failed`/`Unsupported`/`NotRun` を silent skip や成功へ潰さない。

### bridge が照合できる範囲

foundation slice の bridge は、attach 時に直接観測できる以下だけを照合する。

- bus table、port format、endpoint bounds。
- `ProcessConfig`、frame base、delivery policy、budget。
- live-input leg の有無。
- endpoint latency。

host provenance query slice 以降、bridge は descriptor identity/version、実際に load した artifact identity、ABI、host mode、adapter revision、instance bindingを production host queryへ再問い合わせして照合する。query不能、`Unsupported`/`Unknown`、authority mismatch、または1次元でも値が一致しなければ `Verified` へ投影しない。initial state digest、transport/event program digest、tail は host queryの対象外であり、issuer/harnessと runtime gateの責務に残る。in-process API と scoped attestationは暗号学的真正性保証ではないが、registration宣言や caller が手組みした値を host 観測値とみなさない。

`PluginNode` は受け取った attestation を non-RT snapshot として保持する。foundation slice ではこの保持と fail-closed projection までを実装し、その後の sliceで runtime digest gate、host provenance query、real ABI positive verificationを追加した。

## capability matrix

`AdapterCapability::offline_render` を独立次元として追加する。これは backend 一般の実測状況を表す matrix field であり、instance-scoped `Verified` と混同しない。`state_save_restore = Verified` は state verb の証拠であって、offline equivalence の block-split/state/transport/latency/tail oracle を満たさない。したがって state save/restore だけから offline `Verified` を導かない。

AC4-7 slice では VST3/CLAP 両方の scoped fixture baseline evidence がそろったため、`Backend::L1.offline_render` だけを scope 限定付きで `Verified` とする。`Backend::Clap`/`Backend::Vst3` は ABI 全般の能力ではないため `Unknown` のままである。

## host mode の扱い

L0 と L1 は process isolation、lookahead/latency、ordering、crash/timeout 観測が異なるため、一方の証拠を他方へ転用しない。現行 real ABI VST3/CLAP adapter は in-process `create_sendable` endpoint を提供しないため、real ABI positive Verified scope は L1 を前提に設計する。L0 の attestation 型が存在しても、それだけで real ABI L0 endpoint が利用可能になる意味ではない。Ruviform native fixture の L0 structural test は real ABI evidence ではない。

## additive API 方針

既存の `attach` は変更せず、attestation なしでは常に `Unknown` のままとする。scoped attestation は additive seam `attach_with_offline_attestation` で受け取る。これにより active lease 下の plugin-test crate が行う `AttachConfig` struct literal 構築を破壊しない。

`AttachConfig` へ必須 field を追加する破壊的形は採用しない。host provenance query は `HostCommand::QueryProvenance` と wire v12の additive verbとして実装し、既存 lifecycle/state/GUI commandや public struct literalを破壊しない。

## 設計上の残課題

- sub-`max_frames` split/callback chunk の positive equivalence。現行 callback chunk 128 probe は non-invariant な verification failure として記録し、Verified に昇格しない。
- host provenance queryで観測できない市販 plugin 一般への適用拡大。

## AC4-7 implementation update（2026-11-29）

positive harness は VST3/CLAP `test_stateful` real ABI fixture を production scan/load/instantiate/activate/start/attach 経路で L1 out-of-process に起動し、Source → `PluginNode` → Sink の typed graph を `PreparedRender::compile` して production `render()` で駆動する。mock processor、test-only double、in-process bridge、manual `RtRuntime` loop を Pass 根拠にしない。

測定 scope は 48 kHz stereo、activation `min_frames=1`/`max_frames=8192`、baseline callback chunk 8192、L1 `lookahead_blocks=64`、latency 524288 frames、range `0..4096`、tail `Known(4096)`、live input なしである。大きな lookahead は sleep や realtime 化を使わず async L1 ring の cold-start/order race を scoped margin へ変換するためである。emitted window では warmup 64 block だけが pass-through、drop/result failure 0 を oracle とは別に確認し、残る race は retry で吸収せず Failed とする。

初期 state は AC4-7 当時 `StartProcessing` 後・audio submit 前の production `SaveState` blobで確定していたが、capture provenance integration以降は stable `Activated` boundaryの Agreed capture bytesを canonical serializationとする。capture bytesは同一stateの `SaveState` byte oracleと byte-identicalであることを確認し、documented default plain gain 1.0 を ABI 別 layoutから検証する。transport/event program digest は input signal、range/tail/job geometry、callback chunk、initial gain、gain event frame/sequence/normalized bits を含む canonical text の SHA-256 である。

oracle は fixture source を呼ばず、documented gain law `out=in*gain` を独立実装する。gain event は frame offset で plain gain へ denormalize して切り替え、同 frame では sequence 順に後段を有効値とし、block 末尾 gain を carry する。L1 endpoint は declared latency を実際に持つため、PDC emission position `p` は input position `p` に対応する。`job_end = range_end + tail + latency` による pipeline drain を含め、`to_bits` の bit-exact 比較だけを Pass とする。

preflight が render 前に `Verified` を要求する循環は two-phase で扱う。最初の render は test-local provisional measurement input であり evidence に残さない。oracle 一致時だけ final scoped attestation を発行し、fresh instance で confirmation render を実行する。confirmation が bit-exact かつ L1 counter が clean な場合だけ positive outcome の `verified_issued=true` を記録する。

non-default probe は同一 program を callback chunk 128 で実行する。現行 L1 sequence latency は物理 submit block 基準であり、sub-`max_frames` drive では declared frame latency と一致しないため、この probe は bit-exact 不変ではなく Failed として記録し、その scope の Verified は発行しない。capability matrix promotion は baseline exact-chunk scope に限定する。sub-max split を positive にするには render driver、`PluginNode`、または host latency model の scope 外変更が必要である。



## capture provenance integration update（2026-11-30）

canonical initial state は `StartProcessing` 後の byte-only `SaveState` ではなく、activate済みで processingへ入る前の stable non-processing boundary（本 harnessでは `Activated`）で `BeginStateCapture` → `CaptureState { mode: Agreed }` を実行した bytesとする。positive offline `Verified` は `StateCaptureAgreementCapability::Declared`、`Agreed` mode、`VerifiedAgreement` provenance、stable lifecycle boundary、`CoordinatedCapture` initial-state source、token exact echoのsingle-use consume、capture bytesと同一stateの `SaveState` byte oracleとの byte一致をすべて満たす場合だけ発行する。

agreement tokenは generation/nonce/expiryを持つ ephemeral値である。measurementとconfirmationで使い回さず、raw token・nonce・expiryを `OfflineRenderScope` の stable identityへ入れない。scopeへ入れるのは capability、mode、provenance class、lifecycle boundary、initial-state sourceだけであり、token protocol結果は evidence/outcome artifact側へ `ExactEchoConsumed`/`ReuseRejected` 等の分類として記録する。これにより measurement/confirmation間で scope equalityを保ちつつ、token失敗をpositive evidenceへ昇格しない。

capture provenance integration当時、bridgeは host provenanceを独立再証明しなかった。host provenance query slice以降、bridgeの責務は scoped attestationの形式検証、positive issuanceに必要な capture provenance classの fail-closed validation、attach時に観測可能な geometry/host conditions、そして host queryによる identity/instance照合を含む。capability unsupported、byte-only saveだけ、`HostStableBoundary`、`Unverified`、processing中capture、token echo/reuse/stale/mismatch/expiry失敗、byte oracle不一致は positive `OfflineRenderAttestation::verified`を構成できない。

AC8 crash/timeout legsは render pathへ到達させるため従来どおり negative scaffoldを使うが、capture seamを持たない `test_fault`の capability unsupported、byte-only initial-state source、`verified_issued=false`を schema v3 outcomeへ機械可読で残す。この scaffoldは positive evidenceや capability promotionへ転用しない。

## AC8 implementation update（2026-11-30）

AC8 residual slice では、同じ real ABI L1 production route上で `test_fault` の in-band `Fault` parameter を transport/event plan 経由で arm し、offline render中の最初の process blockで crash/timeout を発生させる。VST3/CLAPそれぞれについて `abort`、nonzero `exit(42)`、`hang` を別 instance・別 child（Dedicated isolation）で観測する。外部 kill、env var、argv、child signal を使わない。

crash は `HostNotification::InstanceFailed`、lifecycle `Failed`、exit code/signal、first-observed `FailureCause` で記録する。`hang` は render中に armed event が process blockへ届いたことを fault event program digestと host observationで結び付け、render後の bounded `SaveState` control probeが case-local `command_timeout=500 ms`で `Err(Ipc)`となり、通知causeが `FailureCause::Timeout`であることを確認する。audio leg が substitute/passthrough を返しても成功や Unsupportedへ潰さない。

machine-readable outcome schemaは当初 `rf1071-offline-outcome/2`だったが、capture provenance integrationで `rf1071-offline-outcome/3`へ更新した。各行は ABI、host mode、plugin identity、case/phase、injection種別、`Pass`/`Fail`/`NotRun`/`Unsupported`、failure種別、非空 detail、`verified_issued`、fixture/runner/generated/evidence artifact、oracle verdict、L1 counters、crash/timeout observationを持つ。required input fixture artifact、generated output artifact、evidence artifactを区別し、crash/timeout後に generated outputが欠ける事象を独立な missing artifactへ潰さない。missing artifactは canonical artifactを削除せず、実 laneと同じ required-artifact validation境界に存在しない temp pathを入力して `Fail` classificationを検証する。

scope mismatchは real ABI attach/preflight経路で、live-input presenceが一致しない attestationが `Verified`へ投影されず `preflight_rejected=true`となることを記録する。callback chunk 128 probeは引き続き verification failure evidenceであり、sub-max split positive化には転用しない。自然な `Unsupported` caseはこの matrixにないため捏造せず、schema/classifier controlで `Unsupported` が `Fail`/`NotRun`へ潰れないことを固定する。

## render program digest runtime照合 update（2026-11-30）

attestation/evidence に記録する transport/event program digest は、render geometry（sample rate、layout、range、tail、job window、callback chunk）、deterministic input coefficient、driver transport command、node control の Play 入力、実際に install する event plan の position/sequence/parameter bitsから作る canonical serialization v2 の SHA-256とする。event payloadはこの harnessが実際に使う parameter eventだけを canonicalizeし、未対応 payloadを別名へ潰さず digest計算不能として fail-closed にする。

positive harnessは render 実行直前に、`render()` へ渡す `RenderSpec`、driver transport commands、install した同一 event plan、input parameterから runtime digestを再計算する。`OfflineRenderAttestation::runtime_transport_program_matches` による一致確認ができない場合は renderを実行せず、outcomeを `Fail + render_program_digest_mismatch`、`verified_issued=false` とする。digestは attach時に hostから観測できないため offline preflightは通過し得るが、これを Verified evidenceへ使わない authoritative な harness gateを別に置く。

negative regression では、attestation scopeへ first gain eventを1 frameずらした programの digestを残し、runtimeでは baseline programを使う。両ABIの real ABI L1 production routeで `transport_program_digest_match=false`、preflight非reject、render未実行、`verified_issued=false` を記録する。schema v4は attestation digest、runtime digest、match結果を別fieldに保持し、digest mismatchを oracle mismatchや scope mismatchへ潰さない。


## host provenance query update（2026-11-30）

### query contract と trust boundary

`HostCommand::QueryProvenance` は instance handleを対象とする non-RT queryである。replyの `PluginProvenance` は descriptor、artifact identity、ABI、host mode、adapter revision、instance identityを別次元に保持し、1つの曖昧な identity文字列へ潰さない。各次元は `Unsupported` / `Unknown` / `Value { authority }` を区別する。`Unsupported` は現行 layer/adapterがその次元を返せないこと、`Unknown` は layerが返せる位置にいるが個別 artifactを測定できなかったこと、`Value` は取得できた値とその authorityを意味する。

authorityは `HostObserved`（parent/hostが host modeと public handle bindingを観測し、adapterが実際に loadした binary hash・ABI・adapter crate versionを観測したもの）、`ScanVerified`（scan/handshakeで得た plugin-authored descriptor metadata）、`RegistrationDeclared`（将来の登録宣言）、`PluginReported`（plugin自己申告）を区別する。descriptorは plugin-authored scan metadataなので暗号学的真正性ではなく `ScanVerified` とする。parent側 registration宣言や test harnessだけで計算した fixture hashを host観測値へ転用しない。VST3/CLAP adapterは実際に loaderへ渡した artifact bytesを読み、その lowercase SHA-256、ABI名、adapter crate version（`CARGO_PKG_VERSION`）を `AdapterLoadProvenance` として返す。adapter revisionは workspaceの git commitではなく adapter crate versionである。

### L0/L1 wire propagation

L0 in-process hostは instance queryへ直接応答する。statically linked ruviform-native factoryには load済み外部binaryが存在しないため、artifact/ABI/adapter revisionは defined `Unsupported` とし、host modeと instance bindingだけを host観測値として返す。adapter-backed factoryでは adapter観測値を返す。

L1では wire v12へ `QueryProvenance` command（tag 34）と `Provenance` reply（tag 13）、capability bit `WIRE_CAPABILITY_PROVENANCE` を追加した。wire descriptorは owned表現であり、owned値から `&'static` を偽造しない。string/binary長は既存 bounded codecと同じ方針で制限し、unknown verb、malformed value、reply-kind mismatchは fail-closedとする。child runnerは adapter provenanceを返し、parent compositeだけが host mode（`OutOfProcess`）と public handle instance tokenを overlayする。childが host modeや instance tokenを決めない。runner/adapterが query未対応なら panicではなく defined `HostError::Unsupported` となる。

### instance identity

instance identityは opaque token `l0|l1:<process id>:<host run id>:<slot>:<generation>` である。process idと host run idで process/host起動を、slot/generationで同一binaryの別 instanceと slot再利用を区別する。これは監査用の host-local bindingであり、永続IDや暗号学的 identityではない。attestationは `bind_instance` で measurement対象の tokenへ結び付けられ、bridgeは attach対象 instanceの query tokenと完全一致しなければ `Verified` に投影しない。同じbinaryでも confirmation用fresh instanceや別instanceへは流用できない。

### bridge照合と negative regression

`attach_with_offline_attestation` は non-RT attach pathで queryする。RT `process` callback、shm data plane、allocation/blockingは追加しない。descriptorは `ScanVerified`、artifact/ABI/host mode/adapter revision/instanceは `HostObserved` を要求し、authorityが違う値や `Unknown`/`Unsupported` は一致とみなさない。query失敗、reply mismatch、値 mismatch、instance binding未設定のいずれでも `Verified` にしない。

VST3/CLAP real ABI L1 harnessは、positive measurement/confirmationで実際に load済み fixture cdylib hashと query artifact hash、ABI、host mode、adapter crate version、instance bindingの一致を schema v5 outcomeへ記録する。negativeでは measurement instanceへ発行した attestationを同一binaryの別instanceへ attachする caseと、scope artifact hashを1文字変えた別binary相当の attestationを measurement instanceへ attachする caseを production attach経路で実行する。どちらも `Verified` へ投影されず、`verified_issued=false`、非空 detail、対応する `instance_binding_match=false` または `artifact_match=false` を記録する。

### outcome schema v5

`rf1071-offline-outcome/5` は v4の digest/capture/crash-timeout分類を維持し、`provenance` objectを追加する。objectは `query_status`、descriptor/artifact/ABI/host mode/adapter revision/instance bindingの bool/null照合結果、非空 detailを持つ。queryを行わない capture-only negativeでは `null` を使い、positive baselineやschema v5の provenance negativeと区別する。`adapter_revision` top-level fieldも harnessの暫定 git revisionではなく adapter crate versionを記録する。
