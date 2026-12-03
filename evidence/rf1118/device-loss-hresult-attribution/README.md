# rf1118 の音声 endpoint と HRESULT の観測

## 事前登録

`scarecrow173/ruviform` の `test/1118-device-loss-hresult-attribution` の実装 head で、`virtual-audio-driver-probe.yml` を Windows Server 2025 x64 に 1 回 dispatch する。同時実行は 1 本。再試行は明確なインフラ障害の場合に限り最大 1 回。注入未成立と oracle の結果は再試行理由にしない。

1. 入出力 callback が稼働していることを確認し、既存の disable を試す。拒否された場合は remove/recreate を 1 回使う。
2. `fault-device-loss-timeline-windows-2025.txt` で PnP 操作、元 endpoint の `GetDevice` / `GetState`、MMDevice 通知、同一 capture stream の `GetNextPacketSize` / `GetBuffer` / `ReleaseBuffer`、CPAL のエラー、adapter callback と control 戻り値、復元を UTC マイクロ秒で照合する。
3. 元 endpoint は provision 時の ID と実際に開く候補の ID が一致した場合だけ採取する。capture の HRESULT は COM vtable の戻り値、packet flags・device position・packet QPC はデータのある成功呼び出しの出力。CPAL は adapter 到達時の ErrorKind と message を保持する。内部 HRESULT の欠測は残す。
4. 記録なし、通知登録エラー、timeline の欠損は欠測とする。capture の `dropped` と MMDevice 通知の `dropped_notifications` を確認する。endpoint の state は約 100 ms 間隔のサンプルで、短い遷移の検出は通知に依存する。記録の時刻は取得側で採り、伝送や flush 後の順番から因果を推定しない。
5. 同じ run で xrun probe、negative oracle、permission、MIDI、rf1034 baseline、roundtrip、cleanup を確認する。rf1009 positive は typed xrun、clock discontinuity、forward gap、callback 再開の四条件をそのまま使い、注入成立は ETW で独立に判断する。

前回は PnP remove が成功した後も、ハンドル解放後の列挙で両方の元 endpoint が active だった。稼働中の GetState と通知、HRESULT は欠測だった。capture adapter は WASAPI の device invalidation を `StreamInvalidated` に分類する。CPAL から来る render の `DeviceNotAvailable` も error callback では同じ型に分類する。今回は操作後に endpoint 失効や API エラーが届くかを観測し、型変換の時点と区別する。[前回の証拠](../xrun-device-loss-observation/README.md)

Microsoft の仕様では `GetBuffer` の `AUDCLNT_S_BUFFER_EMPTY` は成功ステータス。通常の Rust の `Result<()>` では成功コードの区別が消えるため、観測を有効にした呼び出しで変換前の HRESULT を保存する。[Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)

旧 5 run の再集計、R01〜R04/R08、timestamp 原因分析と SysVAD 比較の証拠は既存記録にある。今回の run の判定には、稼働中の同じ stream について取得した記録を用いる。[旧 run の再集計](../adapter-chunk-attribution/old-run-correlation.md)・[独立 baseline](../adapter-chunk-attribution/run46988650530-correlation.md)・[SysVAD 比較](../upstream-sysvad-comparison.md)・[Closeout reassessment](../closeout-reassessment.md)

## Windows EXT-L3 の実測

`scarecrow173/ruviform` の SHA `30cf227fbe18b155c5e120e2b144ef536158bbf2` を Windows Server 2025 Datacenter AMD64 `10.0.26100` の GitHub-hosted runner で実行。dispatch 1 回、再試行 0 回。workflow conclusion は success。個別の判定は下記のとおり。[Run 47214994749](https://github.com/scarecrow173/ruviform/actions/runs/47214994749)・[Artifact 15777983112](https://github.com/scarecrow173/ruviform/actions/runs/47214994749/artifacts/15777983112)

| 対象 | SHA-256 |
| --- | --- |
| Artifact archive（GitHub の digest） | `f50795b6a9a810c6ae97fd0a88fc067438fd617965c4c37064278f393465aa1b` |
| `fault-device-loss-timeline-windows-2025.txt` | `bf0cc592cd047d61700880bcf908d8e80607be80c81925420069a1dd6e188661` |
| 署名済み SYS | `6e6ec7432972b4a0cffe840b53e31ccb67bdb7c047eb04528dd41f0391feef06` |
| INF | `5da93e51d9c7d772286df3287efe2f8e79b0385cbe558382597a1699f85c31b3` |
| 元の endpoint ID ペア | `f22168a6050eeb4e355ec398416aaa23cf94a41d0278e2c18af2bceea4458ea3` |

ペアのハッシュは `vaudio-primitive-state.json` の `endpoint.pairs[0]` の `render_id` と `capture_id` を ASCII space 1 個で連結した UTF-8 bytes から算出。両 ID と test が選んだ候補の一致は timeline の `endpoint_observer` 行で確認できる。

### device_loss_audio は Unsupported

| UTC | 観測 |
| --- | --- |
| 22:20:37.064 | 入力 3、出力 7 callbacks。両 endpoint の `GetState` は `0x00000000` で `DEVICE_STATE_ACTIVE (1)`。通知登録は成功。 |
| 22:20:38.536–38.658 | disable は Generic failure と pnputil exit 50。fallback の `ROOT\MEDIA\0000` remove は成功し、WinMM の対象 MIDI port が消失。 |
| 22:20:38.658–49.234 | 元の両 endpoint は稼働中の `after_pnp_live` サンプル各 100 回ですべて active。対象 ID の失効通知は 0。22:20:40.701 前後の入出力 stop/start はすべて `Ok(())`。 |
| 22:20:49.234 | stream 解放完了。入力 1,172、出力 1,223 callbacks、入力・出力エラー、typed invalidation、clock discontinuity はすべて 0。 |
| 22:20:51.288–51.536 | 解放後の復元前 probe に pair 1。recreate 中に元 render と capture の `OnDeviceRemoved` が 22:20:51.520 と 22:20:51.529 に到着。新 devnode `ROOT\MEDIA\0001` は INF bind 成功、再起動要求なし。 |
| 22:20:51.564 以降 | 元 ID の `GetDevice` は両方 `0x80070490`（要素が見つからない）。音声 service 再起動後も capture reopen は `no input devices on this host`。復元は 45 秒の予算で 9 poll、音声 pair 0、MIDI 再出現なし。 |

元 capture の stream 1 は 4,690 呼び出しを記録し、取りこぼし 0。3 API の全 HRESULT は `0x00000000`。remove 成功から stream 解放完了までに `GetNextPacketSize` 2,019 回、`GetBuffer` と `ReleaseBuffer` は各 1,009 回。成功 packet の flags はこの区間すべて `0x00000000`。全区間で唯一の `0x00000001` は PnP 操作前の起動 packet（device position 0）。32 件の MMDevice 通知はすべて stream 解放後で、そのうち 2 件が元 ID の removed。通知の取りこぼし 0、解除は成功。

**最初に途切れた境界は、成功した PnP remove から稼働中の元音声 endpoint の失効まで。** capture の raw API failure、CPAL の adapter 境界前のエラー、adapter が受けた typed error はいずれも観測されなかった。CPAL 内部の render HRESULT と同じ fault stream の driver/PortCls 内部・ETW は欠測。通知が遅れた理由と復元失敗の原因も未確定。次の観測は、元 PnP devnode に対応する音声 device interface と元 endpoint ID を照合し、同じ remove/recreate 中に PortCls の remove 到達と MMDevice 通知を相関させる。

### 同じ run の回帰確認

| Case | Verdict | 観測 |
| --- | --- | --- |
| `xrun_probe` | Pass | 900 ms の capture stall 後に typed xrun 1、discontinuity 2、forward gap 1（42,624 frames）、callback 再開。 |
| rf1009 `capture-overflow-drop-input` | Fail（positive oracle） | 設定は適用済み。対象 capture の非通知 `AllocateAudioBuffer` は NTSTATUS `0x00000000`、通知数・間隔 0。24 件の progression で completion index と packet counter は 0。通知抑止は未成立（`blocked-by-non-notification-allocation`）で、この run で製品の overflow 処理は評価不能。 |
| rf1009 `capture-content-gap-input-negative` | Pass | frame 9,600 から 1,440 frames の PCM gap と driver zero-fill。typed xrun、discontinuity、forward gap は 0。両 rf1009 case の registry cleanup は `cleared`。 |
| permission denial | Pass | `permission_denied` と、権限復元後の再 open・39 capture callbacks。 |
| MIDI と audio round-trip | Pass | MIDI device loss の消失 oracle、WinMM 4/4 events、48 kHz audio marker/RMS、F32 stereo PCM 保持、OS endpoint → L1 MIDI。 |
| rf1034 baseline | Pass | 332 callbacks、158,976 frames、raw/effective regressions 0/0、playback regressions と overlap も 0。audio round-trip 側の raw/effective regressions も 0/0。 |
| cleanup | Pass | devnode・driver store・証明書・consent・service の cleanup exit 0、leftovers 0、errors 0。fault および xrun controller の harness problem は 0。 |

rf1009 の契約は、通知抑止の入り口で driver の trigger、出力で typed `Xrun`、`ClockDiscontinuity`、forward position gap、callback 再開をそれぞれ確認する。negative の PCM gap と、別 case のユーザーモード stall の結果を合わせると、供給の再開だけや sample gap だけを overflow の成立条件に使う根拠はない。

時系列は artifact を展開し、`operation=remove phase=end` から `phase=streams_closed` までの `utc_us` で切り出す。`source=wasapi_capture stream=1` を `api` と `hr` で集計し、`phase=after_pnp_live` の `endpoint_state` および元 ID の `endpoint_notification` と照合する。非回帰は `fault-cases-results-windows-2025.json`、`xrun-cases-windows-2025/`、`os-endpoint-run-metadata-windows-2025/`、`stage-stream-roundtrip-windows-2025.txt`、`vaudio-unprovision-state.json` で再確認できる。

## ローカル検証

Windows x64、OS build 26300.9974、Rust 1.99.1。Windows の実装 SHA は `30cf227fbe18b155c5e120e2b144ef536158bbf2`。後続の `e72e4a01c371f52fee780c9033330ed98b4785dc` は非 Windows 向けの空サンプリング処理を分ける変更。差分適用後に Windows の下表の Rust コマンドを再実行した。

| 検証 | Exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device`、同 `--features real-device` | 0 | Pass |
| `mise run lint ruviform-audio-device`、同 `--features real-device` | 0 | Pass。vendored CPAL の既存警告 7 件 |
| `mise run test ruviform-audio-device` | 0 | 114 件 Pass |
| `mise run test ruviform-audio-device --features real-device` | 0 | 137 件 Pass。provision が必要な 12 件はローカル NotRun |
| PowerShell parser、タイムラインの抽出・ソート例 | 0 | Pass |
| `mise exec -- prek run` | 0 | Pass |
| `mise run check ruviform-audio-device --features real-device --target aarch64-apple-darwin` | 0 | Windows ホストからの型チェック Pass。macOS の native link・実行は NotRun |
| `mise run check ruviform-audio-device --features real-device --target x86_64-unknown-linux-gnu` | 101 | `alsa-sys` の pkg-config がクロスコンパイル未設定。Linux OS-L1 は NotRun。WSL に mise、Rust、ALSA の検証ツールがない |

unit test 91 件と mock backend 17 件を含む。追加の formal proof は NotRun。AudioLens と Synvelis は個別に、公開契約・時刻変換・通常の RT 経路に影響する差分がないことをソースで確認した。両 Consumer の精度と RT の実測・製品受入は NotRun。統合検証は merge 後の対象 SHA で確認する。
