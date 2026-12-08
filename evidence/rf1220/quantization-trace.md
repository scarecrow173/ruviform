# rf#1220 PPQN quantization trace evidence

確認日: 2026-12-08
ruviform base: `d47c949c4515ad49111d6fe8cd80a00fa32bbcfb` (`origin/main`)
synvelis evidence: PR 921 branch `feat/127-frame-indexed-consumer-migration` commit `a4a3cd4504e801bf82dfdc60fd5e44a3ad69d70d`、measurement head `33467a9fbaf9c87d16de82ed975a15d04a930d97`

## 実コード anchor

| 地点 | file/line | 事実 |
| --- | --- | --- |
| Synvelis project source compile | `crates/synvelis-player/src/musical_transport.rs:125-155` | project PPQN を検証し、tempo map と同じ PPQN を `Ppqn` へ変換する。960 fallback はない。 |
| Synvelis plan builder 適用 | `crates/synvelis-player/src/musical_transport.rs:96-99` | `with_musical_transport(map, revision, ppqn)` へ project PPQN を渡す。 |
| ruviform plan 保持 | `crates/ruviform-media-core/src/transport_schedule.rs:789-798` | tempo map、revision、consumer-selected PPQN を plan に保持する。 |
| transport position 生成 | `crates/ruviform-media-core/src/transport_schedule.rs:1329-1364` | `pos_at` は frame base の integer media tick で exact である。musical tick ではない。 |
| per-call position | `crates/ruviform-media-core/src/transport_schedule.rs:906-915` | Playing では `position_ticks + offset` を integer frame のまま返す。 |
| bridge conversion | `crates/ruviform-plugin-core/src/transport_bridge.rs:74-93` | `media_to_beat(position)` の後 `time_info(beat, ppqn)` を呼ぶ。 |
| exact media→beat | `crates/ruviform-media-core/src/music.rs:959-985` | rational interpolation で、結果は丸めない。分母が `u32` に収まらない場合のみ error。 |
| quantization | `crates/ruviform-media-core/src/music.rs:1098-1102` | `TickPosition::from_beat(..., Rounding::NearestEven)` で `position_ticks` を作る。 |
| integer-only ABI snapshot | `crates/ruviform-media-core/src/music.rs:603-621` | `MusicalTimeInfo.position_ticks` は target PPQN の nearest integer tick。sub-tick phase の入る field はない。 |
| wire transport | `crates/ruviform-plugin-core/src/wire.rs:3312-3335,3348-3413` | integer `position_ticks`/`bar_start_tick`/`ppqn` だけを encode/decode する。現行 decode は非 zero reserved を malformed として拒否する。 |
| CLAP host mapping | `crates/ruviform-plugin-clap/src/host.rs:1712-1723` | `position_ticks / ppqn` を beat へ戻す。sub-tick は既に失われている。 |
| VST3 host mapping | `crates/ruviform-plugin-vst3/src/host.rs:2958-2966` | `position_ticks / ppqn` を PPQ へ戻す。sub-tick は既に失われている。 |
| fixture click law | `crates/ruviform-plugin-test-vst3/src/instrument.rs:37-55` | block 先頭の `position_ticks`/`ppqn` から tick boundary までの frame 数を exact ceiling division で求める。 |

行番号は ruviform base SHA での読み取り。Synvelis 側行番号は branch commit `a4a3cd4504e801bf82dfdc60fd5e44a3ad69d70d` での読み取り。

## 数値モデル

条件は tempo 3000.000 BPM、sample rate 48 kHz、project PPQN480、adapter PPQN960 である。3000 BPM は 50 beat/s なので、1 frame は `50/48000 = 1/960` beat、adapter PPQN960 の 1 tick に一致する。一方 project PPQN480 の 1 tick は 2 frame である。したがって奇数 frame phase は project PPQN480 では half tick になり、`NearestEven` の tie となる。

| case | exact adapter tick | exact project tick | nearest-even project tick | rounded adapter tick | adapter tick error | observed |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| delayed B1 | 7603 | 3801.5 | 3802 | 7604 | +1 | expected 777 / observed 776、1 frame early |
| delayed B99 | 7605 | 3802.5 | 3802 | 7604 | -1 | expected 875 / observed 876、1 frame late |
| immediate B99 continuation +1 frame | 7681 | 3840.5 | 3840 | 7680 | -1 | expected 299 に対し `[299,300]` duplicate |
| delayed head B0 | 7604 | 3802.0 | 3802 | 7604 | 0 | exact |
| immediate B1 first post-apply call | 7680 | 3840.0 | 3840 | 7680 | 0 | exact |

tie 方向は固定の床/天井では説明できない。B1 は下側 3801 が奇数、上側 3802 が偶数なので上へ丸まる。B99 は下側 3802 が偶数なので下へ丸まる。immediate B99 も下側 3840 が偶数なので下へ戻る。この符号列 `+1/-1/-1` は synvelis PR 921 `rows-vst3.jsonl` の `click_bearing_nearest_even_rounding_model` と一致する。CLAP rows も同じ shape 分類であり、summary では両 ABI とも delayed interior B1 が early、B99 が late、immediate B99 が multi である。

## 切り分け結果

consumer は musical position を integer tick で渡していない。Synvelis が渡すのは tempo map、revision、project PPQN であり、transport position は ruviform scheduler が media frame integer から生成する。最初の quantization は ruviform 内部の `TempoMap::time_info` で起きる。ただし rounding policy だけを変えても根本原因は残る。現行 `MusicalTimeInfo` が integer tick しか保持できず、wire もそれだけを運ぶため、sub-tick phase を表現する経路が存在しない。したがって原因は「ruviform 内部 conversion での rounding」と「ruviform の plugin-facing transport 表現が integer tick 限定であること」の組合せであり、consumer が integer tick で位置を渡すケースではない。

## 参照 evidence

- synvelis PR 921 `evidence/sv127/tim03-s1-frame-indexed-shape-isolation/analysis.md`
- 同 `rows-vst3.jsonl` rows `delayed-interior-W100-B1-pre0`、`delayed-interior-W100-B99-pre0`、`immediate-interior-W100-B99-pre0`、`delayed-head-W100-B0-pre0`、`immediate-interior-W100-B1-pre0`
- 同 `summary-vst3.json` / `summary-clap.json` の phase series
