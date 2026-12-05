# rf#1191 device loss typed invalidation — CM_Request_Device_Eject 評価と正式 Unsupported 分類

- 対象 Issue: https://github.com/scarecrow173/ruviform/issues/1191
- branch: `fix/1191-device-loss-typed-invalidation`
- 診断 base `origin/main`: `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`
- OS/Arch: Windows 2025 x64（EXT-L3 runner）/ ローカル検証 Windows x64
- 実行日: 2026-12-05
- probe 対象 SHA: `1e89cbdffa1ce4f7f083770e7f3b445a16e1e9d4`
- fresh EXT-L3 run: [47481573995](https://github.com/scarecrow173/ruviform/actions/runs/47481573995), attempt 1, job conclusion `success`, `vaudio-probe (windows-2025)` 9m5s
- fresh artifact: `virtual-audio-driver-probe-windows-2025-attempt-1`, artifact id `15916981458`, size 20,085,862 bytes, expired=false
- 先行 artifact: run [47475862191](https://github.com/scarecrow173/ruviform/actions/runs/47475862191) @ `0d97222eab349694534e2a4043114ea97cd6edb4`、artifact id `15914323105`

## 1. 結論

**open-stream typed invalidation は正式 Unsupported を維持する。** 根拠は前回 evidence の未評価な force/surprise removal 否定ではない。Microsoft が `SurpriseRemovalOK` デバイス向けに指定する `CM_Request_Device_Eject` 経路を source 実装し、fresh EXT-L3 で実測した結果、eject request が device によって veto され、removal stimulus 自体が成立しなかったという artifact/source/public contract の否定根拠である。

fresh run の raw case verdict は **NotRun** であり Unsupported ではない。test oracle が devnode operation 未確認のまま typed invalidation を判定せず fail-closed になったためである。本ファイルの「正式 Unsupported」は raw verdict の繰り上げではなく、公開契約上の positive stimulus path がこの root-enumerated virtual device architecture では成立しないことの分類である。`device_loss_audio` を Pass と扱ってはならない。

## 2. SurpriseRemovalOK / CM_Request_Device_Eject 経路の評価

Microsoft contract は次の通りである。

1. [CM_Query_And_Remove_SubTree](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_query_and_remove_subtreew) は `SurpriseRemovalOK` 非設定デバイス向けであり、設定済みデバイスでは `CM_Request_Device_Eject` を使うべきと明示する。
2. [CM_Request_Device_Eject](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_request_device_ejectw) は removable device の safe removal を prepare し、物理的に eject 可能なら eject する。
3. [DEVICE_CAPABILITIES](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/ns-wdm-_device_capabilities) の `SurpriseRemovalOK` は function driver が `IRP_MN_QUERY_REMOVE_DEVICE` 前の消失を扱えることを示す。`Removable` は immediate parent から動的に外せることを示す。

probe 対象 SHA では次を実装した。

- `drivers/rvf-virtual-audio/common.cpp:1739-1741` — root-enumerated software endpoint は動的に install/remove でき、物理デバイス状態を持たないため、`DEVICE_CAPABILITIES.Removable=TRUE` と `SurpriseRemovalOK=TRUE` を返す。`Removable` は `CM_Request_Device_Eject` の適用条件が removable device であるため併せて設定した。
- `tools/testsigned-driver/TestDevice.ps1:202-206` — `CM_Locate_DevNode` の devinst に `CM_Request_Device_EjectW` を呼び、CONFIGRET / veto type / veto name を fail-closed に記録する。
- `tools/virtual-audio-driver/Invoke-FaultCases.ps1:696-710` — open stream を保持したまま disable が失敗した場合の removal stimulus を `DiUninstallDevice(..., Flags=0)` fallback ではなく eject/recreate fallback に切り替えた。

artifact は capability bitmask そのものを別途採取していないが、probe は exact SHA `1e89cbdf...` から driver を build/provision しており、上記 source と harness が measurement surface である。workflow の provisioning/build stage は成功した。

## 3. fresh EXT-L3 run の device-loss 結果

| 項目 | 値 |
| --- | --- |
| probe 対象 SHA | `1e89cbdffa1ce4f7f083770e7f3b445a16e1e9d4` |
| run / artifact | run 47481573995 / artifact id 15916981458 / attempt 1 / job success 9m5s |
| endpoint identity | render `{0.0.0.00000000}.{35f3045c-3bb4-4e6b-9f50-a9fb761101b2}`、capture `{0.0.1.00000000}.{a0619435-7480-444d-b0cd-d8f3b5db8e85}`、parent devnode `ROOT\MEDIA\0000` |
| raw file result | `case=device_loss_audio result=notrun expected=confirmed-devnode-operation observed=invalidated_0;-control_error_kind_0;-discontinuities_0;-recovery_recovery-failed detail=device-loss-stimulus-confirmation-missing` |
| controller-normalized detail | `pnp-operation-unconfirmed; original=stimulus=none; device-loss-stimulus-confirmation-missing`。raw detail field とは区別する |
| MIDI observation | NotRun。`before=True/0; during=True/1; after=True/0`、detail `devnode-loss-stimulus-was-not-applied` |
| cleanup | driver-store/cert/consent/service/residue-check すべて `status=ok`、`leftovers=0`、unprovision terminal `status=ok` |

### 3.1 eject stimulus の artifact fact

| 時刻（UTC） | fact |
| --- | --- |
| 05:08:06.676 | live stream ready。`in_callbacks=3`、`out_callbacks=6` |
| 05:08:06.801–05:08:07.427 | `Disable-PnpDevice` / `pnputil /disable-device` は open stream 状態で失敗（pnputil exit=50） |
| 05:08:08.002–05:08:08.140 | harness は `CM_Request_Device_Eject` を呼んだ。返り値は `configret=23` (`CR_REMOVE_VETOED`)、`veto_type=6` (`PNP_VetoDevice`)、`veto_name=ROOT\MEDIA\0000` であり、eject は適用されなかった |
| 05:08:08.140 以降 | eject 失敗のため stimulus file は書かれず、`stimulus=none` のままだった。harness は recreation に進まず fail-closed となった |
| 05:08:08–05:08:42 | endpoint state は `waiting_for_pnp` phase で render/capture 各 348 sample、すべて `DEVICE_STATE_ACTIVE (1)`。MMDevice observer notification は 0、`dropped_notifications=0` |
| 同期間 | original capture stream の API は `GetNextPacketSize` 7020 回、`GetBuffer` 3509 回、`ReleaseBuffer` 3509 回、すべて HRESULT `0x00000000`。nonzero HRESULT 0 件 |
| 05:08:42.736 | stream close。`in_callbacks=3509`、`out_callbacks=3612`、`in_errors=0`、`out_errors=0`、`invalidated=0`、`discontinuities=0` |
| 05:09:17.742 | restore signal がないまま recovery wait timeout。endpoint observer unregistration は `Ok(())`、recovery/recreate は未実施 |

重要なのは、eject API が「成功したのに invalidation が出なかった」ことではなく、**`CM_Request_Device_Eject` 自体が veto されて removal preparation に入らなかった**ことである。したがって open audio handles を保持したままでは、この root-enumerated virtual device architecture では eject 経路の removal/invalidation も進まない。本 measurement surface における公開契約ベースの positive path は artifact レベルで否定された。

## 4. 既存 remove-recreate evidence の修正済み fact

先行 run 47475862191（probe SHA `0d97222eab349694534e2a4043114ea97cd6edb4`、artifact id `15914323105`）は、従来の `DiUninstallDevice(..., Flags=0)` fallback で同じ第一境界を再現した。引用は次のように修正する。

- raw test detail field は exactly `typed-invalidation-not-surfaced` である。`stimulus=remove-recreate` は stimulus file / controller context の値であり、raw detail field の一部ではない。controller-normalized JSON/detail が `stimulus=remove-recreate; typed-invalidation-not-surfaced` の形を取る場合があるため、artifact layer を混同しない。
- live stream observation window 内の endpoint state は render/capture 各 **103 sample** であり、すべて active だった。**124** は stream close 後の `waiting_for_restore` sample を handle-release 開始まで含めた件数であり、live window の件数ではない。
- live window 中の capture API は `GetNextPacketSize` 2034 回、`GetBuffer` 1017 回、`ReleaseBuffer` 1017 回で nonzero HRESULT 0 件、`invalidated=0`、`control_error_kind=0`、MMDevice notification 0 件だった。
- removal lifecycle は stream close と AudioEndpointBuilder/Audiosrv restart の後にだけ進み、recreate 後 endpoint re-enumeration + manual clean open/start/stop（callbacks=39）は成功した。これは open-stream invalidation ではなく bounded manual recovery capability である。

### 4.1 recovery-time incidental invalidation の区別

先行 run 47475862191 では、recovery reopen 系の transient stream `stream=2` が audio-service restart 中に `GetNextPacketSize hr=0x88890004` を返し、adapter はこれを `StreamInvalidated` として error callback に写像した（`adapter_callback flow=capture error=StreamInvalidated`）。これは **removal-time original live stream `stream=1` の invalidation ではない**。したがって AC2 の open-stream typed invalidation 証拠にはならないが、adapter mapping が OS-generated invalidation を surface できることの傍証にはなる。original stream counters (`invalidated=0`, errors=0) と recovery-time transient stream を混同してはならない。

## 5. 境界別評価

| 境界 | verdict | 根拠 |
| --- | --- | --- |
| virtual driver PnP/removal semantic | Unsupported を維持 | driver は remove/surprise removal IRP 到達時に cleanup/remove dispatch できるが、fresh eject run では PnP manager が API request を device veto で拒否し、removal IRP へ進まなかった。driver に fake invalidation を生成させることは device loss fact の偽装であり採用しない |
| WASAPI/MMDevice | Unsupported を維持 | endpoint observer registration/unregistration は `Ok(())`、drop 0。notification が落ちたのではなく、invalidation event が発生しなかった |
| cpal/native adapter mapping | defect evidence なし | original live stream の raw WASAPI API は全て成功し、adapter に落とすべき OS error fact が届かなかった。unit-level mapping と recovery-time transient `stream=2` observation は mapping capability の傍証だが AC2 証拠ではない |
| fault harness stimulus/control | stimulus 不成立を正しく検出 | harness は eject veto を握り潰さず、stimulus file を書かず、case を NotRun にした。これは fail-closed の正常動作である |

## 6. capability 分離

| capability | verdict | evidence |
| --- | --- | --- |
| open-stream typed invalidation | **正式 Unsupported** | documented `CM_Request_Device_Eject` path を exact SHA に実装しても `CR_REMOVE_VETOED/PNP_VetoDevice` で stimulus 不成立。`DiUninstallDevice` path でも live stream 中は query removal veto のままだった |
| recreation + endpoint re-enumeration + manual clean reopen | **Pass（従来 remove-recreate path の bounded recovery）** | run 47475862191 で callbacks=39。fresh eject run では stimulus 不成立のため recreation に進まず、この capability を再確認した run ではない |
| MIDI disappearance/reappearance | NotRun（fresh eject run） | eject stimulus が適用されず MIDI は消失しなかった。先行 run の MIDI disappearance/reappearance は audio invalidation evidence に昇格しない |
| permission denial / bounded xrun / cleanup | Pass | fresh run で permission denial Pass（callbacks=38）、bounded xrun Pass（`in_xruns=1`）、cleanup residue 0 |

## 7. production semantic 変更分類

本 branch は production Rust adapter semantic、cpal vendor semantic、test oracle を変更していない。probe 対象 SHA `1e89cbdf...` で変更したのは、test-signed virtual audio driver の capabilities、harness の documented eject stimulus、およびその説明/comment である。これらは measurement surface であり、positive production fix ではない。eject path が veto された以上、capabilities/harness 追加は評価用 infrastructure であり、open-stream invalidation を改善したとは主張しない。

## 8. evidence-only commit 例外

probe 対象 SHA は measurement-surface commit `1e89cbdffa1ce4f7f083770e7f3b445a16e1e9d4` である。fresh run 47481573995 はこの SHA を checkout して実行された。本 evidence を記録する後続 commit は evidence-only 例外とし、probe SHA から final head までの diff で `tools/`、`drivers/`、`crates/`、`.github/workflows/` の measurement surface diff がゼロであることを確認する。evidence-only commit SHA は self-reference 不可能なため PR 本文に記録する。

## 9. 検証コマンド記録

| コマンド / lane | exit / verdict | 要点 |
| --- | --- | --- |
| `mise run fmt-check` | 0 / Pass | rustfmt 差分なし |
| `mise run check ruviform-audio-device` | 0 / Pass | locked all-target check pass |
| `mise run lint ruviform-audio-device` | 0 / Pass | clippy `-D warnings` pass |
| `mise run test ruviform-audio-device` | 0 / Pass | unit/integration/doc tests pass |
| `mise run lint-audio-real-input` | 0 / Pass | real-device feature lint pass |
| PowerShell parser validation | 0 / Pass | `TestDevice.ps1`、`Invoke-FaultCases.ps1` parser-ok |
| `Test-RemovalQuiescenceGate.ps1` selftest | 0 / Pass | 12/12 pass |
| `actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 / Pass | workflow syntax pass |
| `mise exec -- prek run --files <changed files>` | 0 / Pass | whitespace/YAML/private-key/actionlint hooks pass |
| `mise run build-vaudio-driver` locally | environmental fail / NotRun equivalent | ローカル host に `WindowsKernelModeDriver10.0` build tools/WDK がなく MSB8020。driver source の正否はこの失敗では判断しない |
| EXT-L3 `virtual-audio-driver-probe` targeted dispatch | lane success / case NotRun | probe SHA `1e89cbdf...`、直列 1 本、active run 0 を確認後 dispatch、`gh run watch 47481573995 --exit-status` foreground watch 完了 |

## 10. 残リスク

1. 真の物理 USB removal や、root-enumerated ではない virtual bus が生成する asynchronous disappearance では別結果になり得る。本 Unsupported は現行 root-enumerated virtual endpoint architecture と documented user-mode removal API の範囲である。
2. eject request が `PNP_VetoDevice` だった理由の OS 内部分解（audio service handle、PortCls、root enumerator のどの判定が veto type を作ったか）は公開 artifact だけでは確定できない。ただし open-stream invalidation が進まないという acceptance 上の結論には影響しない。
3. output stream は cpal portable path、input stream は native pathであり、真の surprise removal で error kind が異なる可能性は残る。現行 stimulus ではどちらにも OS error fact が届かなかった。

## 11. pstack Verification

- Runtime Verification: Pass。local canonical mise lanes、PowerShell parser/selftest/actionlint/prek が pass。fresh EXT-L3 artifact id 15916981458 を download/展開し、raw/controller detail、eject veto、endpoint/capture counters、permission/xrun/cleanup evidence を照合した。
- Formal Verification: NotApplicable。proof target/formal harness/依存/検証境界を変更していない。`mise run test-formal` は実行していない。
- session-subagent / independent review: NotRun。worker 指示により helper worker/sub-dispatch を使わず、direct sessionで実施した。
