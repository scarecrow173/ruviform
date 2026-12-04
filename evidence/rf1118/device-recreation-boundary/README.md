# rf#1118 device recreation boundary — 監査 evidence

Status: recorded  
Date: 2026-12-04  
基準 commit: `0883ab1d19d5bde5ef326bb81e929d5ea1bc34d7`（PR #1176 merge 後の `main`）  
設計文書: `docs/designs/issue-1118-device-recreation-boundary.md`

この evidence は、即時 device recreation の要求分類、old/new adapter 共存を阻む共有状態の監査、3 候補の比較の根拠を自己完結で記録する。この slice は読み取り専用の調査であり、production semantic を変更していない。実測 run は新たに実行していない（EXT-L3 = NotRun）。

## 1. 入力

| 入力 | 内容 |
| --- | --- |
| rf#1118 | tracking Issue。受入に live audio endpoint の失効観測、audio endpoint の復旧観測、timestamp 非回帰を含む。即時 overlap recreation の時間・順序要求は記載なし |
| `docs/specs/issue-629-provisioning-runbook.md` | fault-cases stage の定義。`device_loss_audio` は「devnode disable を第一選択、拒否時は remove/recreate fallback で stream invalidation 観測 → enable/recreate → reopen recovery」。removal 完了を待たない overlap start の要求はない |
| `docs/designs/issue-629-provisioning-runbook.md` capability matrix | virtual hotplug/devnode loss stimulus = ⚠️、audio device-loss invalidation + recovery = Unsupported、MIDI reappearance = ⚠️（45 秒 bounded polling で再列挙されない不安定境界） |
| `evidence/rf1118/adapter-lifetime-attribution/README.md`（run `47241923230`、artifact `15792535453`、instrumentation SHA `a1d867342e1d55aa10d983cd86cc3c3dc9b375a5`） | 新 `StartDevice` は旧 adapter destructor より約 2.790 ms 早く進入。guard 拒否は guard release end の約 2.8123–2.8128 ms 前。destructor 内部の release 順序コストは 0.0239 ms、removal 開始後の teardown は最大約 4.57 ms、guard 拒否→解放は 5.8464 ms。残参照は PortCls 同期 teardown 1 件 + topology port/subdevice teardown 2 件で leak ではない |
| run `47223689267`（SHA `01be7737ca2ef7931419d8a04235f2dd6bee28b9`） | driver remove/busy attribution。新 start 拒否の直接原因は旧 devnode の非同期 remove 完了未到達 |
| run `47219484243`（SHA `579ba46285a2155f23fdb1efdd05d8716bd256cf`） | PnP deletion 自体は成功し SWD interface/devnode は消失。MMDevice invalidation は recreation 前後でのみ surface。PortCls 内部 arrival は Unsupported |

## 2. 即時 recreation 要求の分類

| 命題 | 分類 | 根拠 |
| --- | --- | --- |
| stream close 後、removal が完了した device と同種の devnode を作成し、endpoint 再列挙 + capture reopen ができること | 検証基盤の製品要求（Ruviform 仮想 endpoint test runtime としての recovery capability） | rf#1118 受入の「endpoint 復旧観測」、#629 spec fault-case 定義の「enable/recreate → reopen recovery」 |
| removal teardown と時間的に重なる即時 start を必ず成功させること | harness が暗に課した条件。製品要求としては未確定 | Windows contract は remove IRP の dispatch が open handle close と PnP manager の非同期処理に依存すると定める。新 start が旧 `DeviceRemoval Start` より先に拒否された実測順序と一致。#629 spec/rf#1118 受入に overlap 成功の要求はない |
| bounded recovery window の具体的な上限値 | 未確定（harness の観測予算 45 秒は製品 contract ではない） | 現行 spec は bounded polling の存在だけを定め、latency 上限の製品意味を定めない |
| 複数 cable instance の同時稼働 | 未確定 | 製品要求の記載なし。singleton guard のコードコメントは sample 設計上の意図を示すが、製品決定の記録ではない |

外部仕様の参照（分類の根拠、推定ではない部分）:

- [Handling an IRP_MN_SURPRISE_REMOVAL Request](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/handling-an-irp-mn-surprise-removal-request): surprise removal 後、開かれた handle がすべて閉じられるまで `IRP_MN_REMOVE_DEVICE` は送られない。handle を閉じない legacy component があると remove IRP は永遠に送られない。
- [IRP_MN_REMOVE_DEVICE](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/irp-mn-remove-device): remove IRP は PASSIVE_LEVEL の system thread context で送られる。driver は success を返す前に device の resource を解放しなければならない。
- [Understanding when Remove IRPs are Issued](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/understanding-when-remove-irps-are-issued): surprise remove 後、全 open handle が閉じられてから remove IRP が送られる。
- [PcRegisterSubdevice](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/portcls/nf-portcls-pcregistersubdevice): subdevice 名は同じ device 内で一意。I/O manager は Name を reference string に連結して instance を区別する。
- [Dynamic Subdevice Registration and Unregistration](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/dynamic-subdeviceregistration-and-unregistration): KSCATEGORY_AUDIO interface 作成の通知を受けて AudioEndpointBuilder が endpoint を作る。endpoint surface の出現は driver start の return と非同期。
- [IoRegisterDeviceInterface](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-ioregisterdeviceinterface): reference string は同一 device の同一 class の複数 instance を区別する仕組み。別 device 間での一意性を製品 semantic として保証する記述はない。

この外部仕様からいえるのは「removal の進行と完了は user-mode の remove 操作の return に同期しない」ことまでである。「だから即時 recreate は絶対に製品要求になり得ない」という逆方向の結論は仕様にない。複数 instance や高速置換を製品要求とするかは未確定であり、本 evidence はその判断を行わない。

## 3. harness の現行順序の監査

`tools/virtual-audio-driver/Invoke-FaultCases.ps1` と Rust fault test（`virtual_audio_device_loss_fault`）の実際の順序:

1. Rust test が capture/render stream を open し callback 動作を確認する。
2. controller が devnode disable を試行し、open stream により拒否された場合は remove/recreate fallback に入る。
3. Rust test は invalidation/制御 error を観測したあと、**stream を drop してから** observed phase file を書く。
4. controller は observed file を見てから `tools/testsigned-driver/TestDevice.ps1 -Action create`（hardware id `ROOT\RvfVirtualAudio`、class `MEDIA`、INF `vaudio-pkg\RvfVirtualAudio.inf`）で recreate し、AudioEndpointBuilder/Audiosrv を一度 restart し、MIDI と audio endpoint surface を最大 45 秒 poll する。
5. Rust test は restore を最大 35 秒待ち、700 ms sleep 後に capture reopen を試みる。Pass には invalidation evidence と recovery 成功の両方が必要。

したがって「stream 生存中の即時 recreate」は現行 harness でも発生していない。発生しているのは「stream close 直後、removal の非同期 teardown 完了前の recreate」である。この順序では、user-mode の remove 操作 return から PnP manager の remove IRP dispatch までの遅延がそのまま race window になる。実測では新 start が旧 `DeviceRemoval Start` より先に到達したため、guard 拒否が確定した。

harness の recovery oracle と Rust test の oracle は一致しない点に注意する。harness は MIDI + audio surface の再列挙を待つが、Rust test の製品 facing な判定は capture reopen である。reopen が成功しても MIDI surface が戻らないケース（逆も）があり得るため、両者を同一の Pass 根拠に混用しない。

## 4. 共有状態の監査（driver）

監査対象 commit `0883ab1d` の読み取り結果。行番号は当該 commit のもの。

### 4.1 singleton guard

`drivers/rvf-virtual-audio/common.cpp:671-682` — `NewAdapterCommon` は `InterlockedCompareExchange(&CAdapterCommon::m_AdapterInstances, 1, 0)` で 0→1 のときだけ作成し、占有済みなら allocation 前に `STATUS_DEVICE_BUSY` を返す。コメントは「CSaveData の static member と Bluetooth HFP logic のため 1 instance のみ」。destructor `common.cpp:750-756` で `InterlockedDecrement` し、guard 解放は destructor 末尾近くである。つまり guard の lifetime は adapter object の最終参照解放に完全に連動しており、PortCls subdevice/port teardown が残参照を保持する限り新 start は拒否され続ける。

### 4.2 `CSaveData`

- `savedata.cpp:61-62` — `m_ulStreamId` / `m_ulOffloadStreamId` は static counter。
- `savedata.cpp:390-414` — `SetDeviceObject`/`GetDeviceObject` は static `m_pDeviceObject` を読み書きする。`common.cpp:945` で adapter Init ごとに新しい FDO で上書きされる。
- `savedata.cpp:684-712` — `InitializeWorkItems` は `m_pWorkItems != NULL` なら早期 return し、初回だけ `IoAllocateWorkItem(DeviceObject)` で work item を割り当てる。つまり最初に初期化した generation の FDO に work item が結び付き、デストラクタの `DestroyWorkItems` で解放される。

old/new が共存すると仮定した場合: 旧 generation の stream が新 generation の adapter Init 後に `Initialize` されると、static device object は新 FDO を指す。work item が未初期化なら新 FDO に結び付き、file saving 有効時に旧 stream の書き込みが新 device object の work item でスケジュールされる。現行の既定では `g_DoNotCreateDataFiles` により file writing は無効だが、registry で有効化できる latent path であり、coexistence 設計では blocker である。stream id counter は file 名の一意化に寄与するが、generation 間で単調性を共有するだけで memory safety 上の blocker ではない。

### 4.3 WMI probe（`WmiControlProbe.cpp`）

- `WmiControlProbe.cpp:133-150` — `g_RvfWmiProbeContext`/`g_RvfWmiProbeRegistration`/logger handle/enabled/registered/registration status/unregister status/sequence/mirror counter など多数の file-static 状態。
- `WmiControlProbe.cpp:686-709` — 登録は `g_RvfWmiProbeRegistration != NULL` なら skip される singleton 構造。
- `WmiControlProbe.cpp:721-733` — unregister は device object を問わず global registration を外し NULL に戻す。`common.cpp:740`（destructor）と `common.cpp:2555`（`Cleanup`）の両方から呼ばれる。

old/new 共存時の危険: new adapter の登録は skip され、old adapter の `Cleanup` または destructor が global registration を外すと new generation の position probe/ETW mirror observability が止まる。audio path ではなく observability だが、rf#1118 closeout の evidence 収集能力を直接壊す。generation 共存を設計するなら per-FDO registration または参照カウント付き owner が必要である。

### 4.4 subdevice cache と endpoint filter

- `common.cpp:2504-2521` — `EmptySubdeviceCache` は list から取り出して port/miniport/power interface などを release する。`common.cpp:2555-2556` で `Cleanup` から呼ばれる。
- cache は adapter instance ごと（`common.cpp:897` で instance ごとに初期化）なので、cache object 自体の共有はない。
- endpoint filter は `adapter.cpp:1188-1202` で render/capture/MIDI を install し、それぞれ `PcRegisterSubdevice` で公開する。subdevice 名は `minipairs.h` と INF `KSNAME_*` が一致する必要があり、同一 device 内で一意。

coexistence 評価: cache の参照 release は cache が持つ参照だけを解放し、PortCls 内部の endpoint filter unregister や interface disable を行うとは限らない。先行実測でも cache 解放後に topology port/subdevice teardown 参照が残り adapter 最終破棄が遅れた。したがって「cache を空にする」だけでは drain 完了を早められず、unregister contract（`IUnregisterSubdevice`、`IUnregisterPhysicalConnection`）を別途設計する必要がある。

### 4.5 loopback registry

- `common.cpp:96-100` — `m_LoopbackLock`/`m_LoopbackRender` は adapter instance のメンバ。
- `common.cpp:894-895` — instance ごとに spinlock 初期化・registry ゼロ化。
- `common.cpp:5328-5440` — render stream が owner 付きで DMA buffer/format/run state/play cursor を登録し、capture stream は lock 保持中に copy する。unregister は owner 一致時のみ。`RvfLoopbackRenderPosition` は lock なしの aligned 64-bit store。

coexistence 評価: registry は per-instance であり、old/new が同じ registry を共有しない。owner scope と「DMA unmap 前に unregister」がある限り、共存の直接 blocker ではない。ただし wave miniport は adapter common への弱参照を持つ設計であり、adapter が miniport より先に破棄されない lifetime 不変条件に依存している。現行では PortCls の参照保持がそれを保証しているが、singleton 撤廃で参照構造を変えるならこの不変条件を明示する必要がある。複数 instance 同時稼働では同名 endpoint の client selection 問題が別途残る。

### 4.6 power/PnP

- `adapter.cpp:1178` — `PcRegisterAdapterPowerManagement` は FDO ごとに呼ぶ。`m_PowerState`/`m_dwIdleRequests` は instance メンバ（`common.cpp:86,94`）。
- `PcUnregisterAdapterPowerManagement` の呼び出しは driver 内に存在しない。明示 unregister が必要な owner か、PortCls/device teardown が担うかは、この audit では Unsupported。推測で driver semantic を変更しない。
- sideband（`SYSVAD_USB_SIDEBAND`/`SYSVAD_BTH_BYPASS`/`SYSVAD_A2DP_SIDEBAND`）の power relations/通知系は現行 `RvfVirtualAudio.vcxproj` の PreprocessorDefinitions に定義がなく compile 対象外。将来有効化するなら instance 単位の audit をやり直す必要がある。
- `PowerChangeState`/`QueryPowerChangeState`（`common.cpp:1620-1784`）は subdevice cache の power interface を instance 内で巡回する。共存で直接共有しない。

### 4.7 driver-wide config と endpoint identity

- `g_RegistryPath`、`g_DoNotCreateDataFiles`、`g_DisableToneGenerator`、sideband-disable flag は driver 全体の global で、`DriverEntry` で registry から読む。読み取り後は immutable とみなせるため共存の直接 blocker ではない。`g_RegistryPath` は `DriverUnload` で解放され、全 instance 終了後なので lifetime 競合は通常発生しない。
- static endpoint 構成（`g_RenderEndpoints`/`g_CaptureEndpoints`/physical connection table）は immutable な descriptor であり共存できる。
- endpoint 名・MIDI port 名は固定。別 devnode 間の interface instance は PDO が異なるため kernel object の直接衝突とは断定できないが、MMDevice/WinMM レベルでは同名 endpoint/port が重複し得る。client/probe が old/new を区別できず、recovery oracle が曖昧になる。実機検証なしに安全とはいえないため、coexistence 設計では blocker として扱う。

## 5. 状態遷移モデル（synthetic model）

removal/recreate を抽象化した状態遷移。実機 trace ではなく、race 構造を説明するためのモデルである。

```
Old generation:  O0 active → O1 removal 要求受理（surprise remove/query remove）
               → O2 open handle 残存のため remove IRP 未到達（任意の長さ）
               → O3 remove IRP dispatch 中（teardown 実行）
               → O4 adapter 最終破棄・guard 解放
New generation:  N0 不存在 → N1 devnode create 要求 → N2 PnP start dispatch
               → N3 start 成功 → N4 endpoint surface 列挙（非同期）
```

現行の observability で確かな遷移:

- `N2` は `O3` より前に発生し得る（実測: 新 start が旧 `DeviceRemoval Start` より 2.790 ms 早い）。
- `N2` が `O4` より前なら singleton guard が `STATUS_DEVICE_BUSY` を返す。これは deterministic な順序保証ではなく、handle close タイミングと PnP dispatch のスケジューリングに依存する race である。
- `N4` は `N3` と非同期（AudioEndpointBuilder 経由）。`N3` 成功だけでは recovery 完了にならない。
- `O2` の長さは client が handle を閉じるタイミングに依存する。現行 harness は stream drop 後に recreate するため `O2` は短いはずだが、PnP manager の dispatch 自体は user-mode から同期できない。

harness wait（推奨候補 A）が要求する不変条件は `N1 は O4（少なくとも O3 の terminal evidence）のあと`である。generation 共存（候補 C）が要求する不変条件は `N2/N3 が O1–O3 と任意に interleave しても共有状態が壊れない`ことであり、その前提となるのが §4 の共有状態の解消である。

## 6. 候補比較の根拠となる数値

run `47241923230` の計測（adapter-lifetime-attribution evidence）:

| 区間 | 計測値 | 意味 |
| --- | --- | --- |
| 新 StartDevice 進入 → 旧 adapter destructor | 約 2.790 ms 早い | 新 start は旧 teardown 完了前に到達 |
| guard 拒否 → guard release end | 5.8464 ms | wait すれば新 start が成功し得た時間幅の実測例 |
| destructor 内部 release 順序コスト | 0.0239 ms | destructor 内の順序最適化はほぼ効果がない |
| removal 開始後の teardown | 最大約 4.57 ms | 候補 B（remove 内早期 teardown）が削れる可能性のある上限の実測例 |
| 新 start 拒否のうち removal 開始前に確定した分 | 直接原因として支配的 | 候補 B 単独では解決しない根拠 |

この数値から、候補 B は「removal 開始後の 4.57 ms」を縮められても「removal 開始前の 2.79 ms」には効かない。直接 race を製品として解くなら候補 C の設計が必要になるが、現時点でその製品要求は未確定である。したがって測定を先に進めるための最小 coherent な変更は候補 A（harness 側の逐次化）である。

## 7. 検証記録（この slice）

| 検証 | 結果 | 備考 |
| --- | --- | --- |
| driver/harness 読み取り監査 | 実施 | §3–§5。commit `0883ab1d` |
| 外部仕様確認 | 実施 | §2 の Microsoft Learn 参照 |
| EXT-L3 fault probe | NotRun | production semantic 不変更の設計 slice。次の harness 実装 slice で Required |
| driver build | NotRun | driver code 変更なし |
| Rust canonical mise 検証 | NotRun | Rust source 変更なし |
| PowerShell parser/self-test | NotRun | script 変更なし |
| actionlint | NotRun | workflow 変更なし |
| 即時 overlap recreation | Unsupported | 製品要求未確定。この slice では測定しない |
| typed invalidation propagation | Unsupported | 既存 evidence のまま。本 slice の範囲外 |

## 8. 残る Unsupported/未確定

1. 即時 overlap recreation を製品要求とするか — 未確定。製品決定が必要。
2. bounded recovery window の製品 latency contract — 未確定。45 秒は harness の観測予算。
3. `PcUnregisterAdapterPowerManagement` の owner — Unsupported。推測で変更しない。
4. old/new topology port の render/capture 厳密対応 — Unsupported（PR #1176 evidence から継続）。
5. PortCls 内部 arrival/release のイベント内訳 — Unsupported（観測手段が surface しない）。
6. 同名 endpoint が transient に複数存在した場合の MMDevice/WinMM identity の実挙動 — 未検証。coexistence 設計の前提条件。
