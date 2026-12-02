---
id: "IMPLIR-Rf1118NativeSchedulingProbe01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 Native WASAPI scheduling-controlled timestamp probe 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-native-scheduling-probe.md"
    - "docs/designs/rf1118-native-scheduling-probe.md"
  verifies:
    - "docs/test-specs/rf1118-native-scheduling-probe.md"
metadata:
  issue: 1118
---

# rf#1118 Native WASAPI scheduling-controlled timestamp probe 実装記録

## 実装内容

`crates/ruviform-audio-test/tests/native_wasapi_clock_probe.rs` に診断専用の Native WASAPI render-only probe を追加した。probe は CPAL stream/callback/timestamp conversion を経由せず、WASAPI shared mode event-driven render stream を直接開く。48 kHz/stereo/f32、10 ms 相当 buffer、1 case 1200 ms、768 event の bounded log を固定条件とする。

各 write chunk event は host QPC/frequency、padding、buffer size、available frames、IAudioClock GetFrequency/GetPosition、IAudioClock2 GetDevicePosition、GetBuffer/ReleaseBuffer、累積供給 frames、wake/chunk index、API status/HRESULT、各 API 呼出前後 host QPCを記録する。`S_FALSE`、error、unavailable、not-attempted を分け、失敗時の position 値は正常値として記録しない。event log は capacity 超過時に overflow count だけを増やす。

scheduling control は 32 回目の signaled wakeup で処理開始を遅らせる。stream は停止せず、GetBuffer 保持中の待機、available frames 超過書込み、人工 timestamp/callback injection は行わない。R03 は初回遅延後に同一 wakeup で複数 chunk を処理し、その後の次回処理遅延を追加する。requested delay と sleep 実測 delay を別に記録し、write chunk の host interval から実効処理間隔を再計算できる。

## case matrix

R01 control、R02 15/25 ms × 2 反復、R03 post-burst 7.000/8.470/10.000/12.000 ms、R04 phase 0/2/5/8 ms、R08-native の合計 14 stream を 1 test invocation で順次実行する。matrix、反復数、停止条件は `docs/test-specs/rf1118-native-scheduling-probe.md` で事前宣言した。

analysis は burst continuation、raw correlated QPC regression、stream position regression、device position regression、burst 直後 regression、非 burst regression、説明モデル `b + d - P` の残差を分類する。trigger status は `Burst`/`NoTrigger`/`Unsupported` で、`NoTrigger` を仮説反証とみなさない。

## workflow 統合

`tools/virtual-audio-driver/Invoke-NativeWasapiClockProbe.ps1` が cargo test を実行し、event JSONL・summary JSON・RunMetadata を `native-wasapi-probe-<os>/` へ集約する。`virtual-audio-driver-probe.yml` に独立 stage `native-wasapi-scheduling-probe` を追加し、14 summary、14 event series、1 RunMetadata、cargo exit、copy failure、metadata identity/result を fail-closed で確認する。

## 変更ファイル

- `crates/ruviform-audio-test/Cargo.toml`
- `crates/ruviform-audio-test/tests/native_wasapi_clock_probe.rs`
- `tools/virtual-audio-driver/Invoke-NativeWasapiClockProbe.ps1`
- `.github/workflows/virtual-audio-driver-probe.yml`
- `docs/specs/rf1118-native-scheduling-probe.md`
- `docs/designs/rf1118-native-scheduling-probe.md`
- `docs/test-specs/rf1118-native-scheduling-probe.md`
- `docs/impl/ir/rf1118-native-scheduling-probe.md`
- `docs/impl/exp/rf1118-native-scheduling-probe.md`
- `evidence/rf1118/native-wasapi-scheduling-probe.md`
- `Cargo.lock`（`ruviform-audio-test` dev-dependency edge の追加に伴う最小差分）

## 残課題

CPAL 生値比較、upstream SysVAD 比較、R05〜R07、原因層確定、production 修正はこの slice に含めない。docs index は Coordinator が統合時に整備する。
