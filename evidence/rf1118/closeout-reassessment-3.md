---
id: "EVIDENCE-Rf1118CloseoutReassessment03"
type: "evidence"
status: "proposed"
title: "rf#1118 closeout 再評価 3 の最終証跡"
created: "2026-12-05"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  references:
    - "evidence/rf1118/closeout-reassessment-2.md"
    - "evidence/rf1118/closeout-reassessment-3-artifact-audit.json"
    - "evidence/rf1186/positive-xrun-injection.md"
    - "evidence/rf1191/device-loss-invalidation.md"
    - "docs/specs/rf1118-closeout-reassessment-3.md"
    - "docs/test-specs/rf1118-closeout-reassessment-3.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 3 の最終証跡

**推薦は `recommend close` である。** ただしこの推薦は、positive overflow injection と open-stream typed invalidation を Pass に読み替えるものではない。両者は evidence-backed な正式 Unsupported であり、closeout 上の accepted disposition として製品 capability の Pass と分けて扱う。Issue を close するかどうかの最終判断と close 操作は Coordinator の責務である。

2026-12-05 時点の基準は `origin/main` の `543dced72218c93df510896a618024fe4eb80748`（PR #1196）。production integration target は Consumer pin revision lineage の `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` とし、`8ed7cd7d..543dced7` で `crates/` diff がゼロであることを独立に確認した。機械可読な照合抽出は [closeout-reassessment-3-artifact-audit.json](closeout-reassessment-3-artifact-audit.json) に記録した。以下の verdict は [POLICIES.md](../../POLICIES.md) の要求状態と実行結果の区別に従う。

## 監査の範囲と方法

この slice は evidence/bookkeeping のみである。production code、driver、tools、workflow、consumer repository、Issue 状態は変更していない。追加 EXT-L3、upstream driver build、consumer 実行、workflow dispatch は行っていない。

実施した照合は次の 4 系統である。

1. Issue #1118 本文の 8 受入条件と [closeout-reassessment-2.md](closeout-reassessment-2.md) の全 B-row を現行 evidence chain へ照合した。
2. rf#1186、rf#1191、consumer-verify run [47486605668](https://github.com/scarecrow173/ruviform/actions/runs/47486605668) の artifact を一時 directory に download し、tuple、lane、case JSON、fault JSON を直接読んだ。
3. close target SHA chain を `git` と `gh api` で独立に確認した。
4. Actions run ID、head SHA、conclusion、artifact ID を API 照会し、run の success と個別 lane/case verdict を分けた。

## Issue 本文の受入条件に対する final audit matrix

要求状態は Issue 本文のまま全件 Required とみなす。`Pass / Unsupported` の併記は capability を繰り上げた合成 Pass ではなく、実行可能 lane の Pass と formal Unsupported lane を分けた記録である。

| # | 受入条件の要約 | final verdict | 根拠と残る限界 |
| --- | --- | --- | --- |
| 1 | 旧 5 run の再集計、最新 baseline の独立評価、R01〜R04/R08 の trigger/非 burst/残差/反証、有限予算 | **Pass** | 旧ログ照合、再集計コード、最新 baseline 照合、14 case の有限探索が残る。自然発生の決定的誘発条件は未確立だが、未確立であることが evidence に明示されている。[old-run-correlation](adapter-chunk-attribution/old-run-correlation.md)・[再集計コード](analyze_adapter_chunk_attribution.py)・[run46988650530-correlation](adapter-chunk-attribution/run46988650530-correlation.md)・[native-wasapi-scheduling-probe](native-wasapi-scheduling-probe.md) |
| 2 | Native/CPAL raw diagnostics、position/QPC/padding/supply/API status/callback/playback、IAudioClock2、driver/ETW の有無 | **Pass** | Native と CPAL の raw 診断があり、比較 12 行で IAudioClock2 は available。CPAL 固有値を Native へ投影しない、順次 API 呼出の同時性非保証、driver/ETW の欠測を正常扱いしない旨が記録されている。[cpal-wasapi-raw-probe](cpal-wasapi-raw-probe.md)・[比較 JSON](upstream-sysvad-comparison/run47203600510-audio-comparison.json) |
| 3 | 固定条件の RVF/Upstream SysVAD × CPAL/Native WASAPI 比較。比較不能と欠測は正直に記録 | **Pass（比較証跡）** | R01/R03/R08 × RVF/upstream × CPAL/Native の 12/12 leg を取得済み。比較 run の同一異常 event を原因帰属へ使っていない。原因帰属には条件 5 の pre-fix 同一 event を使う。[upstream-sysvad-comparison](upstream-sysvad-comparison.md) |
| 4 | 自然発生の再現条件、母数、観測時間、誘発探索、限界 | **Pass（記録要件）** | 旧 roundtrip 5 run 中 1 run、正式 baseline 2 run 中 1 run の自然発生、実行条件差、未誘発、非再現の限界が記録済み。非再現だけを原因確定や修正根拠にしていない。[closeout-evaluation](closeout-evaluation.md)・[native-wasapi-scheduling-probe](native-wasapi-scheduling-probe.md) |
| 5 | 同一 regression event で最初に逆行する層、原因と伝播/誘発の分離 | **Pass（観測した adapter 回帰）** | pre-fix run `46988650530` の R01/R03 で CPAL callback/playback、raw QPC、stream/device position は単調、adapter callback のみ逆行。backend callback 分割時に chunk offset を invocation instant へ加算した adapter mapping が原因、大きな write window は誘発条件、Consumer に見える逆行は伝播結果。旧自然発生 4 event は write window 欠測のため pattern correlation にとどまる。[adapter-chunk-attribution](adapter-chunk-attribution.md) |
| 6 | 修正後の固定条件・同等観測で rf1034 baseline が複数連続 run effective regressions 0 | **Pass（固定 SHA の実測）** | output 修正後 `68d89b6a` の 2 run、input 診断後 `7937f696` の 2 run で baseline/roundtrip の raw/effective regressions 0。成功基準、raw regression、startup grace、前後比較を併記済み。[output-callback-timestamp-fix](output-callback-timestamp-fix.md)・[closeout-evaluation](closeout-evaluation.md)・[input-live-attribution](input-live-attribution.md) |
| 7 | timestamp 隠蔽でないことの raw/property/Windows EXT-L3 証拠、roundtrip・format/PCM・lifecycle・xrun/fault 非回帰 | **Pass（実行可能な非回帰 lane）+ Unsupported（2 つの formal contract limit）** | raw observation、原因 property test、Windows EXT-L3、render/capture round-trip、format/PCM、lifecycle、permission、negative injection、bounded stall xrun、MIDI disappearance/reappearance、manual clean reopen、cleanup は実測範囲で Pass。positive overflow injection は non-notification shared-mode capture の公開契約上の限界で正式 Unsupported。open-stream typed invalidation は root-enumerated virtual endpoint architecture における driver/OS removal semantic の限界で正式 Unsupported。どちらも Pass へ繰り上げないが、rf#1186/rf#1191 で evidence-backed accepted disposition として close 済み。[rf#1186 evidence](../rf1186/positive-xrun-injection.md)・[rf#1191 evidence](../rf1191/device-loss-invalidation.md) |
| 8 | 共通実装の canonical mise、3OS OS-L1、AudioLens/Synvelis 影響の個別評価、Consumer 固有受入の分離 | **Pass（pin revision lineage）+ NotRun（merge exact-SHA CI residual）** | `8ed7cd7d` の ci run [47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457) は verdict pass、17/17 job Pass、22/22 checkout SHA Pass。consumer-verify run 47486605668 は RF `8ed7cd7d` を固定して両 Consumer tuple shaMatch true。`8ed7cd7d..543dced7` の `crates/` diff はゼロ。merge commit `543dced7` exact-SHA Actions run は 0 件で NotRun。これは Daily-CI tracked residual であり、zero-crates-diff chain がない場合の代替 Pass にはしない。 |

## B-row の最終 disposition

| row | 前回判定 | final disposition | 根拠 |
| --- | --- | --- | --- |
| B-02a rf1009 positive drop injection | Unsupported / 製品 oracle NotRun | **Resolved as formal Unsupported。blocking ではない** | rf#1186 は CLOSED/COMPLETED。run [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202)、artifact id `15904860223`、対象 SHA `9c9860f28c66af0930035c3f421607c2116d3731`。positive case verdict は Unsupported、trigger `blocked-by-non-notification-allocation`、typed xrun/discontinuity/forward gap 0。negative injection と bounded stall xrun は Pass。製品 oracle Pass ではない。 |
| B-02b open-stream audio invalidation | Unsupported | **Resolved as formal Unsupported。blocking ではない** | rf#1191 は CLOSED/COMPLETED。run [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810)、artifact id `15924584135`、probe SHA `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce`。eject precheck は `CR_REMOVE_VETOED`/`PNP_VetoDevice`、実 stimulus `remove-recreate` は成立。original live stream は invalidated 0、control error 0、nonzero HRESULT 0、endpoint active のまま close。adapter mapping defect evidence はない。 |
| B-02c audio endpoint recovery | Unsupported | **Resolved as Pass（bounded manual recovery capability）** | 同一 run で removal wait `gate_satisfied`、recreate success、endpoint re-enumeration、manual clean open/start/stop、callbacks=38。manual reopen を既存 stream の自動復旧や透過的 recovery の Pass に読み替えない。 |
| B-03 close target 3OS OS-L1 | NotRun | **Resolved at pin revision。merge exact-SHA CI は residual NotRun** | `8ed7cd7d` の ci run 47470270457 は success。ci-summary artifact id `15911811543` は verdict pass、17/17 job Pass、22/22 checkout Pass、全 checkout SHA `8ed7cd7d`。daily-ci run [47470243703](https://github.com/scarecrow173/ruviform/actions/runs/47470243703) は success で ci run 47470270457 を dispatch 確認。`543dced7` exact-SHA run は 0 件。zero-crates-diff chain により production Rust behavior evidence は pin revision lineage で追跡する。 |
| B-04a AudioLens | NotRun | **Resolved for rf#1118 impact assessment。Consumer 固有 lane は分離** | consumer-verify run 47486605668 success、artifact id `15919061459`。tuple: RF `8ed7cd7d`、AudioLens `7e1203765bd9b2f89760f824176c960dc010795d`、shaMatch true。22 lane中 18 pass、1 not_run、2 unsupported、1 skipped。rf628 oracle、OBS logging/non-interference、UI headless、GUI fake-driver contract は pass。`gui-consumer-side` NotRun、`gui-real-window` と `macos-os` Unsupported は Consumer/別 OS gate として残る。 |
| B-04b Synvelis | NotRun | **Resolved for rf#1118 impact assessment。Consumer 固有 lane は分離** | consumer-verify run 47486605668 success、artifact id `15919555420`。tuple: RF `8ed7cd7d`、Synvelis `64116fc51fb1c9dd386b20c26db961ab2792b5ab`、shaMatch true。25 lane中 20 pass、1 not_run、3 unsupported、1 skipped。rf628 oracle、rf628 RT-alloc、test-rt、OBS logging/non-interference、UI headless/build、GUI fake-driver contract は pass。`gui-consumer-side` NotRun、`gui-real-window`/`plugin-native-dock`/`macos-os` Unsupported は Consumer/別 OS gate として残る。 |

## close target SHA chain の独立検証

### Git chain

| 確認 | コマンド | exit | 結果 |
| --- | --- | --- | --- |
| pin が merge commit の ancestor | `git merge-base --is-ancestor 8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677 543dced72218c93df510896a618024fe4eb80748` | 0 | 成立 |
| `crates/` diff | `git diff --name-only 8ed7cd7d..543dced7 -- crates/` | 0 | 出力なし。`crates/` diff はゼロ |
| 全 diff | `git diff --name-status 8ed7cd7d..543dced7` | 0 | 82 ファイル |
| commit 一覧 | `git log --oneline --reverse 8ed7cd7d..543dced7` | 0 | `46d2d1a6` consumer-verify wiring、`4ae20a36`/`ba59dbee` docs、`16844674` legacy browser/showcase 削除と CI/mise 契約更新、`543dced7` rf#1191 measurement surface |

non-`crates/` 82 ファイルの実際の分類は次のとおりである。Coordinator shorthand の括弧内だけではなく、`ci/`、`ui/`、`mise.toml` も存在する。

| 分類 | 件数 | 内容 |
| --- | ---: | --- |
| `.github/workflows/` | 3 | `ci.yml`、`consumer-verify.yml`、`virtual-audio-driver-probe.yml` |
| `ci/` | 2 | consumer-verify と daily-ci の workflow contract test |
| `docs/` | 10 | ADR/spec/design/test-spec/discovery。`docs/adr/README.md` の index 更新を含む |
| `drivers/` | 1 | rf#1191 measurement driver capability |
| `evidence/` | 7 | rf1171/rf1191/rf281/rf465 evidence |
| `mise.toml` | 1 | task/CI wiring |
| `tools/` | 3 | testsigned driver と virtual-audio-driver harness |
| `ui/` | 55 | legacy browser-test/showcase 基盤の削除 |

全ファイル名と status は [closeout-reassessment-3-artifact-audit.json](closeout-reassessment-3-artifact-audit.json) の `git_close_target_chain.all_diff_name_status` に記録した。`crates/` diff がゼロであることは production Rust implementation behavior を pin revision lineage で追跡できる根拠である。ただし `drivers/rvf-virtual-audio/common.cpp` は test-signed measurement driver の OS-visible semantic であり、production Rust semantic ではないため rf#1191 の fresh EXT-L3 evidence で個別に扱う。

### Actions chain

| SHA | API 照会結果 | 解釈 |
| --- | --- | --- |
| `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | `total_count=2`。ci run [47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457) は workflow_dispatch/success。daily-ci run [47470243703](https://github.com/scarecrow173/ruviform/actions/runs/47470243703) は schedule/success | pin revision exact-SHA evidence あり |
| `543dced72218c93df510896a618024fe4eb80748` | `total_count=0` | exact-SHA CI は NotRun。Pass に読み替えない。Daily CI が後続 main SHA を追跡する residual interpretation とする |

ci-summary artifact `15911811543` では `expectedSha`、workflow SHA、全 checkout SHA が `8ed7cd7d` に一致し、verdict pass、17/17 job Pass、22/22 checkout Pass だった。対象には Ubuntu/Windows/macOS の `verify`/`verify-macos`、RT contract の `rt-verify`、MSRV、L1 real、UI、observability、compression、io-structured の feature matrix job が含まれる。job green だけを個別 case Pass とみなさず、ci-summary の fail-closed verdict と checkout SHA 一致を根拠に使う。

## rf#1186 の転記

Issue #1186 は CLOSED/COMPLETED。close comment は PR #1192（merge `37db419213ef09027e7cde442eb89c11fdc9be37`）を根拠に、positive `capture-overflow-drop-input` を non-notification shared-mode capture の公開契約上の限界として formal Unsupported に分類したことを示す。

fresh EXT-L3 run [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202) は head SHA `9c9860f28c66af0930035c3f421607c2116d3731`、conclusion success。artifact `virtual-audio-driver-probe-windows-2025-attempt-1` id `15904860223` を download して照合した。

- positive case: verdict `Unsupported`、detail `unsupported-positive-overflow-non-notification-allocation;original=positive-oracle-not-met:...`、trigger `blocked-by-non-notification-allocation`、typed xrun 0、clock discontinuity 0、forward gap 0、backend errors 0、callbacks in=299/out=302。
- driver diagnostic: target allocation `allocate-audio-buffer-non-notification`、notification_count 0、notification_interval_ms 0、status `0x00000000`。
- negative case: verdict `Pass`、sample_gap_detected true、typed xrun/discontinuity/forward gap 0。
- probe SHA から merge commit までの measurement surface diff（`drivers`、`tools`、`crates`、`.github`、`mise.toml`、Cargo 系）はゼロ。merge は squash 型の単一 parent commit で、probe branch head が ancestor ではないため、ancestor ではなく diff で chain を確認した。

formal Unsupported は accepted disposition として記録するが、positive end-to-end injection capability の Pass ではない。自然な shared-mode capture overrun が OS から forward device-position gap または `DATA_DISCONTINUITY` として surface するかは残リスクである。

## rf#1191 の転記

Issue #1191 は CLOSED/COMPLETED。close comment は PR #1196（merge `543dced72218c93df510896a618024fe4eb80748`）を根拠に、open-stream typed invalidation を evidence-backed formal Unsupported、recovery capability を Pass と分類したことを示す。

fresh EXT-L3 run [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810) は head SHA `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce`、conclusion success。artifact id `15924584135` を download して照合した。

- eject precheck: `configret=23`（`CR_REMOVE_VETOED`）、`veto_type=6`（`PNP_VetoDevice`）。
- 実 stimulus: `remove-recreate`。removal wait `gate_satisfied`、22 polls、lifecycle satisfied、weak terminal observed、recovery_allowed true。
- original live stream: invalidated 0、control error kind 0、discontinuities 0、endpoint active のまま close。capture stream の `GetNextPacketSize`/`GetBuffer`/`ReleaseBuffer` は成功し、nonzero HRESULT 0。
- recovery: recreate success、endpoint re-enumeration、manual clean open/start/stop、capture callbacks=38。
- fault lanes: permission Pass、bounded stall xrun Pass、negative injection Pass、MIDI disappearance/reappearance Pass、PCM render→capture round-trip Pass、cleanup Pass。
- positive overflow: rf#1186 と同じ formal Unsupported。
- probe SHA から merge commit までの measurement surface diff（`drivers/rvf-virtual-audio`、`tools/testsigned-driver`、`tools/virtual-audio-driver`、`crates`、`.github/workflows/virtual-audio-driver-probe.yml`）はゼロ。merge は squash 型の単一 parent commit で、probe branch head が ancestor ではないため、ancestor ではなく diff で chain を確認した。

open-stream typed invalidation の正式 Unsupported と recreation/manual clean reopen の Pass は別 capability である。manual reopen を自動復旧や透過的 recovery に昇格しない。

## consumer-verify run 47486605668 の転記

workflow `consumer-verify`、workflow_dispatch、head SHA `46d2d1a646c73548bc8d131032f49d00cabd91b7`、conclusion success。artifact 取得そのものは製品受入 Pass ではない。以下は artifact 内 tuple と lane coverage である。

| Consumer | artifact | tuple | coverage | rf#1118 impact assessment で使う lane | 残る Consumer/別 OS lane |
| --- | --- | --- | --- | --- | --- |
| AudioLens | `consumer-evidence-audiolens-attempt-1` id `15919061459` | RF `8ed7cd7d`、consumer resolved `7e1203765bd9b2f89760f824176c960dc010795d`、shaMatch true | 18 pass / 1 not_run / 2 unsupported / 1 skipped | rf628 oracle、OBS logging/non-interference、UI headless、GUI fake-driver contract など pass | `audiolens-gui-consumer-side` NotRun、`audiolens-gui-real-window` Unsupported、`audiolens-macos-os` Unsupported |
| Synvelis | `consumer-evidence-synvelis-attempt-1` id `15919555420` | RF `8ed7cd7d`、consumer resolved `64116fc51fb1c9dd386b20c26db961ab2792b5ab`、shaMatch true | 20 pass / 1 not_run / 3 unsupported / 1 skipped | rf628 oracle、rf628 RT-alloc、test-rt、OBS logging/non-interference、UI headless/build、GUI fake-driver contract など pass | `synvelis-gui-consumer-side` NotRun、`synvelis-gui-real-window`/`synvelis-plugin-native-dock`/`synvelis-macos-os` Unsupported |

daily-ci tuple decision artifact は `budget-exhausted` warning を持つが、rf#1118 の判定に使ったのは manual consumer-verify run 47486605668 の success artifact である。daily decision の warning を consumer lane failure と混同しない。

## close recommendation と根拠

`recommend close`。

- 条件 1〜6 は現行 evidence chain で Pass を維持する。`crates/` zero-diff chain により、pin revision `8ed7cd7d` の production Rust behavior evidence を merge commit `543dced7` の close target lineage へ接続できる。
- 条件 7 の実行可能な非回帰 lane は Pass。positive overflow injection と open-stream typed invalidation は formal Unsupported であり、Pass ではないが、公開契約/ removal architecture の限界として根拠、境界、代替 lane、残リスクが evidence 化されている。POLICIES は Required の NotRun/Fail を受入未達とし、Unsupported を根拠を伴う技術的非対応として区別する。rf#1186/rf#1191 はこの disposition で close 済みである。
- 条件 8 の pin revision exact-SHA CI は Pass。両 Consumer tuple は shaMatch true で、rf#1118 に関係する互換性・精度・RT lane が個別評価されている。Consumer 固有 GUI/native dock/macOS lane は Issue #1118 の共通 timestamp 修正受入へ転用せず、各 Consumer/別 gate の NotRun/Unsupported として残る。
- merge commit `543dced7` exact-SHA CI は 0 件のため NotRun。しかし `crates/` diff がゼロであり、Coordinator policy が定める chain evidence は成立する。これを Pass と偽らず、Daily-CI tracked residual として closeout documentation に記録する。
- B-02a/B-02b/B-02c/B-03/B-04a/B-04b の close-blocking row は、Pass または evidence-backed formal Unsupported/分離済み Consumer gate へ解消された。Required の未分類 Fail、原因不明の Unsupported、close を止める Required NotRun は残っていない。

## 残リスクと残存 NotRun/Unsupported

1. 自然な shared-mode capture overrun が OS から forward device-position gap または `DATA_DISCONTINUITY` として surface するかは未検証。positive injection Unsupported を製品 overrun observability の Pass に読み替えない。
2. 真の物理 USB removal、root-enumerated ではない virtual bus、asynchronous disappearance は rf#1191 の Unsupported 範囲外である。manual clean reopen は自動復旧ではない。
3. `543dced7` exact-SHA CI は現時点で NotRun。Daily CI が main を追跡する。zero-diff chain が崩れる後続 commit ではこの interpretation を使えない。
4. AudioLens/Synvelis の GUI real window、native dock、macOS、consumer-side headless laneは NotRun/Unsupported のままである。これらは rf#1118 の共通実装受入を止めないが、製品受入を Pass にしない。
5. input provenance の再分類、R05/R06 の trigger epidemiology、upstream endpoint topology の差は既存 Deferred/観測限界として残る。
6. docs index（`docs/**/README.md`）はこの slice では更新しない。Coordinator が統合時に整備する。

## pstack Verification

- Runtime Verification: 実行。Issue 本文、rf#1186/rf#1191 close comment、5 つの Actions run、artifact listing、ci-summary、daily report、consumer tuple/lane、xrun case JSON、fault case JSON、removal wait JSON、stage summary を照合した。artifact は一時 directory `C:\Users\akiyoshi\AppData\Local\Temp\rf1118-closeout-audit-artifacts` に download し、直接 JSON を読んだ。抽出結果と SHA-256 は [closeout-reassessment-3-artifact-audit.json](closeout-reassessment-3-artifact-audit.json) に記録した。文書差分は `mise exec -- prek run --files <新規7ファイル>` で exit 0、`git diff --check` と一時 Python front matter/link/JSON 検査は補助証拠として Pass だった。
- Runtime Verification（未実施）: 追加 EXT-L3、consumer repository 実行、upstream driver build、workflow dispatch、workspace 全体 build/test は NotRun。evidence-only slice で製品検証を追加しないため。
- Formal Verification: NotApplicable。proof target、formal harness、依存、検証境界を変更していない。`mise run test-formal` は実行していない。
- 独立 review: NotRun。Orca sub-dispatch は使用せず、pstack session subagent の起動は環境側で provider unavailable により成立しなかった。レビューを Pass 扱いにはしない。

## 照合コマンドの要約

| コマンド種別 | exit | 結果 |
| --- | --- | --- |
| `gh issue view 1118/1186/1191` と close comment 照会 | 0 | #1118 OPEN、#1186/#1191 CLOSED を確認 |
| `gh api repos/scarecrow173/ruviform/actions/runs?head_sha=<SHA>` | 0 | pin `8ed7cd7d` は 2 run、merge `543dced7` は 0 run |
| `gh api repos/scarecrow173/ruviform/actions/runs/<run>` / artifacts | 0 | run metadata と artifact ID を確認 |
| `gh run download <run> --repo scarecrow173/ruviform --dir <tmp>` | 0 | 47470270457、47470243703、47486605668、47454491202、47501354810 を取得 |
| `git merge-base --is-ancestor 8ed7cd7d 543dced7` | 0 | ancestor 成立 |
| `git diff --name-only 8ed7cd7d..543dced7 -- crates/` | 0 | 出力なし |
| `git diff --name-only <probe>..<merge> -- <measurement paths>` | 0 | rf#1186/rf#1191 とも measurement surface diff なし |

詳細な stdout、分類済み file list、artifact SHA-256 は [closeout-reassessment-3-artifact-audit.json](closeout-reassessment-3-artifact-audit.json) を参照する。
