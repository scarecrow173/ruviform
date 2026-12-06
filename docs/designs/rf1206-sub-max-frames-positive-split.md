---
id: "DESIGN-Rf1206SubMaxPositiveSplit01"
type: "design"
status: "proposed"
title: "rf#1206 out-of-process L1 PCM delivery sub-max_frames positive split 設計提案"
created: "2026-12-06"
updated: "2026-12-06"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1206"
    - "https://github.com/scarecrow173/ruviform/issues/1071"
    - "https://github.com/scarecrow173/synvelis/pull/889"
  depends-on:
    - "docs/designs/plugin-l1-out-of-process.md"
    - "docs/designs/rf1071-offline-render-support.md"
    - "docs/specs/rf1071-offline-render-support.md"
    - "docs/test-specs/rf1071-offline-render-support.md"
    - "docs/designs/rf1200-scheduled-control-contract.md"
metadata:
  issue: 1206
---

# rf#1206 out-of-process L1 PCM delivery sub-max_frames positive split 設計提案

## 基本判断

本書は、out-of-process L1 PCM delivery/copy model が sub-`max_frames` positive split、特に `B=1` / `B=W-1` の tiny-edge split を独立した click position として表現できるようにするかどうかを、owner/ユーザーが決裁するための設計提案である。本書だけでは採否を確定しない。実装、wire/shm/sequence metadata 変更、spec/test-spec 更新、real ABI oracle 実装は本 slice の対象外である。

提案する推奨案は **案 C: variable block shape を明示した別 contract/attestation scope として positive 化する** である。ただし、これは owner/ユーザー決裁前の推奨であって確定決定ではない。案 C の technical core は fixed frame latency を保つ frame-indexed output/copy model であり、案 B と同じ root-cause 方向を向くが、既存の block-count horizon contract を既定値から切り離し、opt-in/capability/versioned scope として段階導入する点が異なる。

推奨理由は次のとおりである。

1. Synvelis TIM-03 S1 の実測は、scheduler/bridge が exact physical split を作っている一方で、L1 PCM delivery/copy model 側が block ordinal を時間軸として使うために tiny-edge split を window head へ量子化していることを示す。問題は L1 data plane/copy model の invariant にある。
2. fixed frame latency を保つ frame-indexed model は、live graph と offline render の両方で同じ insertion timing を定義でき、現行の fixed `total_latency` subtract とも整合する。
3. ただし、この移行は wire/shm/sequence metadata、ring overwrite safety、in-flight metadata budget、RT fallback 意味論へ波及する製品契約変更である。既存 consumer（synvelis/audio-lens）と rf1071 の Verified scope を暗黙に拡張せず、明示 opt-in/versioned scope で導入する方が非破壊性と検証可能性を両立できる。
4. 既定 contract をいきなり置き換える案 B は長期的には一本化できるが、negative split/head-clamp legacy 経路を含む全 L1 consumer への影響が大きい。案 C で real ABI oracle と RT evidence を得てから、既定 contract へ昇格するかを別決裁とする方が安全である。

## 現行 contract と root cause

確認対象 SHA は `61649da8efcd667fbf442a6513c9c29f2d47d50e`（`origin/main` と同一）である。行番号はこの SHA の読み取り結果である。

### 現行実装の事実

| 要素 | 現行事実 | 根拠 |
| --- | --- | --- |
| completion horizon | L1 RtLeg は block sequence で submit し、`expected = block - lookahead_blocks` の physical call count horizon で出力を返す。frame 数ではなく call 数が遅延単位である。 | `crates/ruviform-plugin-host/src/l1/data.rs:1017-1075` |
| output copy | copy は current output window へ直接行われる。block には absolute frame や output placement metadata がない。 | `crates/ruviform-plugin-host/src/l1/data.rs:1266-1314` |
| fixed latency publication | latency は `(depth - 1) * staging.frame_capacity`、つまり lookahead blocks × activated `max_frames` の固定 frame 数として公開される。 | `crates/ruviform-plugin-host/src/l1/mod.rs:3848-3857`、public surface は `crates/ruviform-plugin-host/src/endpoint.rs:119-121,169-178` |
| staging/shm shape | staging/shm slot は `D = lookahead_blocks + 1` の block slot であり、各 slot は activated `max_frames × channels` を保持する。slot 選択は `seq % D`、reuse は strict alternation で守られる。 | `docs/designs/plugin-l1-out-of-process.md`、`crates/ruviform-plugin-host/src/l1/data.rs:1-69` |
| consumer-facing exact split | `PluginNode` は `calls_for_span` から physical call `1+127` 等を正しく作り、exact `ProcessOutcomeReport` を emit する。問題は scheduler/bridge の split 生成ではない。 | `crates/ruviform-audio-plugin-bridge/src/node.rs:423-466,649-663,689-803` |
| offline render PDC | fixed `total_latency` を全 frame に一律 subtract する。variable-length split では block-count horizon と frame-based PDC が一致しない。 | `crates/ruviform-audio/src/render.rs:757-778` |
| wire 境界 | `WIRE_VERSION = 13`、slot/frame/channel/sample rate/capability の固定 bound がある。payload 変更時は wire version を上げる方針で、後方互換は持たない。 | `crates/ruviform-plugin-core/src/wire.rs`、`crates/ruviform-plugin-host/src/l1/wire.rs` |
| dims pre-gate | `frames > armed max_frames` は caller contract violation として reject される。sub-`max_frames` 自体は表現可能だが、delivery/copy horizon が block-count 基準である。 | `crates/ruviform-plugin-host/src/endpoint.rs:550-675` |

### root cause

root cause は、**physical call の ordinal を completion/placement の時間単位として使いながら、公開 latency と offline PDC は fixed frame latency として解釈している** という contract の不整合である。

`M` を activated `max_frames`、`k` を `lookahead_blocks` とすると、公開 latency は固定で `L = k × M` frame である。一方、現行 L1 data plane は入力 block `i` の出力を physical call `i + k` の current output window へ返す。全 call length が常に `M` であれば call count horizon は `k × M` frame と一致する。しかし call length `n_i` が variable だと、block `i` から `i + k` までに進む frame 数は `n_i + ... + n_{i+k-1}` となり、`L` と一致しない。さらに output placement metadata がないため、完了した block output は受信時ではなく consume 時の current output window 先頭へ写される。

このため `1 + 127` や `127 + 1` の exact physical split は bridge 側で観測できても、L1 PCM output の時間位置は tiny edge を独立位置として保持できない。`B=1` は実効的に window head、`B=W-1` は実効的に次 window head に量子化される。これは consumer 側の誤用ではなく、L1 PCM delivery/copy model の authoritative invariant が frame position を所有していないことが原因である。

### `block_frames` 記述の解釈差

`docs/designs/plugin-l1-out-of-process.md:148` は遅延を `lookahead_blocks × block_frames / sample_rate` と記述する。現行実装は `lookahead_blocks × activated max_frames` を公開する。`block_frames` が固定 callback quantum を前提した設計語だったのか、variable physical call length を許容する抽象語だったのかは、現行資料だけからは確定できない。実装は少なくとも現時点で fixed `max_frames` latency を authoritative に公開している。

この歴史的意図は owner/ユーザー確認事項とする。ただし、どちらの解釈でも現行の測定不整合は残る。固定 callback quantum を前提していたなら sub-`max_frames` split は contract 外であり、variable length を許容していたなら completion/copy model がその前提を実装していない。

## 計測根拠

引用元は Synvelis TIM-03 S1 の real ABI 実測である。synvelis PR #889 merge commit `5227a1d326f1d3b8a29356689ff42ff50c0c4658`、`evidence/sv127/tim03-s1-scheduled-transport-verification.md` を正本とする。VST3/CLAP 共通、fresh setup、反復 post-seek click で安定再現した consumer 実測として扱う。

| cell | independent expected click | observed click | exact observed physical split | measured quantization |
| --- | ---: | ---: | --- | --- |
| W128/B1 | 833 | 832 | `1 + 127` at starts 384/385 | `B=1` は実効的に `B=0` / window head |
| W128/B127 | 959 | 960 | `127 + 1` at starts 384/511 | `B=W-1` は実効的に次 window head |
| W100/B99 | 875 | 876 | `99 + 1` at starts 300/399 | `B=W-1` は実効的に次 window head |
| W256/B255 | 1343 | 1344 | `255 + 1` at starts 768/1023 | `B=W-1` は実効的に次 window head |

解釈上の前提は次のとおりである。

- mid row（`B=100`）では independent click law と exact process split が一致する。問題は tiny-edge positive sub-`max_frames` split に限定される。
- activation warmup の `Substituted(LatencyWarmup)` calls は split oracle から除外し、`Observed` production `ProcessOutcomeReport` のみを evidence に使用した。
- Synvelis 側は upstream defect として隠さず Unsupported として記録している。Synvelis 側に恒久回避策や重複実装を置かない前提を維持する。
- 本書はこの測定を positive 化の採用実績として扱わない。現行制限を示す root-cause evidence として扱う。

rf1071 の現在の L1 offline render capability note も同じ境界を示す。Verified scope は 48 kHz stereo、8192-frame activation/callback、lookahead 64、no live input 等の scoped baseline に限定され、「128-frame sub-max split did not remain bit-exact」であるため sub-max split は Verified scope 外と明記されている（`crates/ruviform-audio-plugin-bridge/src/cap.rs:157-164`、regression assertion は `crates/ruviform-audio-plugin-bridge/src/cap.rs:297-305`）。この non-invariant 記録を silent Pass へ転用しない。

## 設計上守るべき制約

1. **RT 保証と既存 consumer の非破壊を最優先する。** RT path の NoAlloc、NoBlock、bounded copy、strict ordering、backpressure/drop/pass-through 意味論を弱めない。child や IPC が遅れた場合でも RT caller を待たせない。
2. **provenance を弱めない。** `Observed`、`Substituted(LatencyWarmup)`、`SubmitDropped`、その他 fallback/unobservable outcome を混同しない。positive split の証拠には `Observed` production outcome と clean loss/fallback counters を使う。
3. **consumer 側 workaround を作らない。** synvelis/audio-lens で click をずらす、split を再量子化する、Unsupported cell を positive 扱いへ書き換える等の対応は行わない。
4. **negative split/head-clamp legacy 経路は変更しない。** 本 Issue の対象は positive sub-`max_frames` split に限定する。
5. **製品契約の暗黙変更をしない。** POLICIES.md §6.4 に照らし、positive 化は製品契約・保証範囲の変更になり得る。採用する場合も owner/ユーザー承認を implementation prerequisite とする。
6. **live graph と offline render を分離しない。** offline render PDC だけを局所修正して live insertion timing を未定義のまま残す案は、root cause を残す。同じ PCM delivery invariant で両方を定義する。

## 選択肢

### 案 A: documented limitation を確定し、positive split support を非採用とする

#### 内容

現行の block-count horizon、fixed `max_frames` latency publication、current output window copy、fixed PDC subtract を authoritative contract として維持する。sub-`max_frames` positive split の tiny-edge timing は out-of-process L1 PCM delivery の documented limitation とし、`B=1` / `B=W-1` を独立 click position として表現しないことを明示する。

必要な記録は次のとおりである。

- `plugin-l1-out-of-process` 系の遅延契約を、block-count horizon と fixed frame latency の関係が分かる形で明確化する。
- rf1071 の OfflineRenderSupport scope/attestation と capability notes に、sub-`max_frames` split は Verified scope 外であることを維持・明確化する。
- consumer には Unsupported として伝播し、Pass や positive support と読み替えない。
- 将来再検討条件として、real ABI consumer requirement、resource budget 付き frame-indexed model、cross-consumer precision/RT evidence の少なくとも 1 つを要求する。

#### 利点

- wire/shm/sequence metadata、RT data plane、PDC、consumer 契約を一切変更しない。
- strict alternation、slot capacity、fallback 意味論の既存検証をそのまま使える。
- tiny-edge positive split に対する期待を undocumented ambiguity のまま残さず、明確に拒否できる。

#### 欠点・失敗時の挙動

- Issue の positive 側受入条件を満たさない。Synvelis TIM-03 S1 の tiny-edge cells は Unsupported のままである。
- exact physical split を scheduler/bridge が作れても PCM output timing へ反映されない矛盾が残る。
- 「documented limitation」と「実装上の未検証」を混同すると、consumer が独自 workaround を持ち込む圧力が残る。

#### RT/consumer 影響

RT 影響は最も小さい。consumer 影響は negative で、synvelis は Unsupported 記録を維持し、audio-lens 等の他 consumer も positive sub-`max_frames` split を期待できない。

### 案 B: fixed frame latency を保つ frame-indexed output/copy model へ移行する

#### 内容

L1 PCM delivery/copy model 自体を、block ordinal ではなく stream frame position を authoritative にする model へ移行する。公開 latency は引き続き固定 `L = lookahead_blocks × activated max_frames` frame とし、variable physical call length に依存させない。

概念モデルは次のとおりである。

1. positive delivery scope 内では、endpoint に入力された valid production calls を contiguous audio stream の分割として扱う。physical call `i` は length `n_i` と stream start `s_i` を持つ。
2. zero-delay plugin の入力 frame `x` に対応する出力 frame は、stream frame `x + L` で出力される。output call `[t, t+n)` では source range `[t-L, t-L+n)` を frame-indexed output ring から copy する。
3. source range は 1 つの input block に限らない。variable split では複数 block の output slice を連結する必要がある。したがって、current output window へ 1 block をそのまま写す現行 copy では足りず、frame-addressable staging/shm ring と completion metadata が必要である。
4. sample ring capacity は少なくとも `L + M` frame 程度を必要とする。現行 staging の総量 `(lookahead_blocks + 1) × M` と同程度だが、slot 分割ではなく frame indexing に再構成する必要がある。正確な容量は overwrite safety と wraparound 規則を含めて implementation slice で固定する。
5. input frame region は、前の occupant の child completion と host consumption が終わるまで reuse できない。late completion が newer frame位置を壊さないよう、completion validation、generation/cutoff、または reuse gate が必要である。metadata budget または frame region が不足した場合は、RT callerを block せず defined `SubmitDropped`/pass-through fallback へ落とす。
6. block metadata ring は variable split の in-flight block 数だけ必要になる。`B=1` が window edge に 1 回現れる程度なら小さいが、持続的な 1-frame calls では大きくなる。activation 時に `max_inflight_blocks` 等の bounded budget を定義し、超過時は fallback とする必要がある。

#### 必要な metadata / wire/shm 変更

少なくとも次のいずれかが必要である。

- `BlockIn` または shm block header に absolute stream frame、ring offset、またはそれから一意に計算できる placement metadata を入れる。
- host が seq から stream start/length を引ける completion metadata ring を持ち、reader が output slice を正しい frame位置へ置く。
- late completion と reused frame region を区別する generation/epoch/cutoff metadata を持つ。

child が frame-indexed ring を直接解釈するなら wire/shm layout の変更が必要である。child 側は従来どおり contiguous slot だけを読み、parent が transpose する案もあり得るが、copy 回数と RT/非RT責務が増える。いずれにせよ、block seq と `seq % D` slot だけでは output placement を表現できない。

#### 利点

- root cause を所有 layer である L1 data plane/copy model で修正できる。
- fixed frame latency を維持できるため、live graph の PDC/insertion timing と offline render の fixed `total_latency` subtract を同じ意味論で両立できる。
- exact physical split と PCM output position が一致し、`B=1` / `B=W-1` を independent click position として表現できる。
- 一本化できれば legacy/block-count contract と frame-indexed contractの恒久的な二重保守を避けられる。

#### 欠点・失敗時の挙動

- wire/shm/sequence metadata、staging layout、completion validation、ring reuse、endpoint latency invariant を同時に変える大規模な製品契約変更である。
- 既定の L1 contract を直接置き換えるため、negative split/head-clamp legacy 経路や既存 consumer へ意図しない影響が出るリスクが高い。本 Issue がそれらを対象外としている点と緊張する。
- sustained tiny blocks の worst-case metadata budget が大きい。`max_frames` や `lookahead_blocks` が大きい activation では、無条件に全形状を保証すると metadata/memory/IPC overhead が増える。
- child が遅れた場合の正しい失敗は pass-through/SubmitDropped であり、positive split の成功ではない。fallback を positive evidence へ昇格させない運用が必須である。

#### RT/consumer 影響

RT 保証は設計可能だが、検証難度は最も高い。consumer は fixed latency を維持できる一方、挙動が量子化から exact timing へ変わる。これは bug fix に見えるが製品契約上は behavior change であり、cross-consumer precision/RT evidence が必要である。

### 案 C: variable block shape を明示した別 contract/attestation scope として positive 化する

#### 内容

既存の fixed latency/block-count horizon contract を既定値として残し、variable block shape exact delivery を opt-in/capability/versioned scope として導入する。technical core は案 B の frame-indexed output/copy model を使うが、既存 consumer が混同しないよう contract identity を分ける。

仮称を `l1.frame_indexed_pcm.v1` とする。名称は implementation slice で確定する。少なくとも次を明示する。

- positive split exact placement を要求する contract/scope である。
- fixed frame latency `L = lookahead_blocks × activated max_frames` を維持する。
- contiguous valid production calls を対象とし、transport musical position ではなく audio stream frame を基準にする。
- activation 時の `max_frames`、`min_frames`、lookahead、ring/frame capacity、`max_inflight_blocks` または同等の split-density budget を bounded resource contract として公開する。
- budget exhaustion、late completion、submit drop、pass-through は defined fallback であり、positive split support の成功ではない。
- default/legacy contractでは従来どおり tiny-edge split は保証しない。default を暗黙に upgrade しない。

scope の入口は、OfflineRenderSupport だけに限定しない。Synvelis TIM-03 は live/scheduled transport の real ABI 観測を含むため、L1 endpoint/bridge の PCM delivery contract または activation capability として表現する必要がある。offline render attestation はこの contract を参照する一つの verification scope にすぎない。

#### attestation scope versioning

rf1071 の existing OfflineRenderSupport scope を silent に拡張しない。次のどちらかを owner/ユーザーが選ぶ必要があるが、本書の推奨は **別 scope/version** である。

- 推奨: `OfflineRenderSupport` とは別に `L1FrameIndexedPcmV1` 等の scope/version を作り、live/offline 共通の delivery contract と offline oracle を紐付ける。
- 非推奨だが可能: existing scope に block shape/delivery contract/version フィールドを additive に追加する。ただし、旧 scope の `callback_chunk_128_probe` negative assertion と混同しやすい。

`callback_chunk_128_probe` の negative assertion は、baseline fixed-chunk Verified scope の非保証を示す記録として残す。新 scope で positive oracle が通ったからといって、旧 negative assertion を削除・反転した事实に書き換えない。

#### 利点

- 既存 consumer と existing rf1071 Verified scope を破壊せずに導入できる。
- positive 化が新しい製品契約であることを API/capability/attestation の形で明示できる。
- frame-indexed implementation の RT/resource 影響を opt-in scope に限定し、real ABI oracle と cross-consumer evidence を得てから既定 contract へ昇格するか判断できる。
- tiny-edge positive split に必要な implementation shape を隠さず設計できる。

#### 欠点・失敗時の挙動

- legacy/block-count mode と frame-indexed mode が并存し、保守・検証 matrix が増える。
- opt-in 判定や capability report が曖昧だと、consumer が positive support を過剰に期待する恐れがある。contract identity と attestation scope を厳密にする必要がある。
- 長期的に一本化しない場合、案 C は恒久 workaround に近づく。移行条件と deprecation 方針を決裁時に確認する必要がある。
- 実装が shared core を持たず完全な二重実装になると、同じ invariant が複数箇所に分散する。shared primitives を使いつつ contract gate だけを分ける設計が望ましい。

#### RT/consumer 影響

RT 保証そのものは案 B と同じ難度だが、影響範囲を opt-in consumer に限定できる。既存 consumer は変更しない限り legacy contract を見る。positive scope を使う consumer は、fallback provenance と resource budget を理解する必要がある。

### 参考案 D: variable frame latency を公開する

physical call length に応じて実効 latency を可变とし、block-count horizon を正式な latency semantic にする案も理論上はある。しかし live graph の PDC/insertion timing は一般に fixed latency を要求し、offline render の fixed `total_latency` subtract とも衝突する。click timing が schedule shape に依存するため、independent click law も複雑になる。本書では推奨しない。fixed frame latency を緩和してよいかは owner/ユーザー確認事項の一つだが、緩和を選ぶ場合でも本 Issue の「tiny-edge split を independent click position として表現する」目的に対する simpler solution にはならない。

## 比較

| 比較軸 | 案 A: limitation 確定 | 案 B: 既定 contract を frame-indexed 化 | 案 C: opt-in/versioned frame-indexed scope |
| --- | --- | --- | --- |
| root cause 解消 | しない。制限を明文化するのみ | する。L1 data plane が frame position を所有する | する。ただし opt-in scope に限定される |
| live graph 意味論 | 現行固定 latency と block horizon の不整合を制限として残す | fixed frame latency で統一できる | positive scope 内で fixed frame latency に統一できる |
| offline render PDC | variable split では一致しない limitation を残す | fixed `total_latency` subtract と整合する | positive scope 内で整合する。offline だけの局所修正にしない |
| RT 保証 | 変えないため最小リスク | 再設計が必要。NoAlloc/NoBlock/bounded copy/overwrite safety の検証が重い | 技術リスクは B と同等だが、影響を opt-in に限定できる |
| wire/shm/sequence metadata | 変更不要 | absolute frame/placement metadata、ring layout、version 更新が必要 | 同様に必要。ただし capability/versioned scope で隔離できる |
| ring/lookahead | `D=lookahead+1` slots を維持 | frame-indexed ring と metadata budget が必要 | 同じ。activation 時の bounded resource contract を明示できる |
| `ProcessOutcomeReport` provenance | 現行のまま。Unsupported と positive を混同しない | fallback/outcome loss を exact evidence と分離する必要がある | 同じ。opt-in scopeで clean `Observed` outcome を必須にできる |
| 責務境界 | L1 data plane が frame position を所有しないまま | L1 data plane が completion/placement invariant を所有する | 同じ invariant を versioned contract として所有する |
| rf1071 scope/attestation | sub-max split を除外したまま維持 | 既存 scope の意味が変わるため移行が難しい | 別 scope/version にでき、旧 negative assertion を保存できる |
| consumer 影響 | synvelis tiny-edge は Unsupported のまま。audio-lens も positive を期待できない | 全 consumer の挙動が変わる。cross-consumer evidence が重い | opt-in consumer のみ影響。既存 consumer は非破壊 |
| 保守性 | 最小 | 長期的には一本化できる | 二重 mode のコストがある。昇格/deprecation 方針が必要 |
| 失敗時挙動 | limitation が継続する | fallback/pass-through を positive と誤認すると危険 | fallback は scope 内でも明示失敗。legacy は保証外 |
| 実装リスク | なし | 高 | 中〜高。技術は重いが移行リスクを抑えられる |

## 推奨案の形

推奨は案 C である。ただし「variable block shape を受け付ける」だけでは不十分で、次を implementation prerequisite とする。

1. **fixed frame latency を保つ。** variable frame latency へ緩和しない。`L = lookahead_blocks × activated max_frames` を positive scope でも公開し、output frame `x` を stream frame `x + L` に置く。
2. **frame-indexed placement を authoritative にする。** block seq は ordering/correlation のための metadata であって、時間位置の正本にしない。
3. **resource budget を activation contract にする。** `max_inflight_blocks` 等の bounded budget、ring capacity、activation `min/max_frames`、lookahead から worst-case を説明できるようにする。budget を超えた場合は positive としない defined fallback にする。
4. **legacy contract を変えない。** opt-in しない endpoint/attach は従来どおりであり、negative split/head-clamp legacy 経路も変更しない。
5. **attestation scope を新規 version として区別する。** rf1071 baseline Verified scope を silent expansion しない。
6. **shared core + explicit gate にする。** copy/ring metadata の共通 primitive は共有しつつ、block-count legacy と frame-indexed positive の semantic gate を明確に分ける。完全な二重実装は避ける。

## owner/ユーザーへ確認すべき判断点

1. positive sub-`max_frames` split support を採用するか。採用しない場合は案 A の documented limitation を正式化する。
2. 採用する場合、fixed frame latency は非破壊の必須条件か。variable latency を許容する設計は本書では推奨しない。
3. 導入形態は opt-in/versioned scope（案 C）でよいか。最初から既定 contract を置き換える案 B を選ぶ理由があるか。
4. positive scope の対象は、TIM-03 で実測された tiny-edge splitを含む通常の variable split全般か。持続的な 1-frame calls のような adversarial shape まで exact success を保証するのか、bounded budget 内の fallback を認めるのか。
5. `max_inflight_blocks` 等の resource budget を consumer へ公開する API/capability の粒度をどうするか。
6. stream frame coordinate を L1 endpoint が cumulative valid input frames から構成するのか、bridge/PluginNode が absolute stream frame metadata を渡すのか。後者は public endpoint API の additive 変更になり得る。
7. `docs/designs/plugin-l1-out-of-process.md` の `block_frames` が固定 callback quantum を意図していたか。意図が確定できない場合、現行実装の `activated max_frames` publication を authoritative とみなしてよいか。
8. rf1071 OfflineRenderSupport は別 scope/version で拡張するか。既存 scope に version フィールドを足すか。
9. 将来、frame-indexed positive mode を既定 contract へ昇格する条件と、legacy/block-count mode を deprecate する条件を何にするか。
10. 本変更を製品契約・保証範囲の変更として承認するか。POLICIES.md §6.4 の承認対象とする。

## 採用時の implementation prerequisite

採用が決裁された場合でも、以下は後続 implementation slice で行う。本 slice では実施しない。

### contract/API

- `l1.frame_indexed_pcm.v1`（仮称）の exact semantics、activation 条件、fallback 条件、attestation scope、consumer-visible capability を spec 化する。
- endpoint/bridge/attach のどこで opt-in を表現するかを決める。OfflineRenderSupport だけの flag にせず、live/scheduled transport を含む PCM delivery contract として定義する。
- stream frame coordinate の owner を決める。`PluginNode` の engine-frame start を authoritative metadata として endpoint へ渡すか、endpoint が contiguous valid input stream を構成するかを決裁する。
- positive scope の対象外（negative split/head-clamp legacy、unrepresentable block、fallback outcome）を明確化する。

### wire/shm/data plane

- absolute stream frame、ring offset、placement metadata、generation/cutoff のどれを `BlockIn`/shm header/completion metadata に入れるかを決める。
- wire version を `14` 以降へ上げるか、capability bit と payload version をどう組み合わせるかを wire policy に従って決める。既存 wire compatibility を壊さない移行順序を定義する。
- frame-indexed input/output ring、reader staging copy、RT output copy、overwrite safety、late completion invalidation を実装する。
- metadata ring capacityと split-density budget を bounded にし、budget exhaustion を `SubmitDropped` 等の provenance 付き fallback へ写像する。
- strict ordering、NoAlloc、NoBlock、bounded copy を unit/property/RT evidence で維持する。

### bridge/render/PDC

- `PluginNode` は引き続き exact physical split と `ProcessOutcomeReport` provenance を所有する。PCM placement invariant を bridge 側で再計算して二重化しない。
- render の fixed `total_latency` subtract は、positive scope で frame-indexed fixed latency が成立することを前提に維持できるか検証する。必要なら scope 外で fixed PDC を使わない gate を設ける。
- live graph latency publication と offline render PDC が同じ `L` を参照することを確認する。

### attestation/spec/test-spec

- rf1071 baseline scope を変更せず、新しい positive scope/version を追加する。
- `callback_chunk_128_probe` の negative assertion を baseline scope の非保証として保存し、新 positive scope との関係を明記する。
- positive scope の support matrix、fallback/unsupported 判定、attestation fields、consumer migration rule を spec/test-spec 化する。

## 採用時の検証計画

本 slice では実行しない。implementation slice の最低検証案を示す。

### real ABI oracle（live/scheduled transport）

VST3/CLAP の real ABI oracle で、少なくとも次を fresh setup・反復 post-seek click で検証する。

| case | oracle |
| --- | --- |
| W128/B1 | physical split `1+127` が `Observed` production outcome で確認でき、click が window head でなく independent expected position に出る |
| W128/B127 | physical split `127+1` が確認でき、click が次 window head へ snap しない |
| W100/B1 / W100/B99 | window size が activation `max_frames` と異なる場合でも independent expected position を保持する |
| W256/B1 / W256/B255 | より大きい window でも同じ法則が成立する |
| W128/B100 | mid split positive control が従来どおり exact である |

共通条件は次のとおりである。

- warmup `Substituted(LatencyWarmup)` を oracle から除外する。
- `Observed` production `ProcessOutcomeReport` のみを split evidence に使う。
- `SubmitDropped`、fallback、pass-through、result failure、outcome loss、receipt lossが zero であることを確認する。非 zero の runは positive Pass にしない。
- click oracle は host/runner 側の自己申告ではなく、independent click law に基づく外部 oracle とする。
- VST3/CLAP 両形式で実行し、片方の Pass をもう片方の Pass にしない。

### offline render oracle

- fixed callback chunk = activated `max_frames` の baseline bit-exact oracleを維持する。
- sub-`max_frames` callback chunk probe を positive scope で実行し、fixed `total_latency` subtract と frame-indexed output placementが一致することを検証する。
- baseline scopeでは旧 negative assertionが変わっていないことを確認し、non-invariantを silent Passへ転用しない。

### RT/negative/formal verification

- RT callback 内で allocation、blocking lock、shm access、unbounded scanがないことを検証する。
- sustained tiny blocks、alternating `1/(M-1)`、budget exhaustion、child stall、late completion、ring wraparound、submit channel full、reader lagの negative casesで、RT callerが block せず defined fallbackになることを検証する。
- completion ordering、ring reuse、generation/cutoff、sequence monotonicityに対する model/property testまたは同等の Formal Verificationを実施する。
- live graph PDC と offline render PDCの両方で同じ insertion timingになることを検証する。

## consumer 影響と残件

- synvelis: tiny-edge cells は現時点で Unsupported のままである。positive scope採用後も、ruviform merge/pin 更新と real ABI oracle 合格後に別 slice で再検証する。unsupported cell を勝手に positive 化しない。
- audio-lens: 既存 contract を変えない案 Cでは直接影響を最小化できる。positive scopeを利用する場合は latency/precision/RT evidence が必要である。
- cross-consumer: ruviform#281 は hard blocker ではないが、latency/copy model を変更する implementation slice では cross-consumer precision/RT evidence と整合させる必要がある。特に PCM precision、RT非干渉、independent consumer oracleを #281/#294 系の証拠モデルへ接続する。
- ruviform#318: audio-rate/sample-accurate control delivery は本 Issue 本体ではないが、frame-indexed delivery coordinate を導入する場合、将来の sample-accurate contract と coordinate ownershipが衝突しないよう残件として確認する。
- docs index: 本 sliceでは `docs/**/README.md` を編集しない。文書追加による index 未同期は Coordinator が統合時に整備する。

## 結論

現行制限は、exact splitを作る scheduler/bridge と、block-count horizon/current-window copy に依存する L1 PCM delivery/copy model の境界にある。fixed frame latencyを保つ frame-indexed modelは root causeを解消できるが、製品契約と RT/data plane の広い変更である。したがって本書は、既定 contractを壊さずに opt-in/versioned scope として導入する案 Cを推奨する。

最終採否、scope粒度、resource budget、attestation versioning、将来の既定化は owner/ユーザー決裁が必要である。決裁前に実装へ進まない。
