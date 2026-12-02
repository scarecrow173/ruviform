# rf#1118 vendored CPAL 0.18.2（test-only 診断 patch）

このディレクトリは upstream CPAL 0.18.2 の vendored copy に、rf#1118 診断 slice
の test-only instrumentation を加えたものである。production 修正ではない。

## 取得元・version/SHA

- upstream: https://github.com/RustAudio/cpal
- version: 0.18.2（tag `v0.18.2` = commit `e1612d5d98152f8dc2a62e1b51ef7cbf4f7f26b7`）
- 取得元は crates.io 公開 0.18.2 の `.crate` 内容に相当する（`Cargo.toml` が
  registry normalized form で `Cargo.toml.orig` を同梱するのはそのため）。
  workspace root の `[patch.crates-io] cpal = { path = "vendor/cpal-0.18.2" }` で
  crates.io の cpal を全依存 graph について置き換える。

## upstream からの全差分

1. `Cargo.toml`: `[features]` に `rf1118-diagnostics = []` を 1 行追加（既定 off）。
2. `src/host/wasapi/mod.rs`: `mod rf1118_diagnostics;` を 1 行追加。
3. `src/host/wasapi/rf1118_diagnostics.rs`: 新規。診断イベント capture 本体。
4. `src/host/wasapi/stream.rs`: output path に診断 hook を挿入。
   - `run_output`: 診断の load・lifecycle 記録・`IAudioClock2` 可用性記録・
     wake index 計数・initial/post-burst delay 注入点。
   - `process_commands` / wait: command/wait の status と host QPC 計測の記録。
   - `process_output`: padding・GetBuffer・ReleaseBuffer・data callback・
     frames_written の raw 値と host QPC 計測を記録するため、padding 取得を
     inline 化（`get_available_frames` helper と同一の計算）し、各 API 呼出の
     前後で `QueryPerformanceCounter` を読む。
   - `output_timestamp`: `IAudioClock::GetPosition` の raw position/correlated
     QPC（100ns 単位）・status/HRESULT と、callback/playback timestamp の
     補正前後の値・buffered/stream_latency 内訳を記録。`IAudioClock2` が
     利用可能な場合のみ `GetDevicePosition` を追加呼出しする（診断 active 時のみ）。
5. このファイル `RF1118-VENDORED.md`: 新規（本ドキュメント）。

## 挙動無変更の根拠

- feature `rf1118-diagnostics` は既定 off。off の場合、診断 hook はすべて
  no-op inline 分岐であり、`QueryPerformanceCounter` ・プロパティファイル読取・
  イベント記録・delay 注入・`IAudioClock2` 追加呼出しは一切実行されない。
- feature off 時の WASAPI API 呼出列は upstream と同一順序・同一引数
  （padding → GetBuffer → fill → GetPosition → data callback → ReleaseBuffer →
  frames_written 加算）。error propagation も upstream と同じ `.context`/`?` を
  保持する。
- feature を compile しても、`CPAL_RF1118_DIAGNOSTICS_DIR` が
  `current-case.properties` を持つ directory を指さない限り inactive であり、
  active 判定は stream run thread 開始時に 1 回だけ行われる。
- production crate はこの feature を有効化しない。有効化するのは
  `ruviform-audio-test` の dev-dependency のみで、feature unification により
  test build graph にだけ適用される。`mise run check/test ruviform-audio-device`
  等の production 検証では feature off の cpal が build される。
- delay 注入（`thread::sleep`）は active かつ properties で非ゼロ指定された
  case のみで発生し、production 経路には到達しない。

## 診断イベントの仕様

`current-case.properties` のキー: `case_label`・`output_path`・`initial_delay_us`・
`post_burst_delay_us`（空=なし）・`injection_wake_index`。イベントは JSONL で
`output_path` に書かれる。kind: `lifecycle` / `command` / `wait` / `delay` /
`clock2_availability` / `output_callback` / `diagnostics-overflow`。
イベント buffer は 1,024 件で bounded・preallocated 相当（overflow は
`diagnostics-overflow` イベントで明示され、欠測を正常扱いしない）。
詳細は `docs/specs/rf1118-cpal-raw-probe.md` を参照。
