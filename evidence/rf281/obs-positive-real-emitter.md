# OBS positive real-emitter evidence — run 48384770194

対象: [ruviform #281](https://github.com/scarecrow173/ruviform/issues/281) の OBS-06 cross-consumer gate における positive real-emitter evidence slice。ruviform PR #1243 の per-case ingest、audio-lens PR #391、synvelis PR #943 の emitter が main に入った状態で、既存 `consumer-verify` workflow を `workflow_dispatch` で実行し、実 consumer emitter 出力が consumer evidence と cross-consumer aggregate まで機械可読に残ることを確認した。

この記録は transport/schema/ingest/aggregate の positive evidence であり、OBS-06 formal acceptance 全体の Pass ではない。consumer repo のコードは変更していない。aggregate verdict と emitter result は再解釈していない。

## fixed tuple と dispatch

| element | value |
| --- | --- |
| ruviform candidate | `2cd871a5e17f0728cd93f59050b5d004e91231bf`（dispatch 時点の `origin/main`） |
| audio-lens requested/expected/resolved | `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0` / 同左 / 同左（`shaMatch=true`） |
| synvelis requested/expected/resolved | `43684a6c2dcfc398f422b19951338224f0b70a43` / 同左 / 同左（`shaMatch=true`） |
| contract | `consumer-verify-tuple/v2` |
| workflow | `consumer-verify` |
| run | [48384770194](https://github.com/scarecrow173/ruviform/actions/runs/48384770194), attempt `1`, event `workflow_dispatch`, conclusion `success` |
| dispatch inputs | `ruviform_rev=2cd871a5e17f0728cd93f59050b5d004e91231bf`, `audiolens_ref=audiolens_expected_sha=3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`, `synvelis_ref=synvelis_expected_sha=43684a6c2dcfc398f422b19951338224f0b70a43`, extra tasks なし |
| jobs | [preflight 148592127157](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592127157), [verify-audiolens 148592519915](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592519915), [verify-synvelis 148592519964](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592519964), [summary 148601287033](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148601287033) |

audio-lens の emitter merge commit は PR #391 の `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0` であり、今回の resolved SHA と同一である。synvelis の emitter merge commit は PR #943 の `a2dc384fabe59a373aee7ab3d50dc9ff598638a6` であり、今回の resolved SHA `43684a6c2dcfc398f422b19951338224f0b70a43` はそれを ancestor に持つ main commit である（GitHub compare: ahead 18 / behind 0）。

## artifact 保存値

| artifact name | artifact id | saved file | SHA-256 |
| --- | ---: | --- | --- |
| `consumer-evidence-audiolens-attempt-1` | 16325128960 | `consumer-evidence-audiolens-run-48384770194.json` | `a6bb13e4779002d55f1d926539c4df002154f4b82232bac176fa47cb4450106d` |
| `consumer-evidence-synvelis-attempt-1` | 16326544267 | `consumer-evidence-synvelis-run-48384770194.json` | `324e54c31e9ed75d972afa2565414cf231b23ec66e3aabf2775720555cc4ba26` |
| `consumer-evidence-cross-consumer-aggregate-attempt-1` | 16325474404 | `consumer-evidence-cross-consumer-aggregate-run-48384770194.json` | `57c8ada89d4357f5150e56cba69d75157cb5325ecd4e35d25b951ea263dcf466` |

## positive control

positive control は mocked fixture ではなく、run 48384770194 で両 consumer の canonical test が出力した実 emitter artifact を使う。workflow は artifact path と consumer/lane/oracle/tuple/run/attempt identity env を canonical test に渡し、finalize が strict JSONL を ingest した。確認結果の機械的 assertion transcript は `positive-real-emitter-validation-run-48384770194.txt` にある。

| consumer | lane | emitter rows | non-null fixture_version | explicit null fixture_version | lane outcome | emitter_result |
| --- | --- | ---: | ---: | ---: | --- | --- |
| audiolens | `audiolens-obs-logging-oracle` | 13 | 13 | 0 | pass | 13/13 pass |
| audiolens | `audiolens-obs-noninterference-oracle` | 2 | 2 | 0 | pass | 2/2 pass |
| synvelis | `synvelis-obs-logging-oracle` | 7 | 0 | 7 | pass | 7/7 pass |
| synvelis | `synvelis-obs-noninterference-oracle` | 8 | 0 | 8 | pass | 8/8 pass |
| total | — | 30 | 15 | 15 | — | 30/30 pass |

確認した保持境界は次のとおりである。

- consumer evidence では、4 つの OBS lane すべてで lane-level `expected` / `observed` / `fixture_version` が null のままである。値は lane outcome や通常 stdout から推測されていない。
- consumer evidence では、検証済み emitter row だけが lane の additive `case_results` に入る。
- aggregate `obsCases` は 30 行あり、consumer/lane/case identity、candidate tuple、run `48384770194` / attempt `1`、OS `ubuntu-latest`、arch `X64`、OS version `Ubuntu 26.04.1 LTS`、owner routing、`fixture_version`、structured JSON の `expected` / `observed` を保持する。
- audio-lens の 15 行は実 fixture version を持つ。例: `al-cli-observability-wav-s16le-mono-48khz-960f@sha256:9d8839460cf2e118e4154f4badec0dc44a5f3e4a4ed5a6bb77cdf31b711daeab`。
- synvelis の 15 行は emitter 契約どおり `fixture_version=null` であり、rf628 の fixture version や lane outcome から補完されていない。
- aggregate `cases` は 47 lane rows、`caseVerdicts` は AudioLens `Pass 18 / Fail 0 / NotRun 2 / Unsupported 2`、Synvelis `Pass 20 / Fail 0 / NotRun 2 / Unsupported 3` のままである。`obsCases` は `cases` / `caseVerdicts` / workflow status / overall acceptance に昇格していない。
- `expected` と `observed` の保存は transport の証拠であり、両者の一致を再判定して emitter result を上書きしていない。30 行中 14 行（audio-lens 1 / synvelis 13）では `expected` と `observed` の raw JSON が一致しないが、これは consumer emitter が predicate/condition と measured actual を別 shape で出力するためであり、いずれも `emitter_result=pass` である。例: synvelis は `events_written_min` のような期待条件と `events_written` の実測値を分け、audio-lens の non-interference row は per-mode digest を observed 側へ入れる。case の意味論上の合否は emitter を所有する consumer oracle の責務である。

## negative control

negative control は `mise run test-ci-consumer-verify` の contract test で確認した。`cli: OBS emitter malformed or identity-mismatched artifact fails closed` が pass し、malformed JSON、tuple identity mismatch、run/attempt identity mismatch、lane case identity mismatch、consumer identity mismatch、schemaVersion incompatibility、case_id 重複、未知 emitter field、未知 run metadata field、`expected` 欠落で finalize が非ゼロ終了することを固定している。`cli: OBS emitter artifact absent leaves values null instead of inferring from lane outcome` も pass し、artifact 不在時に lane-level 値が null、`case_results` なしに留まることを固定している。

## ローカル検証

実施環境: Windows 11 x64（Git Bash）、mise 管理 toolchain。対象 worktree SHA は検証時点の branch base `2cd871a5e17f0728cd93f59050b5d004e91231bf` に evidence ファイルだけを追加したもの。

| コマンド | 結果 |
| --- | --- |
| `mise run fmt-check` | Pass |
| `mise run test-ci-consumer-verify` | Pass — tests 114 / pass 114 / fail 0 |
| `mise exec -- actionlint .github/workflows/consumer-verify.yml` | Pass — 指摘なし |
| `mise exec -- prek run --all-files` | Pass — 全 hook Passed（check illegal windows names は no files で Skipped） |

## 残件

- OBS-06 formal acceptance overall は未達であり `NotRun` を維持する。Windows GUI-L2/EXT-L3、Windows/macOS OS-L1、ruviform exact 3OS CI、consumer exact Full CI、formal cross-consumer handoff の証拠はこの slice では埋めていない。
- この run は ubuntu headless の OS-L1 deterministic evidence である。実 Window、仮想 OS endpoint、実 ABI plugin、native dock の証拠ではない。
- `workflow_dispatch` run の workflow status `pass` は job 集約値であり、個別 case acceptance や overall acceptance の Pass ではない。
