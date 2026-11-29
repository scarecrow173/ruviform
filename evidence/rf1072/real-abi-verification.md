# rf#1072 real ABI coordinated state capture — local verification evidence

Date: 2026-11-30
OS: Microsoft Windows NT 10.0.26300（Git Bash/MSYS shell、x86_64）
Branch: `feat/1072-real-abi-coordinated-capture`
Implementation verification baseline: `0440a31b`（PR head。negative matrix 拡張 commit を含む。実装本体は `5a080c3c`、base `2d5a99f3fcf8780469595d095eb0822fa48598a6` = dispatch 時点の最新 `origin/main`）。`fmt-check`/`lint-l1-real-plugin`/`test-l1-real-plugin` は negative matrix 拡張後の tree で再実行し exit 0 を確認済み
Scope: real ABI adapter/fixture slice only。これは local validation であり、merge 後 CI を統合検証証拠として代替しない。`*-full`、Feature Matrix、MSRV、3OS 横断は日常ローカル検証では NotRun とし、branch CI / merge後 CI / Daily CI に委譲する。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | 最終 tree で workspace format check。 |
| `mise run check ruviform-plugin-core` | 0 | Pass | core は未変更。downstream nonbreakage。 |
| `mise run lint ruviform-plugin-core` | 0 | Pass | 同上。 |
| `mise run test ruviform-plugin-core` | 0 | Pass | 同上。 |
| `mise run check ruviform-plugin-host` | 0 | Pass | host は未変更。 |
| `mise run lint ruviform-plugin-host` | 0 | Pass | 同上。 |
| `mise run test ruviform-plugin-host` | 0 | Pass | 初回 batch run は `ruviform-plugin-l1-runner` binary 未 build のため `editor_session_l1` 5件が infrastructure failure（exit 101、lease外の artifact 前提）。`mise run test ruviform-plugin-export`（補助証拠、後述）で runner binary を build 後の canonical retry は exit 0。 |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix compile。 |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix lint。 |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | scoped `Verified` 更新後の unit/e2e assertion を含む。 |
| `mise run check-l1-real-plugin` | 0 | Pass | real plugin harness compile lane。 |
| `mise run lint-l1-real-plugin` | 0 | Pass | 初回は自分の変更の `type_complexity`/`map_unwrap_or`/`unnested_or_patterns`/`too_many_lines` で Fail。type alias 導入・`is_ok_and`・nested or-pattern・`#[expect(clippy::too_many_lines)]`（既存 e2e の先例）で修正し再検証 Pass。警告抑制ではなく lint 解消。 |
| `mise run test-l1-real-plugin` | 0 | Pass | 最終 tree での clean run。VST3 stateful suite 10/10、CLAP stateful suite 8/8 を含む全 binary Pass。coordinated capture positive/negative matrix 3件×両 ABI を含む。rf#1071 offline harness 2件も Pass（編集していない）。 |
| `mise run check ruviform-plugin-vst3` | 0 | Pass | adapter compile。 |
| `mise run test ruviform-plugin-vst3` | 0 | Pass | adapter unit test。 |
| `mise run check ruviform-plugin-clap` | 0 | Pass | adapter compile。 |
| `mise run test ruviform-plugin-clap` | 0 | Pass | adapter unit test。 |

補助証拠（canonical = mise の lane外）: `mise run test ruviform-plugin-export` exit 0 — `ruviform-plugin-l1-runner` binary を build するために実行（host test の artifact 前提を満たすため）。export は lease外・未変更であり、この lane は canonical 17 lane の一部ではない。

## Real ABI positive evidence（両 ABI）

| evidence | result | observation |
| --- | --- | --- |
| VST3 positive coordinated capture | Pass | `real_stateful_test_plugin_l1_coordinated_capture_matrix`（`l1_stateful_test_plugin_e2e.rs`、fixture cdylib を actual child process runner 経由）で `BeginStateCapture` → `HostReply::StateCaptureAgreement`、`CaptureState { mode: Agreed }` → `HostReply::CapturedState` + `StateCaptureProvenance::VerifiedAgreement { token, lifecycle: Activated }` を観測。returned token は一致し、capture bytes は同一 state の `SaveState` oracle と byte-identical。host-observed lifecycle は stable non-processing（`Activated`）。 |
| CLAP positive coordinated capture | Pass | 同名 test が CLAP fixture で同じ matrix を観測。bytes は `clap.ext.state` の single-stream RFST v2 oracle と byte-identical。 |

## Real ABI negative matrix（両 ABI、positive evidence と区別）

| case | result | observation |
| --- | --- | --- |
| consumed token reuse | Pass | successful agreed capture 後の same token reuse は `Err(HostError::InvalidValue)`。 |
| stable non-processing ad-hoc | Pass | `HostStableBoundary` provenance で `VerifiedAgreement` ではない。bytes は oracle と一致するが昇格しない。 |
| restore 後の stale token | Pass | host-mediated restore 後の pre-restore token は `InvalidValue`。 |
| nonce mismatch / unknown token | Pass | generation/scope/expiry 同一で nonce だけを変えた token は `InvalidValue`。 |
| generation mismatch | Pass | nonce/scope/expiry 同一で generation だけを +1 した token は `InvalidValue`。両 ABI の matrix test で実測。 |
| expiry mismatch（field mutation） | Pass | generation/nonce/scope 同一で expires_at_ticks だけを変えた token は `InvalidValue`。両 ABI の matrix test で実測。実時間経過による expiry 失効 leg とは別（後述 NotRun）。 |
| scope mismatch | NotRun（構造的に構成不可能） | `StateCaptureScope` は `InstanceState` 単一 variant の typed enum であり、型付き token API では mutation 先となる異なる scope 値が存在しない。wire 上の未知 scope discriminant は両 adapter の discriminant mapping（`ruviform-plugin-vst3/src/host.rs`・`ruviform-plugin-clap/src/host.rs` の `None` fail-closed 変換）で decode 時に fail closed する契約。typed token の field mutation leg としては構成不可能なため NotRun とし、wire decode の fail-closed は adapter 実装契約で担保。 |
| lifecycle invalidation（processing 開始） | Pass | `StartProcessing` で pre-processing token は stale → `InvalidValue`。 |
| processing 中 begin | Pass | `BeginStateCapture` は `InvalidValue` で fail-closed、token は発行されない。 |
| processing 中 ad-hoc | Pass | bytes 成功時でも provenance は `Unverified` で verified へ昇格しない。 |
| capture seam 無し plugin | Pass | `test_fault`（standard state verb 対応・capture seam 無し）と `test_gain`（state extension 無し）の両方で `BeginStateCapture` は `Unsupported`。token は発行されず、capability を宣言しない。 |
| save failure | Pass | `test_fault` permission-denied arming 下で `CaptureState AdHoc` は typed error（`PermissionDenied`/`PluginFailed`）となり、bytes/provenance positive evidence を返さない。 |
| echo mismatch 専用 fixture leg | NotRun | real ABI では未実施。lower-layer（production runner mock の wrong-echo fixture）evidence を `production-runner-verification.md` に参照。残件。 |
| 30秒 expiry 実時間待ち leg | NotRun | 実時間待機は行わない。stale/invalidation と expiry は混同しない。残件。 |
| Created boundary positive | NotRun / out of scope | VST3/CLAP adapter は ABI object が `init` まで存在しないため、positive evidence は `Initialized`/`Activated` に限定。Created 対応は後続設計。 |

## Capability matrix 根拠

`crates/ruviform-audio-plugin-bridge/src/cap.rs` の `coordinated_state_capture` を、L1・Vst3・Clap について scoped `Verified` へ更新した。根拠は上記の両 ABI real ABI positive/negative matrix の実行成功である。この `Verified` は ruviform `test_stateful` fixture の明示的 opt-in seam（VST3 `IRvfStateCapture` / CLAP `ruviform.state-capture`）に限定された evidence であり、標準 state verb のみの plugin・市販 plugin一般・rf#1071 offline attestation・consumer quality 昇格を意味しない。`state_save_restore` とは独立次元であり、Pass/Fail/Unsupported/NotRun を混同しない。fixture seam を持たない plugin が `Unsupported` に留まることは negative matrix が実測で示す。

## Non-evidence（この evidence が主張しないもの）

- rf#1071 offline attestation vocabulary との統合: 未実施（残件）。
- consumer repository（Synvelis/AudioLens）の pin/code 更新、`StateCaptureQuality` 採用: 未実施（残件）。
- 市販 plugin 一般や標準 state verb のみの plugin の coordinated 対応推測: 未実施かつ non-goal。
- 3OS 横断・`*-full`・Feature Matrix・MSRV: NotRun（branch CI / merge後 CI / Daily CI に委譲）。
- GUI/Native Editor、AU、物理機材: 対象外。
- docs index（`docs/**/README.md`）: 未同期。Coordinator が統合時に整備する。

## Artifact / infrastructure note

- 全 test は `#[ignore]`-gated real ABI lane であり、`mise run test-l1-real-plugin` が fixture cdylib と runner binary を build してから `--ignored` を選択する。artifact 不在は skip ではなく failure になる既存契約を維持している。
- 初回 `test ruviform-plugin-host` の failure は lease外 artifact 前提（`ruviform-plugin-l1-runner` binary 未 build）に起因する infrastructure failure であり、自分の変更に起因しない。runner build 後の retry で Pass を確認した。spawn timeout retry signature 等の既存 flake 契約は変更していない。
