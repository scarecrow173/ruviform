# rf#1072 Created boundary contract design — verification evidence

Date: 2026-11-30  
OS: Microsoft Windows 10.0.26300.9974（Git Bash/MSYS shell、x86_64）  
Branch: `feature/1072-created-boundary-contract`  
Verification target: `85a5397761cebc4a5d2e80534e14d105bc1fa844`（作業時点の最新 `origin/main`）+ 本 slice の working tree diff。base advanceは発生しなかった。最終 PR head は本 evidence を含む docs/rustdoc-only descendant であり、implementation diff を追加しない。  
Scope: Issue rf#1072 partial Created-boundary contract-design slice。fixture/adapter/host実装、real ABI evidence実行、consumer採用、rf#1071 offline残件、docs index最終統合は対象外。これは local validation であり、merge後CIを統合検証証拠として代替しない。

## 確定した設計判断

採用案は、現行 VST3/CLAP real ABI coordinated capture の positive capture scope を `Initialized`/`Activated` に限定し、`Created` positive を設計上の対象外（要求状態として `NotApplicable`）とする案である。`Created` は中立lifecycle上の stable non-processing boundary に留める。これは processing中という意味ではなく、stable boundary と state byte surface/agreement seam の到達可能性を分ける判断である。

却下案は、factory/instantiation layerでABI objectをinit前に作り、adapterがpre-init capture seamをqueryし、host/runner/wireがpre-init acknowledgementを通す設計である。現行 VST3/CLAP adapterではinit前の `save_state`/`restore_state` が `PluginFailed` であり、acknowledgementだけを作っても同じcapture pointのhost-visible bytesを伴う `VerifiedAgreement` を構成できない。object lifetime、pre-init state byte surface、capability negotiation、failure ownership、runner/host wiringを同時に変える必要があり、公開契約として採用しなかった。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | workspace format check。 |
| `mise run check ruviform-plugin-core` | 0 | Pass | rustdoc契約更新を含む core compile。 |
| `mise run lint ruviform-plugin-core` | 0 | Pass | `-D warnings` lane。 |
| `mise run test ruviform-plugin-core` | 0 | Pass | core unit/doctest lane。 |

`*-full`、Feature Matrix、MSRV、3OS横断、GUI/Native Editor、real ABI laneはこの contract-design sliceでは NotRun。branch CI / merge後CI / Daily CIに委譲し、local passをintegration acceptanceへ転用しない。手動CI dispatchは受入条件に含まれず実施しなかった。

## Created boundary evidence status

| cell/lane | status | honest interpretation |
| --- | --- | --- |
| real ABI VST3/CLAP `Created` positive coordinated capture | NotApplicable by design | positive capture scope外。未実行の `NotRun` ではなく、Initialized/Activated evidenceから推論してはいけないcell。 |
| real ABI VST3/CLAP `Created` agreement begin negative contract leg | NotRun / deferred | 後続で `BeginStateCapture` が defined `Unsupported`、tokenがmintされない、init後capabilityと区別されることを実測する。positive evidenceではない。 |
| real ABI VST3/CLAP `Initialized` positive capture | contract-eligible / real ABI measured evidenceなし | positive scopeには入るが、現行 measured real ABI positive legは `Activated` を観測している。 |
| real ABI VST3/CLAP `Activated` positive capture | existing scoped evidence | 既存 echo/expiry/matrix evidenceが観測するlifecycle scope。Createdを証明しない。 |
| production reference runner `Initialized` positive pass-through | existing scoped evidence | capable mock `GainPlugin` と production runner mechanismのscope。real ABI adapter/fixture evidenceではない。 |
| L0 fake-plugin `Created` positive verified agreement | existing scoped evidence | in-process Rust objectが `Created` から存在するcontrolled fixtureのscope。VST3/CLAP real ABIへ転用しない。 |

## Existing evidence scope preservation

既存の real ABI VST3/CLAP positive、expiry realtime、echo mismatch、byte==`SaveState` oracle、capability matrixのscoped `Verified` は弱めていない。これらは観測されたlayer/lifecycle/fixture scopeだけを示し、特に real ABI positive evidenceは `Activated` を観測したものであって `Created` positive evidenceではない。bridge capability matrixのscoped `Verified` も、標準state verbのみのpluginや市販plugin一般、Created、consumer quality昇格を意味しない。

## rf#1071 offline initial stateへの影響評価

現行 `Verified` attestation scopeに限り、影響なしと評価する。canonical initial stateはactivate済みでprocessingへ入る前の `Activated` captureであり、`Created` positive evidenceを前提にしていないためである。pre-init initial state exactnessという仮想的な拡張は現行scope外であり、必要になった場合はobject lifetimeとpre-init state byte surfaceの責務を別途設計・検証する。本sliceはrf#1071 offline残件そのものや実装へ踏み込まない。

## Failure/unsupported semantics確認

本sliceは implementation を変更せず、docs/rustdocで公開契約を確定した。現行hostは agreement capabilityが `Declared` でなければtokenをmintせず defined `Unsupported` を返す。現行 VST3/CLAP adapterではinit前capabilityが `Unsupported` であり、`Created` の public agreement beginはtoken非発行の `Unsupported` となる。init前のbyte capture失敗は `PluginFailed` であり、いずれも positive provenanceへ昇格しない。byte-only `save_state` 成功、`HostStableBoundary`、`Unverified`、unknown/stale/reused/mismatched/expired token、echo mismatch、processing中capture、save failureを `VerifiedAgreement` へ昇格しない原則は維持する。

## Non-evidence（この evidence が主張しないもの）

- Issue rf#1072全体、AC1/AC8全項目、またはIssue closeの完了。
- `Created` positive coordinated captureのreal ABI実測。設計上のpositive scope外であり、positive evidenceの欠落として扱わない。
- `Created` negative contract legの実測。fixture/test実装と両stateful L1 testでの実行は後続。
- real ABI lane、consumer repository（Synvelis/AudioLens）pin/code更新、`StateCaptureQuality`採用、project state store/recipe wiring。
- rf#1071 offline render側の独立残件。
- wire schema/version、production adapter/host/fixture/bridge/capability matrixの変更。本sliceはlease内docs/rustdoc/evidenceだけを変更した。
- docs index（`docs/**/README.md`）同期。Coordinatorが統合時に整備するため未編集。
- merge後 main SHAに対する必須CI。統合検証はmerge後CI証拠であり、本書のlocal Passはその代替ではない。
