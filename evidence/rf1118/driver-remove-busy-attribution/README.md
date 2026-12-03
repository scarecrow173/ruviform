# rf1118 の driver remove と STATUS_DEVICE_BUSY の帰属

前回は新 devnode の start failure が元 devnode の Kernel-PnP surprise removal より約 1.13 ms 早かった。今回は同じ disable → fallback remove → recreate の経路で、テスト署名ドライバーの guard 判定を採取する。[前回の実測](../device-interface-portcls-correlation/README.md)

## 計測と判定

- Windows Server 2025 x64 の `virtual-audio-driver-probe.yml` を対象 SHA で 1 回 dispatch する。同時実行は 1 本。明確なインフラ障害時のみ再試行を最大 1 回検討する。注入未成立と欠測はその run の結果として記録する。
- `fault-device-loss-etw-*.etl` で `Ruviform.VirtualAudio.Lifecycle` を既存の Kernel-PnP、PortCls、Microsoft-Windows-Audio と同時採取する。イベントの `Qpc` と `QpcFrequency` でドライバー内の順序を読み、ETW の `SystemTime` で controller と MMDevice 通知の UTC に合わせる。QPC はイベントを発行する時点のサンプル。
- `DeviceIdentity` の成功した `InstanceId` を PnP と controller の元・新 devnode ID に結び付ける。同じ FDO と IRP の組で PnP の到達・PortCls 呼び出し・戻りを照合する。ポインター値は対象区間内の照合に使う。IRP minor `0x17` は surprise removal、`0x02` は remove、`0x00` は start。IRP の非同期最終完了は Unsupported。PortCls の戻りに `STATUS_PENDING` が出た場合も dispatch return までが観測の範囲。
- 新 devnode の `AdapterGuardDecision.PreviousInstances` と、その `NewAdapterCommonExit`、`StartDeviceExit` を照合する。判定値が非ゼロで双方が `0x80000011` なら guard 拒否を直接確認できる。判定値がゼロなら、後続の status と照合して start failure の範囲を絞る。元 FDO の `AdapterDestroyEnter` と `AdapterGuardReleaseBegin/End` があれば破棄と guard 解放の前後を読む。`PnpAdapterRelease.RefsReturned` はデバイス拡張が持つ参照を解放した時点の戻り値。参照保持者の内訳は Unsupported。
- 同じ run で xrun probe、rf1009 negative、permission、MIDI、round-trip、rf1034 baseline、cleanup を確認する。rf1009 positive は allocation mode と driver trigger を確認し、注入未成立時は製品の overflow verdict を保留する。

プロパティ取得の NTSTATUS と ETW の loss・変換結果を照合する。元の start は fault trace の開始前。driver イベントの発行と devnode ID の取得は計測対象のタイミングに影響し得る。

## Windows EXT-L3

対象は `scarecrow173/ruviform` の SHA `01be7737ca2ef7931419d8a04235f2dd6bee28b9`。GitHub-hosted Windows Server 2025 Datacenter AMD64 10.0.26100。dispatch 1 回、再試行 0 回。WDK 10.0.26100.6584 で build、テスト署名、署名検証はいずれも exit 0。workflow conclusion は success。[Run 47223689267](https://github.com/scarecrow173/ruviform/actions/runs/47223689267)・[Artifact 15783616970](https://github.com/scarecrow173/ruviform/actions/runs/47223689267/artifacts/15783616970)

| 対象 | SHA-256 |
| --- | --- |
| Artifact archive（GitHub の digest） | `2796a84970305d06ea2d5087df0b66f75589cd27305cc5a0047c25ae223d4035` |
| 署名済み `RvfVirtualAudio.sys` | `28a453a8fdf9d31794c5e5f0de7175d05f5c0541d0bd93a7159e485b47298655` |
| `RvfVirtualAudio.inf` | `5da93e51d9c7d772286df3287efe2f8e79b0385cbe558382597a1699f85c31b3` |
| `fault-device-loss-etw-windows-2025.etl` | `fb44d0f571b186f10cbe04657b9f110c8724c8f8c81608f0dc733f984d6b724a` |
| `fault-device-loss-etw-windows-2025.xml` | `a4a067650cda335d19ac1ff299984665a2fb0b1fb7b08d3fdf0bacaac4f7ca4a` |
| `fault-device-loss-timeline-windows-2025.txt` | `4acee6b9071d6453e67515c31845d4d35a07e315b49d99b5a9931e2e7a561f40` |

### 新 devnode の start failure と元 adapter の破棄

ETW は開始・停止・XML 変換が exit 0。158,123 events のうち driver provider は 24 件。ETL header の `EventsLost` と `BuffersLost` は 0、driver の QPC 周波数は 10 MHz。下表の時刻は日付を省略した UTC。ドライバーイベントを再抽出するには XML で provider GUID `{9e87b254-645e-4368-a17c-2bb2dfdbf19a}` を選び、`RenderingInfo/Task` と `EventData/Data` を読む。

| UTC | 観測 |
| --- | --- |
| 23:09:46.100368–46.889019 | 元 `ROOT\MEDIA\0000` の disable は失敗。Kernel-PnP 225/1000 は `audiodg.exe` による veto を記録。 |
| 23:09:46.891517–46.962827 | fallback remove は成功。元の render と capture の SWD interface が順に無効化（1143、46.920765、46.928549）。元 MEDIA devnode の削除は 420、46.961064。 |
| 23:09:46.962827–57.306072 | 両 MMDevice はライブ観測で各 100/100 回 active。stream 解放まで入力 1,109、出力 1,133 callbacks。入出力 error、typed invalidation、discontinuity は 0。 |
| 23:09:58.668344–58.797731 | recreate を開始。新 `ROOT\MEDIA\0001` の INF bind は Kernel-PnP 400 で `Status=0x0`。 |
| 23:09:58.808849–58.808860 | 新 FDO の start IRP が `PcDispatchIrp` に到達し、`STATUS_PENDING` で戻った。 |
| 23:09:58.808916–58.808921 | 同じ FDO と IRP で `StartDeviceEnter`。guard の `PreviousInstances=1`（QPC 8869698652）。`NewAdapterCommonExit` と `StartDeviceExit` は両方 `0x80000011`。直後の `DeviceIdentity` は `ROOT\MEDIA\0001`。 |
| 23:09:58.808959–58.809278 | Kernel-PnP 218 と 411 が新 devnode の `0x80000011` を記録した。411 は Code 10。新 FDO の `IRP_MN_REMOVE_DEVICE` の PortCls dispatch は 58.809105–58.809139 に `0x0` で戻った。 |
| 23:09:58.809603–58.809862 | Kernel-PnP 1010 が元 devnode を記録。直後に同じスレッド 3688 で、別 FDO に `IRP_MN_SURPRISE_REMOVAL` が到達した。デバイス拡張の参照解放は `RefsReturned=3`。PortCls dispatch は 58.809657–58.809862 に `0x0` で戻った。 |
| 23:09:58.811706–58.811730 | surprise removal と同じ FDO の `AdapterDestroyEnter`（QPC 8869726540）。guard 解放の前後は QPC 8869726775–8869726780、`RemainingInstances=0`。 |
| 23:09:58.812290–58.812590 | 同じ FDO に `IRP_MN_REMOVE_DEVICE` が到達し、PortCls dispatch は `0x0` で戻った。 |
| 23:09:58.816871、58.821311 | Microsoft-Windows-Audio 65 が元 render、capture を `NewState=4`（NOTPRESENT）に変更。 |
| 23:09:58.835275、58.836554 | 同じ render、capture の `OnDeviceRemoved` が recreate 中に届いた。SWD interface の無効化から約 11.91 秒。通知登録・解除は成功、drop は 0。 |

新 devnode の start failure は **`NewAdapterCommon` の単一インスタンス guard の拒否**に帰属する。新 `StartDevice` の入口は元 adapter の destructor 入口より 2.790 ms 早く、guard 拒否は解放を挟む計測時点より 2.8123–2.8128 ms 早かった。元 FDO の `DeviceIdentity` は surprise removal と remove の両方で `0xC0000034` を返したため、元 devnode との照合には Kernel-PnP 1010 の ID・スレッドと直後の driver event、および同じ FDO の adapter 解放を使った。元 FDO からの直接の instance ID、非同期 IRP の最終完了、残った 3 参照の保持者は Unsupported。今回の順序は guard の占有を実測した範囲で説明する。WASAPI timestamp が最初に逆行する境界は引き続き未確定。

### 同じ run の非回帰

| Case | 結果 | 観測 |
| --- | --- | --- |
| device_loss_audio | Unsupported | fallback remove 成立。稼働中の endpoint 失効は未成立。回復ポーリング 10 回で audio pair 0、MIDI 再出現なし。 |
| xrun_probe | Pass | 900 ms stall、typed xrun 1、discontinuity 2、forward gap 1（42,624 frames）、callback 再開。 |
| rf1009 positive | 注入未成立 | controller は Fail を記録。driver trigger は `blocked-by-non-notification-allocation`。overflow の製品 oracle は評価保留。 |
| rf1009 negative | Pass | frame 9,600 から 1,440 frames の gap と driver zero-fill。typed xrun、discontinuity、forward gap は 0。両 rf1009 case の registry cleanup は `cleared`。 |
| permission denial | Pass | `permission_denied`、権限復元後に reopen、38 capture callbacks。 |
| MIDI | Pass | WinMM loopback と OS endpoint → L1 MIDI。故障ケースでは port の消失を確認。復元後の再出現は未観測。 |
| audio round-trip | Pass | 48 kHz の実 OS render/capture、F32 stereo の左右独立 PCM。出力 callback は 333、raw/effective regressions 0/0。 |
| rf1034 baseline | Pass | 332 callbacks、158,976 frames、raw/effective regressions 0/0、playback regressions と overlap は 0。 |
| cleanup | Pass | unprovision exit 0、leftovers 0、errors 0。fault と xrun controller の harness problems は各 0。 |

Case-level の出典は `fault-cases-results-windows-2025.json`、`xrun-cases-windows-2025/`、`os-endpoint-run-metadata-windows-2025/`、`stage-stream-roundtrip-windows-2025.txt`、`vaudio-probe-windows-2025.json`。

## ローカル検証

Windows 11 Pro x64、10.0.26300。

| コマンド・検証 | Exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device`、同 `--features real-device` | 0 | Pass |
| `mise run lint ruviform-audio-device`、同 `--features real-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | 114 件 Pass |
| `mise run test ruviform-audio-device --features real-device` | 0 | 137 件 Pass、provision が必要な 12 件は NotRun |
| `Invoke-FaultCases.ps1` の PowerShell parser | 0 | Pass |
| 合成 TraceLogging イベントの `logman` 採取と `tracerpt -of XML -lr` 変換 | 0 | Pass。XML の Task 名と `PreviousInstances=1` を照合 |
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 | Pass |
| `mise exec -- prek run` | 0 | Pass |
| MSVC x64 `cl /c /kernel /W3 /WX`、WDK 10.0.26100.6584 で変更したドライバー翻訳単位をコンパイル | 0 | Pass。補助検証 |

macOS/Linux の実行、追加の形式的検証は NotRun。統合検証は merge 後の対象 SHA の CI を使う。
