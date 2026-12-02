---
id: "SPEC-Rf1118CpalRawProbe01"
type: "spec"
status: "proposed"
title: "rf#1118 CPAL raw scheduling probe"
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
    - "docs/test-specs/rf1118-cpal-raw-probe.md"
  references:
    - "docs/specs/rf1118-native-scheduling-probe.md"
    - "docs/specs/issue-1034-render-timestamp-contract.md"
metadata:
  issue: 1118
---

# rf#1118 CPAL raw scheduling probe

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` Phase 1 の CPAL diagnostic slice として実装する CPAL/WASAPI output path raw 観測 probe の契約を定める。前提として、PR #1140 / run 46975986918 の Native WASAPI probe は 14/14 burst trigger・1,726 writes で raw/stream/device regression がすべて 0 であり、CPAL artifact の synthetic +10ms step は Native raw correlated QPC では再現しなかった。ただし CPAL の drain/call ordering は Native probe と異なるため、この結果は仮説の反証ではない。次の診断段階として、CPAL の実呼出について raw 値・padding・call ordering を同一 stream で観測する。

本 spec は production 契約を変更しない。`docs/specs/issue-1034-render-timestamp-contract.md` の callback timestamp oracle、consumer harness、公開 Clock API、driver は変更しない。fresh-QPC 置換・clamping・smoothing 等の production 修正は本 slice の非目標である。

## probe の責務境界

probe は upstream CPAL 0.18.2 を基準とした最小差分の test-only diagnostic patch と、`ruviform-audio-test` の integration test に閉じた診断実装で構成する。patch は compile-time feature `rf1118-diagnostics`（既定 off）と env opt-in の二重 gate で有効化し、既定の製品挙動を変えない。upstream version/SHA・取得元・全差分・無変更根拠は `vendor/cpal-0.18.2/RF1118-VENDORED.md` に記録する。外部 fork/repository は作成しない。

stream は production adapter `ruviform-audio-device` の公開 API 経由で開く。これにより CPAL 内部の raw 値と adapter 観測値を同一 stream で対応付けられる。adapter 側の観測は raw 値の記録に限定し、adapter 本体・consumer oracle には変更を加えない。

## 記録契約

CPAL 内診断 hook は `IAudioClock::GetPosition` の raw stream position/correlated QPC/HRESULT、host QPC/frequency、`GetCurrentPadding` の padding/available frames、GetBuffer/ReleaseBuffer の status と供給 frames、callback timestamp 補正前後、playback 補正前後、buffered/stream_latency の内訳、`IAudioClock2::GetDevicePosition` の可用性/結果を event 系列で記録する。event buffer は bounded で、overflow は専用イベントで明示する。`S_FALSE`、error、unsupported、overflow、欠測を区別し、欠測を 0 や正常値へ置き換えない。診断が active でない場合に `IAudioClock2` 追加呼出しや host QPC 計測は行われない。

## scheduling control 契約

stream は case 内で停止しない。burst 誘発は CPAL output run thread が event wait 復帰後に処理開始を遅らせる境界でのみ行い、その後は正規の buffer availability・GetBuffer・ReleaseBuffer 経路で蓄積分を処理する。注入位置は CPAL run loop 内であり、Native probe の write 前遅延とは機構が異なる。この違いを case summary に記録し、Native trigger と CPAL callback burst を同一機構と断定しない。requested delay と実測 delay を別々に記録する。

## 判定語彙

trigger status・regression analysis・説明モデル残差の語彙は Native probe artifact と揃える。`Burst`/`NoTrigger`/`Unsupported` を区別し、`NoTrigger` は仮説反証ではなく、`Unsupported` は非再現でもない。raw stream position、raw correlated QPC、device position（利用可能時）、callback/playback timestamp について独立に regression を記録し、burst 時 P/b/d と説明モデル残差を Native artifact と同じ語彙で残す。

## 後続 slice との境界

この slice では upstream SysVAD 比較、原因層確定、production 修正、R05〜R07、Issue close を行わない。case summary と evidence には `NotRun`/`Deferred` と理由を記録する。PR は `Refs #1118` とし、`Closes` にしない。
