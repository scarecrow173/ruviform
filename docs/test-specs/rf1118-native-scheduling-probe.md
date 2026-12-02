---
id: "TSPEC-Rf1118NativeSchedulingProbe01"
type: "test-spec"
status: "proposed"
title: "rf#1118 Native WASAPI scheduling-controlled timestamp probe テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-native-scheduling-probe.md"
  references:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 Native WASAPI scheduling-controlled timestamp probe テスト仕様

## 目的と判定の位置づけ

本書は Issue `scarecrow173/ruviform#1118` Phase 1 の最初の diagnostic slice における case matrix、反復数、観測時間、停止条件を事前に固定する。対象は CPAL を経由しない Native WASAPI render-only probe であり、production timestamp、driver、CPAL、consumer oracle は変更しない。

この slice の case verdict は「bounded な観測系列を取得できたか」を判定する。trigger の未発生は Fail ではなく `NoTrigger`、観測不能は `Unsupported`、仮説の反証や修正証明でもない。原因層確定、CPAL 生値比較、upstream SysVAD 比較、R05〜R07、production 修正は後続 slice とする。

## 固定条件

各 case は次の条件を共有する。

| 項目 | 固定値 |
| --- | --- |
| endpoint | 既存 harness と同じ virtual-name hint に一致する active render endpoint の先頭候補。名前一致は候補であって provisioning 証明ではない。 |
| API | WASAPI shared mode、event-driven render、COM/WASAPI を直接呼ぶ。CPAL stream・callback・timestamp conversion を経由しない。 |
| format | 48 kHz / stereo / f32 / `WAVEFORMATEXTENSIBLE` |
| requested buffer | 480 frames（10 ms相当）。初期化失敗時はその case を `Unsupported` とし、黙って別条件へ落とさない。 |
| stream lifecycle | case 内で stop/start/reset しない。epoch は 0 固定。 |
| drain policy | 1 wakeup 内で `min(available_frames, measured_period_frames)` を上限に GetBuffer/ReleaseBuffer を繰り返す。1 wakeup 最大 8 chunk。端数 chunk は partial として記録する。 |
| 観測時間 | stream start 後 1200 ms |
| scheduling injection | 32 回目の signaled wakeup。注入しない case では同じ wakeup index を観測するだけとする。 |
| event log | case ごとに 768 entries に bounded。overflow は count し、欠測を正常扱いしない。 |
| trigger 閾値 | 同一 wakeup 内の連続 write chunk で、chunk start の host QPC interval が 100 µs 未満。100 µs は探索用閾値であり製品契約ではない。 |

## case matrix

| Case | 反復 | requested delay / phase | 目的 | 停止条件 |
| --- | ---: | --- | --- | --- |
| R01 | 1 | scheduling injection なし | 通常対照。既知症状の独立再現と非 burst 対照。 | 1200 ms 経過、または API error。 |
| R02-delay15ms | 2 | wakeup 後処理開始を 15 ms 遅延 | 正規 buffer availability/event notification/GetBuffer/ReleaseBuffer 経路での burst 誘発。 | 1200 ms 経過、または API error。再試行しない。 |
| R02-delay25ms | 2 | wakeup 後処理開始を 25 ms 遅延 | 有限遅延 sweep。trigger 生成率を R02-delay15ms と分けて記録する。 | 同上。 |
| R03-post7.0ms | 1 | 初回遅延 25 ms、burst 後次回処理まで 7.000 ms | burst 後の次回処理タイミング 7〜10 ms 帯。 | 同上。 |
| R03-post8.47ms | 1 | 初回遅延 25 ms、burst 後次回処理まで 8.470 ms | 旧再現 event に近い約 8.47 ms 近傍。 | 同上。 |
| R03-post10ms | 1 | 初回遅延 25 ms、burst 後次回処理まで 10.000 ms | 10 ms 境界。 | 同上。 |
| R03-post12ms | 1 | 初回遅延 25 ms、burst 後次回処理まで 12.000 ms | 10 ms 以上の負対照。 | 同上。 |
| R04-phase0ms | 1 | 20 ms + 0 ms phase offset | engine wakeup/period に対する位相掃引の基点。実測 period と wakeup 時刻を記録する。 | 同上。 |
| R04-phase2ms | 1 | 20 ms + 2 ms phase offset | 位相掃引。 | 同上。 |
| R04-phase5ms | 1 | 20 ms + 5 ms phase offset | 位相掃引。 | 同上。 |
| R04-phase8ms | 1 | 20 ms + 8 ms phase offset | 位相掃引。 | 同上。 |
| R08-native | 1 | scheduling injection なし | Native raw API snapshot。IAudioClock/IAudioClock2/padding/supply frames/API status の取得可能性を独立記録する。 | 1200 ms 経過、または API error。 |

合計 14 stream を 1 provisioned run 内で順次実行する。case 間で endpoint を再列挙してもよいが、1 case の観測は同一 stream epoch に限定する。観測時間を延長する retry、trigger が出るまでの反復、条件の事後変更は行わない。

## 記録項目

各 write chunk event に少なくとも次を記録する。API 呼出は順次観測であり、atomic snapshot とみなさない。

- host QPC、host QPC frequency、各 API 呼出前後の host QPC
- event wait の開始/終了/結果、timeout、wake index
- GetCurrentPadding、buffer size、available frames、HRESULT/status
- IAudioClock::GetFrequency、GetPosition の raw stream position/correlated QPC/HRESULT
- IAudioClock2 の availability。利用可能な場合は GetDevicePosition の device frames/correlated QPC/HRESULT
- GetBuffer/ReleaseBuffer の requested frames、HRESULT/status、ReleaseBuffer flags
- 累積供給 frames、chunk index、write-in-wakeup index、partial chunk 区分
- requested delay と実測 delay。両者を同一とみなさない
- lifecycle、epoch、log overflow、wait timeout、case abort 理由

取得不能、`S_FALSE`、error、unsupported、log overflow を区別する。IAudioClock2 が得られないことは欠測として記録し、正常値として補完しない。

## trigger と regression の分類

case ごとの trigger status は次のとおり。

| status | 意味 |
| --- | --- |
| `Burst` | 100 µs 未満の host interval を持つ連続 write chunk を 1 件以上観測した。 |
| `NoTrigger` | stream は bounded 観測を完了したが、burst 条件を観測しなかった。仮説反証ではない。 |
| `Unsupported` | endpoint、format、event notification、buffer API、clock API、wait の欠測により trigger 判定に必要な系列を得られなかった。 |

analysis は write chunk 系列について raw correlated QPC、raw stream position、device position（利用可能時のみ）の差分を計算する。burst 直後の regression、burst を伴わない regression、非 burst 対照の regression を分ける。説明モデルの残差は `actual - (b + d - P)` として記録する。ここで `b` は burst chunk の host interval、`P` は同じ chunk の raw QPC interval、`d` は次回 write chunk の host interval、`actual` は次回 write chunkの raw QPC intervalである。値が取れない場合は欠測理由を残し、0 とみなさない。

## 検証入口

canonical 入口は mise とする。

| lane | command |
| --- | --- |
| format | `mise run fmt-check` |
| type check | `mise run check ruviform-audio-test` |
| lint | `mise run lint ruviform-audio-test` |
| package test | `mise run test ruviform-audio-test` |
| provisioned manual lane | `mise exec -- cargo test -p ruviform-audio-test --test native_wasapi_clock_probe native_wasapi_scheduling_probe -- --ignored --test-threads=1 --nocapture`（workflow 内補助証拠。canonical package test とは区別する） |
| workflow static check | `mise run actionlint`（workflow 変更時） |

provisioned run は `virtual-audio-driver-probe.yml` の独立 stage `native-wasapi-scheduling-probe` で実行する。既存 baseline/roundtrip/MIDI/fault legs の verdict、oracle、stage 順序の意味を変更しない。

## 非目標

- production timestamp source、driver clock model、CPAL implementation、oracle、startup grace の変更
- GetBuffer 保持中の待機、available frames を超えた書込み、人工 callback/timestamp injection
- upstream SysVAD driver build、CPAL 生値比較、R05〜R07
- trigger 未発生を仮説反証や修正証明とみなすこと
- 原因層確定の宣言
