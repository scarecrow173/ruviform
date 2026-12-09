# OBS per-case expected/observed ingest — 検証証跡

対象: [ruviform #281](https://github.com/scarecrow173/ruviform/issues/281) の残 gap `x-per-case-expected-observed-ingest`。本記録は ruviform 側 transport/schema/ingest/aggregate slice の検証であり、consumer emitter 本体の実装（AL #127 / SV #28）や OBS-06 overall acceptance Pass ではない。

## 実装境界

- workflow は OBS canonical test 実行に `RUVIFORM_OBS_CASE_RESULTS_OUT` と consumer/lane/oracle/tuple/run/attempt identity env を供給する。
- consumer emitter が strict JSONL artifact を書いた場合だけ、`evidence.mjs finalize` が `consumer-obs-case-result` schemaVersion 1 を照合して lane の additive `case_results` に保存する。
- 通常 stdout、cargo test の成否、rf628 の Cargo.lock fixture version から `expected` / `observed` / `fixture_version` を推測しない。artifact 不在なら lane-level 値は null、`case_results` は付かない。
- malformed JSON、未知 field、schema version 不一致、consumer/lane/oracle/run/attempt/tuple identity 不一致、case_id 重複は finalize を fail-closed にする。
- aggregate は `case_results` を `obsCases` に flatten する。`obsCases` は `cases` / `caseVerdicts` / workflow status / overall acceptance に昇格しない。

正本 contract は `docs/specs/issue-281-obs-consumer-oracle-lanes.md` の per-case emitter ingest contract 節。

## ローカル検証

実施環境: Windows 11 x64（MINGW64 / Git Bash）、mise 管理 toolchain。

| コマンド | exit code | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run test-ci-consumer-verify` | 0 | Pass — tests 114 / pass 114 / fail 0 |
| `mise exec -- actionlint .github/workflows/consumer-verify.yml` | 0 | Pass — 指摘なし |
| `mise exec -- prek run --all-files` | 0 | Pass — 全 hook Passed（check illegal windows names は no files で Skipped） |

## positive / negative control

positive control は `ci/consumer-verify/tests/fixtures/obs-case-results-positive.jsonl` を使う CLI 端末間 test である。`synvelis-obs-noninterference-oracle` lane artifact 内の 2 case について、`fixture_version`、structured JSON の `expected` / `observed`、run/attempt、tuple identity が consumer evidence の `case_results` と cross-consumer aggregate の `obsCases` まで保持されることを確認した。同時に lane-level `expected` / `observed` / `fixture_version` は null のままで、`caseVerdicts` の Pass/Fail 件数が変わらないことを確認した。

negative control は同じ lane に対し、malformed JSON、tuple identity mismatch、run identity mismatch、lane case identity mismatch、consumer identity mismatch、schemaVersion incompatibility、case_id 重複、未知 field、`expected` 欠落で finalize が非ゼロ終了することを確認した。artifact 不在の control では lane outcome `pass` から値を推測せず、lane-level 値が null、`case_results` なしに留まることを確認した。

## workflow_dispatch 実走

branch `scarecrow173/rf281-obs-ingest`、head SHA `2d371beb35f769aa3b71743af13d6f6c3436993b` に対して run [`48339022077`](https://github.com/scarecrow173/ruviform/actions/runs/48339022077) を `workflow_dispatch` で開始した。入力は default（`ruviform_rev` 空、両 consumer `main`）であり、候補 ruviform revision は branch head、consumer resolved SHA は run artifact が記録する。

2026-12-09T15:39:12Z 時点の状態は `in_progress` だった。現行 consumer emitter は strict artifact を実装していないため、この実走で positive ingest が起きることは期待しない。実走の目的は wiring を含む workflow が既存 lane を退行させないこと、artifact 不在でも evidence が null/未接続のまま出力されることの確認であり、emitter 出力がある場合の positive 証拠は上記 local control に限られる。最終 conclusion と artifact 観察は run 完了後に本ファイルへ追記する。

## 残件

- consumer emitter 本体の strict artifact 出力は AL #127 / SV #28。
- OBS-06 の acceptance、Windows GUI-L2/EXT-L3、formal cross-consumer handoff は本 slice では完了しない。
