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
