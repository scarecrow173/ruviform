# rf1118 B-02 の xrun・device loss 観測

## 実験予算

`scarecrow173/ruviform` の `test/1118-xrun-device-loss-observation` を対象に、`virtual-audio-driver-probe.yml` を workflow_dispatch で 1 回実行する。同時実行は 1 本。再試行は明確なインフラ障害の証拠がある場合に限り、failed job の rerun または再 dispatch を最大 1 回とする。注入未成立や oracle の Fail は再試行の理由にしない。

- `xrun_probe` は試験専用の capture callback を 25 回目に一度だけ 900 ms 遅延させ、3 秒間の観測で実測の遅延、遅延後の typed capture xrun、入力 callback の再開を確認する。position gap、最大 gap、clock discontinuity とその他のエラーも記録する。
- `device_loss_audio` は入出力 callback の活動を確認してから device を disable する。失敗時は既存の remove/recreate を 1 回使う。操作成功の通知を受けてから、10 秒を上限として typed callback error を観測し、必要時は 2 秒後に stop/start を一度実行する。ハンドル解放後かつ復元前の audio endpoint probe を記録する。
- rf1009 の positive と negative を各 1 回実行する。registry readback の `applied`、driver ETW の `trigger_status`、adapter の `case.result` を照合する。rf1034 render baseline、audio roundtrip、MIDI、permission denial、cleanup も同じ run で確認する。

## 既存 run の再評価

対象は `7937f6962e29c20724fcfa288d081b6cf7d12d1d`、Windows 2025 x64、OS build 26100。GitHub の artifact API の digest を記録した。

| Run | Artifact | Artifact SHA-256 | Driver SYS SHA-256 |
| --- | --- | --- | --- |
| [47046795838](https://github.com/scarecrow173/ruviform/actions/runs/47046795838) | [15692330130](https://github.com/scarecrow173/ruviform/actions/runs/47046795838/artifacts/15692330130) | `269dbd293b9b71c4775c3af9519728627b587af2304327ecd30b2bdba12fcf5c` | `ad651ea9a03c637257592ba171a586cfcf82e059c9882216399b2a2cc8e4e91f` |
| [47050204797](https://github.com/scarecrow173/ruviform/actions/runs/47050204797) | [15691654073](https://github.com/scarecrow173/ruviform/actions/runs/47050204797/artifacts/15691654073) | `6acc3aba0c50a49be7e4d4ac93cdacbb6ebb062f6cdfdda9ea6b48a3a3e0f524` | `ed7c61786e6654a4a8cf96da6fcf92ad43a7d09c683bea80c40535acf2a5c621` |

両 run の positive ETW decode では対象 capture に成功した `AllocateAudioBuffer`、通知数 0、間隔 0、`skipped-zero-interval` を記録した。対象 progression 24 件で completion index と packet counter はすべて 0。ETW の EventsLost と BuffersLost は 0。現在の driver の通知抑止は `TimerNotifyRT` 内の completion index に依存するため、この OS/PortCls の allocation mode では trigger に到達できない。adapter まで drop が届かなかったケースであり、positive oracle は 4 項目欠測の Fail として残る。診断は `rf1009-xrun-case-capture-overflow-drop-input-windows-2025.json` と同 case の `driver-trace-decode.json` で再確認できる。

実際に forward device-position gap が届いた場合の現行契約は typed `Xrun`、`ClockDiscontinuity`、forward gap、callback 再開を要求する。clock flag 単独や PCM のゼロ埋めは typed xrun の根拠にできない。Windows の入力は native `wasapi_input.rs` の `handle_packet` で分類し、CPAL render の時刻補正を経由しない。既存の property tests は forward gap の通知順序と re-anchor を検証する。negative は content gap を検出し、typed xrun、clock discontinuity、forward position gap は 0 で両 run とも Pass。

`xrun_probe` は両 run で CPU 負荷中に合計 423 callback を記録した。xrun、discontinuity、invalidation、その他エラーはすべて 0。scheduler 負荷の発生は capture 読み取り停止や OS packet loss の成立を証明しない。

`device_loss_audio` は両 run で disable に失敗し、remove/recreate の PnP 操作に進んだ。MIDI は消失した。audio 側は invalidated、control error、discontinuity がすべて 0 で capture の再列挙にも失敗した。従来の ready は start 要求が成功した段階で出力され、backend 操作は controller の PnP 結果と同期していなかった。`now()` はローカルクロックである。同じ stream の WASAPI HRESULT と packet flags は採取されていない。PnP 操作と MIDI の証拠だけでは、WASAPI の音声 invalidation と CPAL での伝播を切り分けられない。

元の burst 集計、raw Native/CPAL 診断、SysVAD 比較および timestamp 修正の証拠は、既存成果を参照する。[旧 run の再集計](../adapter-chunk-attribution/old-run-correlation.md)・[独立 baseline](../adapter-chunk-attribution/run46988650530-correlation.md)・[Native WASAPI/CPAL 比較](../upstream-sysvad-comparison.md)・[Closeout reassessment](../closeout-reassessment.md)
