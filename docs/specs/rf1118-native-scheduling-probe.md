---
id: "SPEC-Rf1118NativeSchedulingProbe01"
type: "spec"
status: "proposed"
title: "rf#1118 Native WASAPI scheduling-controlled timestamp probe"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-native-scheduling-probe.md"
  references:
    - "docs/specs/issue-1034-render-timestamp-contract.md"
metadata:
  issue: 1118
---

# rf#1118 Native WASAPI scheduling-controlled timestamp probe

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` Phase 1 の diagnostic slice として実装する Native WASAPI render-only raw clock probe の契約を定める。目的は、CPAL を経由しない同一 stream epoch の raw API 系列と、test-only scheduling control に対する trigger 生成/未生成を、後続の原因分離に使える形で残すことである。

本 spec は production 契約を変更しない。`docs/specs/issue-1034-render-timestamp-contract.md` の callback timestamp oracle、bounded startup grace、epoch 規則、consumer harness の責務はそのまま維持する。trigger 実験で自然な OS timestamp 逆行が観測できても、それだけで原因層を確定しない。

## probe の責務境界

Native probe は `ruviform-audio-test` の integration test に閉じた診断専用実装とする。production crate、driver、CPAL dependency、oracle へ逆方向の依存や修正を持ち込まない。COM/WASAPI API を直接呼び、CPAL stream、CPAL callback、CPAL timestamp conversion、adapter `MediaTime` をこの probe の同一 event 証拠と混同しない。

probe は render-only とする。capture loopback、xrun fault injection、production fixture oracle に依存しない。出力 PCM は silence でよい。観測対象は音声内容ではなく、buffer/event/clock API の系列と供給 frame 数である。

## 記録契約

event log は bounded/preallocated とし、RT 相当の diagnostic worker で allocation・blocking I/O・文字列化を行わない。scheduling delay は診断 worker が event wait 復帰後の処理開始を遅らせる境界でのみ行う。GetBuffer 保持中に待機せず、available frames を超えて書かず、人工 callback や timestamp を注入しない。

記録値は raw 値と status を分ける。`IAudioClock::GetPosition` の stream position/correlated QPC、`IAudioClock2::GetDevicePosition` の device position/correlated QPC、`GetCurrentPadding`、GetBuffer/ReleaseBuffer、host QPC、累積供給 frames を、呼出順序が分かる event 系列で残す。異なる API の値は同じ host instant の atomic snapshot ではない。`S_FALSE`、error、unsupported、overflow、欠測を区別し、欠測を 0 や正常値へ置き換えない。

## scheduling control 契約

stream は case 内で停止しない。burst 誘発は event notification の復帰後に診断 worker の処理開始を遅らせ、その後に正規の buffer availability、GetBuffer、ReleaseBuffer 経路で蓄積分を処理する方法に限定する。製品 RT callback には sleep/blocking を追加しない。requested delay と実測 delay を別々に記録し、実測値を分析に使う。

native probe の drain policy は CPAL の 1 callback 1 GetBuffer とは同じでない。probe は measured period frames を上限に同一 wakeup 内の複数 chunkへ分割する。この違いを case summary に記録し、native trigger を CPAL callback burst と同一機構と断定しない。

## 判定語彙

trigger status は `Burst` / `NoTrigger` / `Unsupported` とする。`Burst` は事前宣言した探索閾値を満たす連続 write chunk の観測、`NoTrigger` は bounded 観測完了時の未観測、`Unsupported` は trigger 判定に必要な API/event 系列の欠測を意味する。`NoTrigger` は仮説反証ではなく、`Unsupported` は非再現でもない。

regression analysis は raw correlated QPC、raw stream position、device position（利用可能時）について独立に行う。burst 直後 regression、burst を伴わない regression、非 burst 対照 regression、説明モデル `b + d - P` の残差を分けて記録する。絶対時刻の host clock と OS clock の原点はそろえず、同一 clock domain 内の差分だけを解釈する。

## 後続 slice との境界

この slice では CPAL 生値比較と upstream SysVAD 比較を実施しない。case summary と evidence にはそれぞれ `NotRun` / `Deferred` と理由を記録する。R05〜R07、原因層確定、production 修正、Issue close も後続である。診断 slice の PR は `Refs #1118` とし、`Closes` にしない。
