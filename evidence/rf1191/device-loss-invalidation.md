# rf#1191 device loss typed invalidation — 第一境界と正式 Unsupported 分類

- 対象 Issue: https://github.com/scarecrow173/ruviform/issues/1191
- branch: `fix/1191-device-loss-typed-invalidation`
- 診断 base `origin/main`: `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`
- 診断時の現行コード: 上記 base と同一（本ファイル作成時点では production/test harness code 非変更）
- OS/Arch: Windows 2025 x64（EXT-L3 runner）/ ローカル検証 Windows x64
- 実行日: 2026-12-05
- Worker: Orca dispatched worker（task_815c8c5248eb / dispatch ctx_1d5fe3f06830）
- 参照 artifact: run [47374667605](https://github.com/scarecrow173/ruviform/actions/runs/47374667605) @ `a349fff3ec7db049b1d69881f51000e4f57e0c8e`（artifact `virtual-audio-driver-probe-windows-2025-attempt-1` id `15862138593`）、run [47300558606](https://github.com/scarecrow173/ruviform/actions/runs/47300558606) @ `2962787998372d21ca4d7eadf8cae8f5cb6e27a6`（artifact id `15823748458`）
- fresh EXT-L3 run: run [47475862191](https://github.com/scarecrow173/ruviform/actions/runs/47475862191) @ probe 対象 SHA `0d97222eab349694534e2a4043114ea97cd6edb4`、attempt 1、job conclusion `success`、artifact `virtual-audio-driver-probe-windows-2025-attempt-1` id `15914323105`

## 1. 結論

**第一境界は Windows PnP の orderly/query removal と shared-mode audio client handle の境界である。** root-enumerated な仮想 devnode を user-mode から削除する刺激では、live stream を保持する `audiodg.exe` が query removal を veto し、removal IRP は stream が live の間 driver へ到達しない。driver removal、MMDevice endpoint invalidation、WASAPI error、cpal/native adapter mapping のどれも、まだ発生していない device loss fact を欠いている。したがって、現行の仮想 endpoint と user-mode remove stimulus では、open-stream typed invalidation を公開契約上再現できない。

本 slice はこの case を **正式 Unsupported** と分類する。Unsupported は Pass ではなく、rf#1186 と同じく「契約上 stimulus が成立しない」という evidence-backed classification である。`typed-invalidation-not-surfaced` の raw verdict は観測 gap を示す harness detail であり、この formal classification そのものではない。typed invalidation oracle の success 条件、production semantic、adapter public contract、driver semantic、harness の fail-closed vocabulary は変更していない。

### 1.1 因果の要点（run 47374667605）

| 時刻（UTC） | fact |
| --- | --- |
| 16:30:04.581 | test は live stream を確認（input callbacks=1、output callbacks=5）して ready file を書いた |
| 16:30:05.206 / 16:30:06.320 / 16:30:06.411 | Kernel-PnP が `ROOT\MEDIA\0000` の query removal round を開始し、各 round で `audiodg.exe` が removal/ejection を停止し、event 1000 が `could not be query removed as the removal was vetoed` / `Vetoed By: ROOT\MEDIA\0000\Driver\RvfVirtualAudio` を記録した |
| 16:30:06.452 | devnode deletion event 420 は出たが、driver lifecycle にはこの時点で removal IRP がなかった |
| 16:30:06.454 | controller の user-mode remove invocation は success を返し、stimulus file を書いた |
| 16:30:06.454–16:30:17.058 | live stream の capture API は `GetNextPacketSize` 2025 回、`GetBuffer` 1012 回、`ReleaseBuffer` 1012 回、すべて HRESULT `0x00000000`。endpoint state は render/capture 各 103 sample で全て `DEVICE_STATE_ACTIVE (1)`。MMDevice notification は 0 件。typed invalidation、backend error、clock discontinuity は 0 |
| 16:30:08.521 | 2 秒後の control probe は input/output stop/start とも `Ok(())` だった。ただし adapter の start/stop は worker queue への enqueue 成功であり、backend removal の同期証拠ではない |
| 16:30:17.058 | test は input/output stream を close し、observed file を書いた |
| 16:30:18.898–16:30:20.236 | harness は recovery 用に AudioEndpointBuilder / Audiosrv を restart した。stream close 後である |
| 16:30:18.901 | 初めて元 render/capture endpoint の `state_changed state=4` と `removed` notification が出た。stream close から約 1.84 秒後、service restart 開始から約 3 ms 後である |
| 16:30:19.175–16:30:19.176 | driver に `PnpEnter Minor=23`（surprise removal）と続けて `Minor=2`（remove）が到達し、same FDO で `AdapterGuardReleaseEnd RemainingInstances=0` → `PcDispatchIrpReturn Minor=2 Status=0` が揃った |
| 16:30:35.887–16:30:38.755 | gate satisfied 後に recreate、endpoint re-enumeration、manual capture reopen（callbacks=38）が成功した |

artifact 参照: `fault-device-loss-timeline-windows-2025.txt`、`fault-device-loss-etw-windows-2025.xml`、`fault-device-loss-removal-wait-windows-2025.json`、`fault-device-loss-result-windows-2025.txt`、`fault-device-loss-observed-windows-2025.txt`、`fault-audio-during-disable-windows-2025.txt`、rf#1118 の curated `evidence/rf1118/removal-positive-path/ext-l3-47374667605-timeline-extract.json` / `ext-l3-47374667605-summary.json`。

### 1.2 独立確認（run 47300558606）

| fact | 値 |
| --- | --- |
| live stream 中の endpoint | remove invocation 成功後から stream close まで render/capture 各 103 sample で `DEVICE_STATE_ACTIVE (1)`、MMDevice notification 0 件 |
| live stream 中の capture API | `GetNextPacketSize` 2031 回、`GetBuffer` 1016 回、`ReleaseBuffer` 1016 回、すべて HRESULT `0x00000000` |
| query removal | 3 round とも `audiodg.exe` veto。`run47300558606-pnp-veto-analysis.json` の `finding` は live stream 中の全 round veto を記録する |
| removal lifecycle | test-owned stream destroy 後も trace window 終了（stream close から約 35 秒後）まで `AdapterGuardReleaseEnd` と successful remove dispatch は 0 件。gate verdict は `quiescence_timeout`、normalized case verdict は NotRun |
| result | raw detail は `typed-invalidation-not-surfaced; recovery_observation=restore-signal-missing` |

run 47300558606 は「10 秒の observation window を延ばせば invalidation が出た」という仮説を否定する。service restart などで OS audio handle を解放しない限り、query removal は進まず、少なくとも 35 秒経っても removal lifecycle に到達しなかった。

## 2. 4 境界の独立評価

### 2.1 virtual driver PnP/removal semantic

| 種別 | 内容 |
| --- | --- |
| fact（artifact） | run 47374667605 では、veto されていた間 driver lifecycle ETW に removal IRP がなく、service restart 後の 16:30:19.175813 に `PnpEnter Minor=23`、続いて `Minor=2` が同じ FDO `0xFFFF9A8B8D52EC60` に到達した。`AdapterGuardReleaseEnd RemainingInstances=0` と `PcDispatchIrpReturn Minor=2 Status=0` は 0.36 ms 内に揃い、recreate は `start-not-busy-observed` だった。run 47300558606 では veto 継続中に driver lifecycle event が出なかった |
| fact（現行コード） | driver は `IRP_MN_REMOVE_DEVICE` / `IRP_MN_SURPRISE_REMOVAL` / `IRP_MN_STOP_DEVICE` で `CAdapterCommon::Cleanup()` と `Release()` を行い、PortCls へ dispatch する（`drivers/rvf-virtual-audio/adapter.cpp:1351-1368`, `1387-1394`）。interface 登録自体は start/provisioning 側の責務であり、remove 到達前に driver が能動的に endpoint invalidation を起こす経路はない |
| inference | driver の remove handling は、実際に IRP が届いた時点では gate/recreate まで動いた。typed invalidation が出ない第一原因は driver の remove dispatch defect ではなく、removal IRP が live stream 中に到達しないことである |
| unresolved | 真の surprise removal が driver/PortCls へ届いた場合に、既存 open pin が OS contract どおり invalidate されるかは、この stimulus では未検証。driver が仮想 device loss を自作して OS へ偽装する API は公開契約上確認できなかった |
| owner | 第一境界の owner は driver ではなく Windows PnP/audio service の removal arbitration。仮想 bus 設計を変えない限り in-lease driver fix はない |

### 2.2 WASAPI/OS notification

| 種別 | 内容 |
| --- | --- |
| fact（artifact） | run 47374667605 では、remove invocation 後 10.6 秒の live observation 中、両 endpoint は active、MMDevice notification 0、capture API は全て成功だった。endpoint removal notification は stream close + service restart 開始後の 16:30:18.901 に初めて出た。run 47300558606 でも live observation 中の notification は 0 だった |
| fact（現行コード） | test の `EndpointTrace` は provisioned endpoint ID を検証して `IMMNotificationClient` を登録し、`OnDeviceStateChanged` / `OnDeviceRemoved` / `OnDefaultDeviceChanged` を落とさず drain している（`crates/ruviform-audio-device/tests/virtual_endpoint.rs:731-978`）。artifact の endpoint observer unregistration は `Ok(())`、`dropped_notifications=0` だった |
| inference | OS notification layer は observer の欠測ではなく、invalidation event 自体が stream close 後まで発生しなかった。観測対象 endpoint は runner 上の唯一の virtual pair で default endpoint でもあったが、pinned endpoint ID を明示して開いているため、default-device change monitor の有無はこの case の direct cause ではない |
| unresolved | AudioEndpointBuilder / Audiosrv のどの内部 handle が veto の直接原因かは Kernel-PnP event だけでは分解できない。`audiodg.exe` が veto したことは確定だが、service 内部参照の詳細は OS 内部実装である |
| owner | Windows audio service / MMDevice / PnP notification 境界 |

### 2.3 cpal/native adapter mapping

| 種別 | 内容 |
| --- | --- |
| fact（artifact） | live stream 中の raw capture API HRESULT は全て `0x00000000` で、`AUDCLNT_E_DEVICE_INVALIDATED` や `ERROR_DEVICE_NOT_CONNECTED` 相当は一度も adapter に届かなかった。`in_errors=0`、`out_errors=0`、`invalidated=0`、`discontinuities=0`。stream close 後の reopen は別 stream で成功した |
| fact（現行コード） | native input は `AUDCLNT_E_DEVICE_INVALIDATED` / `AUDCLNT_E_ENDPOINT_CREATE_FAILED` を control path `DeviceNotFound`、error-callback path `StreamInvalidated` に写像し、`AUDCLNT_E_RESOURCES_INVALIDATED` を `StreamInvalidated` に写像する（`crates/ruviform-audio-device/src/wasapi_input.rs:233-249`）。cpal mapping も `DeviceNotAvailable` を context 別に `DeviceNotFound` / `StreamInvalidated` に写像する（`crates/ruviform-audio-device/src/error.rs:45-58`） |
| fact（現行コード） | pinned endpoint activation は `IMMDevice::Activate` を使い、default-device monitor は付かない（`wasapi_input.rs:492-514`, `1338-1368`）。vendored cpal も `DeviceHandle::Specific` では monitor を作らない（`vendor/cpal-0.18.2/src/host/wasapi/device.rs:548-557`）。ただし packet/control error は monitor なしでも error callback へ mapping される設計である |
| fact（現行コード） | start/stop の `Ok(())` は `push_command` の enqueue/`SetEvent` 成功を意味し（`wasapi_input.rs:1245-1265`）、backend の同期 HRESULT ではない。worker 内の backend error は error callback へ写像される |
| inference | adapter mapping は入力 fact を落とした第一境界ではない。落とすべき OS error fact が存在しなかった。pinned endpoint に default monitor がないことは design fact だが、今回の zero invalidation を説明する根因ではない。endpoint removal notification 自体も stream close 前に発生していない |
| unresolved | 真の surprise removal 時に pinned endpoint の packet/control API が `AUDCLNT_E_DEVICE_INVALIDATED` を返すか、output side cpal stream がどの error kind を出すかは未検証のまま残る |
| owner | adapter は mapping owner だが、本 slice で修正すべき欠陥 fact は確認できなかった。cpal vendor 編集は行っていない |

### 2.4 fault harness stimulus/timing/control

| 種別 | 内容 |
| --- | --- |
| fact（現行コード） | controller は disable 失敗時に `Invoke-TestDeviceState 'remove'` を呼び（`tools/virtual-audio-driver/Invoke-FaultCases.ps1:699`）、user-mode invocation success 直後に stimulus file を書く（同 711-714）。test は stimulus file 後 10 秒を上限に live observation し、2 秒後に stop/start probe、最後に stream を drop して observed file を書く（`crates/ruviform-audio-device/tests/virtual_endpoint.rs:1214-1280`）。controller は observed file を待ってから AudioEndpointBuilder / Audiosrv を restart し、lifecycle gate 後に recreate する（`Invoke-FaultCases.ps1:719-744`） |
| fact（artifact） | remove invocation success は driver removal の成立を意味しなかった。veto 中は endpoint active/notification なし/capture success が続き、service restart 後にだけ removal lifecycle が進んだ |
| inference | harness は「実際の removal 前に measurement window を閉じる」 timing mismatch を持つ。しかし window extension は修正にならない。run 47300558606 では stream close 後も service restart なしに 35 秒経って removal lifecycle が進まず、open handle を保ったまま query removal を通す方法がないためである。control probe も removal surface を隠していない。raw capture API と endpoint state が success/active であり、隠せる invalidation fact が存在しなかった |
| unresolved | virtual bus を新設して OS 側から asynchronous surprise removal を起こす、または Windows が documented な force removal を提供するかは、この slice の lease と既存 driver architecture の外である |
| owner | harness は stimulus owner だが、現行 architecture 内で contract を維持した positive fix はない。fake invalidation を注入する harness fix は禁止事項に該当する |

## 3. 公開契約に基づく正式 Unsupported の根拠

1. Microsoft の query-remove contract は、user-mode application と kernel driver に removal query を通知し、application は handle を閉じるか query を fail できると定める。open handle は query remove の成功を妨げる。参照: [Handling an IRP_MN_QUERY_REMOVE_DEVICE Request](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/handling-an-irp-mn-query-remove-device-request)、[Registering for Notification of Device Interface Arrival and Removal](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/registering-for-notification-of-device-interface-arrival-and-device-removal)。
2. surprise removal は bus driver が device の消失を検出した物理/バスイベントである。参照: [A User Unplugs a Device](https://learn.microsoft.com/en-us/windows-hardware/drivers/wdf/a-user-unplugs-a-device)。root-enumerated `ROOT\MEDIA\0000` には、この case で independent な physical bus disappearance を起こす仕組みがない。
3. `DiUninstallDevice` は devnode uninstall API であり、Flags は Windows 7 以降 0 でなければならない。open handle を無視して surprise removal へ変換する documented force semantics はない。参照: [DiUninstallDevice function](https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-diuninstalldevice)。
4. 実測はこの contract と一致する。user-mode invocation は devnode deletion event を伴っても、veto 中は driver removal・endpoint invalidation・WASAPI error に進まない。service restart で OS audio handle が解放された後にだけ removal lifecycle が進んだ。

したがって、positive fix に必要なのは harness timeout の延長や adapter mapping の追加ではなく、asynchronous surprise removal を生成できる virtual bus/device architecture か、OS が提供する documented force-removal contract である。どちらもこの slice の編集 lease 内の局所修正ではなく、現行仮想 endpoint では再現不能と確定する。driver が removal を受けていない段階で stream invalidation を自作することは、device loss fact の偽装であり fake fix である。

## 4. capability 分離

| capability | verdict | evidence | 解釈 |
| --- | --- | --- | --- |
| open-stream typed invalidation | **Unsupported（正式）** | live stream 中は removal が veto され、driver/OS/adapter に invalidation fact が届かなかった。fresh run の raw case verdict は `Unsupported` のまま Pass に繰り上げない | `StreamInvalidated` または同一 live stream の契約上 control-path `DeviceNotFound` は未観測。manual reopen や endpoint disappearance を代用にしない |
| device recreation + endpoint re-enumeration + manual clean reopen | **Pass（bounded recovery capability）** | run 47374667605 で callbacks=38、fresh run 47475862191 でも gate satisfied + endpoint pair 1 + capture clean open-start-stop callbacks=39 | 既存 stream の自動復旧・透過的 recovery ではない。stream close 後の manual reopen capability である |
| MIDI disappearance/reappearance | Pass | MIDI loopback が removal 中に消え、recreate 後に再出現した | audio open-stream invalidation evidence に昇格しない |
| permission denial / negative injection / bounded xrun probe / PCM round-trip / cleanup | 非退行確認対象 | fresh run 実測を §5/§6 に記録する | typed invalidation evidence に昇格しない |

## 4.1 evidence-only commit 例外

Coordinator 承認に基づき、probe 対象 SHA `0d97222eab349694534e2a4043114ea97cd6edb4` で EXT-L3 を実走し、run 結果を記録する後続 commit は evidence-only 例外とする。probe 実走 SHA から head までの diff は `evidence/rf1191/device-loss-invalidation.md` のみであり、`tools/`、`drivers/`、`crates/`、`.github/workflows/` を含む measurement surface diff はゼロでなければならない。run 結果を記録した primary evidence-only commit SHA は `64456accb110e007e3bce10a00d9c47b70e89020`。この SHA を追記する commit も evidence-only であり、final head SHA は PR 本文に記録する。記録後に measurement surface の再修正が必要になった場合は probe SHA で再実行する。

## 5. fresh EXT-L3 run（Required targeted manual lane）

**実施済み。** dispatch 前の `gh run list --workflow virtual-audio-driver-probe.yml` では active run 0 件であり、同一 SHA 同時実行 1 本の制約を満たした。`gh workflow run virtual-audio-driver-probe.yml --ref fix/1191-device-loss-typed-invalidation` で 1 本だけ起動し、`gh run watch 47475862191 --exit-status` を foreground で完了まで待った。workflow job conclusion と case verdict は混同しない。

| 項目 | 値 |
| --- | --- |
| probe 対象 SHA | `0d97222eab349694534e2a4043114ea97cd6edb4`（branch head as dispatched） |
| run | [47475862191](https://github.com/scarecrow173/ruviform/actions/runs/47475862191), attempt 1, conclusion `success`, job `vaudio-probe (windows-2025)` 8m0s |
| artifact | `virtual-audio-driver-probe-windows-2025-attempt-1`, artifact id `15914323105`, size 14,933,703 bytes, expired=false |
| artifact 参照方法 | `gh run download 47475862191 --dir <local-dir>`。本 evidence では展開後の `fault-cases-results-windows-2025.json`、`fault-device-loss-timeline-windows-2025.txt`、`fault-device-loss-etw-windows-2025.xml`、`fault-device-loss-removal-wait-windows-2025.json`、stage logs、`xrun-cases-windows-2025/*.json` を参照した |
| `device_loss_audio` | **Unsupported**。expected `streaminvalidated-or-control-device-not-found+reopen`、observed `invalidated_0; control_error_kind_0; discontinuities_0; recovery_re-enumerated-device__Ruviform-Cable-Output...; clean-open-start-stop; callbacks_39`、detail `stimulus=remove-recreate; typed-invalidation-not-surfaced`。raw line でも `result=unsupported` であり Pass に繰り上げない |
| endpoint identity（removal 前） | render `{0.0.0.00000000}.{feb5dfb8-b8ef-4ded-b842-77cd27d9c9ad}`、capture `{0.0.1.00000000}.{a3ea2153-0eca-4993-af12-1aac9c38f27a}`、devnode `ROOT\MEDIA\0000` |
| endpoint identity（recreate 後） | render `{0.0.0.00000000}.{f20217cc-2113-4d29-a682-148307231c41}`、capture `{0.0.1.00000000}.{37363d76-6afa-42e7-97e7-cb89925e4c0c}`。どちらも AudioEndpoint `Started`、parent `ROOT\MEDIA\0000`、MMDevice state active |
| cleanup | cleanup-stage `devnode` / `driver-store` / `cert` / `consent` / `service` / `residue-check` すべて `status=ok`、`leftovers=0`、unprovision terminal `status=ok` |

### 5.1 fresh run の device-loss lifecycle

| 時刻（UTC） | fact |
| --- | --- |
| 04:02:28.926–04:02:29.095 | controller の remove invocation は success を返した。stimulus file completed は 04:02:29.0971401 |
| 04:02:27.968 / 04:02:28.942 / 04:02:29.038 | Kernel-PnP event 830/831/832 の query removal round が 3 回あり、各 round で event 225 が `audiodg.exe` process id 8676 による removal/ejection 停止、event 1000 が `could not be query removed as the removal was vetoed` / `Vetoed By: ROOT\MEDIA\0000\Driver\RvfVirtualAudio` を記録した。最初の round は controller remove begin 前の disable 試行に対応する |
| 04:02:29.093 | devnode deletion event 420 が出たが、この時点では driver lifecycle removal は未達だった |
| 04:02:29.095–04:02:39.737 | live stream observation window。capture API は `GetNextPacketSize` 2034 回、`GetBuffer` 1017 回、`ReleaseBuffer` 1017 回で nonzero HRESULT 0 件。endpoint state は render/capture 各 124 sample で全て state `1`。MMDevice notification 0 件 |
| 04:02:39.737 | test stream close。`in_callbacks=1212`、`out_callbacks=1263`、`in_errors=0`、`out_errors=0`、`invalidated=0`、`discontinuities=0` |
| 04:02:41.815–04:02:43.173 | harness は stream close と observed file 後に AudioEndpointBuilder / Audiosrv restart を行い、overall_exit=0 |
| 04:02:41.818 | 元 render/capture endpoint で初めて `state_changed state=4` と `removed` notification が出た。stream close から約 2.08 秒後、service restart 開始から約 3 ms 後 |
| 04:02:42.090767–04:02:42.091005 | same-FDO lifecycle で `AdapterGuardReleaseEnd RemainingInstances=0` → `PcDispatchIrpReturn Minor=2 Status=STATUS_SUCCESS` が揃った |
| 04:02:58.705 | removal wait verdict `gate_satisfied`、weak terminal observed、recovery_allowed=true |
| 04:02:59.209 | restore file `restored stimulus=remove-recreate` |
| 04:03:01.671 | recovery observation は `re-enumerated device="Ruviform Cable Output..."; clean open-start-stop; callbacks=39` |
| 04:03:05.491 | recovery surface poll は audio pair count 1、MIDI present true、polls=1 で success |

この fresh run は診断 run 47374667605 と同じ境界を再現した。typed invalidation の欠如は adapter が受けた error を落とした結果ではなく、stream close と audio service restart 前に removal/invalidation fact が発生しない結果である。

## 6. 非退行判定

**変更範囲に対する非退行あり（fresh EXT-L3）。** production/test harness code を変更していないため期待どおり既存挙動を維持した。positive `capture-overflow-drop-input` は rf#1186 の正式 Unsupported のままであり、Fail へ戻っていない。

| case / lane | fresh verdict | observed/detail | 判定 |
| --- | --- | --- | --- |
| `permission_denial_audio` | Pass | `capture-open-error_permission_denied` + post-restore reopen、callbacks=38、detail `os-consent-deny-mapped-exactly-and-allow-restored` | 非退行 |
| bounded stall `xrun_probe` | Pass | `stall_ms_900; in_xruns_1; discontinuities_2; forward_gaps_1; errors_3`、detail `capture-xrun-observed-after-stall` | 非退行 |
| negative injection `capture-content-gap-input-negative` | Pass | detail `sample-gap-without-typed-xrun-or-discontinuity`、injection cleanup `cleared` | 非退行 |
| positive injection `capture-overflow-drop-input` | Unsupported（期待値） | `unsupported-positive-overflow-non-notification-allocation`、trigger `blocked-by-non-notification-allocation`、typed xrun 0。rf#1186 の正式 Unsupported 維持 | 非退行（Fail ではない） |
| PCM render→capture round-trip | Pass | `render_capture_round_trip` Pass、stereo preserve oracle Pass、7 tests passed / 0 failed | 非退行 |
| endpoint / MIDI / os-endpoint wiring stages | Pass | workflow stage は全て exit 0。MIDI device-loss observation は before=True、during=False、after=True | 非退行 |
| cleanup | Pass | devnode removed、driver package deleted、certificate/consent/service restored、residue `leftovers=0` | 非退行 |

## 7. production semantic 変更分類

**production semantic 非変更。** 本 slice は driver、adapter、cpal vendor、test oracle、harness controller、workflow を変更しない。公開契約・rollback・round-trip/permission/xrun/cleanup への production impact は発生しない。evidence/docs のみの変更であり、docs index は編集しない。

## 8. 代替観測と残リスク

代替観測として残るのは、stream close 後の device recreation、endpoint re-enumeration、manual clean reopen、MIDI disappearance/reappearance、permission denial、negative injection、bounded xrun probe、PCM round-trip、cleanup である。これらは open-stream typed invalidation evidence に昇格しない。

残リスクは次のとおりである。

1. production の物理 USB removal や真の surprise removal が、error callback `StreamInvalidated` または control-path `DeviceNotFound` として surface するかは未検証である。
2. pinned non-default endpoint と default endpoint で通知/error propagation が異なる可能性がある。今回の endpoint は runner 上で default だったが、test は pinned endpoint ID を使って開いた。default-only monitor の有無は今回の因果ではないが、真の surprise removal での差は未検証である。
3. output stream 側は cpal portable path であり、input native pathと error surface が異なる可能性がある。今回は両方とも error 0 で、差分は観測できなかった。
4. adapter mapping unit test は raw HRESULT を受けた場合の写像を確認するが、OS がその HRESULT を生成することは証明しない。

## 9. 検証コマンド記録

ローカル検証は変更範囲に比例した検証であり、merge 後統合 CI の代替ではない。fresh EXT-L3 は targeted manual lane であり full CI の代替ではない。

| コマンド | OS | exit | verdict | 要点 |
| --- | --- | ---: | --- | --- |
| `mise run fmt-check` | Windows x64 | 0 | Pass | production/test code 非変更でも canonical lane を実行し差異なし |
| `mise run check ruviform-audio-device` | Windows x64 | 0 | Pass | `cargo check --locked --all-targets -p ruviform-audio-device` 成功 |
| `mise run lint ruviform-audio-device` | Windows x64 | 0 | Pass | `clippy -D warnings` 成功 |
| `mise run test ruviform-audio-device` | Windows x64 | 0 | Pass | unit/integration/doc tests 成功（manual virtual endpoint lane は ignored/0 run） |
| `mise run lint-audio-real-input` | — | — | NotRun（条件付き対象外） | `crates/ruviform-audio-device/**` 非変更 |
| `mise run build-vaudio-driver` | — | — | NotRun（条件付き対象外） | driver 非変更 |
| PowerShell parser validation | — | — | NotRun（条件付き対象外） | `.ps1` / `.psm1` 非変更 |
| `Test-RemovalQuiescenceGate.ps1` | — | — | NotRun（条件付き対象外） | removal quiescence / handle-release / gate logic 非変更 |
| `actionlint .github/workflows/virtual-audio-driver-probe.yml` | — | — | NotRun（条件付き対象外） | workflow 非変更 |
| `mise exec -- prek run --files evidence/rf1191/device-loss-invalidation.md` | Windows x64 | 0 | Pass | whitespace/EOF/line-ending/private-key checks passed |

## 10. pstack Verification

- Runtime Verification: local canonical mise lanes Pass（`fmt-check`/`check`/`lint`/`test`、すべて exit 0）。prek Pass（exit 0）。fresh EXT-L3 artifact verification Pass（run 47475862191 artifact id 15914323105 を download/展開し、device-loss、fault/xrun/round-trip/cleanup evidence を照合）。
- Formal Verification: NotApplicable。本 slice は proof target、formal harness、依存、検証境界、production/test code を変更せず、evidence-backed classification のみを記録する。`mise run test-formal` は実行していない。
- session-subagent / independent review: NotRun。worker 指示により sub-dispatch/helper worker を使わず、調査・分類・文書化を direct session で実施した。pstack session subagent も使用していない。
