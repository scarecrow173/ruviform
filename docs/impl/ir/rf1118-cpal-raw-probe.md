---
id: "IMPLIR-Rf1118CpalRawProbe01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 CPAL raw scheduling probe 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-cpal-raw-probe.md"
    - "docs/designs/rf1118-cpal-raw-probe.md"
  verifies:
    - "docs/test-specs/rf1118-cpal-raw-probe.md"
metadata:
  issue: 1118
---

# rf#1118 CPAL raw scheduling probe 実装記録

## 実装内容

### vendored CPAL 診断 patch

`vendor/cpal-0.18.2/` に upstream CPAL 0.18.2（tag `v0.18.2` = commit `e1612d5d98152f8dc2a62e1b51ef7cbf4f7f26b7`、crates.io 公開物相当）を vendor し、test-only 診断 hook を追加した。workspace root の `[patch.crates-io] cpal = { path = "vendor/cpal-0.18.2" }` で全依存 graph の cpal を置き換える。upstream version/SHA・全差分・無変更根拠は `vendor/cpal-0.18.2/RF1118-VENDORED.md` に記録した。差分は feature 1 行・mod 宣言 1 行・新規 `rf1118_diagnostics.rs`・`stream.rs` の output path hook のみで、input path・device 列挙・公開 API は変更していない。

診断は feature `rf1118-diagnostics`（既定 off）かつ env `CPAL_RF1118_DIAGNOSTICS_DIR` の `current-case.properties` で active になる。`output_callback` イベントは padding/buffer size/available frames、raw stream position/correlated QPC（100ns 単位）/frequency/status/HRESULT、`IAudioClock2` device position/QPC、GetBuffer/ReleaseBuffer status と呼出前後 host QPC、requested/released frames、frames_written 前後（= 累積供給 frames）、callback/playback timestamp の秒・subsec ナノ秒・総ナノ秒、consumed/written/buffered/stream latency 内訳、data callback 時間、outcome を記録する。`lifecycle`/`command`/`wait`/`delay`/`clock2_availability`/`diagnostics-overflow` イベントで call ordering と delay の requested/actual を追跡できる。event buffer は 1,024 件 bounded で overflow は明示され、欠測を正常扱いしない。

### probe integration test

`crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs`（Windows のみ、`#![cfg(windows)]`）に ignored test `cpal_wasapi_scheduling_probe` を追加した。stream は production adapter 公開 API（`DeviceEnumerator::output_devices` → `Device::open_output_stream`）で開き、CPAL 内部 raw 値と adapter 観測値を同一 stream で記録する。固定条件は 48 kHz stereo f32、requested buffer 480 frames、1,200 ms 観測、注入 wake index 32。adapter 側 capture は容量 2,048 の固定長 atomic log で、callback 内で allocation しない。

case matrix は Native probe と同じ 14 case（R01 control、R02 15ms/25ms × 2 反復、R03 post-burst 7/8.47/10/12ms、R04 注入 wake index 32〜35 の位相 sweep、R08 CPAL raw comparison）。R04 は Native の write phase offset ではなく注入 wake index 変更で近似し、Native phase offset は reference metadata としてのみ記録する。

flush は stream drop 後に `diagnostics-flush` lifecycle イベントを bounded poll（20ms 間隔・2,000ms timeout）で待つ。JSONL 欠測・flush 未到達・parse error・CPAL/adapter イベント欠測・overflow は `Unsupported`、CPAL 処理 error は `Fail`、endpoint 不在は `NotRun` であり、欠測を正常な系列として扱わない。CPAL `frames_written` window と adapter supply-frame cursor の対応付けを順序で行い、complete/missing/mismatch を記録する。

### workflow

`tools/virtual-audio-driver/Invoke-CpalWasapiClockProbe.ps1` と `.github/workflows/virtual-audio-driver-probe.yml` の独立 stage `cpal-wasapi-scheduling-probe` を追加した。cargo exit、14 artifact line、14 summary、14 event series、1 RunMetadata、copy failure、metadata identity/result を fail-closed で確認する。artifact upload に `cpal-wasapi-probe-<os>/` を追加し、既存 legs の oracle・stage 判定は変更していない。

## Native probe との差異（artifact にも記録）

- CPAL 注入は output run loop 内の wake 後処理開始遅延であり、Native の write loop 注入ではない。
- CPAL は 1 wake 1 GetBuffer/ReleaseBuffer であり、Native の same-wakeup multi-chunk drain は存在しない。
- このため trigger 検出は surrogate（CPAL catch-up frame spike・adapter close-callback chunk）であり、exact native trigger status は `Unsupported` と記録する。
- post-burst delay は initial delay 後の最初の CPAL process 後であり、Native 式 multi-chunk burst drain 後ではない。
- cross-layer timestamp は逐次観測であり atomic snapshot ではない。

## feature unification

`mise exec -- cargo tree -p ruviform-audio-test -e features -i cpal --locked` で、cpal feature `rf1118-diagnostics` が `ruviform-audio-test` の Windows dev-dependency 経由でのみ test build graph に unified されることを確認した。`ruviform-audio-device` 経由は `default` feature のみで、production build に診断 feature は波及しない。

## 検証

canonical（mise）で実施:

- `mise run fmt-check`: exit 0
- `mise run check ruviform-audio-test`: exit 0
- `mise run lint ruviform-audio-test`: exit 0
- `mise run test ruviform-audio-test`: exit 0（新規 target 4 passed・1 ignored）
- `mise run check ruviform-audio-device`: exit 0
- `mise run lint ruviform-audio-device`: exit 0
- `mise run test ruviform-audio-device`: exit 0
- workflow: `actionlint .github/workflows/virtual-audio-driver-probe.yml` exit 0

補助証拠（canonical = mise）として `cargo check --manifest-path vendor/cpal-0.18.2/Cargo.toml` を feature on/off 両方で exit 0 を確認した。vendored cpal に `frames_to_duration`/`get_available_frames` の dead-code warning が残るが、dependency build では `--cap-lints=allow` が効くため workspace 検証には影響しない。`get_available_frames` は padding raw 値記録のための inline 化で不使用になった upstream helper であり、差分記録に明記した。

## 後続 slice への Deferred

upstream SysVAD 比較、provisioned endpoint での EXT-L3 実走、原因層確定、R05〜R07、production 修正、Issue close は後続 slice。case summary の `deferred_or_not_run` に記録している。
