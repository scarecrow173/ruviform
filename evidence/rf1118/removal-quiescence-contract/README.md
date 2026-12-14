# rf#1118 removal quiescence contract evidence

## 概要

この evidence は、PR #1179（merge commit `7dce4ae1`、workflow run `47282705800`）で観測された removal wait / recreate / adapter lifecycle の相関を、recreate gate 再設計の一次資料として整理したものです。

結論は次のとおりです。

1. Kernel-PnP event 832 は query removal が `audiodg.exe` に veto された round でも発火するため、removal 成功を示しません。
2. `ROOT\MEDIA\0000` devnode の削除は weak terminal evidence を成立させますが、remove / surprise-removal IRP が driver へ到達したことを示しません。
3. PR #1179 の gate が satisfied になった時点では、旧 adapter の singleton guard はまだ解放されておらず、新規 `ROOT\MEDIA\0001` の `StartDevice` は `STATUS_DEVICE_BUSY` (`0x80000011`) で失敗しました。
4. 最後の event 832 も `AdapterGuardReleaseEnd RemainingInstances=0` より早いため、「最後の event 832 を待つ」だけでは sound な recreate gate にできません。

詳細な設計判断は [docs/designs/issue-1118-removal-quiescence.md](../../../docs/designs/issue-1118-removal-quiescence.md) に記録しています。

## 収録物

| path | 内容 |
| --- | --- |
| `removal-lifecycle-correlation-47282705800.json` | workflow run `47282705800` の Kernel-PnP event log、harness timeline、driver lifecycle ETW を突き合わせた curated correlation。時刻は順序と相対間隔の証拠として使い、wall-clock の正当性は製品証拠にしません。 |

## 一次資料

- PR #1179 merged evidence: [evidence/rf1118/removal-wait-strong-validation/README.md](../removal-wait-strong-validation/README.md)
- PR #1179 ETW correlation summary: [evidence/rf1118/removal-wait-strong-validation/etw-correlation-47282705800.json](../removal-wait-strong-validation/etw-correlation-47282705800.json)
- PR #1179 removal-wait artifact: [evidence/rf1118/removal-wait-strong-validation/run-47282705800/fault-device-loss-removal-wait-windows-2025.json](../removal-wait-strong-validation/run-47282705800/fault-device-loss-removal-wait-windows-2025.json)

## 抽出方法

run `47282705800` の artifact に含まれる `fault-device-loss-etw-windows-2025.xml`（tracerpt decode）、`fault-device-loss-timeline-windows-2025.txt`、eventlog artifact を対象に、次の条件で時系列を突き合わせました。

- Kernel-PnP: `ROOT\MEDIA\0000` / `ROOT\MEDIA\0001`、endpoint devnode、event id 420/831/832/1000、StartDevice / removal / deletion メッセージ
- driver lifecycle ETW: `Ruviform.VirtualAudio.Lifecycle` provider の TraceLogging payload `Event` field。custom event の `EventId` は全て 0 なので、`Event` field と `Fdo` / `Irp` / `Minor` / `Status` / `RemainingInstances` を使って識別します
- harness timeline: `removal_wait`、`recreate begin/end`、`streams_closed`、endpoint observer の `GetState` / `GetDevice`

原本 XML は大型のため repository へ追加していません。因果判断に必要な event、payload、相対間隔は `removal-lifecycle-correlation-47282705800.json` に転記しています。

## 主要な時系列

`T0` は最初の `ROOT\MEDIA\0000` query-removal round の `Begin removal` です。詳細な値は JSON を参照してください。

| relative | event | gate/lifecycle 上の意味 |
| ---: | --- | --- |
| T0 + 0.014 s | event 832 (`End removal`) | 直前に `audiodg.exe` veto があるが発火する |
| T0 + 0.686 s | event 832（PR #1179 gate が match） | この round も veto 済みで、driver teardown は未開始 |
| T0 + 0.783 s | event 832 | 3 回目の veto round の終了でも発火する |
| T0 + 0.800 s | `ROOT\MEDIA\0000 was deleted` | weak terminal は成立するが、driver へ remove IRP は未到達 |
| T0 + 14.791 s | recreate begin | removal wait satisfied の直後 |
| T0 + 14.996 s | `ROOT\MEDIA\0001` StartDevice failure | `PreviousInstances=1`、`0x80000011` |
| T0 + 14.997 s | 旧 driver `PnpEnter Minor=23` | `IRP_MN_SURPRISE_REMOVAL` が初めて driver へ到達 |
| T0 + 14.998 s | 旧 root の最後の event 832 | surprise-removal round の終了。guard release より約 4.0 ms 早く、後続の `IRP_MN_REMOVE_DEVICE` 成功より約 6.4 ms 早い |
| T0 + 15.002 s | `AdapterGuardReleaseEnd RemainingInstances=0` | singleton guard quiescence の直接証拠 |
| T0 + 15.004 s | `PcDispatchIrpReturn Minor=2 Status=0` | 旧 `IRP_MN_REMOVE_DEVICE` dispatch の成功終了 |

## 解釈上の注意

- この evidence は overlap recreation を製品要求として証明するものではありません。現時点では recreate は fault-case harness の仮定です。
- removal wait timeout は製品 latency contract ではありません。timeout は製品 Fail に読み替えず、後続 recreation を行わない conservative な `NotRun` / `Unsupported` として扱います。
- endpoint surface の disappearance / reappearance は OS/user-mode audio surface の観測であり、driver-owned shared state の quiescence barrier ではありません。
