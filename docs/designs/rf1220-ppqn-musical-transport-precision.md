---
id: "DESIGN-rf1220-ppqn-musical-transport-precision"
type: "design"
status: "draft"
title: "rf#1220 PPQN musical transport precision 設計"
created: "2026-12-08"
updated: "2026-12-08"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1220"
    - "evidence/rf1220/quantization-trace.md"
  depends-on:
    - "docs/adr/configurable-ppqn-resolution-independent-musical-time.md"
    - "docs/designs/issue-189-rational-beat-variable-ppqn-tempomap.md"
    - "docs/designs/shared-foundations-and-modularization-policy.md"
metadata:
  issue: 1220
---

# rf#1220 PPQN musical transport precision 設計

## 設計原則

音楽位置の正本は特定 PPQN の整数 tick ではなく、分解能に依存しない exact beat position である。この原則は configurable PPQN resolution の accepted ADR と rf#189 rational beat variable PPQN TempoMap 設計で確定済みである。本設計はその原則を plugin-facing transport snapshot へ適用し、media frame スケールで exact に生成された transport continuation の位置を integer project tick へ再投影して失わせないようにする。

対象は musical transport position の精度である。frame-indexed PCM の copy/placement、scheduler の physical split、atomic receipt は synvelis PR 921 で exact と確認済みであり変更しない。既存の integer `MusicalTimeInfo` を使う consumer の意味も破壊しない。

## 量子化地点の trace

確認 base は ruviform `d47c949c4515ad49111d6fe8cd80a00fa32bbcfb`、synvelis は PR 921 branch commit `a4a3cd4504e801bf82dfdc60fd5e44a3ad69d70d` である。行番号表と数値抜粋は `evidence/rf1220/quantization-trace.md` に固定した。

production path は次の順序で動く。

1. Synvelis は project snapshot から tempo map と project PPQN を compile し `PlanMusicalTransport` を作る。`crates/synvelis-player/src/musical_transport.rs:125-155` が project PPQN と tempo snapshot PPQN の一致を検査し、`musical_transport.rs:96-99` が `TransportPlanBuilder::with_musical_transport(map, revision, ppqn)` へ project PPQN を渡す。consumer が musical position を integer tick で渡す経路ではない。
2. ruviform は tempo map、revision、consumer-selected PPQN を plan に保持する（`crates/ruviform-media-core/src/transport_schedule.rs:789-798`）。
3. transport position は media frame base の integer tick として exact に生成される。`transport_schedule.rs:1329-1364` の `pos_at`/`context_at` は media frame を保持し、`transport_schedule.rs:906-915` の `position_at_offset` は Playing 中に frame offset を整数のまま加える。ここには musical tick への投影がない。
4. `crates/ruviform-audio-plugin-bridge/src/node.rs:791` は physical call ごとに `call_transport_info(&span.ctx, rel, musical.tempo_map, musical.ppqn)` を呼ぶ。
5. `crates/ruviform-plugin-core/src/transport_bridge.rs:74-93` は media position を `media_to_beat` で exact beat へ変換し、続けて `time_info(beat, ppqn)` を呼ぶ。`crates/ruviform-media-core/src/music.rs:959-985` の `media_to_beat` は exact rational interpolation であり丸めない。
6. 最初の quantization は `music.rs:1098-1102` で起きる。`time_info` が exact beat position を `TickPosition::from_beat(..., Rounding::NearestEven)` で target PPQN grid へ投影する。`music.rs:603-621` の `MusicalTimeInfo` には integer `position_ticks` と `ppqn` しかなく、sub-tick phase を保持する field はない。
7. `crates/ruviform-plugin-core/src/wire.rs:3312-3335,3348-3413` は integer `position_ticks`/`bar_start_tick`/`ppqn` だけを wire transport へ encode する。adapter host は CLAP で `crates/ruviform-plugin-clap/src/host.rs:1712-1723`、VST3 で `crates/ruviform-plugin-vst3/src/host.rs:2958-2966` のとおり `position_ticks / ppqn` を beat/PPQ へ戻す。失われた sub-tick phase はここで復元できない。

したがって切り分けは (a) である。量子化は ruviform 内部で起き、consumer が integer tick で位置を渡す (b) ではない。ただし rounding policy 単独の問題でもない。現行の plugin-facing `MusicalTimeInfo` と wire transport が integer tick 限定なので、floor/ceil/nearest のどれを選んでも sub-tick phase を正確に表せない。修正は rounding policy の調整ではなく、transport position の表現契約を直す必要がある。

## nearest-even tie と実測符号の一致

tempo 3000.000 BPM、sample rate 48 kHz では 1 frame は `1/960` beat であり、adapter PPQN960 の 1 tick に一致する。project PPQN480 の 1 tick は 2 frame なので、奇数 frame phase は project tick の half tick になる。

| case | exact adapter tick | exact project tick | nearest-even project tick | rounded adapter tick | error | click |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| delayed B1 | 7603 | 3801.5 | 3802 | 7604 | +1 | expected 777 / observed 776、early |
| delayed B99 | 7605 | 3802.5 | 3802 | 7604 | -1 | expected 875 / observed 876、late |
| immediate B99 continuation +1 frame | 7681 | 3840.5 | 3840 | 7680 | -1 | `[299,300]` duplicate |
| head B0 | 7604 | 3802.0 | 3802 | 7604 | 0 | exact |

逆方向パターンは nearest-even の tie 規則と矛盾しない。B1 は tie の上側 3802 が偶数なので上へ丸まり、B99 は下側 3802 が偶数なので下へ丸まる。immediate B99 も下側 3840 が偶数なので 1 frame 巻き戻る。固定方向 rounding なら符号は shape に依らず同じ向きになるはずなので、この逆方向は `NearestEven` の説明を支持する。数値は synvelis PR 921 `rows-vst3.jsonl` の `click_bearing_nearest_even_rounding_model` と一致し、CLAP summary でも同じ shape 分類が観測されている。

## 修正案の比較

### 案 A: exact rational position を transport contract に追加する（推奨）

`TransportInfo` に exact beat position を保持する optional snapshot を追加し、legacy `MusicalTimeInfo` と併存させる。`call_transport_info` は `media_to_beat` の exact result を捨てず、legacy `time_info` の integer projection と exact position の両方を供給する。adapter は exact position が存在するとき ABI native の連続 beat/PPQ field を exact position から作る。CLAP では fixed-point beat、VST3 では `projectTimeMusic` の `f64` PPQ である。legacy field は既存 consumer との互換、診断、未対応 adapter のために残す。

wire では `TransportInfo.reserved` の 16 byte を versioned transport extension として使う案を第一候補とする。`BeatPosition` の `num: i64` と `den: u32`、presence/version tag は 16 byte に収まる。現行 decode は非 zero reserved を malformed として拒否するため wire version を bump する。`TRANSPORT_LEN` は変えず、shm slot layout と in-flight byte budget を維持できる。opaque reserve が将来拡張を吸収するという既存設計意図に沿う。bit layout は公開 wire contract として文書化し、consumer が reserved raw bytes を直接解釈する経路は作らない。

scope の明示: bar start は本件の click 位置の原因ではないので第一版では exact position のみを保証し、`bar_start_tick` は legacy projection に残す。完全な beat-native musical snapshot 化は別契約とする。

### 案 B: adapter-facing PPQN と project PPQN を分離する

plan へ project PPQN と adapter-facing PPQN を別々に持たせ、`time_info` の投影先を adapter-facing PPQN にする。今回の shape では adapter PPQN960 を選べば 1 frame が 1 adapter tick なので B1/B99 は exact になる。変更は小さく wire format を変えずに済む。

しかし一般の exactness は保証できない。任意の tempo、sample rate、frame phase に対して有限 PPQN の integer tick が exact frame phase を表せるとは限らない。frame phase が adapter tick の half に乗る条件では同じ量子化が再発する。また adapter PPQN の選択責務を consumer へ移すと、同じ precision rule を consumer ごとに再実装することになる。原因境界が ruviform の transport conversion にある以上、これは恒久修正ではなく緩和策である。

### 案 C: 高い固定 PPQN へ寄せる

大きな PPQN で投影すれば量子化誤差は小さくなるが、有理数の frame phase を有限 tick grid で常に表せるわけではなく誤差はゼロにならない。`MusicalTimeInfo.ppqn` の `u16` 上限と tick overflow も残る。exact を要求する受入条件を満たせない。

### 案 D: rounding policy を floor/ceil へ変える

方向付き rounding は early/late の一方を systematic にし、duplicate や巻き戻しを別 shape で悪化させる。sub-tick phase そのものは失われる。不採用である。

### 案 E: consumer 側で adapter position を補正する

synvelis が click や continuation をずらす方法は consumer workaround であり、transport conversion invariant を所有する ruviform の責務を consumer へ分散させる。不採用である。

## 推奨案

案 A を推奨する。invariant を所有する layer は `ruviform-plugin-core::transport_bridge` と plugin-facing transport contract である。`TempoMap` はすでに exact beat を返しており media-core は原因ではない。scheduler も exact media frame position を生成している。最初に invariant が失われるのは exact beat を integer tick しか持たない `MusicalTimeInfo` へ写像する地点なので、その写像を所有する bridge と wire contract で修正する。

推奨実装の概要は次のとおりである。

1. `BeatPosition` を保持する exact musical position snapshot 型を media-core または plugin-core に定義する。型は `Copy`、allocation-free、正規化済み `(num: i64, den: u32)` を保持する。仮名は `ExactMusicalPosition` とする。
2. `TransportInfo` に optional exact position を追加し、`with_musical` の従来契約は変えない。exact position がない既存データは従来どおり integer `MusicalTimeInfo` だけを使う。
3. `call_transport_info` は `media_to_beat` の結果を exact position へ保持し、legacy `time_info` も従来どおり計算する。`time_info` が error でも exact position が作れる場合の扱いは実装 slice で契約化する。exact position の成功を integer projection の失敗で巻き込まないことが望ましい。
4. wire version を bump し、reserved 16 byte に versioned exact-position payload を定義する。decode は unknown version/presence、非正規化、`den == 0` を malformed として拒否する。
5. CLAP/VST3 host adapter は exact position を優先し、ない場合だけ legacy integer position を使う。adapter native 精度への写像は単回で行い、CLAP fixed point/VST3 f64 の誤差契約を adapter 側に明示する。
6. `Tick`/`TickDuration` は integer tick 前提のまま維持する。sub-tick phase はこれらの型へ拡張せず、`BeatPosition` ベースの別型で表す。`TickPosition` は tick grid 上の投影結果であり canonical musical position ではないという既存 ADR の責務分界を保つ。

RT contract との整合では、exact rational conversion は既存 `media_to_beat` と同じく integer math で実装でき allocation は不要である。diagnostics を有効化していない通常経路での追加コストは exact position の Copy と wire encode だけである。RT no-alloc/no-block を崩す I/O、格式化、動的収集は行わない。

## 実装 slice の lease 候補

実装 slice では次のファイルが変更候補になる。現 slice では変更しない。

- `crates/ruviform-media-core/src/music.rs`: exact position snapshot 型、`time_info` との関係、unit test。
- `crates/ruviform-plugin-core/src/transport.rs`: `TransportInfo` exact position 保持 API。
- `crates/ruviform-plugin-core/src/transport_bridge.rs`: exact media-to-beat の保持、legacy projection との併存。
- `crates/ruviform-plugin-core/src/wire.rs`: `WIRE_VERSION` bump、reserved exact-position payload codec、malformed 条件。
- `crates/ruviform-plugin-core/tests/transport_scheduler.rs`: direct conversion oracle。
- `crates/ruviform-plugin-clap/src/host.rs`: CLAP transport mapping を exact position 優先にする。
- `crates/ruviform-plugin-vst3/src/host.rs`: VST3 `ProcessContext` mapping を exact position 優先にする。
- `crates/ruviform-plugin-test-clap/tests/l1_real_test_plugin_e2e.rs` と VST3 対応 test: PPQN480→960 tiny interior split oracle。
- `docs/specs/rf1220-ppqn-musical-transport-precision.md`、`docs/test-specs/rf1220-ppqn-musical-transport-precision.md`: approved 後の契約反映。
- `evidence/rf1220/`: oracle rows、verification ledger、diagnostics sample。

`crates/ruviform-plugin-host/src/l1/data.rs` は wire encode の caller として検査対象だが、`TRANSPORT_LEN` を変えない案では変更不要の見込みである。shm layout を変える代替案を取る場合だけ lease に追加する。

## oracle テスト設計

direct conversion oracle では 3000.000 BPM、48 kHz、project PPQN480、adapter PPQN960 の tempo map を構築し、exact adapter tick 7603/7605/7681 に対応する media position を与える。期待は次の二層である。

- exact position 側: beat position が adapter tick 7603/7605/7681 に一致する rational 値を保持する。
- legacy projection 側: 現在の `NearestEven` ではそれぞれ 7604/7604/7680 へ投影される。legacy field を削除しない限りこの差分は互換契約として固定する。

positive control は project grid に exact に乗る `(W128/B100, seek 15360, offset 0)` で、legacy/exact が一致し click も frame-exact であることを確認する。negative sensitivity は expected click frame を +1 と -1 にずらした評価が Fail になることを同じ validation helper で確認する。correct expectation だけが Pass になることを row evidence へ残す。

real ABI oracle では PPQN480 project source を使い、行を `(case, seek_frame, expected_click_offset)` で駆動する。3000.000 BPM、48 kHz では 1 beat が 960 frame、PPQN960 の 1 tick が 1 frame、PPQN480 の 1 tick が 2 frame である。conversion row は `(W100/B1, seek 15359, offset 1)` とする。15359 frame は project tick exact `7679.5`、adapter tick exact `15359` であり、exact rational では click output frame 402、legacy `NearestEven` では project tick 7680 へ丸められ output frame 401 になる。immediate-continuation row は `(W100/B99, seek 15360, offset 0)` で callback 数を 6 とし、exact では click が `[499]` だけ、legacy では tie-to-even rewind によって `[499,500]` の duplicate が観測できるようにする。click law が `[0]` 固定へ退化しないよう、`independent_click_source_frame = apply_frame + click_offsets[0]` で期待位置を作る。rf#1217 の PPQN960 dynamic interior oracle は単一 PPQN direct shape の非回帰として残す。新しい oracle は rf#1217 を置き換えず PPQN conversion axis を追加する。

## diagnostics seam 設計

per-call TransportInfo 観測は diagnostics の責務であり、RT path で整形や I/O をしない。shared foundations policy の区分に従い、RT では固定サイズの事実 record を bounded non-blocking handoff へ入れ、解析と表示は非 RT で行う。

推奨 seam は `TransportObservationRecord` という `Copy` 固定長 record である。少なくとも次を保持する。

- node/endpoint identity、plan generation、tempo revision、transport generation。
- physical call start、offset、frames、transport status。
- media position `(value, time base)`。
- exact beat `(num, den)` と presence。
- legacy `position_ticks`/`ppqn`。exact beat と legacy projection の差は consumer 側で導出できるため両方を残す。
- enqueue overflow count。record loss を成功 evidence へ混ぜないためである。

`call_transport_info` 自体は pure function なので sink を持たせない。観測点は `crates/ruviform-audio-plugin-bridge/src/node.rs` の `run_call` に置き、`TransportInfo` 作成直後に optional observer へ record を push する。observer は attach/prepare 時に非 RT で設定し、RT では bounded queue への non-blocking push だけを行う。queue full では record を捨て drop count を増やす。global subscriber や環境変数の暗黙有効化は行わない。

consumer は control plane から drain して per-call exact/legacy position を直接確認できる。これにより click 配置から逆算せず quantization の有無を row evidence へ記録できる。diagnostics が off のときは allocation-free fast path を維持し、on/off 両方で RT test を実行する。

## synvelis 側への波及

synvelis#127 の consumer migration 完了 slice では、ruviform pin を本修正を含む SHA へ更新し、S1 tiny-edge 両 ABI lane を再実行する必要がある。`mise run test-tim03-s1-vst3` と `mise run test-tim03-s1-clap` を Pass させ、shape isolation probe lane も再実行して rows/summaries/evidence hash を再生成する。pin 更新で `Cargo.lock` が変わる場合は ruviform source fragment が単一 SHA へ一致することを確認する。

PR 921 の blocked verification は product exactness lane が Fail のままなので、本修正を取り込んだ pin で少なくとも次を確認する。

1. delayed interior W100/B1 と W100/B99 が frame-exact。
2. immediate interior W100/B99 で duplicate click がない。
3. pre-roll 0/1/2 で direction/delta が残らない。
4. VST3/CLAP 両 ABI で独立に Pass。
5. diagnostics seam から採取した per-call exact/legacy transport rows が click evidence と一致する。

synvelis 側で consumer wiring を変える必要はない想定である。`PlanMusicalTransport` が project PPQN を渡す現行構造を維持したまま、ruviform が exact position を adapter-native continuous position へ届けることを確認する。実装 slice で adapter-facing PPQN 分離を併用する判断に変わる場合は、synvelis 側の project PPQN/adapter PPQN 供給契約も別途更新する。

## 未検証の推論と検証済み事実

検証済み事実は、synvelis PR 921 の production real ABI matrix、click mismatch、receipt/physical split/fallback zero、nearest-even rounding model、ruviform/synvelis 実コードの data path である。per-call `TransportInfo` の実値は現行 seam がなく未観測である。exact/legacy record を直接取得する diagnostics seam は推論ではなく必要な追加観測面として設計する。

実装 slice で確定すべき未検証事項は、reserved 16 byte へ exact position を詰める具体的 bit layout、`time_info` error と exact position 成功の優先順位、adapter native fixed/f64 変換の誤差上界、diagnostics on/off の RT コストである。これらは本設計の方向を変えるほどの不確実性ではないが、実装 PR で数値と test evidence を添える必要がある。

## 決裁が必要な論点

1. exact position を reserved 16 byte の versioned payload として運ぶか、`TRANSPORT_LEN` を拡張するか。本設計は reserved 案を第一候補とする。
2. exact position の第一版の scope を position のみとし、bar start の exact 化を後続へ送ることの可否。
3. diagnostics seam を runtime optional observer とし compile-time feature を増やさないことの可否。
