# rf1118 の device interface と PortCls remove の相関

## 事前登録

Windows Server 2025 x64 の `virtual-audio-driver-probe.yml` を対象ブランチの head で 1 回実行する。同時実行は 1 本。明確なインフラ障害に限り最大 1 回の再試行を検討する。注入結果と欠測は再試行理由から除く。

1. 既存の fault case で、元の render/capture ID が実際に開いた endpoint と一致したことを確認する。両 ID をキーにした `SWD\MMDEVAPI` devnode の Parent と、元の MEDIA devnode 側の Children を照合する。PnPUtil の `/interfaces` 出力で、その devnode の interface path、class GUID、状態を確認する。[PnPUtil の仕様](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/pnputil-command-syntax)
2. `fault-device-loss-timeline-windows-2025.txt` の UTC マイクロ秒で操作の開始・終了と採取区間を照合する。注入前、注入成功直後、stream 解放後の復元前、復元直後、回復ポーリング後の PnP snapshot を参照する。各 snapshot は区間内の観測であり、状態遷移の瞬間は区間内に特定できたイベントから読む。
3. 既存の rf1009 の ETL は別 stream の証拠。今回の fault session の ETL で Kernel-PnP、PortClsEvent、PortCls_AudioEngine、Microsoft-Windows-Audio を採取し、`tracerpt` XML の `System/TimeCreated/@SystemTime` を UTC で合わせる。同じ instance ID、interface path、endpoint ID を持つイベントか、独立に結合できる識別子を持つイベントだけを対象の remove 到達の証拠にする。ETW の起動・停止・デコードの exit、保持範囲、loss、provider ごとのイベント内容を確認する。provider の稼働や別 stream のイベントだけでは remove 到達を判定できない。
4. 同じ ID の `OnDeviceRemoved` が届いたら時刻を記録し、interface の観測区間と `streams_closed` の前後を示す。通知がなければ登録・解除の成功と drop 数、監視終了時刻を確認し、その区間での未観測とする。PortCls の対象 remove がない場合は内部到達を Unsupported とし、遅延の理由を保留する。
5. 復元は、`instance_id=`、`bind_ok=`、復元直後の driver/service/interface、サービス再起動の前後、audio/MIDI の再列挙に分けて読む。列挙・ETW コマンドの実行エラーは観測欠損として記録する。
6. 同じ run で xrun probe、rf1009 negative oracle、permission、MIDI、round-trip、rf1034 baseline と cleanup を確認する。rf1009 positive は driver 側の trigger を独立確認する。非通知 allocation によって注入が成立しない場合は製品 oracle の評価対象外とする。

前回の成功した PnP remove では、稼働中の元 endpoint の両方が active のまま、recreate 中に初めて両方の removed 通知が到着した。復元の audio pair は 0 だった。[前回の実測](../device-loss-hresult-attribution/README.md)

旧 5 run の集計、独立 baseline、優先実験と比較は既存の証拠を参照する。[再集計](../adapter-chunk-attribution/old-run-correlation.md)・[独立 baseline](../adapter-chunk-attribution/run46988650530-correlation.md)・[優先実験](../closeout-reassessment.md)・[SysVAD 比較](../upstream-sysvad-comparison.md)

## Windows EXT-L3 の実測

対象は `scarecrow173/ruviform` の SHA `579ba46285a2155f23fdb1efdd05d8716bd256cf`。GitHub-hosted Windows Server 2025 Datacenter AMD64 10.0.26100 で dispatch 1 回、再試行 0 回。workflow conclusion は success。各 case の結果は下表に記録した。[Run 47219484243](https://github.com/scarecrow173/ruviform/actions/runs/47219484243)・[Artifact 15781372091](https://github.com/scarecrow173/ruviform/actions/runs/47219484243/artifacts/15781372091)

| 対象 | SHA-256 |
| --- | --- |
| Artifact archive（GitHub の digest） | `373c414120da80cac7fbbf679b92cc026f7afb01ad38ab4def22b88ae661acbd` |
| `fault-device-loss-timeline-windows-2025.txt` | `398af4d6ba92b421c3a8231a75c077b1eec93632167c0bf987a7b2acd8d1d443` |
| `fault-device-loss-etw-windows-2025.etl` | `420da00cf84e5982b4aff80171a736b86169f46bedca31bef2cda5f114ab3c70` |
| `fault-device-loss-etw-windows-2025.xml` | `118b556920f9e2ae97553b20c7a56bb25dd7954375ea88eb01344eb731e306ec` |
| 署名済み SYS | `cb2528d31e092878b3b81b257d0ead7bf4ecc3b6fde56e838a75f64d2d663793` |
| INF | `5da93e51d9c7d772286df3287efe2f8e79b0385cbe558382597a1699f85c31b3` |

### 元 endpoint と remove の時系列

元の `ROOT\MEDIA\0000` は Started、service は `RvfVirtualAudio`。PnPUtil は 14 件の有効な interface を返した。例として `WaveSpeaker` は class `{65e8773e-8f56-11d0-a3b9-00a0c9223196}`、`WaveMicIn` は class `{65e8773d-8f56-11d0-a3b9-00a0c9223196}`。元の render `{0.0.0.00000000}.{d63d2172-d0b1-4ab1-9df2-3048060d9fc9}` と capture `{0.0.1.00000000}.{90ec9d44-3981-4fb4-9b95-741d753b62d1}` は、両方の `SWD\MMDEVAPI` devnode の Parent と MEDIA 側の Children で相互に一致した。Rust 側の `endpoint_observer` が選んだ ID も一致した。

| UTC | 観測 |
| --- | --- |
| 22:45:24.602–25.641 | disable。Kernel-PnP 225/1000 が元 devnode の query-remove veto と `audiodg.exe` PID 8028、`RvfVirtualAudio` を記録。controller は disable 失敗と pnputil exit 50 を記録。 |
| 22:45:25.643–25.778 | fallback remove。Kernel-PnP 225/1000 はこの区間にも元 devnode の veto を記録。同じ区間で両 endpoint の SWD interface が無効化され（1143、capture 25.702191、render 25.725367）、SWD devnode が削除された（420）。元 MEDIA devnode にも再起動が必要という記録（1065、25.765818）と削除（420、25.774891）があり、controller の remove は成功を返した。 |
| 22:45:25.780–25.801 | PnPUtil の対象限定列挙で元 MEDIA devnode が消失。復元直前の再列挙でも同じ結果。元 ks interface 個々の無効化時刻は欠測。 |
| 22:45:25.778–36.344 | 元の両 MMDevice は各 100 回の `after_pnp_live` サンプルですべて active。stream を閉じた直後も両方 active。入力 1,143、出力 1,186 callbacks、入出力 error、typed invalidation、discontinuity は 0。 |
| 22:45:36.479–37.994 | stream 解放後、復元前の音声列挙で pair 1。 |
| 22:45:38.186370 | Kernel-PnP 1010 が元 MEDIA devnode の surprise removal を記録。これは再作成開始後。 |
| 22:45:38.206041、38.212541 | Microsoft-Windows-Audio 65 が元 render、capture の順に `NewState=4`（NOTPRESENT）を記録。 |
| 22:45:38.221297、38.223245 | MMDevice `OnDeviceRemoved` が元 render、capture の順に到着。各 SWD interface 無効化から約 12.5 秒。通知登録・解除は成功、drop は 0。 |

PnP の削除が成功した時点で SWD の interface と devnode は無効化・削除されていた。一方、同じ ID の MMDevice の失効は再作成中まで観測されなかった。実測では MMDevice 側の状態変更から通知までは約 11–15 ms だった。主な時間差は PnP 側の interface 無効化から MMDevice 側の状態変更までにある。Kernel-PnP の 225/1000 と 1065 は、列挙からの削除と元 stack の remove 完了を区別する根拠になる。理由の確定には stack 内の到達と解放の観測が必要。

ETW の起動、停止、XML 変換は exit 0。164,485 events、`EventsLost=0`、`BuffersLost=0`。Kernel-PnP 6,571 件、Microsoft-Windows-Audio 154,358 件、PortCls_AudioEngine class GUID 56 件、PortCls_Position class GUID 3,478 件。両 PortCls class の最終レコードは 22:45:36.342 より前で、payload から元 devnode に結び付く remove の dispatch/完了を確認できなかった。Kernel-PnP 1010 は PnP の surprise removal 記録。PortCls 内部到達は Unsupported。raw capture の 4,574 呼び出しは全件成功、drop 0。remove 成功から stream 解放までの 4,065 呼び出しもすべて `0x00000000`。CPAL 内部 render HRESULT と元 stack が解放を待った条件は欠測。

### 再作成後に audio pair が 0 の境界

| 段階 | 観測 |
| --- | --- |
| devnode 作成 | 22:45:38.032167 に `ROOT\MEDIA\0001` を記録。 |
| INF bind | 22:45:38.173000 に Kernel-PnP 400 の `oem12.inf`、`Status=0x0`。TestDevice は 38.227531 に `bind_ok=True`、直後に新 devnode の `reboot_required=False` を出力。 |
| デバイス開始 | 22:45:38.185241 に Kernel-PnP 218 が `\Driver\RvfVirtualAudio` の `0x80000011` を記録。411 と PnPUtil は Code 10（`CM_PROB_FAILED_START`）。WDK 10.0.26100.0 の `shared/ntstatus.h` では同値は `STATUS_DEVICE_BUSY`。[Code 10 の仕様](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/cm-prob-failed-start) |
| device interface と endpoint | 新 devnode の復元直後と回復待ち後の PnP snapshot に interface 行も Children もなかった。回復待ち後の接続済み AudioEndpoint は 0。 |
| service 再起動と再列挙 | AudioEndpointBuilder と Audiosrv は再起動後に Running。45 秒の回復待ちで 10 poll、音声 pair 0、WinMM port の再出現なし。元 ID の GetDevice は `0x80070490`、capture reopen は `no input devices on this host`。 |

復元時に最初に確認できた失敗は、新 devnode の INF bind 後のデバイス開始。新 devnode の start failure は元 devnode の PnP surprise removal より約 1.13 ms 早い。コード上では `StartDevice` が最初に `NewAdapterCommon` を呼び、この関数は single-instance guard が占有中なら `STATUS_DEVICE_BUSY` を返す。元インスタンスの破棄はその guard を解放する。順序と戻り値は guard が占有されたまま新 start が来た可能性を支持する。戻り値の発生箇所と元 adapter の refcount は未観測であり、これらの原因帰属は Unsupported。次に必要な最小観測は、元 devnode の `IRP_MN_SURPRISE_REMOVAL`・`IRP_MN_REMOVE_DEVICE`、`PcDispatchIrp` の到達と戻り、新 devnode の `NewAdapterCommon` の guard 判定、元 `CAdapterCommon` の破棄を同じ UTC/QPC 区間で記録すること。[StartDevice](https://github.com/scarecrow173/ruviform/blob/579ba46285a2155f23fdb1efdd05d8716bd256cf/drivers/rvf-virtual-audio/adapter.cpp#L1119)・[guard と破棄](https://github.com/scarecrow173/ruviform/blob/579ba46285a2155f23fdb1efdd05d8716bd256cf/drivers/rvf-virtual-audio/common.cpp#L634-L702)

照合を再現するには、timeline の `utc_us` を UTC に変換し、ETW XML の `System/TimeCreated/@SystemTime` と合わせる。Kernel-PnP の 225、1000、1065、420、1010、1143、218、411 を抽出し、`DeviceInstanceId`、`InstanceId`、`DeviceInstance`、`DriverName` または `SymbolicLink` の対象 ID を確認する。Microsoft-Windows-Audio の 65 は `DeviceId` と `NewState` を参照する。PortCls の class 件数は `ExtendedTracingInfo/EventGuid` で集計する。状態の根拠は `fault-device-loss-pnp-*-windows-2025.txt`、ETW loss の根拠は XML ヘッダーと `fault-device-loss-etw-windows-2025-summary.txt`。

### 同じ run の非回帰

| Case | Verdict | 観測 |
| --- | --- | --- |
| device_loss_audio | Unsupported | PnP fallback remove は成立。稼働中の音声 endpoint 失効は未成立。復元は上記の新 devnode start failure で止まった。 |
| xrun_probe | Pass | 900 ms stall、typed xrun 1、discontinuity 2、forward gap 1（42,624 frames）、callback 再開。 |
| rf1009 positive | 注入未成立 | controller の positive oracle は Fail。driver trigger は `blocked-by-non-notification-allocation`。製品の overflow 動作は評価対象外。 |
| rf1009 negative | Pass | frame 9,600 から 1,440 frames の gap と driver zero-fill。typed xrun、discontinuity、forward gap 各 0。両 rf1009 case の registry cleanup は `cleared`。 |
| permission denial | Pass | `permission_denied`、権限復元後の reopen、38 capture callbacks。 |
| MIDI と audio round-trip | Pass | MIDI の消失 oracle、WinMM loopback、OS endpoint → L1 MIDI、48 kHz audio round-trip と F32 stereo の独立チャンネルを確認。MIDI の再出現は未観測。 |
| rf1034 baseline | Pass | 332 callbacks、158,976 frames、raw/effective regressions 0/0、playback regressions と overlap 0。round-trip 側も raw/effective 0/0。 |
| cleanup | Pass | unprovision exit 0、leftovers 0、errors 0。fault と xrun controller の harness problems は各 0。今回の ETW stop は exit 0。 |

非回帰の出典は `fault-cases-results-windows-2025.json`、`xrun-cases-windows-2025/`、`os-endpoint-run-metadata-windows-2025/`、`stage-stream-roundtrip-windows-2025.txt`、`vaudio-unprovision-state.json`。timestamp regression の原因・修正、他 OS、Consumer の正式受入は別の検証。

## ローカル検証

対象は `579ba46285a2155f23fdb1efdd05d8716bd256cf` の実装差分。Windows 11 Pro x64、OS build 26300.9974。

| コマンド・検証 | Exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device`、同 `--features real-device` | 0 | Pass |
| `mise run lint ruviform-audio-device`、同 `--features real-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | 114 件 Pass |
| `mise run test ruviform-audio-device --features real-device` | 0 | 137 件 Pass、provision が必要な 12 件は NotRun |
| PowerShell parser と観測ヘルパーの self-test | 0 | Pass。既存の NVIDIA 音声 endpoint と親 devnode の相互参照、interface GUID、UTF-8 への保存、実行ファイル欠落時の観測結果を確認 |
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 | Pass |
| `mise exec -- prek run` | 0 | Pass |

ローカルの self-test は既存 endpoint を読み取る。仮想ドライバーの fault case と ETW の実効性は Windows EXT-L3 で判定する。macOS/Linux の実行と追加の形式的検証は NotRun。統合検証は merge 後の対象 SHA の CI を使う。
