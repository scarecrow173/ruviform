# rf#1072 production runner coordinated state capture — local verification evidence

Date: 2026-11-29  
OS: Microsoft Windows NT 10.0.26300.9974（Git Bash/MSYS shell）  
Branch: `feat/1072-production-runner-capture`  
Implementation verification baseline: `919cc389aca92ce7816a0cf2001230d73292718f`  
Scope: production reference-runner slice only。これは local validation であり、merge 後 CI を統合検証証拠として代替しない。最終 PR head は本 evidence 追加だけを行う descendant of `919cc389aca92ce7816a0cf2001230d73292718f` であり、baseline から implementation diff を追加しない。

Baseline note: sweep 前に最新 `origin/main` `f1865381c7da2a254b146d601cdc8349087fea74`（docs-only PR #1078）を取り込んだ。`Cargo.lock` diff なし。`*-full`、Feature Matrix、MSRV、3OS 横断は日常ローカル検証では NotRun とし、branch CI / merge後 CI / Daily CI に委譲する。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | post-merge workspace format check。 |
| `mise run check ruviform-plugin-export` | 0 | Pass | production runner compile。 |
| `mise run lint ruviform-plugin-export` | 0 | Pass | clippy。capture matrix helper抽出後 Pass。 |
| `mise run test ruviform-plugin-export` | 0 | Pass | lib 11件、audio runner e2e 28件、video runner e2e 20件、doctest 2件。wire-level positive/negative capture matrixとwrong-echo fixtureを含む。 |
| `mise run check ruviform-plugin-host` | 0 | Pass | composite/host compile。host src は変更していない。 |
| `mise run lint ruviform-plugin-host` | 0 | Pass | clippy。composite capture assertion helper抽出後 Pass。 |
| `mise run test ruviform-plugin-host` | 101 → 0 | Pass（retry） | 初回 post-merge run は lease外・既存の `l1::video::tests::render_round_trips_valid_output` 50ms test-harness race（`waiter registered` / `render ok: Ipc`）で exit 101。同一 tree の canonical retry は exit 0、host lib 243件、`l1_proxy_e2e` 191件、`l1_scale_probe` 115 pass + 6 ignored、`l1_video_e2e` 36件、doctest 3件を含む全 Pass。類似 race は `docs/evidence/media-core-time-evidence.md` にも既知 flake 候補として記録済み。 |
| `mise run check ruviform-plugin-core` | 0 | Pass | downstream nonbreakage。core API/wire schemaは未変更。 |
| `mise run lint ruviform-plugin-core` | 0 | Pass | downstream nonbreakage。 |
| `mise run test ruviform-plugin-core` | 0 | Pass | downstream nonbreakage。 |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix compile。matrixは未変更。 |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix lint。matrixは未変更。 |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix unit/e2e nonbreakage。matrix値を実測済みへ昇格した証拠ではない。 |
| `mise run check ruviform-plugin-vst3` | 0 | Pass | downstream compile nonbreakage。adapter/fixtureは未変更。 |
| `mise run test ruviform-plugin-vst3` | 0 | Pass | downstream test nonbreakage。coordinated capture fixture evidenceではない。 |
| `mise run check ruviform-plugin-clap` | 0 | Pass | downstream compile nonbreakage。adapter/fixtureは未変更。 |
| `mise run test ruviform-plugin-clap` | 0 | Pass | downstream test nonbreakage。coordinated capture fixture evidenceではない。 |
| `mise run check-l1-real-plugin` | 0 | Pass | real plugin harness compile lane。coordinated capture evidenceではない。 |
| `mise run lint-l1-real-plugin` | 0 | Pass | real plugin harness lint lane。coordinated capture evidenceではない。 |
| `mise run test-l1-real-plugin` | 0 | Pass | real ABI stateful/fault harness nonbreakage（VST3/CLAP含む）。coordinated capture negotiation/fixture evidenceではない。 |

## Production runner positive evidence

| evidence | result | lane / observation |
| --- | --- | --- |
| audio runner mechanism advertisement | Pass | `l1_runner_e2e` の Hello assertion が Windows で `WIRE_CAPABILITY_GUI_FLOATING \| WIRE_CAPABILITY_STATE_CAPTURE`、非Windowsで `WIRE_CAPABILITY_STATE_CAPTURE` を期待。video runnerは引き続き `capabilities == 0`。bit は mechanism capability であり、個別plugin supportの主張ではない。 |
| direct wire positive exact echo | Pass | `e2e_state_capture_positive_adhoc_and_negative_matrix` が `BeginStateCapture` → `CaptureState Agreed` で `VerifiedAgreement`、exact token echo、`RFG1` + little-endian gain bytes、`SaveState` byte oracle一致を観測。 |
| composite production pass-through | Pass | `runner_bin_serves_real_gain_plugin` が real production runner process背後の composite/negotiated gate経由で `StateCaptureAgreement`、`CapturedState`、`VerifiedAgreement { lifecycle: Initialized }`、restored `0.75_f32` gain bytesを観測。 |
| capability-less plugin non-promotion | Pass | direct runner laneで `UnderwritePlugin` の `BeginStateCapture` が `Unsupported`。`PanicPlugin`/`UnderwritePlugin`/`GuiPlugin` は capability-less/defaultのまま。 |

## Negative and provenance matrix

| case | result | observation |
| --- | --- | --- |
| consumed token reuse | Pass | direct/composite lanesで `Err(HostError::InvalidValue)`。 |
| unknown token | Pass | direct laneで `InvalidValue`。fail-closed validation後は pending valid tokenも stale。 |
| per-instance token isolation | Pass | instance 1はinstance 0のtokenをrejectし、owner issuerだけが自分のtokenを一度だけaccept。 |
| restore invalidation | Pass | direct/composite lanesでrestore後のpre-restore tokenが `InvalidValue`。 |
| processing boundary | Pass | `StartProcessing`がActivated時点agreementをinvalidate。Processing中 `BeginStateCapture` は `InvalidValue`。 |
| stable `AdHoc` provenance | Pass | `HostStableBoundary`、byte successでも `VerifiedAgreement` へ昇格しない。composite代表legでも確認。 |
| processing `AdHoc` provenance | Pass | bytesは取得できるが provenance は `Unverified { lifecycle: Processing }`。 |
| exact echo mismatch | Pass | opt-in test-only `RUVIFORM_GAIN_CAPTURE_WRONG_ECHO` fixtureで `Err(HostError::PluginFailed)`、bytes非返却、token consume済み。default fixture behaviorはexact echoのまま。 |
| 30秒 expiry | NotRun | 実時間待機は行わない。本 evidence は stale/invalidation と expiry を混同しない。 |

## Acceptance-oriented evidence matrix

| acceptance area | result | evidence / remaining truth |
| --- | --- | --- |
| production runner capability advertisement | Pass | audio runnerがstate-capture mechanism bitをadvertise。video runnerはadvertiseしない。 |
| per-instance child-side issuer/pass-through | Pass | `InstanceEntry` が `StateCaptureIssuer` を持ち、parent/compositeはmetadata transportのまま。token mint/consume/invalidationはchild control planeで完結。 |
| positive exact-echo capture | Pass（mock reference runner） | direct wire/composite production runner lanesで観測。real ABI evidenceではない。 |
| `AdHoc` non-promotion/provenance | Pass | stable/processing provenanceをdirect lane、stable代表legをcomposite laneで観測。 |
| lifecycle/restore invalidation | Pass | direct/composite lanes。`DestroyInstance`はentry除去で旧handleを無効化する既存契約を維持。 |
| negative matrix | Pass（production mock lane） | unknown/reuse/stale/restore/processing/capability-less/wrong-echoをカバー。real ABI negative matrixは残件。 |
| capability matrix non-promotion | Pass（non-update） | `cap.rs`/bridge e2e未変更。L1は conservative `Declared`、CLAP/VST3は `Unavailable` のまま。production mock positive evidenceをmatrix promotionやreal ABI evidenceへ転用しない。 |
| VST3/CLAP adapter/fixture coordinated capture | Unsupported / out of scope | adapter negotiation surface・fixture capabilityは未実装。 |
| real ABI positive/negative coordinated capture | NotRun / no evidence | `test-l1-real-plugin` Passはreal ABI nonbreakage evidenceであってcoordinated capture evidenceではない。 |

## Matrix note follow-up

`crates/ruviform-audio-plugin-bridge/src/cap.rs` は Coordinator指示どおり未変更。現行 note の「production runner/real ABI path has no positive evidence」という字句は、この slice 後は production reference-runner mock positive evidence が存在する点で字義的に stale である。ただし real ABI adapter/fixture positive evidence は依然なく、matrixの `Declared`/`Unavailable` 値自体は conservative に正しい。note更新は matrix-owning follow-up sliceへ引き継ぐ。

## Explicit non-evidence

- VST3/CLAP adapter coordinated-capture negotiation: **Unsupported / not implemented in this slice**。
- VST3/CLAP `test_stateful` fixture-private/opt-in extension capabilityとRFST oracle後方互換: **Unsupported / not implemented in this slice**。
- real ABI positive/negative coordinated capture evidence: **NotRun / no harness evidence in this slice**。
- rf#1071 offline attestation vocabulary integration、`initial_state_sha256` schemaやcapture provenanceとの統合: **NotRun / deferred**。
- consumer repository（Synvelis/AudioLens）の pin/code更新と `StateCaptureQuality` 採用: **NotRun / deferred**。
- docs index（`docs/**/README.md`）同期: **NotRun / Coordinatorが統合時に整備**。
- merge後 main SHA に対する必須CI: **NotRun locally**。統合検証はmerge後CI証拠。
- `*-full`、Feature Matrix、MSRV、3OS横断: **NotRun**。daily/branch CIへ委譲。
