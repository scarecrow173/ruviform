---
id: "DESIGN-Rf1118NativeSchedulingProbe01"
type: "design"
status: "proposed"
title: "rf#1118 Native WASAPI scheduling-controlled timestamp probe 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-native-scheduling-probe.md"
  references:
    - "docs/designs/ruviform-architecture-design-baseline.md"
    - "docs/adr/select-audio-device-backend.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 Native WASAPI scheduling-controlled timestamp probe 設計

## 設計上の中心判断

probe は event source、buffer write、clock snapshot、scheduling control、analysis を一つの大型状態機械に混ぜない。`NativeProbeEvent` を固定長の観測レコード、case spec を不変の入力表、case summary を non-RT analysis の出力として分ける。worker は event を貯めるだけにし、分類と JSON 出力は stream 終了後に行う。

この分割には二つの理由がある。第一に、RT 相当の diagnostic worker で allocation や文字列化を避けつつ、artifact schema は non-RT 側で変更しやすくするためである。第二に、trigger 判定を発生させた worker と独立に読めるよう、生の event 系列と後処理の verdict を分けるためである。

## 実行構造

1 case につき 1 本の diagnostic worker thread を立てる。worker は同じ thread 上で COM 初期化、render endpoint 列挙、`IAudioClient` activation/initialization、event wait、buffer write、clock query、stream stop を行う。COM object を control thread と worker thread の間で受け渡さないので、apartment と ownership の境界を単純に保つ。

worker は `Vec::with_capacity` で確保した fixed-capacity event logへ `NativeProbeEvent` を追加する。capacity を超えた場合は overflow count を増やし、Vec の再確保や無制限記録をしない。delay の `sleep` は診断 worker に限定し、GetBuffer から ReleaseBuffer までの区間には置かない。

control thread は worker の完了後に event series JSONL、case summary JSON、RunMetadata を書く。production RT callback は存在せず、production crate の callback 経路にも手を入れない。

## WASAPI 観測の順序

各 write chunk では、padding、clock、device clock、GetBuffer、ReleaseBuffer の順に呼び、各 API 呼出前後の host QPC を同じ event に記録する。この event は複数 API の順次観測をまとめた記録であり、atomic snapshot ではない。analysis が誤って同一時刻の値として扱わないよう、summary schema にもその注記を残す。

`IAudioClock2` は `IAudioClock` からの QueryInterface で確認する。利用できない場合は `availability=unavailable` または `error` を記録し、device position regression の分析対象から外す。利用できないこと自体を stream 失敗とはみなさない。

## scheduling control

scheduling control は単発の state machine とする。R02/R04 は指定 wakeup の復帰後に初回遅延だけを入れる。R03 は初回遅延に加えて、同一 wakeup で複数 chunk を処理した後、次回処理までの遅延を入れる。どちらも stream を止めず、event を消費した後の処理開始位置だけをずらす。

R04 の phase offset は engine period の内部状態を直接読むものではない。WASAPI event wakeup からの追加遅延として記録し、実測 `GetDevicePeriod` と wakeup interval を artifact に残す。これにより、位相依存性の仮説を過剰に断言せず、後続で実測 period を使った再分析ができる。

## artifact schema

case ごとに 2 種類の JSON artifact を出す。

- `native-wasapi-events-<case>.jsonl`: bounded raw event series
- `native-wasapi-summary-<case>.json`: fixed conditions、trigger status、regression counts、model residual、欠測、deferred comparison

summary schema は `rf1118-native-wasapi-case-summary/v1` とする。CPAL raw comparison と upstream SysVAD comparison はこの slice では常に `NotRun` / `Deferred` を明示する。artifact の存在は trigger 発生を意味しない。trigger status は summary の値だけを根拠にする。

## workflow 統合

`virtual-audio-driver-probe.yml` には独立 stage `native-wasapi-scheduling-probe` を追加する。stage は provisioning 済み endpoint を再利用し、既存 os-endpoint-wiring の 3 legs とは別の cargo test target/filter を実行する。artifact は専用 directory に集め、upload path に追加する。既存 baseline/roundtrip/MIDI/fault stage の status 計算や artifact 名は変えない。

独立 stage にした理由は、診断 case の失敗や artifact 欠測を既存 wiring verdict と混ぜないためである。native probe は stream close までに stop を行い、driver や OS 状態を別途変更しない。
