---
id: "EVIDENCE-Rf1118CloseoutReassessment01"
type: "evidence"
status: "proposed"
title: "rf#1118 closeout evidence reassessment"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  references:
    - "evidence/rf1118/closeout-evaluation.md"
    - "evidence/rf1118/input-chunk-attribution.md"
    - "evidence/rf1118/input-callback-timestamp-fix.md"
    - "evidence/rf1118/input-live-attribution.md"
    - "evidence/rf1118/upstream-sysvad-comparison.md"
    - "docs/specs/rf1118-closeout-reassessment.md"
    - "docs/designs/rf1118-closeout-reassessment.md"
    - "docs/test-specs/rf1118-closeout-reassessment.md"
metadata:
  issue: 1118
  evaluation-kind: closeout-evidence-reassessment
---

# rf#1118 closeout evidence reassessment

## 1. 目的と境界

本 evidence は Issue #1118 の closeout 判定材料を再評価した記録である。PR #1145 の初回 evaluation 後に merge された PR #1147/#1149/#1151/#1155/#1157/#1158/#1160/#1161 と、provisioned run `47139955001`、Full CI run `47067357308`、consumer-verify run `47084911327` を照合した。新しい EXT-L3 run、upstream driver build、consumer test、production 修正は行っていない。Issue close も行わない。

verdict は POLICIES.md の語彙を使う。`Pass` は必要な evidence が取得済みであること、`NotRun` は必要な検証を実行していないこと、`Deferred` は明示的な後続扱い、`Unsupported` は現行観測手段では技術的に成立しないことを意味する。`Partial` は正式 verdict にしない。

## 2. 照合した一次 evidence

| evidence | run / PR | SHA / artifact | 役割 |
| --- | --- | --- | --- |
| 初回 closeout evaluation | PR #1145 | merge `22784ac0c5e7c87f14fb957e7a3d0d6eafba16b6` | 再評価の基準となる verdict と blocking items |
| output callback fix | PR #1143 | merge `68d89b6a9278003658c12850b59a25dabbd99424` | split output chunk が backend invocation instant を共有する修正 |
| output EXT-L3 連続 2 run | runs `47023326737` / `47024616213` | SHA `68d89b6a` | rf1034 baseline/roundtrip output raw/effective/playback regressions 0 |
| input chunk attribution | PR #1147 | merge `f3885ff19fabe812b40656de219294bf079da13d` | input split chunk の deterministic measured attribution |
| input callback fix | PR #1149 | merge `e207e245ad9250b5563d62a3b9f12efb6f186bf0` | split input chunk が backend invocation instant を共有する修正 |
| input live attribution | PR #1151 | merge `037ecff7e4a9e111824f857048e2dbf5d0acfb84` | input timestamp event/artifact 観測と no-position integration fixture |
| input EXT-L3 連続 2 run | runs `47046795838` / `47050204797` | SHA `7937f6962e29c20724fcfa288d081b6cf7d12d1d`、artifact zip SHA256 `269dbd293b9b71c4775c3af9519728627b587af2304327ecd30b2bdba12fcf5c` / `6acc3aba0c50a49be7e4d4ac93cdacbb6ebb062f6cdfdda9ea6b48a3a3e0f524` | input/output roundtrip attribution と fault case 状態 |
| upstream comparison lane | PR #1155/#1157/#1158/#1160/#1161 | merge `9a96500573b49cb1e300b0be3cf71ccf3f505094` | upstream SysVAD source build/sign/install/endpoint selection/probe の修復 |
| upstream comparison run | run `47139955001` | artifact `15743367902`、zip SHA256 `b2993df50f8e49374ae5df27e4c04270bbf0ca9e37b8f5e96f5bb437abbe3b1e` | RVF/upstream CPAL bounded 3 case artifact acquisition |
| manual Full CI | run `47067357308` | SHA `f9985c4c28e57a499ebee5151b73ed1705ba24fc`、ci-summary artifact `15701740296` | 3OS OS-L1/RT/MSRV lane の pass 証拠 |
| consumer verify | run `47084911327` | SHA `f9985c4c`、AudioLens artifact `15709995277` zip SHA256 `0b770c6d05846351aec0d5ba834a360c59b879efc7f02b5fbed20ebb5df38c78`、Synvelis attempt 2 artifact `15718610521` zip SHA256 `6148a69871c6f7392f9e83e498e16c56649762ef40938cd9463d9abd4b16ee8a` | consumer tuple と deterministic OS-L1/oracle evidence |

`f9985c4c` は `68d89b6a`、`e207e245`、`037ecff7`、`7937f696` を ancestor に持つ。`f9985c4c..9a965005` の `crates/`、`drivers/`、`vendor/`、`Cargo.toml`、`Cargo.lock` 差分は 0 件だった。同 range の差分は upstream SysVAD comparison の docs/evidence と `tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1` に限られ、production implementation 差分ではない。この事実は production implementation が変わっていないことを示すが、target SHA に対する CI 実行そのものの代替にはしない。

## 3. upstream SysVAD comparison run `47139955001`

### 3.1 acquisition verdict

run `47139955001` は workflow `upstream-sysvad-comparison`、merge SHA `9a96500573b49cb1e300b0be3cf71ccf3f505094`、conclusion `success` だった。upstream SysVAD は pinned source `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`、WIL submodule `3c00e7f1d8cf9930bbb8e5be3ef0df65c84e8928` から source build され、external prebuilt binary は使われていない。endpoint readiness は `Speakers (Virtual Audio Device (WDM) - Tablet Sample)` を一意に選択し、broad fallback は発生しなかった。cleanup problems は空だった。

`rvf-upstream-comparison.json` の status は `Pass` だが、schema 自体が明記するとおり、この `Pass` は RVF/upstream 両 leg の bounded artifact がそろったことだけを意味する。regression 不存在、driver defect、adapter defect、原因証明を意味しない。

### 3.2 bounded case の観測値

| case | leg | output callbacks | adapter callbacks | write windows | raw cb/playback regressions | adapter cb/playback regressions | position regressions | padding max | ordering violations |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| r01-control | RVF | 120 | 122 | 119/120 (99.2%) | 0/0 | 0/0 | 0/0/0 | 1056 | 0 |
| r01-control | upstream SysVAD | 120 | 122 | 120/120 (100.0%) | 0/0 | 0/0 | 0/0/0 | 576 | 0 |
| r03-post8_47ms | RVF | 118 | 122 | 118/118 (100.0%) | 0/0 | 0/0 | 0/0/0 | 576 | 0 |
| r03-post8_47ms | upstream SysVAD | 118 | 122 | 118/118 (100.0%) | 0/0 | 0/0 | 0/0/0 | 576 | 0 |
| r08-cpal-raw | RVF | 120 | 122 | 119/120 (99.2%) | 0/0 | 0/0 | 0/0/0 | 1056 | 0 |
| r08-cpal-raw | upstream SysVAD | 120 | 122 | 120/120 (100.0%) | 0/0 | 0/0 | 0/0/0 | 576 | 0 |

position regressions は stream/device/raw QPC の順に 0 である。trigger status は 3 case 両 leg とも `burst` で、complete adapter matches は観測された write window と一致した。

### 3.3 解釈 guard

この comparison は post-fix adapter を対象にしている。両 leg で regression が 0 なので、pre-fix backward jump を RVF driver と upstream SysVAD で対比する因果実験にはならない。仮に upstream で regression が出ても adapter 合成が driver-independent であることの追加確認にすぎず、出なくても RVF driver defect の証明にならない。実際には両 legとも 0 であり、対照差も観測されなかった。

比較 lane は CPAL render-only である。Native WASAPI upstream leg、input capture、MIDI、xrun/device-loss fault injection は取得していない。endpoint topology、format、share mode、period、notification 実装の完全一致も保証しない。RVF と upstream で padding max が異なる case（1056 vs 576）があり、timing shape の完全一致は主張できない。

したがって run `47139955001` は upstream comparison の大きな欠測を解消したが、Issue 受入条件 3 の strict な RVF/Upstream × CPAL/Native evidence を完成させたとは判定しない。CPAL cell は取得済み、Native upstream cell は `NotRun` である。

## 4. input path の再評価

| 項目 | 現時点 verdict | 根拠と残件 |
| --- | --- | --- |
| deterministic measured attribution | **Pass** | PR #1147 が backend raw `callback`/`capture`/`frame_position` 単調な fixture で consumer-visible `callback` の `-9,780,200ns` regression を固定した。 |
| production input callback fix | **Pass** | PR #1149 が split input chunk の `callback` を同一 backend invocation instant に揃え、`capture`/`frame_position` だけを進める契約へ修正した。deterministic regression test、TDD red、boundary evidence、canonical mise verification が残る。 |
| no-position integration fixture | **Pass** | PR #1151 が CPAL 型の capture/frame_position 非報告 backend で `None` を偽装しないことを fake backend から public stream 経由で固定した。 |
| live input attribution | **Pass** | runs `47046795838`/`47050204797` で input 329 callbacks / 157,920 frames、raw/effective regressions 0、capture/frame_position present 329/329、input errors/xruns/discontinuities/invalidated/backend errors 0。output 側も raw/effective/playback regressions 0。 |
| capture provenance 再分類 | **Deferred** | nonzero offset chunk の capture は adapter derived だが provenance label は入力された `Carried` を維持する。consumer の信頼判断に関係するが、output backward jump の close blocker にはしない。 |
| consumer final acceptance | **NotRun** | consumer-verify の deterministic tuple は `f9985c4c` で存在するが、close 対象 HEAD `9a965005` の tuple ではない。consumer 固有受入は別 Issue/対象 SHA evidence とする。 |

input path blocking item は、初回 evaluation 時点の「measured attribution なし・production 修正 Deferred」から大きく進んだ。少なくとも callback regression の同型問題については、attribution、修正、live attribution がそろった。残るのは provenance 契約の再設計であって、本 slice で close blocker に追加しない。

## 5. 3OS/consumer evidence の再評価

manual Full CI run `47067357308` は SHA `f9985c4c`、workflow_dispatch、conclusion `success` だった。ci-summary artifact は `verify`（Ubuntu/Windows/macOS の checkout SHA 証拠）、`verify-macos`、`l1-real-verify`（Ubuntu/Windows/macOS）、`rt-verify`、`msrv-verify`、UI/observability/io/compression/bench の各 laneを `Pass` と記録し、全 checkout SHA が `f9985c4c` だった。

consumer-verify run `47084911327` は SHA `f9985c4c`、workflow_dispatch、conclusion `success` だった。AudioLens resolved SHA `80e762724322f3d41969290650ba6df9de57830f` の status は pass で、18 pass / 0 fail / 1 not_run / 2 unsupported / 1 skipped、`rf628_oracle` と OBS oracle lanes が pass だった。Synvelis は attempt 1 で `test-full` failure を記録したが、attempt 2 resolved SHA `c626f757a7715e8f06eb6fdf078e838ede97d4f6` の status は pass で、19 pass / 0 fail / 2 not_run / 3 unsupported / 1 skipped、`test-rt`、`rf628_oracle`、`rf628_oracle_rt_alloc` が pass だった。

これらは `f9985c4c` に対する独立 evidence である。しかし close 対象 HEAD `9a965005` に対する Full CI run と consumer tuple は存在しない。target-SHA 原則を緩めないため、受入条件 8 全体は `NotRun` とする。consumer artifact 内の GUI real-window、native plugin dock、macOS/実 OS、consumer-side headless の `not_run`/`unsupported` は consumer 固有受入の外部 gate であり、rf#1118 の timestamp 修正の直接否定ではない。

## 6. xrun/device-loss の再評価

run `47046795838`/`47050204797` の fault case は両 run とも同じ結果だった。

| case | result | observed/detail |
| --- | --- | --- |
| permission_denial_audio | Pass | consent deny を exact に観測し、restore 後 re-open/callbacks を確認 |
| midi_device_loss_observation | Pass | remove/recreate 中に MIDI loopback disappearance を観測 |
| xrun_probe | Unsupported | bounded starvation で xrun 0、typed xrun observation は現行 adapter contract では成立せず |
| device_loss_audio | Unsupported | typed invalidation が surface せず、recovery observation は no input devices |

rf#1009 xrun positive overflow oracle は `capture-overflow-drop-input` で result `Fail`、detail `positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero` だった。negative case `capture-content-gap-input-negative` は Pass であり、harness problem は 0 だった。この Fail は製品 regression 証明ではなく、positive oracle を成立させる注入/観測ができていないことを示す。受入条件 7 の xrun/fault 子証拠は依然 `Unsupported` である。

## 7. Issue #1118 受入条件の照合表

要求状態は Issue 本文のまま全件 `Required` とみなす。verdict は証拠の実行結果であり、受入条件の緩和ではない。

| # | 受入条件の要約 | verdict | 最新の根拠と残件 |
| --- | --- | --- | --- |
| 1 | 旧 5 run と最新 baseline 再集計、R01〜R04/R08 の追加入力、反証/残差を evidence 化 | **Pass** | 初回 evaluation の evidence が成立し、後続 PR もこの判定を覆す artifact を追加していない。自然発生条件の完全な決定論的再現は未確立だが、その限界は受入条件どおり記録済み。 |
| 2 | Native/CPAL raw diagnostics、timestamp/padding/supply/API status/callback/playback の追跡可能性、IAudioClock2、driver/ETW 観測の有無明記 | **Pass** | Native probe、CPAL raw probe、IAudioClock2 availability、driver/ETW limitation が evidence 化済み。upstream comparison の CPAL artifact でも同じ語彙の summary/event series を取得。 |
| 3 | 固定条件の RVF/Upstream SysVAD × CPAL/Native WASAPI 比較 evidence。不能なら NotRun/理由/代替切り分け | **NotRun** | run `47139955001` で RVF/upstream CPAL bounded 3 case artifact は取得済み。しかし Native WASAPI upstream leg は未取得であり、post-fix runの zero regression は pre-fix causal experiment ではない。strict な CPAL/Native 比較 evidence は未完成。 |
| 4 | 自然発生 mid-stream regression の再現条件、試行母数、観測時間、誘導探索結果を記録。決定的再現不可なら限界明示。非再現を原因/修正証明に使わない | **Pass** | mechanism level の発火条件、bounded case、失敗 injection 分類、自然発生未確立の限界が記録済み。後続 run も非再現を単独証拠にはしていない。 |
| 5 | 同一 regression event correlation で最初に backward jump する layer を特定し、cause/propagated effect/trigger candidate を区別 | **Pass** | pre-fix output event は raw layers 単調・adapter callback 逆行で adapter mapping が cause。input でも deterministic fixture が同型の first broken layer を示した。 |
| 6 | 修正後、固定再現条件/同等観測で rf1034 baseline 複数連続 run effective regressions 0。事前基準、raw/startup grace/before-after を含め、非再現だけにしない | **Pass** | output fix 後の runs `47023326737`/`47024616213` と input live 後の runs `47046795838`/`47050204797` で baseline/roundtrip effective regressions 0。deterministic contract test と raw observation を併記済み。 |
| 7 | 修正が timestamp 隠蔽でないことを raw observation、原因 Property regression test、Windows EXT-L3 で示し、roundtrip/format/PCM/lifecycle/xrun/fault 非回帰を範囲に応じ検証 | **Unsupported** | raw observation、deterministic contract test、Windows EXT-L3、roundtrip/format/PCM/lifecycle の bounded passはある。しかし `xrun_probe` と `device_loss_audio` は Unsupported、rf#1009 positive oracle は typed xrun を観測できず、xrun/fault 子証拠を Pass にできない。 |
| 8 | 共通実装を canonical mise 検証・必要な 3OS OS-L1 で確認し、consumer 影響を個別評価。consumer 受入は別 evidence と分離 | **NotRun** | output/input fix の canonical mise 検証、`f9985c4c` の 3OS Full CI success、`f9985c4c` の consumer tuple successはある。ただし close 対象 HEAD `9a965005` に対する Full CI/consumer tuple は未取得であり、target-SHA evidence は NotRun。consumer 固有の GUI/plugin/macOS gates は別 evidence に分離する。 |

## 8. PR #1145 時点 blocking item の解消状況

| blocking item | 再評価 verdict | 解消状況 |
| --- | --- | --- |
| upstream comparison | **NotRun** | CPAL bounded comparison artifact は取得済み。Native upstream leg と strict matrix は未取得。artifact acquisition Pass を受入 Pass に読み替えない。 |
| input path | **Pass（callback regression 範囲）/ Deferred（provenance）** | deterministic attribution、production fix、no-position fixture、live attribution がそろった。capture provenance 再分類は後続。 |
| 3OS/consumer | **NotRun** | `f9985c4c` では Full CI/consumer tuple が成功。close 対象 HEAD `9a965005` では未取得。 |
| xrun/device-loss | **Unsupported** | typed xrun/device-loss observation は現行手段で成立していない。positive oracle failure を製品 regression と混同しない。 |

## 9. strict close 可否と blocking rows

### 結論

現時点でも **strict close 不可** と評価する。output/input の adapter timestamp 原因は修正され、upstream CPAL comparison artifact、input live attribution、`f9985c4c` の 3OS/consumer evidence までそろった。それでも受入条件 3 の Native comparison、受入条件 7 の xrun/device-loss、受入条件 8 の close 対象 SHA evidence が残る。

### 最小 blocking rows

| row | 対象 | verdict | 種別 / owner | close に必要な作業 |
| --- | --- | --- | --- | --- |
| B-01 | upstream SysVAD Native WASAPI comparison leg | **NotRun** | ruviform 内で閉じられる provisioned lane / Coordinator | Native WASAPI upstream leg を追加するか、Issue 上で alternative evidence を受け入れる明示判断を行う。黙って緩和しない。 |
| B-02 | xrun/device-loss fault observation | **Unsupported** | ruviform 内で閉じられる EXT-L3/fault lane / rf#1009 owner | typed xrun/device-loss を観測できる injection/adapter contract を作り、positive oracle を成立させる。 |
| B-03 | close 対象 HEAD `9a965005` の 3OS OS-L1 Full CI | **NotRun** | 外部 CI gate / Coordinator | 対象 SHA で manual Full CI または Daily Full CI を実行し、ci-summary と checkout SHA evidenceを確認する。 |
| B-04 | close 対象 HEAD `9a965005` の consumer tuple evidence | **NotRun** | consumer/external gate / Coordinator + AudioLens/Synvelis owner | consumer-verify を対象 SHA で実行し、AudioLens/Synvelis tuple、oracle、not_run/unsupported lanes を個別判定する。 |

`f9985c4c..9a965005` に production code 差分がないため B-03/B-04 の技術リスクは低いが、未実行を Pass にしない。B-01/B-02 は ruviform repository 内の lane/test 改善で閉じられる。B-03/B-04 は CI/consumer gate の実行を必要とする。

## 10. close blocker にしない残件

| 項目 | verdict | 扱い |
| --- | --- | --- |
| input capture provenance 再分類 | **Deferred** | adapter derived capture が `Carried` に見える契約上の緊張。consumer 影響を含む後続設計件。output backward jump の close blocker にはしない。 |
| R05 driver-position jump / R06 callback pacing の trigger epidemiology | **Deferred** | adapter cause 確定後は close-blocking ではない。upstream comparison は trigger 研究価値を残す。 |
| endpoint topology/format/share mode の完全一致 | **Deferred** | upstream SysVAD sample topology 依存。完全一致は保証しない limitation として残す。 |
| consumer GUI real-window/native plugin/macOS/consumer-side headless lanes | **NotRun/Unsupported** | consumer 固有受入の外部 gate。rf#1118 timestamp 修正の直接否定ではない。 |

## 11. 本 audit で行わなかったこと

- production code、driver、CPAL/vendor、workflow、consumer repository の変更: 行わない
- 追加 EXT-L3 run / upstream SysVAD build / consumer test: NotRun
- docs index 更新: NotRun（Coordinator が統合時に整備）
- Issue close: NotRun（Coordinator 判断）
