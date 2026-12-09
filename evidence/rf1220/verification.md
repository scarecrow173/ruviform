# rf#1220 PPQN musical transport precision verification

実施日: 2026-12-09
branch: `wip/1220`

## 実装 anchor

- `TransportInfo`: versioned reserved extension に exact rational beat position `(num:i64, den:u32)` を保持。legacy `MusicalTimeInfo` の `NearestEven` integer projection は互換のため変更しない。
- wire: `WIRE_VERSION` 14。exact position payloadを round-tripし、未知version・`den == 0`・非正規化 rationalを malformed として拒否する。
- CLAP/VST3 host adapter: continuous musical position（`song_pos_beats` / `projectTimeMusic`）は exact positionを優先し、absent時だけ legacy `position_ticks / ppqn` を使う。
- diagnostics: bridgeのopt-in bounded non-blocking handoffが per-call media position・exact position・legacy musical snapshot・plan generation・tempo revision・transport generation・physical geometryを返す。disabled時はRT callbackで record construction/queue操作を行わず、full時は drop countを明示する。
- failure separation: exact position retentionはlegacy projection/bar-start構成の成否に連結しない。`time_info` が overflow する条件でも exact rationalは `TransportInfo` に残り、adapter-facing musical contextは absentとなる。adapterはtempo/signatureを捏造せず、musical timeline flagを立てず、integer quantization fallbackへ戻らない。

## Focused oracle結果

- repro commit `e0b29f32`: `ppqn_conversion_preserves_half_frame_phase` は修正前に `left: 7604 / right: 7603` で failし、PPQN480 nearest-even projectionが half-frame phaseを失うことを再現した。
- 修正後の direct conversion oracle: exact adapter positions 7603/7605/7681 を保持し、legacy projectionはそれぞれ 7604/7604/7680（NearestEven）のままであることをPassで固定した。
- 7681は project tick 3840.5 の exact tieであり、nearest-evenは偶数3840を選ぶ。adapterへ戻すと7680になり、これがrewind/duplicate側の力学である。exact position経路は tieを発生させず 7681/960 beatを保持する。

## Canonical verification

Pass: `fmt-check`; `ruviform-media-core`/`ruviform-plugin-core` の check/lint/test/build; `ruviform-audio-plugin-bridge`/`ruviform-plugin-clap`/`ruviform-plugin-vst3` の check/lint/test; `test-plugin-core`; `lint-plugin-core`; `check-l1-real-plugin`; `lint-l1-real-plugin`; `test-l1-real-plugin`; `test-rt`; `prek run --all-files`。GUI-L2はGUI非変更のためNotRun。EXT-L3相当のreal-plugin laneはPass。diagnostics on/offのallocation testsは `rt_transport_diagnostics_disabled_process_does_not_alloc` / `rt_transport_diagnostics_enabled_process_does_not_alloc` であり、canonical `cargo test --workspace rt_` laneで検出される。

## rf#1220 real-ABI oracle rows

| ABI | case | verdict | click | expected/observed | ±1 sensitivity |
| --- | --- | --- | --- | --- | --- |
| clap | W128/B100 | pass | True | 612/612 | +1 fail, -1 fail |
| clap | W100/B1 | pass | True | 401/401 | +1 fail, -1 fail |
| clap | W100/B99 | pass | True | 499/499 | +1 fail, -1 fail |
| clap | immediate-interior-W100/B99 | pass | True | 499/499、+1 duplicateなし | +1 fail, -1 fail |
| vst3 | W128/B100 | pass | True | 612/612 | +1 fail, -1 fail |
| vst3 | W100/B1 | pass | True | 401/401 | +1 fail, -1 fail |
| vst3 | W100/B99 | pass | True | 499/499 | +1 fail, -1 fail |
| vst3 | immediate-interior-W100/B99 | pass | True | 499/499、+1 duplicateなし | +1 fail, -1 fail |

## synvelis#127 再検証

推奨pin: このPRのhead SHAをsynvelisのruviform git dependency revisionにpinする。merge後はmerge commit SHAへ更新する。pin後の再検証手順は synvelis worktreeで `mise run setup`、`mise run check-ruviform-rev`、`mise run test-tim03-dynamic-musical-transport` を実行し、PPQN480 project sourceからCLAP/VST3 adapter PPQN960への tiny interior W100/B1・W100/B99 rowsが frame-exactであること、positive controlがPassで±1 frame sensitivityがFailであることを確認する。比較対象は `evidence/sv127/dynamic-musical-transport.jsonl` の従来rowsである。
