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

NotRun。run URL、対象 SHA、artifact と署名済み SYS・ETL・XML の SHA-256、trigger と欠測、非回帰の case を実行後に記録する。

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
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 | Pass |
| MSVC x64 `cl /c /kernel`、WDK 10.0.26100.6584 で変更したドライバー翻訳単位をコンパイル | 0 | Pass。補助検証 |

macOS/Linux の実行、追加の形式的検証は NotRun。統合検証は merge 後の対象 SHA の CI を使う。
