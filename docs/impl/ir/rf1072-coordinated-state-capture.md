---
id: "IMPL-rf1072coordinatedcapture"
type: "impl"
status: "completed"
title: "rf#1072 coordinated state capture agreement foundation implementation record"
created: "2026-11-29"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1072"
  implements:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
  verified-by:
    - "docs/test-specs/rf1072-coordinated-state-capture.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1072 — coordinated state capture implementation record

## Summary

capture bytesとは独立したagreement token/capability/provenance契約を`ruviform-plugin-core`へadditiveに追加し、wire v11、L0 host、composite host、`l1-test-worker`、bridge capability matrixへfoundation propagationを実装した。production-runner sliceでは、`ruviform-plugin-l1-runner`がcapture family bitをadvertiseし、instance entryごとのissuerでcapable mock `GainPlugin`へpositive pass-throughする。本real-ABI sliceでは、VST3/CLAP両adapterへfixture-private negotiation pass-throughを、両`test_stateful` fixtureへopt-in capture seamを実装し、real ABI経路のL1 positive evidenceとnegative matrixを追加した。expiry-realtime sliceでは、両ABIのreal ABI stateful L1 testにissuer-local TTL 30,000 msの実時間経過によるfail-closed evidenceを追加した。echo-mismatch sliceでは、両fixtureにinstance-scoped wrong-echo制御とreal ABI fail-closed evidenceを追加した。Created-boundary contract-design sliceでは、現行VST3/CLAP real ABI positive scopeを`Initialized`/`Activated`へ限定し、`Created` positiveを設計上の対象外とする公開契約を確定した。Created-negative contract sliceでは、両ABIのreal ABI stateful L1 testに`Created`のnegative contract legを追加し、`BeginStateCapture`のdefined `Unsupported`、init前ad-hoc captureの`PluginFailed`、post-init begin対照を実測した。Initialized-positive capture sliceでは、両ABIのreal ABI stateful L1 testにActivateへ進まない`Initialized` boundaryの完全なpositive capture evidenceを追加した。

## Implementation

### plugin-core

- `StateCaptureScope`/`StateCaptureToken`/`StateCaptureContext`/`StateCaptureMode`/`StateCaptureCapability`/`StateCaptureResponse`/`StateCaptureProvenance`/`StateCaptureOutcome`を追加。
- host-side `StateCaptureIssuer`を追加し、single-use、generation invalidation、issuer-local monotonic expiry、stable boundary checkを1箇所に集約。
- `Plugin`にdefault `Unsupported`の`state_capture_capability`/`begin_state_capture`/`capture_state_with_agreement`を追加。`ErasedPlugin`経由でforwardする。

### wire v11

- `WIRE_VERSION`を10から11へbump。
- command tags 32/33、reply tags 11/12を追加。既存tagと`PermissionDenied` error tagは変更しない。
- token/context/mode/provenanceのencode/decodeを追加し、roundtripとunassigned discriminant fail-closed testを追加。
- `Hello.capabilities` bit 1をstate-capture familyとして割り当て。

### host/composite/L1 fixture

- `HostCommand::BeginStateCapture`/`CaptureState`と`HostReply::StateCaptureAgreement`/`CapturedState`を追加。
- `InProcessHost`はinstanceごとにissuerを保持し、lifecycle/restore commandをcapture invalidation boundaryとして扱う。
- agreed captureではtokenをplugin hook前にconsumeし、exact echoを検証してから`VerifiedAgreement` provenanceを構築する。
- compositeはL0 retargetとL1 wire mapping/reply pairingを行う。
- L1 negotiated capability gateはbit 1をadvertiseしないchildへdefined `Unsupported`を返す。
- `l1-test-worker`はbit 1をadvertiseし、fixtureとしてchild-side issuer semanticsとstate blob propagationを実装する。

### production plugin-export runner

- audio `ruviform-plugin-l1-runner`はstate-capture mechanism bitをadvertiseする。video runnerはadvertiseしない。
- `InstanceEntry`は`StateCaptureIssuer`を所有し、capability declared pluginにだけcandidate tokenをmintし、acknowledgement/capture hookへpass-throughする。
- lifecycle/restore boundaryでissuerをinvalidateし、agreed captureのtokenをhook前にconsumeする。exact echo mismatchではbytesを返さず`PluginFailed`とする。
- `AdHoc` captureは`save_state` byte oracleを共有するがprovenanceをverifiedへ昇格しない。stable boundaryでは`HostStableBoundary`、processing中では`Unverified`とする。
- reference mock `GainPlugin`だけがcoordinated capture hooksを実装する。capture bytesは既存`RFG1` save/restore oracleと同一であり、`PanicPlugin`/`UnderwritePlugin`/`GuiPlugin`はcapability-lessのままである。wrong-echo negative legはopt-in test fixture seamに限定される。

### real ABI adapter/fixture slice（本 slice）

- VST3 fixture-private seam: `test_stateful` の component objectは`IRvfStateCapture`（IID `RVFSTATECAPT0001`、versioned `FUnknown` custom interface、vtableは`contract_version`/`begin_state_capture`/`capture_state_echo`）を公開する。lease外の`preset.rs`を変更しない判断として、`stateful.rs`内の`TestStatefulCaptureComponent`が`TestStatefulComponent`をwrapし、標準`IComponent`/`IAudioProcessor`/`IProcessContextRequirements`/`IProgramListData`/`IUnitData`をverbatim delegationしつつcapture seamだけを追加する。factoryは同じ`test_stateful` CIDでこのwrapperをinstantiateし、`test_stateful_single`や他fixtureの既定挙動は変えない。採用理由: `preset.rs`・`component.rs`・`controller.rs`・`single.rs`はlease外であり、wrapper方式ならlease内だけでinterface exposureを完結できる。不採用: `preset.rs`のlease拡張ask — wrapperで十分でありCoordinator確認の往復を不要にできた。
- CLAP fixture-private seam: `test_stateful`だけが`ruviform.state-capture` v1 extensionを登録する。acknowledgement tupleはshared objectの`Mutex`に保持し、main-thread/state ownership契約に従う。`clap.ext.state`のsave/load契約、params rescan、DSP law、RT process pathは不変。`test_fault`の`ruviform.state-permission`とは独立のseamであり混同しない。
- token encoding: `generation`/`nonce`/`expires_at_ticks`は`u64`、`scope`/`boundary`/`reserved`は`u32`の固定幅。scope `InstanceState = 0`、boundary `Created = 0`…`Destroyed = 5`の固定discriminant。`expires_at_ticks`はopaqueでありplugin側でdeadline解釈しない。unknown discriminant・非零reserved・null out pointerはfail-closed。pluginはacknowledgement/echo participationだけを行い、issuer/validatorではない。
- adapter pass-through: `crates/ruviform-plugin-vst3/src/host.rs`と`crates/ruviform-plugin-clap/src/host.rs`にseam mirrorと`state_capture_capability`/`begin_state_capture`/`capture_state_with_agreement`を実装。`Declared`はlive ABI object上のversion handshake成功だけを意味し、標準state verbやfixture/descriptor名を根拠にしない。bytesはseamに乗せず、exact echo検証後に既存standard state verbで取得するため、coordinated capture bytesは同一stateの`SaveState` bytesとbyte-identicalである。echo不一致・seam失敗・bytes失敗は成功へ潰さずdefined errorを返す。adapterはtokenを発行・再利用・検証済み扱いしない。
- lifecycle現実: VST3/CLAP adapterはABI objectが`init`まで存在しないため、`Created`でのcapture seam到達はなくpositive evidenceは`Initialized`/`Activated` boundaryに限定した。instantiation timingは変えない。Created-boundary contract-design sliceでは、この現実を公開契約として確定し、`Created`をstable non-processing boundaryではあるが現行real ABI positive scopeではないと定義した。L0 fake-pluginの`Created` positive evidenceはin-process objectが存在するcontrolled scopeに限定し、real ABIへ転用しない。
- RFST v2 blob oracleとの分離: agreement metadataをblobへ埋め込まず、VST3 framing（component/controller payload）・CLAP single-stream layout・magic/version/checksum・v1 migration/degrade/rejection semanticsは不変。fixture version/formatは変更しなかった。
- real ABI L1 tests: 両形式の`l1_stateful_test_plugin_e2e.rs`に`Activated` positive matrix（exact echo・`VerifiedAgreement`・bytes==`SaveState` oracle・host-observed lifecycle stable）とnegative matrix（reuse、stable ad-hoc非昇格、restore後stale、nonce/generation/expiry-field mismatch、processing中begin/agreed fail-closed、processing中ad-hoc`Unverified`、seam無し`Unsupported`、permission-denied save failure非昇格）を追加した。token順序依存を隠さないよう1 child内のsequential構成とした。Initialized-positive sliceでは、同名の`real_stateful_test_plugin_l1_initialized_coordinated_capture_positive`を両形式へ追加し、Activateへ進まない`Initialized` boundaryで同じ中立契約を実測する。
- expiry realtime leg: 両形式に`real_stateful_test_plugin_l1_capture_expires_after_real_ttl`を追加した。即時controlでは専用tokenで`VerifiedAgreement` positive captureを確認し、expiry legでは別tokenをbeginして30,000 ms + 500 ms marginを`thread::sleep`/`Instant`による実時間経過で待つ。待機中のlifecycle/restore/processing/supersede/token mutationを排除し、同一tokenの`CaptureState`が`Err(HostError::InvalidValue)`でfail-closedすることをassertする。fake clock/mock time/test-only time injectionは使わない。
- echo-mismatch leg: 両形式に`real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed`を追加した。各testは同一instanceでまずdefault exact-echo positive controlを`VerifiedAgreement`かつbytes==`SaveState` oracleで確認し、その後fixture-private sentinel gain `f64::MIN_POSITIVE`の通常`RestoreState`でそのinstanceだけwrong echoをarmする。fresh tokenをbeginし、pluginは正しいpresented tokenをacknowledgeしてtoken一致検証を通るが、成功echoの`nonce`だけを`wrapping_add(1)`ずらす。host-visible `CaptureState`は`Err(HostError::PluginFailed)`で、`CapturedState` bytes/provenanceを返さず、同token retryは`Err(HostError::InvalidValue)`である。VST3ではcomponent-state streamを読み取って巻き戻してから通常`setState`へdelegateし、CLAPでは`clap.ext.state` `load`後にmirror値を見て制御する。制御はinstance-scopedであり、production adapter/core/wire/runner/capability matrix、fixture descriptor/class inventory、RFST layoutは変更していない。

### bridge

- capability matrixへ`coordinated_state_capture`を追加。
- L0はfake-plugin host laneの実行証拠に対応して`Verified`。L1・CLAP・VST3は本sliceのreal ABI fixture-scoped evidenceに対応してscoped `Verified`へ更新した。この`Verified`はruviform `test_stateful` fixtureの明示的opt-in seamに限定され、標準state verbのみのplugin・市販plugin一般・rf#1071 offline attestation・consumer quality昇格を意味しない。`state_save_restore`から昇格しないことをunit/e2e testで固定する。

## Created boundary contract-design slice（2026-11-30）

採用した判断は、現行 VST3/CLAP real ABI coordinated captureのpositive scopeを`Initialized`/`Activated`へ限定し、`Created` positiveを`NotApplicable`とする案である。`Created`は中立lifecycle上のstable non-processing boundaryに留める。これはobject lifetimeとstate verb到達可能性の問題であり、`Created`がprocessing中であるという意味ではない。

却下した案は、pre-init participation seamをfactory/instantiation layerへ追加する設計である。この案はobject lifetime分離だけでなく、init前のstate byte surface、capability negotiation、failure ownership、runner/host wiringを同時に必要とする。現行 VST3/CLAP adapterではinit前の`save_state`/`restore_state`が`PluginFailed`であり、acknowledgementだけを先に作ってもcapture bytesを伴う`VerifiedAgreement`を構成できないため、公開契約として採用しなかった。

本sliceではproduction adapter/host/fixture/wire/core implementationを変更しない。既存adapterはinit前capabilityを`Unsupported`として返し、hostはcapabilityが`Declared`でない限りtokenをmintしないため、確定した契約に反する実装差分はない。`Created` negative contract legのtest実装と実測は次節のとおりであり、positive capture実装ではない。

既存evidenceのscopeは次のとおり固定する。Initialized-positive slice以前のreal ABI VST3/CLAP positive、expiry realtime、echo mismatch、byte==`SaveState` oracleは`Activated`観測のevidenceであり、Createdを証明しない。Initialized-positive sliceで追加した`Initialized`観測はruviform `test_stateful` fixture-private opt-in seamとreal ABI L1 laneへ限定される。production reference runnerのpositive evidenceは`Initialized`観測であり、L0 fake-pluginの`Created` positiveはin-process fixture scopeに限定される。bridge capability matrixのscoped `Verified`もこれらのscope外へ転用しない。

rf#1071 offline initial stateへの影響は、現行`Verified` attestation scopeに限り「影響なし」と評価する。canonical initial stateは`Activated`のAgreed captureであり、Created positiveを前提にしていないためである。pre-init initial state exactnessという仮想的な拡張は現行scope外であり、必要になった場合はobject lifetimeとpre-init state byte surfaceの設計を別途評価する。

## Created negative contract leg slice（2026-11-30）

VST3/CLAP両方の`l1_stateful_test_plugin_e2e.rs`へ、同名の`real_stateful_test_plugin_l1_created_capture_begin_unsupported`を追加した。testは1 child内で instantiate → `Created`での`BeginStateCapture` negative → `Created`での`CaptureState { mode: AdHoc }` negative → `Initialize` → post-init `BeginStateCapture` positive control（beginのみ）→ `Destroy` の順に実行する。

black-box観測では、`Created`の`BeginStateCapture`は`Err(HostError::Unsupported)`であり、`Ok(HostReply::StateCaptureAgreement)`、agreement context、tokenは返らない。これをhost/runnerのcapability-first implementation contract（agreement capabilityが`Declared`でなければissuerへ進まずcandidate tokenをmintしない）と照合し、token非発行として記録する。opaque tokenのgeneration/nonce初期値へ依存するassertionは追加していない。

同じ`Created` instanceでの`CaptureState { mode: AdHoc }`は、init前のstandard state verb未存在により`Err(HostError::PluginFailed)`であり、`CapturedState` bytes、`HostStableBoundary`、`VerifiedAgreement` provenanceを返さない。この`PluginFailed`はcapability unsupportedとは別のfailure classとして記録する。`Initialize`後のbegin対照では`StateCaptureContext::boundary() == LifecycleState::Initialized`を確認するが、このnegative leg自体はcapture bytes、`SaveState` oracle、provenanceを伴うInitialized positive capture evidenceではない。完全なpositive evidenceは次節のInitialized-positive capture sliceで追加した。production adapter/host/core/wire/runner/fixture source、cargo metadata、capability matrix、rf#1071 offline harnessは変更していない。

## Initialized positive capture leg slice（2026-12-01）

VST3/CLAP両方の`l1_stateful_test_plugin_e2e.rs`へ、同名の`real_stateful_test_plugin_l1_initialized_coordinated_capture_positive`を追加した。testは1 child内で instantiate → `Initialize` → `host.lifecycle_state(handle) == Some(LifecycleState::Initialized)` の確認 → 同一stateの`SaveState` oracle取得 → `BeginStateCapture` → agreed `CaptureState` → `Destroy` の順に実行する。Activate/StartProcessingへ進めず、Activated positive matrixの複写ではないことをtest構造で固定する。

black-box観測では、`BeginStateCapture`が`Ok(HostReply::StateCaptureAgreement { context })`を返し、`context.boundary() == LifecycleState::Initialized`である。agreed captureは`Ok(HostReply::CapturedState { outcome })`を返し、`outcome.provenance`はtoken一致の`StateCaptureProvenance::VerifiedAgreement { token, lifecycle: LifecycleState::Initialized }`、`outcome.bytes`は同一stateの`SaveState` oracleとbyte-identicalである。byte equalityはequivalence checkであり、provenance昇格の根拠はtoken一致の`VerifiedAgreement`である。token consumeの追加negative chainは既存matrixへ委ね、child instanceは`Destroy`で終了する。

このsliceでもproduction adapter/host/core/wire/runner/fixture source、capability matrix、rf#1071 offline harness、consumer repositoryは変更していない。Initialized positive evidenceのscopeはruviform `test_stateful` fixture-private opt-in seamとreal ABI L1 laneに限定され、Created positive、標準state verbのみのplugin、市販plugin一般、consumer quality昇格へ転用しない。

## Provider側の評価と残件

[受入条件と既存証拠の照合](../../../evidence/rf1072/closeout-scope-evaluation.md)により、現行Issueのprovider側受入範囲には追加のfixture・adapter・host実装や実測範囲の拡張は不要と判断した。real ABIの`Created` positiveは`NotApplicable`とし、既存negativeは保持する。`Initialized`/`Activated` positive実測とbridge matrixのL1・VST3・CLAPのscoped `Verified`は`test_stateful`のfixture-private explicit opt-in seamに限り、`state_save_restore`や一般的なproduction capabilityとは区別する。

現行 `WIRE_VERSION` は13であり、追加順はcapture familyがv11、`QueryProvenance`がv12、parameter snapshotがv13である。この文書更新ではwireやproduction codeを変更していない。

- Synvelis/AudioLensのpin・コード更新と`StateCaptureQuality`、Recipe、Project、compatへの採用。
- rf#1071 offline render側の独立残件。
- merge後の対象SHAに対するOS-L1／3OS統合CI。ローカル文書検証は統合受入へ転用しない。
- docs index更新（Coordinatorが統合時に整備）。

## Verification record

canonical verification and evidence are recorded under `evidence/rf1072/`. This file does not treat local validation as post-merge integration acceptance.

## rf#1071 offline integration update（2026-11-30）

follow-up sliceでは、本capture語彙をrf#1071 offline attestation/evidence/outcome schema v3へ接続した。offline positive `Verified`は `Declared` capability、`Agreed` mode、`VerifiedAgreement` provenance、stable non-processing boundary、exact echoのsingle-use consume、capture bytesと同一state `SaveState` byte oracleのbyte一致を要求する。ephemeral tokenはscope identityへ入れず、token結果分類だけをevidence/outcomeへ残す。

`HostStableBoundary`、`Unverified`、byte-only save only、capability unsupported、token/provenance mismatchはoffline positive evidenceへ昇格しない。real ABIで安全に発生させられない mismatchはbridge validationのfail-closed regressionで示し、fake成功を作らない。AC8 crash/timeout scaffoldはcapture unsupportedを正直に記録し、`verified_issued=false`のままである。

このupdateはoffline attestationへの語彙接続の記録であり、offline renderの独立残件やconsumer採用の実績ではない。
