# rf1072 provider側の受入範囲評価

- 照合対象: `origin/main` の `6d1a121acfcd788dd323719f7ad5d4765c64a14e`（Created negative、Initialized positive、rf#1090 host/wire・bridge契約のマージを含む）。
- 評価ブランチ: `feature/1072-closeout-scope-evaluation`。ローカル環境: Windows 11 Pro x64（10.0.26300）。
- 対象: [Issue 1072の本文とAC1–9](https://github.com/scarecrow173/ruviform/issues/1072)、[設計](../../docs/designs/rf1072-coordinated-state-capture.md)、[仕様](../../docs/specs/rf1072-coordinated-state-capture.md)、[テスト仕様](../../docs/test-specs/rf1072-coordinated-state-capture.md)、[実装記録](../../docs/impl/ir/rf1072-coordinated-state-capture.md)。

## AC1–9と既存証拠

表は対象SHAの実装・テスト定義と過去の実行記録の照合であり、対象SHAでの再実測ではない。各記録のOS・対象SHA・コマンド・終了コード・適用範囲はリンク先を正とする。

| AC | 照合結果と根拠 |
| --- | --- |
| 1. 公開契約 | 設計の「token の公開契約」「protocol sequence と lifecycle ordering」「L1 trust model」「failure semantics」に、issuer、scope、世代、期限、単回使用・無効化、順序、child側の信頼境界、失敗時の結果がある。 |
| 2. 中立API | [coreの`Plugin`契約](../../crates/ruviform-plugin-core/src/plugin.rs)と[foundation](foundation-verification.md)。bytesとは別にcapabilityとoutcome/provenanceがあり、`HostStableBoundary`、`Unverified`、`Unsupported`、`VerifiedAgreement`を区別できる。consumer enumの実装は含まない。 |
| 3. 後方互換 | `Plugin::save_state`の既定値は`HostError::Unsupported`のまま。agreement hookは追加契約で、byte-only成功は昇格しない。[foundation](foundation-verification.md)のL0 ad-hoc／default pluginが対照。 |
| 4. Host／L1 wire | [wire](../../crates/ruviform-plugin-core/src/wire.rs)のcommand/reply codecと[foundation](foundation-verification.md)のroundtrip・未知discriminant拒否、[production runner](production-runner-verification.md)のmetadata伝播、capability未広告時の`Unsupported`、unknown/stale tokenのfail-closedを照合した。 |
| 5. Adapter negotiation | [VST3](../../crates/ruviform-plugin-vst3/src/host.rs)と[CLAP](../../crates/ruviform-plugin-clap/src/host.rs)はlive object上のversioned seamを照合し、標準state verbの存在だけでは`Declared`にしない。[real ABI](real-abi-verification.md)のseamなし対照にも対応する。 |
| 6. 両ABIのfixture | [VST3 `test_stateful`](../../crates/ruviform-plugin-test-vst3/src/stateful.rs)の`IRvfStateCapture`と[CLAP `test_stateful`](../../crates/ruviform-plugin-test-clap/src/stateful.rs)の`ruviform.state-capture`を[real ABI](real-abi-verification.md)で実測済み。RFST v2のlayoutと従来のblob roundtrip oracleは維持し、同一stateの`SaveState`とのbyte一致をagreementの代用にしない。 |
| 7. L0／L1のpositive | [foundation](foundation-verification.md)のL0はin-process fake plugin。[production runner](production-runner-verification.md)のL1 reference runnerは`Initialized`のmock。real ABI L1は両ABIの[Initialized positive](initialized-positive-capture-verification.md)と[Activated positive](real-abi-verification.md)で区別する。 |
| 8. Negative matrix | [real ABI](real-abi-verification.md)はstable ad-hocの`HostStableBoundary`、processing時のagreement拒否とad-hocの`Unverified`、`test_fault`（標準state verbのみ）と`test_gain`（state extensionなし）の`Unsupported`、stale／reuse／mismatch、save失敗をpositiveと区別する。echo mismatchと実時間expiryも別leg。[Created negative](created-negative-contract-verification.md)は未初期化時の拒否を示す。 |
| 9. Bridge matrix | [`cap.rs`](../../crates/ruviform-audio-plugin-bridge/src/cap.rs)と[bridge E2E](../../crates/ruviform-audio-plugin-bridge/tests/e2e.rs)は`state_save_restore`と`coordinated_state_capture`を別能力として扱う。matrixの能力値`Verified`は実測範囲を示し、laneの`Pass`／`Fail`／`NotRun`や操作結果`Unsupported`の代用ではない。 |

## 判断と適用範囲

現行Issueのprovider側受入範囲について、追加のfixture・adapter・host実装や実測範囲の拡張は不要と判断した。ACは両`test_stateful`の明示的opt-in、L0とL1を区別したpositive実測、negative matrix、独立したbridge capabilityを求めている。標準state verbのみのpluginの昇格や市販plugin一般への対応は要求していない。この判断はIssue全体の受入判定ではない。

現行VST3/CLAP adapterは`init`までABI objectを作らず、`Created`ではstate verbにもcapture seamにも到達できない。real ABI `Created` positiveは設計上`NotApplicable`である。過去の[real ABI記録](real-abi-verification.md)の`NotRun / out of scope`は当時の状態として残し、現行分類は[Created設計判断](created-boundary-contract-design-verification.md)に従う。[Created negative](created-negative-contract-verification.md)の`BeginStateCapture = Unsupported`（token非発行）とinit前ad-hocの`PluginFailed`（bytes/provenance非返却）は保持する。L0 fake pluginの`Created` positiveは別のobject lifetimeに対する証拠である。

`Initialized`/`Activated` positiveとbridge matrixのL1・VST3・CLAPの`coordinated_state_capture = Verified`は、両`test_stateful`のfixture-private explicit opt-in seamを観測した範囲に限る。L0行の`Verified`はin-process fixtureの証拠に限る。どちらも標準state verbのみのplugin、市販plugin一般、別のhost経路、rf#1071 offline attestation、consumerのquality昇格を証明しない。

wireはv11で`BeginStateCapture`／`CaptureState`と対応replyを追加し、v12で`QueryProvenance`、rf#1090でv13のparameter snapshotを追加した。現行`WIRE_VERSION`は13で、capture familyのtagと意味はv11から変わらない。

## ローカル検証

| 正規コマンド（canonical = mise） | OS | 終了コード | 結果 |
| --- | --- | --- | --- |
| `mise run fmt-check` | Windows 11 | 0 | Pass。workspaceのformat差分なし。 |
| `mise exec -- prek run --all-files` | Windows 11 | 0 | Pass。適用対象hookが成功し、Windows名検査hookは対象ファイルなしでskip。 |

- Rust check/lint/test、real ABI lane、pstack Runtime Verification・Formal Verification: `NotRun`。文書のみの差分であり、ACごとの判断は既存証拠の照合に限る。独立swarmも`NotRun`（このdispatchでは委譲しない）。
- `*-full`、Feature Matrix、MSRV、3OS横断: ローカルでは`NotRun`。branch CI／merge後CI／Daily CIへ`Deferred`。CIの手動dispatchとwatchはこのsliceの受入条件に含めない。

## 外部gateと残件

- Synvelis/AudioLensのpin・コード更新と`StateCaptureQuality`、Recipe、Project、compat trackingへの採用は未対応。downstreamの主対象は`scarecrow173/synvelis#128`、compat trackingは`scarecrow173/synvelis#28`と`scarecrow173/audio-lens#127`で扱う。
- rf#1071 offline renderの独立残件はこの差分に含めない。[既存の語彙接続](offline-integration-verification.md)はその残件やconsumer利用の完了を示さない。
- merge後の対象SHAに対する必須CI（OS-L1／3OS統合）は`Deferred`。ローカル文書検証や過去の実測は統合受入へ転用しない。CIは通常非ブロッキングである。
- `docs/**/README.md`のindexは更新していない。Coordinatorが統合時に整備する。
