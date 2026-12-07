---
id: "TSPEC-rf1217-dynamic-transport-oracle"
type: "test-spec"
status: "proposed"
title: "rf#1217 dynamic interior scheduled transport oracle テスト仕様"
created: "2026-12-07"
updated: "2026-12-07"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1217"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "docs/specs/rf1206-frame-indexed-pcm.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/test-specs/rf1206-frame-indexed-pcm.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by: []
  verifies: []
  verified-by: []
  references: []
  defers: []
  deferred-by: []
---

# rf#1217 dynamic interior scheduled transport oracle テスト仕様

> 本書は `rf1217-s1-dynamic-transport-oracle` の oracle-first reproduction slice を固定する。目的は、fixed outer `W` frame callback 内で atomic `Stop+Seek+Play` scheduled control group を arbitrary interior boundary `B` へ適用する dynamic shape を、production real ABI 経路で観測し、upstream reproduction の有無と first false layer を machine-readable evidence へ固定することである。production fix、RuntimeVerified attestation issuance、capability `Verified`、offline render oracle、consumer migration は本 slice の完了条件ではない。

## 対象経路と非 vacuous 性

- VST3/CLAP の `tests/l1_real_test_plugin_e2e.rs` にある ignored test `attach_frame_indexed_dynamic_interior_transport_oracle_matrix` を対象とする。
- canonical lane は `mise run test-l1-real-plugin` とし、同 lane が fixture cdylib、runner binary、real cdylib scan/load/instantiate/activate/start/attach、`l1-runner`、production bridge/node、frame-indexed L1 endpoint を通る。direct `cargo test` は補助証拠にすぎない。
- matrix は ABI ごとに独立した 7 case とする: positive control `W128/B100`、および `W100/B1`、`W100/B99`、`W128/B1`、`W128/B127`、`W256/B1`、`W256/B255`。一方の ABI の row、artifact、log、click law 結果を他方へ転用しない。
- positive control は dynamic harness と click detection が機能することの control であり、tiny-edge Pass ではない。positive control が Fail/Invalid の ABI では non-control row を Pass にしない。
- negative sensitivity は positive control row で、correct expectation、意図的に `+1` frame ずらした expectation、意図的に `-1` frame ずらした expectation を同じ validation helper で評価する。correct expectation だけが Pass、shifted expectation が Fail になることを row の `sensitivity` object に残す。shifted expectation が product defect と偶然一致した non-control row を sensitivity evidence に使わない。

## Dynamic geometry

- outer callback は pre-roll、measurement、post-roll を通じて常にちょうど `W` frames とする。measurement callback 内を test 側で手動 `[B, W-B]` に分解しない。physical split は production scheduler/bridge/host 経路が作ることを観測する。
- measurement callback index は 2、callback 数は 5 とする。absolute apply frame は `2W+B`、epoch は 0 とする。
- atomic group は caller order `Stop`、`Seek`、`Play`、同一 absolute apply frame、個別 correlation token `9101`、`9102`、`9103` とする。
- Seek target は media frame `960*16`、tempo `3000` BPM（milli-BPM `3_000_000`）、PPQN `960`、sample rate `48 kHz` とする。この条件では projected 1 tick が 1 frame であり、beat boundary 上の seek は second physical segment の frame 0 に click を置く。
- expected output click frame は independent に `absolute apply frame + lookahead_blocks * W` で計算する。`lookahead_blocks` は 2 とし、host publication の budget latency との一致は surface check として扱う。fixture、ABI adapter、runner、host metadata、wire seq、ProcessOutcomeReport を expectation source にしない。

## Required evidence

各 case row は schema `rf1217.dynamic-transport-row.v1` とし、少なくとも次を含める。

- ABI、case、base SHA、measurement head SHA/tree SHA、adapter revision、fixture cdylib path/hash、runner path/hash。
- activation/endpoint/compiler/outer callback geometry、lookahead blocks、published fixed latency、window `W`、interior boundary `B`、absolute apply frame/epoch、seek target、command order、correlation tokens。
- group enqueue/acceptance/rejection、receipt rows。receipt rows は status、requested frame、applied frame、epoch、correlation、reject reason、degradation を持つ。
- physical rows。各行は ordinal、callback、start、frames、provenance を持つ。measurement callback は連結した exact `B` frames + `W-B` frames の少なくとも 2 rows、後続 callback は再び `W` frames刻みへ戻ることを示す。
- warmup exclusion count/range。measurement区間では `Observed` production `ProcessOutcomeReport` だけを positive evidence にする。
- independent click source/output frame、observed click positions、click match、sensitivity verdict。
- `passthrough_submits`、`dropped_submits`、drop cause、result failure/drop の before/after/delta、outcome/report overflow bracket、endpoint errors、critical reports、detach receipt status。
- verdict、failure kind/detail、first false layer/confidence。

行生成は required key presence を test 内で assert する。raw row と人間向け ledger が矛盾した場合は raw row/log を正本とする。

## Pass/Fail/Invalid と reproduction verdict

case verdict は次の条件をすべて満たす場合だけ `pass` とする。

1. frame-indexed contract/budget surface が case geometry と一致する。
2. atomic group が enqueue/accept され、rejection がない。
3. `Stop`→`Seek`→`Play` の stable FIFO order が Requested/Pending/Applied receipt で示され、requested/applied frame が同じ exact interior boundary である。
4. measurement physical rowsが exact `B`/`W-B`、chained、Observed provenance を持ち、後続 outer callback が `W` framesへ戻る。
5. click-bearing measurement regionで pass-through、submit drop、result failure、outcome/report loss、endpoint error、critical report、receipt lossがない。
6. observed click output frame が independent expected output click frame と一致し、余分な click がない。
7. positive control sensitivityが有効である。

`upstream_reproduced` は、positive control/sensitivity が有効で、少なくとも 1 つの non-control tiny-edge row が zero fallback/loss の下で independent click mismatch を示す場合とする。両 ABI の全 non-control row が pass で positive control/sensitivity も有効なら `upstream_not_reproduced` とする。artifact absent、harness invalid、loss/timeout、層判定不能な場合は `inconclusive` とする。

## Oracle test の exit status と product verdict の分離

本 slice は production fix を行わない oracle-first reproduction slice である。したがって `attach_frame_indexed_dynamic_interior_transport_oracle_matrix` の test assertion は、matrix completeness、row schema、positive control/sensitivity の非 vacuous 性を gate し、non-control tiny-edge product verdict を canonical lane の exit statusへ直接写像しない。product verdictは rowと summary `rf1217.dynamic-transport-summary.v1` に残る。これは失敗を隠すためではなく、再現された upstream defect を後続 fix slice へ引き渡す measurement oracle を main に残すための分離である。ledger/PR は lane exit statusと reproduction verdictを混同してはならない。

## 2026-12-07 measurement head `656de013` の verdict

measurement head `656de013` での canonical lane evidence は `evidence/rf1217/dynamic-transport-oracle/2026-12-07-656de013/` に固定する。VST3/CLAP とも 7 row が pass、positive control/sensitivity が有効、zero fallback/loss であり、summary verdict は ABI ごとに `upstream_not_reproduced`、overall verdict も `upstream_not_reproduced` と分類する。これは consumer 側欠陥の確定ではない。upstream で証明された invariant と、consumer-side absolute-frame construction、musical position conversion、measurement alignment に残る仮説を分けて `scarecrow173/synvelis#127` へ引き渡す。

## 後続残件

- upstream reproduction が確認された場合に invariant-owning layer を修正する `rf1217-s2-layered-fix`。
- consumer migration、pin更新、TIM-03 S1 Unsupported cells 再判定。
- deterministic negative/RT hardening、formal/model verification、offline render positive oracle。
- RuntimeVerified attestation actual issuance、capability `Verified`、ABI-wide/commercial support claim。
