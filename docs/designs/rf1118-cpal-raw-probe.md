---
id: "DESIGN-Rf1118CpalRawProbe01"
type: "design"
status: "proposed"
title: "rf#1118 CPAL raw scheduling probe 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-cpal-raw-probe.md"
  references:
    - "docs/designs/rf1118-native-scheduling-probe.md"
    - "docs/adr/select-audio-device-backend.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 CPAL raw scheduling probe 設計

## 設計上の中心判断

### vendored patch 方式

CPAL 内部の raw 値は CPAL の外側からは観測できない。`IAudioClock::GetPosition` の correlated QPC、padding、GetBuffer/ReleaseBuffer の call ordering は CPAL run thread 内部に閉じているため、upstream CPAL 0.18.2 の vendored copy に最小差分の診断 hook を挿入し、workspace の `[patch.crates-io]` で置き換える方式を採る。外部 fork/repository は作らない。

代替案としては (a) adapter で CPAL を fork せずに外側から推定する、(b) upstream に診断 patch を提案して取り込まれるのを待つ、があった。(a) は raw 値と call ordering を直接観測できず本 slice の目的を満たさない。(b) は診断 slice の期限に合わない。vendored patch は診断 slice 専用であり、production 修正の恒久手段としては採用しない。

### 二重 gate

診断は compile-time feature `rf1118-diagnostics`（既定 off）と、run-time env `CPAL_RF1118_DIAGNOSTICS_DIR`（`current-case.properties` を持つ directory）の両方が揃ったときだけ active になる。feature が off のビルドでは hook は no-op 分岐のみで、WASAPI API 呼出列は upstream と同一順序・同一引数を保つ。feature を compile しても env がなければ inactive で、host QPC 計測・`IAudioClock2` 追加呼出し・delay 注入は実行されない。production crate は feature を有効化せず、`ruviform-audio-test` の dev-dependency だけが feature unification で test build graph に適用する。

### 観測の構造

run thread 内の観測レコードは固定フィールドの `CallbackRecord` で、文字列化・JSON 化・ファイル書出しは stream 終了時に一度だけ行う。callback 単位の allocation を避けるため event 系列は 1,024 件の bounded buffer に貯め、超過は `diagnostics-overflow` イベントで明示する。delay 注入は event wait 復帰直後（wake index 一致時）と post-burst 1 回に限定し、GetBuffer 保持中の待機や available frames 超過の書込みは行わない。

### adapter 観測との対応付け

stream は production adapter の公開 API で開き、data callback で adapter が consumer に渡す timestamp を test 側で bounded log に記録する。CPAL 内部イベントの process ordinal/wake index と adapter 側 series の callback index は同一 stream の同一順序で対応付ける。絶対時刻の原点は揃えず、同一 clock domain 内の差分だけを解釈する。

## Native probe との差異

Native probe は write 前に遅延を入れる独自 drain loop を持ち、1 wakeup 内で複数 chunk に分割する。CPAL probe の注入は CPAL run loop 内の wakeup 後処理開始遅延で、drain は CPAL 本来の 1 callback 1 GetBuffer 経路に従う。phase sweep は Native の write タイミング offset ではなく注入 wake index の変更で近似する。これらの差異は case summary の notes に明示し、同一機構と断定しない。

## 非目標

production 修正、fresh-QPC 置換、clamp/smoothing、consumer oracle 緩和、driver 修正、upstream SysVAD build、R05〜R07、原因層確定の宣言は行わない。
