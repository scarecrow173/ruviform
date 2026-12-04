# rf1118 adapter lifetime と device recreation の帰属

`Refs #1118` の measurement slice。前回確定した `NewAdapterCommon` の singleton guard 拒否について、元 adapter の残参照保持者と guard 解放遅延の責務を、test-signed driver に追加した bounded lifecycle/reference ETW で採取する。production semantic は変更していない。

## 計測方法と境界

- `Ruviform.VirtualAudio.Lifecycle` に、adapter の非 delegating AddRef/Release、QueryInterface、power registration、subdevice/port init/register、wave/topology/MIDI miniport、wave stream create/init/destroy/set-state を追加した。各イベントは `Qpc` と `QpcFrequency` を持ち、参照イベントは shadow refcount、IRQL、return address を持つ。stream state 以外は hot path に置かず、回数は endpoint・stream・IRP 数に比例して bounded。
- `AdapterRelease` の `TraceRefs` は driver 内で Interlocked decrement した shadow count。`PnpAdapterRelease.RefsReturned` は device extension が持つ参照を解放した後の実 refcountであり、今回は両方が 3 で一致した。
- 元 adapter の作成は ETW 開始前なので、`AdapterAddRef` と作成時の `AdapterQueryInterface` は採取できなかった。return address は同一 run 内の grouping token として使えるが、driver は session 開始前に load 済みで image base 対応が XML にないため、return address 自体の module/symbol 帰属は Unsupported。`RvfVirtualAudio.pdb` は artifact に残した。
- PortClsEvent と PortCls_AudioEngine を provider file に指定したが、XML には両 provider のイベントが 0 件だった。このため PortCls 内部の個別関数や object 名までは確定しない。確定は、少なくとも FDO・IRP・thread・miniport/stream・event 順序の 2 つ以上が一致する範囲に限定する。
- ETW start/stop/decode は exit 0。`tracerpt` summary は 170,040 events processed・0 events lost。lifecycle provider は 55 events。QPC frequency は 10 MHz。XML 全体は大きいため artifact に残し、この evidence には抽出済みの `analysis-run-47241923230/lifetime-summary.json` と `lifecycle-events.jsonl` を置く。抽出には `analyze_lifetime_trace.py` を使った。

## 対象 run と artifact

対象は `scarecrow173/ruviform` の branch `test/1118-adapter-lifetime-attribution`、SHA `a1d867342e1d55aa10d983cd86cc3c3dc9b375a5`。GitHub-hosted Windows Server 2025 x64。dispatch 1 回、同時実行 1 本、再試行 0 回。workflow conclusion は success。[Run 47241923230](https://github.com/scarecrow173/ruviform/actions/runs/47241923230)・[Artifact 15792535453](https://github.com/scarecrow173/ruviform/actions/runs/47241923230/artifacts/15792535453)

| 対象 | SHA-256 / digest |
| --- | --- |
| Artifact archive（GitHub digest） | `sha256:0c89cbfe06037501c411faaff6553d2bcd312787435c2eb0a7d289d77377d9b1` |
| 署名済み `RvfVirtualAudio.sys` | `c716dce400c058812b0188ef96ffd3641084ff335a0522a0545a376ba0c23947` |
| `RvfVirtualAudio.inf` | `5da93e51d9c7d772286df3287efe2f8e79b0385cbe558382597a1699f85c31b3` |
| `RvfVirtualAudio.cat` | `ba11eef1070594df86adff43a81cc8a7e44d16253bc55d68a9eef49424001295` |
| `RvfVirtualAudio.pdb` | `a71b97fd292d20eea9b1b669e08d07fe780d278abc0384b99399eae2e1c3d8fc` |
| `fault-device-loss-etw-windows-2025.etl` | `e07a95acca11c473d309202ce2a6beff5504641707d705abf155321db3be4d70` |
| `fault-device-loss-etw-windows-2025.xml` | `8a6afce13b7e86fb5d8a065eb630fd06e656c1785cdebc4d4cd394dba170c61c` |
| `fault-device-loss-timeline-windows-2025.txt` | `313d65103c959386ec3ede9f629a6eccc98a0892bde1bcd5f3d88a998665793d` |
| `fault-cases-results-windows-2025.json` | `292b51d52543acf3f86b6d704b9dc59e7c58c03d73555655e5ea5efad45487cd` |

## 時系列

UTC は ETW `SystemTime` のミリ秒表示、QPC 差は 10 MHz で換算する。`0x80000011` は `STATUS_DEVICE_BUSY`。新 FDO は `0xffffce0d4b5d5c40`、旧 FDO は `0xffffce0d4bd43c30`、旧 adapter は `0xffffce0d4b9c02a0`。

| 時刻 / 差分 | 観測 |
| --- | --- |
| 01:23:02.478 / .492 | 旧 adapter 配下で capture pin 1 と render pin 0 の stream が作成・初期化された。adapter、miniport、stream、pin、capture を同一 thread 5756 で相関できる。 |
| 01:23:14.321 / .816 | 両 stream は destroy 済み。capture stream は guard 拒否の 2.8280 s 前、render stream は 2.3332 s 前に終了している。今回の残参照保持者は、テスト側の開いたままの stream ではない。 |
| 01:23:17.149 | 新 `ROOT\MEDIA\0001` の start IRP `0xffffce0d498db010` が `PcDispatchIrp` に到達し `STATUS_PENDING` で戻った。同じ FDO/IRP で `StartDeviceEnter`。guard は `PreviousInstances=1`、`NewAdapterCommonExit` と `StartDeviceExit` は `0x80000011`。`DeviceIdentity` は `ROOT\MEDIA\0001`。 |
| 01:23:17.149931 | Kernel-PnP `DeviceStart Stop` が新 `ROOT\MEDIA\0001` の `0x80000011` を記録。問題コード 10。 |
| 01:23:17.150965 | 旧 `ROOT\MEDIA\0000` の Kernel-PnP `DeviceRemoval Start` は、新 devnode の start failure 確定より後。driver の旧 FDO surprise removal 到達も新 start 拒否より後。 |
| 01:23:17.151 | 旧 FDO/IRP `0xffffce0d498e2460` で `Cleanup()` 後の device extension release。`AdapterRelease TraceRefs=3`、直後の `PnpAdapterRelease RefsReturned=3`。guard 拒否から 1.2521 ms 後。 |
| +0.2853 ms | 同じ thread 2420、同じ surprise-removal dispatch の enter/return の内側で `AdapterRelease TraceRefs=2`。したがって残 3 参照の 1 つは PortCls の同期 PnP/remove dispatch teardown が解放した。非同期 IRP ではない。 |
| +2.5397 ms | thread 9560 で topology miniport `0xffffce0d49ed4010` destroy の直後に `AdapterRelease TraceRefs=1`。return address は最終 release と同じ `0xfffff8004ff732e6`。 |
| +4.5695 ms | 2 つ目の topology miniport `0xffffce0d4c8ceb80` destroy の直後に `AdapterRelease TraceRefs=0`。直後に `AdapterDestroyEnter`。残 3 参照の 2 つは、2 つの topology port/subdevice teardown 経路で解放されたと帰属する。 |
| +0.0239 ms | `AdapterDestroyEnter` から `AdapterGuardReleaseEnd RemainingInstances=0` まで 0.0239 ms。guard は destructor 内の既存設計どおり遅く解放される。guard 拒否から release end までは 5.8464 ms。 |
| 01:23:17.155–.157 | adapter destructor と guard release の後、capture wave miniport、MIDI miniport、SWD audio/MIDI endpoint removal、driver unload が進んだ。 |
| 01:23:17.157 / .201 | SWD endpoint removal と `RvfVirtualAudio` driver unload は status 0。旧 `ROOT\MEDIA\0000` は problem code 24。 |

## 参照保持者の帰属

`RefsReturned=3` の残参照は、少なくとも次の 2 類に分類できる。

1. **PortCls の同期 PnP/remove dispatch teardown: 1 参照。** 同じ thread 2420、同じ旧 FDO、`PcDispatchIrpEnter` と `PcDispatchIrpReturn` の内側で `TraceRefs 3→2` に解放された。PortCls 内部の power management unregister とその他の device-node teardown を XML だけでは分けられないが、少なくとも power/pnp 系の同期 teardown であり、未完了 IRP 保持ではない。
2. **2 つの topology port/subdevice teardown 経路: 2 参照。** 同じ thread 9560、同じ return address、topology miniport destructor 直後という 3 条件で `TraceRefs 2→1→0` に解放された。`CMiniportTopology` は adapter pointer を保持しないため、miniport object 自身が owner ではなく、その外側の PortCls topology port または subdevice registration lifetime が owner 側の責務境界となる。render/capture のどちらの topology がどちらの release かは Unsupported。

次の候補は残参照保持者ではないと除外できる。

- **テスト側 stream:** capture/render 両 stream は guard 拒否より 2 秒以上前に destroy 済み。stream lifetime は残参照 3 の構成要素ではない。
- **wave miniport 自体:** wave miniport は adapter を weak reference として扱う設計で、render wave miniport destroy の前後に adapter release は 1 件だけ、capture wave miniport destroy は adapter destructor 後。topology destructor 直後の 2 解放とは対応しない。
- **MIDI miniport 自体:** MIDI miniport は adapter 引数を保持せず、destructor も adapter destructor 後。
- **参照 leak:** 3 参照すべては 4.57 ms 以内に解放され、refcount 0・destructor・guard release・driver unload まで到達した。漏れではなく、removal に伴う通常の lifetime retention。

取得側の `AdapterAddRef` は元 adapter 作成が trace 開始前のため Unsupported。PortCls provider 欠測と image base 欠測により、同期 PnP release の細分（power management unregister か他の device-node teardown か）、topology port/subdevice の render/capture 厳密対応は Unsupported のまま残す。

## guard 解放遅延と start 拒否の分類

guard は `CAdapterCommon` destructor の終盤で解放される設計であり、destructor 内部では hardware/WMI/ETW/service group/WDF cleanup の後に release される。今回 destructor 本体から guard release までは 0.0239 ms しかなく、destructor に入った後の設計内遅延は小さい。

新 devnode start 拒否の直接原因は **非同期 remove 完了の未到達**に帰属する。新 devnode の `0x80000011` は、旧 devnode の `DeviceRemoval Start` より先に確定している。つまり参照保持の有無以前に、旧 adapter に対する remove/surprise-removal 処理そのものが新 start 時点では始まっていなかった。

残参照は leak ではないが、remove が始まってからの二次遅延ではある。device extension release 後、同期 dispatch teardown が 0.2853 ms、2 つの topology port/subdevice teardown が最長 4.5695 ms、合計で guard 拒否から guard release まで 5.8464 ms だった。したがって分類は「非同期 remove 完了が直接原因。guard の destructor 寿命設計と通常の PortCls subdevice 参照保持が遅延を拡大する。参照 leak ではない」となる。

## device recreation を Pass にする最小修正候補

今回の測定だけでは production semantic を変更しない。候補は副作用が異なるため分けて記録する。

1. **measurement/harness 側の最小候補: recreate 前に旧 devnode removal 完了または guard release を bounded wait する。** 責務は fault-case controller。即時 recreate race を測る性質は失われ、rapid recreate failure を隠す副作用がある。製品修正ではない。
2. **driver 側の最小候補: `CAdapterCommon::Cleanup()` で cache empty だけでなく endpoint filter unregister を明示し、subdevice/port references を remove dispatch 内でより早く解放する。** 責務は adapter/subdevice lifetime owner。PortCls の通常 teardown と二重 unregister にならない契約確認、endpoint 消失順序、物理接続 disconnect、MIDI path への影響が必要。remove dispatch が始まった後の 4.57 ms は短縮できても、今回のように新 start が旧 removal start より早い race だけでは解決しない。
3. **根本候補: singleton guard を adapter object の destructor 寿命から分離し、old adapter drain と new adapter creation を generation 付きで共存させるか、singleton 前提自体を取り除く。** 責務は adapter common の instance ownership。`CSaveData` や loopback registry など singleton 前提で共有されている状態の同時使用監査が必要で、side effect は最も大きい。即時 recreate を製品として Pass にするにはこの設計判断が必要。

## 同じ run の非回帰と欠測

| Case | 結果 | 観測 |
| --- | --- | --- |
| device_loss_audio | Unsupported | remove/recreate stimulus は成立。typed invalidation は surface せず、recovery observation は `no input devices`、回復は未成立。製品 Pass/Fail には分類しない。 |
| xrun_probe | Pass | 900 ms stall、typed xrun 1、discontinuity 2、forward gap 1（42,624 frames）、callback 再開。 |
| rf1009 positive | 注入未成立 | controller は Fail、driver trigger は `blocked-by-non-notification-allocation`。overflow oracle は評価保留であり製品 Fail としない。 |
| rf1009 negative | Pass | content gap negative は Pass。injection cleanup は `cleared`。 |
| permission denial | Pass | permission denied exact mapping、権限復元後に reopen、38 callbacks。 |
| MIDI | Pass | fault case では loopback port の消失を確認。復元後の再出現は bounded window で未観測。OS endpoint → L1 MIDI e2e は Pass。 |
| audio round-trip | Pass | `stream-roundtrip` stage exit 0。 |
| rf1034 baseline | Pass | `os-endpoint-wiring` stage は baseline/audio/midi いずれも pass。 |
| native/cpal scheduling probes | Pass | 両 stage exit 0、result pass。 |
| cleanup | Pass | unprovision primitive ok、leftovers 0、errors 0。fault/xrun controller の harness problems は各 0。 |

## ローカル検証

Windows 11 Pro x64。`mise run build-vaudio-driver` は local machine に `WindowsKernelModeDriver10.0` toolset がなく失敗したため、local canonical driver build は NotRun/Unsupported。代わりに workflow の `driver-build` exit 0 を EXT-L3 の build 証拠とし、ローカルでは NuGet WDK/SDK 10.0.26100.6584 を使った compile を補助証拠として実行した。

| コマンド・検証 | Exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `Invoke-FaultCases.ps1` の PowerShell parser | 0 | Pass |
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 | Pass |
| `mise exec -- prek run`（stage 後） | 0 | Pass |
| MSVC x64 `cl /c /kernel /W3 /WX` で変更した driver translation units を compile | 0 | Pass。canonical ではなく補助証拠 |
| `analyze_lifetime_trace.py` の `py_compile` と synthetic tracerpt XML self-test | 0 | Pass |
| Rust package `check/lint/test` | - | NotRun。Rust source 変更なし |
| macOS/Linux 検証・形式的検証 | - | NotRun |

統合検証は merge 後の対象 SHA の CI 証拠であり、この README のローカル検証は変更範囲の検証である。
