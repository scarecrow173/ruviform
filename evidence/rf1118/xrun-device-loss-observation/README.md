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

## ブランチの Windows EXT-L3

[Run 47210279567、attempt 1](https://github.com/scarecrow173/ruviform/actions/runs/47210279567) は `workflow_dispatch`、対象 repo は `scarecrow173/ruviform`、実装 SHA は `9242ea00e015a196ed1c88756d259a5844e83b5e`。Windows Server 2025 Datacenter x86_64 `10.0.26100` の GitHub-hosted runner で 1 回実行した。再試行は 0。workflow conclusion は success。ケース別 verdict は次表のとおり。

- [ダウンロードした artifact 15778075382](https://github.com/scarecrow173/ruviform/actions/runs/47210279567/artifacts/15778075382) の GitHub archive SHA-256 は `f3bccbcd3bb93497ee94594729fb7336d5d0c406c34a17a18e75de9fff2d0d3b`。
- `vaudio-primitive-state.json` の署名済み driver SYS SHA-256 は `38bb0dff10983a4628025ddf3408ff868035888f00eaaa4521b36a8f4d97710a`、INF SHA-256 は `5da93e51d9c7d772286df3287efe2f8e79b0385cbe558382597a1699f85c31b3`。
- `vaudio-primitive-state.json` の render ID と capture ID をその順で ASCII space 1 個で連結した UTF-8 bytes の SHA-256 は `3bf78dfb44ee1dd728d48b869488dd2e3ac45ce84d9139423eb90213df602850`。同じ手順で既存 run `47046795838` は `36e772bded7b4f703830b9106b2e8e61aa82bf8cdae7fcf228e3ab2900b66d3d`、`47050204797` は `0a6665f9a05faf1a6caf58462d42df4e62d7b759d96b9b5571a9bc7454e3f771`。

| Case | Verdict | Trigger・観測 |
| --- | --- | --- |
| `xrun_probe` | **Pass** | capture callback 25 回目の遅延実測 900 ms。遅延前 xrun 0、遅延後 typed capture xrun 1、clock discontinuity 2、forward gap 1、最大 43,104 frames。入力は再開し計 210 callbacks、出力 302 callbacks。invalidation 0。 |
| `device_loss_audio` | **Unsupported** | 入出力 callback 活動と PnP remove を確認。元の音声 endpoint ID は両方とも復元前の MMDevice 列挙で `active`。callback と control のエラーは 0。再作成後 45 秒の再列挙で pair 0、capture reopen は `no-input-devices-on-this-host`。 |
| `capture-overflow-drop-input` | **Fail** | 設定は適用済み。driver の非通知 allocation で `blocked-by-non-notification-allocation`。allocation NTSTATUS `0x00000000`、通知数と間隔は 0。24 件の対象 progression で completion と packet counter は 0。typed xrun、clock discontinuity、forward gap、最大 gap は全て 0。 |
| `capture-content-gap-input-negative` | **Pass** | start frame 9,600、1,440 frames の content gap。ETW `0x1004` と PCM の sample gap を観測。typed xrun、clock discontinuity、forward gap は 0。 |
| `permission_denial_audio` | **Pass** | capture open が `permission_denied`、権限復帰後に capture reopen と 39 callbacks。 |
| `midi_device_loss_observation` | **Pass** | remove 前に存在、remove 中に消失。復元待ちの範囲では再出現を観測できず。 |

`device_loss_audio` の ready は 21:57:21.828 UTC に input 2、output 7 callbacks を記録した。Disable-PnpDevice は Generic failure、pnputil は exit 50。fallback の `ROOT\MEDIA\0000` remove は 21:57:22.895 UTC に成功。10 秒の観測後に input 1,128、output 1,131 callbacks を記録し、stop/start への戻り値はすべて `Ok(())`。native capture の control 戻り値は command enqueue の成功で、backend error callback も 0。ハンドル解放後、復元操作前の audio probe で、元の 2 endpoint ID と `active` を照合した。MIDI の PnP 消失が、稼働中の audio stream の失効に届かなかったことが観測で切り分けられた。再作成した `ROOT\MEDIA\0001` は INF bind 成功、再起動要求なし。音声 service の再起動後も bounded recovery は pair 0。audio pair の消失時点と復元失敗の原因は未確定。

両 rf1009 ケースの ETW は EventsLost 0、BuffersLost 0、registry cleanup は両方 `cleared`。positive oracle の Fail は通知抑止の注入未成立に対応する。capture stall の Pass はユーザーモードの読み取り遅延に対する別の観測で、driver の notification suppression の EXT-L3 は Unsupported のまま。stall と device loss の同一 stream 上では、`GetNextPacketSize`、`GetBuffer`、`ReleaseBuffer` の生 HRESULT、packet flags、CPAL render の生エラーを採取していない。HRESULT が成功したという扱いにはできない。

### 同じ SHA の非回帰と cleanup

- rf1034 render baseline は 48 kHz、332 callbacks、158,976 frames。raw と effective regressions は 0、playback regressions と overlap も 0。audio roundtrip の相関 sidecar も raw 0、effective 0。artifacts は `os-endpoint-run-metadata-windows-2025/` にある。
- rf629 の render/capture roundtrip は 48 kHz 入出力と marker/RMS oracle で Pass。stream-roundtrip の個別結果 `render_capture_round_trip` と rf1029 の F32 stereo PCM 保持も Pass。rf629 WinMM loopback は 4/4 events。OS endpoint → L1 MIDI も Pass。
- 既存の native WASAPI と CPAL render scheduling probe は両方 exit 0、各 14 summaries と 14 events files を格納。これらは同一 fault stream の raw 観測として使っていない。
- fault と xrun のコントローラーは harness problem 0。最終 unprovision は devnode、driver store、certificate、consent、service の cleanup を実行し、leftovers 0、errors 0。

### 残る観測

音声 device loss を切り分ける次の最小単位は、元の endpoint ID の `IMMDevice::GetState` と通知をストリーム稼働中から時系列で採り、同じ stream の WASAPI capture API の HRESULT と CPAL render のエラーを、adapter 変換前後で照合すること。endpoint の失効と再列挙を独立に測ることで、PnP 操作の成功、audio endpoint の失効、adapter mapping、復元のどこが最初に崩れたかを判定できる。今回の再試行予算は消費せず、この追加実験は NotRun。

## ローカル検証

Windows x64、OS build `26300.9974`、Rust `1.99.1`。検証対象は実装 commit `9242ea00` の差分。

| コマンド | Exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` と `--features real-device` 付き | 0 | Pass |
| `mise run lint ruviform-audio-device` と `--features real-device` 付き | 0 | Pass。vendored CPAL の既存警告 7 件 |
| `mise run test ruviform-audio-device` | 0 | 114 件 Pass |
| `mise run test ruviform-audio-device --features real-device` | 0 | 137 件 Pass、実機試験 12 件はローカル NotRun |
| PowerShell parser、`Invoke-XrunCases.ps1 -ValidateOnly` | 0 | Pass。fixture による trigger 判定、schema、既存 oracle の静的検証 |
| `mise exec -- prek run` | 0 | Pass。対象外の workflow 検査はスキップ |

既存の unit test 91 件と mock backend 17 件を含む。WASAPI input の position property tests は OS を介さない mapping 検証。Linux/macOS の対象 SHA、Consumer 固有受入、追加の形式的証明は NotRun。変更範囲はテストと Windows コントローラーで、製品 crate の公開 API、精度、RT callback の変更はない。統合受入は merge 後の対象 SHA の CI 証拠で判定する。
