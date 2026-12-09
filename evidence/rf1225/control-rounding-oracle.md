# rf#1225 control rounding oracle evidence

Date: 2026-12-09  
Branch: `wip/1225`  
Scope: `crates/ruviform-audio-plugin-bridge/tests/param_delivery.rs` の `rf1225_*` oracle、関連 docs。production implementation は変更していない。

## Fixture derivation

- sample rate: 48 kHz
- tempo: 3000 BPM
- frames per beat: `48_000 * 60 / 3000 = 960`
- authored position: `BeatPosition::new(n, 1920)`
- ideal frame position: `n * 960 / 1920 = n / 2`

したがって偶数 `n` は frame-exact、奇数 `n` は exact half-frame tie である。NearestEven の tie table は次のとおり。

| n | ideal frames | expected rounded frame |
| ---: | ---: | ---: |
| 1 | 0.5 | 0 |
| 3 | 1.5 | 2 |
| 5 | 2.5 | 2 |
| 7 | 3.5 | 4 |

## Oracle matrix

| test | case | expected evidence |
| --- | --- | --- |
| `rf1225_frame_exact_positive_control_delivers_exact_frames` | frame-exact positive control | `n=128→64`、`n=256→128`。boundary event は次 call offset 0 |
| `rf1225_half_frame_phase_rounds_nearest_even_before_delivery` | half-frame phase / tie-to-even | tie table Pass。delivery は frame 62/66 |
| `rf1225_rounding_collision_uses_source_sequence_order` | rounding collision | distinct な `n=129` seq0 と `n=127` seq1 が `beat_to_media` で frame 64 に衝突。insertion order は seq1, seq0 だが、plan ordering と wire order は seq0, seq1 |
| `rf1225_fine_base_media_time_is_rejected_exact_only` | fine-base MediaTime rejection | 96 kHz 1 tick は 48 kHz frame exact conversion 不可。builder は `Error::TimeOverflow`、plan に入らない |
| `rf1225_tempo_change_conversion_uses_segment_owner` | tempo change | beat 0.5 で 3000→1500 BPM。beat 0.75 は constant-tempo 720 frame ではなく 960 frame |
| `rf1225_loop_boundary_repeats_rounded_frame_grid` | loop boundary | loop `[0,192)` で rounded frame 128/190 が各 lap の offset 32/94 に再発火 |

## Executed checks

| command | result | notes |
| --- | --- | --- |
| `cargo test -p ruviform-audio-plugin-bridge --test param_delivery rf1225_rounding_collision -- --nocapture` | Pass | 修正後 collision oracle の補助実行で 1 passed / 0 failed。正規入口の結果は下表で記録する |
| `mise run fmt-check` | Pass | 2026-12-09 に実行 |
| `mise run check ruviform-audio-plugin-bridge` | Pass | 2026-12-09 に実行 |
| `mise run lint ruviform-audio-plugin-bridge` | Pass | 2026-12-09 に実行。初回は test comment の `NearestEven` backtick 不足で Fail、修正後 Pass |
| `mise run test ruviform-audio-plugin-bridge` | Pass | 2026-12-09 に実行。`param_delivery` は 19 passed / 0 failed、package 全体 Pass |
| `mise run test-rt` | NotRun | rt_ test は追加・変更していない |
| `mise exec -- prek run --all-files` | Pass | docs hygiene の補助確認として 2026-12-09 に実行 |

## Audit conclusion evidence

- `TempoMap::beat_to_media` は BeatPosition 起点の唯一の defined rounding point であり、collision oracle ではここで distinct な half-frame phase が失われることを直接確認する。
- `TransportPlanBuilder::event` は rounding せず、`media_time_ticks` による exact conversion を要求する。
- `event_engine_frame` と `build_call_event_list` は pure integer math であり、RT delivery path に rounding fallback はない。
- rounding collision ordering は plan build の `(position_ticks, source_sequence)` が owner である。oracle は insertion order と期待順を逆にし、plan ordering と wire delivery を分けて検査する。
- `ParamDispatchLedger` は rounded `MediaTime` と `source_sequence` を持つが、rounding provenance は持たない。
