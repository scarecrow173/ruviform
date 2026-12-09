# rf#1220 PPQN musical transport precision verification

実施日: 2026-12-09
branch: `wip/1220`
oracle measurement head: `9227d2334015ae3bc6c5a3d06d7b4ffba9ed3cdd`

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

## Real-ABI oracle design

- 幾何: `3_000_000` milli-BPM = 3000.000 BPM、48 kHzでは 1 beat = 960 frames。PPQN960では 1 tick = 1 frame、PPQN480では 1 tick = 2 frames。seek 15360 は beat 16ちょうど、seek 15359 は PPQN480 exact `7679.5` tick / PPQN960 exact `15359` tickである。
- rowsは `(case, seek_frame, expected_click_offset)` 駆動: `(W128/B100,15360,0)` control、`(W100/B1,15359,1)` conversion、`(W100/B99,15360,0)` immediate-continuation。
- oracleは `click_offsets == [0]` を仮定しない。`independent_click_source_frame = apply_frame + click_offsets[0]` を使い、そのframeに latencyを足した output frameだけを期待する。
- W100/B99 は callback 数を 6 にする。exact実装では `[expected]` だけを観測し、legacyの rewind/duplicate 実装では `[expected,expected+1]` が観測できる。
- ±1 sensitivityは controlだけでなくconversion/continuation rowsでもgateする。W100/B1 は exact 402 / legacy 401 の分離、W100/B99 は duplicate/non-duplicate の分離を real ABI row自体で持つ。

## rf#1220 real-ABI oracle rows

`mise run test-l1-real-plugin` の canonical laneで両ABIともPass。`project tick` は seek frameをPPQN480へ写した exact値 / legacy `NearestEven` 値、`click source` は `apply_frame + expected_click_offset`、observedは実出力click positionsである。

| ABI | case | seek frame | project tick exact / legacy | click source | expected click / observed positions | callbacks | verdict / ±1 |
| --- | --- | ---: | --- | ---: | --- | ---: | --- |
| clap | W128/B100 | 15360 | 7680 / 7680 | 356 + 0 = 356 | 612 / `[612]` | 5 | pass / +1 fail, -1 fail |
| clap | W100/B1 | 15359 | 7679.5 / 7680 | 201 + 1 = 202 | 402 / `[402]` | 5 | pass / +1 fail, -1 fail |
| clap | W100/B99 | 15360 | 7680 / 7680 | 299 + 0 = 299 | 499 / `[499]` | 6 | pass / +1 fail, -1 fail |
| vst3 | W128/B100 | 15360 | 7680 / 7680 | 356 + 0 = 356 | 612 / `[612]` | 5 | pass / +1 fail, -1 fail |
| vst3 | W100/B1 | 15359 | 7679.5 / 7680 | 201 + 1 = 202 | 402 / `[402]` | 5 | pass / +1 fail, -1 fail |
| vst3 | W100/B99 | 15360 | 7680 / 7680 | 299 + 0 = 299 | 499 / `[499]` | 6 | pass / +1 fail, -1 fail |

W100/B1 は exact rationalでは click offset 1、source 202、output 402になる。legacy `NearestEven` は `7679.5` を偶数 `7680` へ丸めて offset 0、source 201、output 401になるため、この行は401/402を分離する。W100/B99 は 6 callbackで `[499]` だけを許容し、legacy continuation duplicateがあれば `[499,500]` となってfailする。従来の `401/401` 行や別建ての immediate-interior行は残っていない。

## Canonical verification

Pass: `mise run fmt-check`; check/lint/test/build tasks for `ruviform-media-core` and `ruviform-plugin-core`; check/lint/test tasks for `ruviform-audio-plugin-bridge`, `ruviform-plugin-clap`, and `ruviform-plugin-vst3`; check/lint/test tasks for `ruviform-plugin-test-clap` and `ruviform-plugin-test-vst3` with `--features l1-runner`; `mise run lint-plugin-core`; `mise run test-plugin-core`; `mise run check-l1-real-plugin`; `mise run lint-l1-real-plugin`; `mise run test-l1-real-plugin`; `mise run test-rt`; `mise exec -- prek run --all-files`。GUI-L2はGUI非変更のためNotRun。EXT-L3相当のreal-plugin laneはPass。diagnostics on/offのallocation testsは `rt_transport_diagnostics_disabled_process_does_not_alloc` / `rt_transport_diagnostics_enabled_process_does_not_alloc` であり、canonical `mise run test-rt` laneでPassした。

## synvelis#127 再検証

推奨pin: このPRの最終head SHAをsynvelisのruviform git dependency revisionにpinする。merge後はmerge commit SHAへ更新する。pin後の再検証手順は synvelis worktreeで `mise run setup`、`mise run check-ruviform-rev`、`mise run test-tim03-dynamic-musical-transport` を実行し、PPQN480 project sourceからCLAP/VST3 adapter PPQN960への tiny interior W100/B1・W100/B99 rowsが frame-exactであること、positive controlがPassで±1 frame sensitivityがFailであることを確認する。比較対象は `evidence/sv127/dynamic-musical-transport.jsonl` の従来rowsである。
