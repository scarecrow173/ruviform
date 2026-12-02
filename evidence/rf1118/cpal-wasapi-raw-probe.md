# rf#1118 CPAL raw scheduling probe evidence

## この evidence の意味境界

本書は rf#1118 Phase 1 CPAL diagnostic slice の実装・ローカル検証証跡である。provisioned endpoint 上の EXT-L3 観測、原因層確定、production 修正の証拠ではない。upstream SysVAD 比較は後続 slice の `NotRun/Deferred` である。

## 事前宣言

case matrix、固定条件、反復数、停止条件は `docs/test-specs/rf1118-cpal-raw-probe.md` に記録した。合計 14 case は R01 control、R02 delay sweep、R03 post-burst timing、R04 phase sweep（注入 wake index）、R08 CPAL raw comparison からなる。trigger status は Native 語彙に揃え、exact native trigger は CPAL drain 差異により `Unsupported`、surrogate trigger を別途記録する。`NoTrigger` を反証とみなさない。

## vendored patch 証跡

upstream CPAL 0.18.2（tag `v0.18.2` = commit `e1612d5d98152f8dc2a62e1b51ef7cbf4f7f26b7`、crates.io 公開物相当）を `vendor/cpal-0.18.2/` に vendor し、`[patch.crates-io]` で置き換えた。全差分と無変更根拠は `vendor/cpal-0.18.2/RF1118-VENDORED.md` に記録:

- `Cargo.toml`: feature `rf1118-diagnostics = []` 1 行追加（既定 off）
- `src/host/wasapi/mod.rs`: mod 宣言 1 行追加
- `src/host/wasapi/rf1118_diagnostics.rs`: 新規（bounded event capture）
- `src/host/wasapi/stream.rs`: output path のみ hook 挿入。API 呼出列・引数・error propagation は upstream と同一。`IAudioClock2` 追加呼出し・host QPC 計測・delay 注入は診断 active 時のみ
- 外部 fork/repository は作成していない

feature unification の確認: `cargo tree -p ruviform-audio-test -e features -i cpal --locked` で `rf1118-diagnostics` が test dev-dependency 経由のみに unified されることを確認（補助証拠、canonical = mise）。

## artifact schema

case ごとに次を出力する。

- `cpal-wasapi-events-<case>.jsonl`: lifecycle/command/wait/delay/clock2_availability/output_callback の bounded event series
- `cpal-wasapi-summary-<case>.json`: schema `rf1118-cpal-wasapi-case-summary/v1`、fixed conditions、facts、CPAL raw analysis、adapter analysis、supply-frame correlation、model residual、Native 差異 notes、deferred comparison

`output_callback` event には host QPC/frequency、padding、buffer/available frames、raw stream position/correlated QPC、device position/correlated QPC（IAudioClock2 利用可能時）、GetBuffer/ReleaseBuffer status、累積供給 frames、callback/playback timestamp 補正前後、buffered/latency 内訳が含まれる。欠測・error・unavailable・overflow は区別し、欠測を 0 や正常値へ置き換えない。

## workflow lane

`virtual-audio-driver-probe.yml` の独立 stage `cpal-wasapi-scheduling-probe` は、cargo exit、14 artifact line、14 summary、14 event series、1 RunMetadata、copy failure、metadata identity/result を確認する。既存 os-endpoint baseline/roundtrip/native/MIDI/fault legs の oracle や stage 判定は変更していない。`actionlint` exit 0。

## ローカル検証（canonical = mise）

- `mise run fmt-check`: exit 0
- `mise run check ruviform-audio-test`: exit 0
- `mise run lint ruviform-audio-test`: exit 0
- `mise run test ruviform-audio-test`: exit 0（cpal probe target 4 passed・1 ignored）
- `mise run check ruviform-audio-device`: exit 0
- `mise run lint ruviform-audio-device`: exit 0
- `mise run test ruviform-audio-device`: exit 0

## 残課題（後続 slice）

- provisioned endpoint での EXT-L3 実走と raw 系列の評価
- 旧 5 run の burst 再集計と本 probe artifact の突合
- upstream SysVAD 比較、原因層確定、production 修正、R05〜R07

## adapter chunk attribution 追記（2026-12-03）

run 46988650530 artifact の R01 control / R03 post8.47ms と旧 regression event の照合は `evidence/rf1118/adapter-chunk-attribution.md` に分離した。要約: CPAL raw callback/playback/raw QPC/stream position/device position regression はなく、write window/supply cursor mismatch も 0。逆行するのは adapter callback timestamp だけであり、1056-frame backend callback が 480/480/96 に分割されて +0/+10/+20ms に合成された後、近接した次 backend callback で backward jump になる shape を確認した。旧 idx155/idx285/idx145/idx201 も write window direct evidence はないが、正確な +10ms split、100µs 未満の host 近接、供給 cursor 連続、catch-up 幅が一致する pattern correlation だった。
