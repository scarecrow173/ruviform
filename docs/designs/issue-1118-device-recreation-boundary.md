# rf#1118 device recreation の責務境界と次実装 slice 設計

Status: proposed  
Date: 2026-12-04  
Issue: rf#1118（tracking。close しない）  
基準 commit: `0883ab1d19d5bde5ef326bb81e929d5ea1bc34d7`（PR #1176 merge 後の `main`）

## 目的と範囲

この文書は、`rvf-virtual-audio` の remove/recreate fault で観測された `STATUS_DEVICE_BUSY` について、即時 device recreation を製品要求として扱うべきかを分類し、old adapter の drain と new adapter の作成を阻む共有状態を監査して、次に実装する slice を一つ選ぶ。この slice では driver の production semantic、audio core/device production semantic、CPAL、consumer repository、timestamp 契約を変更しない。調査は読み取り専用であり、結論のうち実測または外部仕様で裏付けられない部分は推定または Unsupported として区別する。

先行実測では、新 devnode の start が旧 devnodeの `DeviceRemoval Start` より先に `NewAdapterCommon` の singleton guard で拒否された。残参照は leak ではなく、PortCls の同期 teardown 1 件と topology port/subdevice teardown 2 件であり、guard 解放は remove 開始後の二次遅延だった。詳細は `evidence/rf1118/adapter-lifetime-attribution/README.md` に記録済みである。

## 即時 recreation 要求の分類

結論として、**旧 devnode の removal teardown と重なる即時 recreation を必ず成功させることは、現時点では製品要求ではなく fault harness が暗に課していた条件**と分類する。一方、devnode を削除したあとに同種の root-enumerated devnodeを作成し、audio endpoint が再列挙されて capture を reopen できることは、Ruviform の仮想 endpoint 検証基盤として要求された recovery capability である。ただし、その recovery に許容する遅延上限や、removal 完了前の重複 start を製品として保証するかは未確定である。

根拠は次の 4 点である。

1. rf#1118 の受入条件は、live audio endpoint の失効観測、audio endpoint の復旧観測、修正後の timestamp 非回帰を要求するが、removal teardown と重なった start の成功や上限時間を明示しない。復旧観測は必要でも、即時 overlap の成功を意味しない。
2. `docs/specs/issue-629-provisioning-runbook.md` の fault case 定義は、devnode disable を第一選択とし、拒否された場合は remove/recreate fallback で「stream invalidation 観測 → enable/recreate → reopen recovery」を行うと定める。ここでも順序は書かれているが、removal 完了を待たずに create する要求は書かれていない。`tools/virtual-audio-driver/Invoke-FaultCases.ps1` のコメントも、test が stream を閉じたあとに recreate する前提を示す。
3. Windows の surprise removal contract では、`IRP_MN_SURPRISE_REMOVAL` 成功後であっても、開かれた handle がすべて閉じられるまで `IRP_MN_REMOVE_DEVICE` は送られない。remove IRP 自体は PASSIVE_LEVEL の system thread context で送られ、driver は success を返す前に device の resource を解放しなければならない。したがって user-mode の remove 操作が返った時点で、旧 device stack の teardown が完了しているとは contract 上いえない。参照: [Handling an IRP_MN_SURPRISE_REMOVAL Request](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/handling-an-irp-mn-surprise-removal-request)、[IRP_MN_REMOVE_DEVICE](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/irp-mn-remove-device)、[Understanding when Remove IRPs are Issued](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/understanding-when-remove-irps-are-issued)。
4. 実測でも、新 devnodeの `STATUS_DEVICE_BUSY` は旧 devnodeの `DeviceRemoval Start` より先に確定した。つまり今回の失敗は、driver が removal を開始したのに解放が遅いというだけではなく、Windows が非同期に進める removal の開始前に新しい start が到達した順序競合である。

この分類は「即時 recreation を今後も保証しない」という製品決定ではない。複数の仮想 cable instance、高速な provisioning 置換、または test runner の短時間再利用を製品要求として認めるかは未確定であり、別途承認が必要である。現行 evidence が支持するのは、removal 完了を待ってから recreate する逐次 recovery までである。

## Windows/PortCls contract と製品要求の境界

Windows contract は、remove の完了が open handle の close と PnP manager の dispatch に依存することを示す。PortCls contract は、`PcRegisterSubdevice` が audio adapter 上の subdevice を clients へ公開し、subdevice 名は同じ device 内で一意でなければならないと定める。endpoint surface は KSCATEGORY_AUDIO interface の登録通知を受けた AudioEndpointBuilder が作るため、driver start の return と MMDevice/WinMM surface の再列挙完了は同じ瞬間ではない。参照: [PcRegisterSubdevice](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/portcls/nf-portcls-pcregistersubdevice)、[Dynamic Subdevice Registration and Unregistration](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/dynamic-subdeviceregistration-and-unregistration)、[IoRegisterDeviceInterface](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-ioregisterdeviceinterface)。

したがって、harness が測るべき製品側の性質は「remove 操作の return 直後に新 devnode が必ず start する」ではない。測るべき性質は、少なくとも現行受入条件の範囲では、「stream handle を閉じたあと、旧 device の removal が完了し、その後に作成した device が start して endpoint surface が bounded window に再列挙され、capture を reopen できる」である。bounded window の値は harness の観測予算であり、製品 latency contract として確定していない。

## old/new adapter 共存を阻む共有状態

詳細な根拠と state model は `evidence/rf1118/device-recreation-boundary/README.md` に記録した。ここでは設計判断に必要な結論だけを示す。

| 状態 | 現行 owner / lifetime | old drain と new creation の共存に対する評価 |
| --- | --- | --- |
| `CAdapterCommon::m_AdapterInstances` | driver 全体の static counter。`NewAdapterCommon` が 0→1 のときだけ作成し、destructor で解放する | 共存を直接禁止する唯一の明示 gate。guard 自体を外しても、下位の共有状態を先に解消しなければ安全でない |
| `CSaveData::m_pDeviceObject` | static。adapter Init ごとに新しい FDO で上書きされ、stream ごとの work item 割当に使われる | 危険。file saving を有効化した構成では、旧 generation の stream 初期化が新 FDOへ work item を結び付け得る。既定では data file 無効だが registry で有効化できる latent path |
| `CSaveData` の stream id counter | driver 全体の static counter | file 名の衝突を避ける方向には働くが、generation 間で意味論が共有される。メモリ安全性の直接 blocker ではない |
| WMI probe の registration/counter | `WmiControlProbe.cpp` の file-static singleton。最初の adapter だけが登録し、どの adapter の unregister でも global registration が外れる | 危険。共存すると new adapter の登録が skip され、old adapter の cleanup/destructor が new generation の観測を無効化し得る。audio path ではなく observability だが、rf#1118 の検証能力を壊す |
| subdevice cache | adapter instance ごとの list。cache は port/miniport/power interface の参照を持つ | object 自体は per-instance で共存できる。ただし cache の参照解放だけでは endpoint filter unregister にならず、PortCls topology/subdevice teardown が adapter 最終解放を遅らせる。早期 teardown を設計する場合は unregister contract を別途確認する必要がある |
| endpoint filter/interface | PDO ごとに `IoRegisterDeviceInterface` し、同じ reference string（`TopologySpeaker`、`WaveSpeaker` など）を使う | kernel object 名の直接衝突は断定できないが、overlap 中は同名 endpoint/WinMM port が重複し得る。client と probe が old/new を区別できず、recovery の oracle が曖昧になる。実機検証前に安全とはいえない |
| render→capture loopback registry | adapter instance ごとの `m_LoopbackRender`。owner 付きで render stream が DMA buffer/run state/cursor を登録し、capture stream が lock 下で読む | per-instance なので old/new の memory sharing はない。owner scope と DMA unmap 前 unregister がある限り、共存の直接 blocker ではない。ただし singleton を外して複数 cable を同時稼働させる場合は同名 endpoint の選択規則が必要 |
| power/PnP state | adapter instance ごとの `m_PowerState` と `m_dwIdleRequests`。`PcRegisterAdapterPowerManagement` は FDO ごとに呼ぶ | per-instance が基本。共存の直接 blocker ではないが、PortCls power teardown の参照保持は実測済みで、明示 unregister の owner はこの audit だけでは Unsupported。sideband 系の power relations は現行 vcxproj では compile 対象外 |
| driver-wide registry path/config flag | `DriverEntry` で読む `g_RegistryPath`、`g_DoNotCreateDataFiles`、`g_DisableToneGenerator` | immutable な設定としては共存できる。`g_RegistryPath` は DriverUnload で解放され、通常は全 instance 終了後なので直接 blocker ではない |
| lifecycle ETW provider | driver-wide provider。event には FDO/adapter pointer を含む | memory safety の blocker ではない。ただし overlap を観測するには devnode instance/generation を stable に記録しないと old/new の attribution が難しい |
| endpoint 名と MIDI port 名 | INF/minipair で固定。render/capture/MIDI とも同名で公開される | kernel memory の問題ではないが、複数 generation または複数 instance の同時存在で user-mode identity が曖昧になる。singleton 撤廃を製品機能にするなら命名か selection contract が必要 |

この監査から、guard を単純に外す変更は正しい修正にならない。少なくとも `CSaveData` の device object、WMI probe singleton、endpoint identity、partial-start rollback、power/subdevice teardown owner を generation ごとに設計し直す必要がある。

## 3 候補の比較

| 候補 | 責務境界 | 効果 | 副作用・残るリスク | 評価 |
| --- | --- | --- | --- | --- |
| A. harness で旧 removal 完了を bounded wait してから recreate する | fault-case controller | 現在の race を Windows contract に沿った逐次 recovery へ修正できる。production semantic を変えずに、invalidation と reopen recovery の測定へ進める | 即時 overlap race は測らない。whitebox な guard だけを待つと driver 内部実装へ依存するため、OS/ETW の removal terminal evidence と bounded timeout を記録する必要がある。timeout は製品 Fail ではなく harness NotRun/Unsupported | **推奨** |
| B. remove dispatch 内で endpoint filter unregister/subdevice reference を早期解放する | adapter/subdevice lifetime owner | removal が始まったあとの 4.57 ms 級の二次遅延は短縮できる可能性がある。endpoint 消失を早める効果もあり得る | 今回の直接原因である「新 start が旧 removal start より早い」race は解決しない。二重 unregister、physical connection disconnect 順序、MIDI/power/endpoint 通知順序の確認が必要。production semantic 変更 | 単独では次 slice に不適。A の後で必要になれば別 slice |
| C. generation 共存または singleton 撤廃 | adapter common の instance ownership | 即時 overlap を製品要求にする場合の根本設計。old drain と new start を共存できる | `CSaveData`、WMI probe、endpoint identity、power registration、partial-start rollback、observability generation の段階的 migration が必要。副作用と検証範囲が最大 | 製品要求が未確定なので今は選ばない |

## 推奨する次実装 slice

次の slice は **A: fault harness が旧 devnode removal の terminal evidence を bounded wait してから recreate する**とする。これは製品 semantic の修正ではなく、現行 harness が Windows の非同期 removal contract を越えて即時 overlap を暗に要求していた部分の是正である。

実装 scope の案は次のとおりである。

1. `Invoke-FaultCases.ps1` の remove/recreate fallback に bounded wait を追加する。待つ条件は、少なくとも旧 instance の adapter teardown を示す lifecycle ETW（利用可能なら `AdapterDestroyEnter` または guard release end）と、Kernel-PnP removal の terminal event を run 内で相関できることとする。terminal event が欠測した場合は推測で成功扱いにしない。
2. wait の timeout、budget、観測不能時の verdict を事前に固定する。timeout は driver 製品 Fail ではなく、removal 未完了の harness/Unsupported 結果として記録する。recreate を timeout 後に続行するかは実装 slice で決めるが、続行するなら overlap race を意図的に測る別 case と区別する。
3. recreate 後の audio/MIDI surface recovery は既存の bounded polling と reopen oracle を維持する。新 devnode start の `STATUS_DEVICE_BUSY` が消えたことだけを Pass にせず、endpoint surface の再列挙と capture reopen を確認する。
4. 変更は harness/script と evidence に限定する。workflow を変える場合は actionlint と PowerShell parser/self-test を行う。driver code、timestamp oracle、consumer は変更しない。

Rollback は script 差分の revert で足りる。driver semantic を変えないため、driver の rollback plan は不要である。残る Unsupported/NotRun は、即時 overlap recreation の製品要求、live endpoint の typed invalidation propagation、PortCls 内部 release の細分、render/capture topology release の厳密対応、複数 instance 同時稼働である。

## generation 共存を選ぶ場合の条件付き migration 概要

現時点では C を推奨しないが、将来「removal 未完了でも replacement devnode を start できる」が製品要求として承認された場合は、次の順で小さく移行する必要がある。

1. 製品要求を確定する。同時に許す instance 数、endpoint 名/ID の世代規則、client が選ぶべき active generation、旧 stream の drain 完了条件を定義する。
2. `CSaveData` の static device object を instance または stream owner へ移し、work item の device object を generation ごとに固定する。file saving disabled の既定でも latent path を残さない。
3. WMI probe を per-FDO registration にするか、diagnostic singleton であることを明示して unregister owner を generation ref-count 化する。少なくとも old teardown が new generation の観測を止めないようにする。
4. endpoint/interface identity に generation を含めるか、同名 endpoint が transient に複数存在する間の client selection oracle を定義する。MIDI port 名も同じ問題を持つ。
5. `PcRegisterAdapterPowerManagement`、subdevice unregister、physical connection disconnect、partial-start rollback の owner を PortCls contract に照合し、remove dispatch 内で安全に解放できる境界を確認する。
6. lifecycle ETW に stable generation/device instance を追加し、old/new adapter、miniport、stream、endpoint surface を cross-correlate できるようにする。
7. 最後に singleton guard を外すか generation gate へ置き換え、test-signed driver の EXT-L3 で overlap recreation、通常 recreation、power、MIDI、round-trip、timestamp raw observation を検証する。

この migration は製品 semantic 変更なので、この slice では実施しない。

## 検証 matrix

| 検証 | この設計 slice | 次の harness slice で必要な結果 |
| --- | --- | --- |
| Markdown/構成/リンク軽量検査と `mise exec -- prek run` | Required | Required |
| PowerShell parser/self-test | NotRun。script 変更なし | Required。wait/timeout/phase file logic |
| actionlint | NotRun。workflow 変更なし | workflow 変更時だけ Required |
| Windows EXT-L3 fault probe | NotRun。production semantic を変えず、設計判断のみ | Required。remove/recreate fallback で start busy が解消されること、endpoint recovery/reopen、timestamp/xrun/MIDI 非回帰 |
| driver build | NotRun。driver code 変更なし | 原則 NotRun。driver 変更が混入した場合は Required |
| Rust canonical mise 検証 | NotRun。Rust source 変更なし | Rust source 変更がある場合だけ対象 package Required |
| 即時 overlap recreation | Unsupported。製品要求未確定 | 引き続き Unsupported。A はこの性質を測らない |
| typed invalidation propagation | Unsupported。本 sliceの範囲外 | 引き続き Unsupported の可能性がある。recreation wait は invalidation 契約を修復しない |

## 未確定事項

- 即時 overlap recreation を製品要求として承認するか。
- bounded recovery window を製品 latency contract とみなすか、harness の観測予算に留めるか。
- removal terminal evidence として、ETW lifecycle event と Kernel-PnP event のどこまでを harness が利用可能にできるか。
- `PcUnregisterAdapterPowerManagement` が必要な owner か、PortCls/device teardown が担うべきか。この audit だけでは Unsupported。
- old/new topology port の render/capture 厳密対応。PR #1176 の evidence でも Unsupported のまま残っている。
