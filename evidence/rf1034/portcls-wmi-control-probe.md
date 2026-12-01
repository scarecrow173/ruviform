# rf#1034 PortCls WMI control/callsite probe evidence（訂正版）

- Issue: `scarecrow173/ruviform#1034`（closeoutではない。PR linkageは `Refs #1034`）
- branch: `test/1034-portcls-wmi-control-probe`
- 旧診断run対象SHA: `d24decae4db56ae9f208b55a184e986154b55137`
- 正式再検証対象SHA: `6f77f3df55caae62a4175ba47562dfe613411e7c`
- 最初のevidence記録commit: `b48d8f26b7520658ae549196f6d1a2f8ec7272e1`
- この訂正前のPR head: `c231c15f4ff19ca3104d22e5cc744822d40231f8`
- 訂正Worker/Dispatch: `orca_session_id:18a44828-875d-4dfa-86dd-9b27f9263ded` / `task_99c094ea1867` / `ctx_3ae8308129e7`

本版はCoordinatorが実施した正式再検証の追記である。今回の文書更新では追加実走、GitHub Actions起動/再実行、workflow編集、driver/harness/raw artifact/`actions.jsonl`変更は行っていない。Issue #1034のcloseoutはregression本体を扱う [Issue 1118](https://github.com/scarecrow173/ruviform/issues/1118) に依存する。

## 訂正の要点

1. 旧版は `final head` を固定値のように記していたが、run対象SHA、evidence記録commit、訂正前headを区別する。run対象は `d24decae4db56ae9f208b55a184e986154b55137`、最初のevidence記録commitは `b48d8f26b7520658ae549196f6d1a2f8ec7272e1`、この訂正前headは `c231c15f4ff19ca3104d22e5cc744822d40231f8` である。
2. run SHAと訂正前headの実装同一性は、commitが同一であるとは書かず、変更ファイル起点で照合した。`git diff --name-only d24decae...c231c15f -- crates drivers tools .github Cargo.toml Cargo.lock mise.toml mise.ci.toml .pre-commit-config.yaml` は空であり、差分は `evidence/rf1034/` 以下の証跡ファイルだけだった。したがって実装差分がないことは確認できるが、実際に走ったSHAと訂正前headが同一commitであるという意味ではない。
3. 旧seriesのprovisioned workflow dispatchは手順上最大3回までのところ、10回あった。旧series最後の2回が非重複であっても、それ以前の超過・重複という手順不適合は解消しない。
4. 旧10 runは診断履歴であり、正式証拠には使わない。正式再検証は別seriesとして記録する。

## process deviation記録

`drivers/rvf-virtual-audio/WmiControlProbe.cpp` と `WmiControlProbe.h` は事前承認なしに追加され、その後Coordinatorが遡及的に承認した。lease拡大はこの2ファイルだけであり、他のlease拡大はない。この事実は実装の正否とは別のprocess deviationとして残す。

## probe設計と観測boundary

driver-owned WMI control/callsite probeは次の診断面を分離する。製品挙動、timestamp oracle、workflow、cpal、adapter、RunMetadata/Case Schemaは変更しない。

- control GUID `{6F1D2B3A-1034-4A7F-9E2C-5A11C0FF2101}`、event GUID `{6F1D2B3A-1034-4A7F-9E2C-5A11C0FF2102}`
- schema 1、signature `RVF1034W`、120-byte payload
- kind: control enable=1 / control disable=2 / `WriteEtwEvent` mirror=3
- mirror sampling: ordinal/schema keyごとの先頭4件、その後enabled中は32件ごと
- 専用sidecar `backend-os-trace-pair0-<pid>-wmi-control-probe.json`（schema `rf1034-portcls-wmi-control-probe/v1`）

## workflow dispatch履歴とserialization不適合

`virtual-audio-driver-probe.yml` はread-onlyのままだったが、branch `test/1034-portcls-wmi-control-probe` の旧seriesでは次の10回のrunが確認できる。

| run | head | conclusion | createdAt UTC | 訂正上の扱い |
| --- | --- | --- | --- | --- |
| `46037662321` | `8afa85dd` | success | `2026-11-27T16:55:35Z` | implementation iteration |
| `46041953797` | `f1935e28` | success | `2026-11-27T17:27:15Z` | implementation iteration |
| `46045524841` | `2f19cc49` | cancelled | `2026-11-27T17:55:13Z` | implementation iteration |
| `46046645274` | `21b2e57f` | success | `2026-11-27T18:04:13Z` | implementation iteration / trace capture blocker |
| `46047827060` | `21b2e57f` | cancelled | `2026-11-27T18:13:29Z` | implementation iteration |
| `46048751409` | `a4a18e50` | success | `2026-11-27T18:20:40Z` | pre-final harness head |
| `46050338327` | `a4a18e50` | cancelled | `2026-11-27T18:33:18Z` | 重複seriesの先行走行 |
| `46050601140` | `a4a18e50` | cancelled | `2026-11-27T18:35:23Z` | `46050338327` と重複した誤dispatch。pending後にcancel |
| `46052251860` | `d24decae` | success | `2026-11-27T18:49:09Z` | 最終実装run 1。診断履歴として参照 |
| `46053237700` | `d24decae` | success | `2026-11-27T18:57:35Z` | 最終実装run 2。診断履歴として参照 |

`46050338327` が実行中に `46050601140` をdispatchしたことが重複である。`46050601140` はcancelledとなったが、dispatch自体は発生している。最大3回の条件に対し合計10回起動しており、最後の `46052251860` / `46053237700` が互いに重複せず逐次だったとしても、超過dispatchと重複dispatchの手順不適合は遡って解消されない。

## 最終実装runの診断履歴

以下は正式な受入結果ではなく、既存artifactに残る診断履歴である。run `46052251860` / `46053237700` は同じrun対象SHA `d24decae4db56ae9f208b55a184e986154b55137` で、workflow conclusionはsuccess、ETW trace captureとdriver-build stageは成立した。

| run | artifact id | artifact zip SHA-256 | probe verdict | write delta | mirror key/emit delta | miniport events | rf1034 / rf629 audio / rf629 midi |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `46052251860` | `15224319150` | `159ee5baf40c1249e97bec55e2c8833901e946ecd47bb79bd3a6eed920394a0e` | `driver-wmi-control-and-callsite-decoded` | 13 | 13 / 5 | 0 | pass / fail / pass |
| `46053237700` | `15225373315` | `416678b6caa4a5f8047d816cf4a8570f5d42b33bfa30aea73659c9d410ead934` | `driver-wmi-control-and-callsite-decoded` | 15 | 15 / 5 | 0 | fail / fail / pass |

run `46052251860` のupdated_atは `2026-11-27T18:57:06Z`、run `46053237700` のcreated_atは `2026-11-27T18:57:35Z`、updated_atは `2026-11-27T19:06:00Z` だった。第2run作成時刻が第1run終了時刻より後であることは、この2本に限ったtimestamp上の非重複根拠である。ただし、それは全seriesのserialization適合を証明するものではなく、前述の超過・重複dispatchを解消しない。

両runで、driver-owned control enable/disable eventがidentity+payload一致でdecodeされ、`WriteEtwEvent` mirror 5件もdecodeされた。counter windowではhelper-null delta 0、forward-error delta 0だった。trace statusは両runとも `captured`、provider discovery / logman start / stop / tracerptはsuccess、classic self-testはdecode済み、stream successはtrueだった。callback countはrun `46052251860` がinput 328 / output 331、run `46053237700` がinput 329 / output 332だった。run `46052251860` のrf629 audio failはoutput timestamp regression 1件によるものだった。この範囲では、driver-owned WMI control callback経路、kernel WMI payload capture、sampled `WriteEtwEvent` callsite到達はpositiveである。

一方、実PortCls miniport eventは両runとも0件であり、rf position schema `0x2001`・standard presentation position eventも観測されなかった。sidecarのposition比較でもordinal4 mirror 0、ordinal5 mirror 0、schema `0x2001` mirror 0だった。したがってpin/xrun-like callsite到達とdownstream miniport absenceの分離にはなるが、position source-side callの有無・頻度はこのcontrol windowでは確定できない。

## 正式再検証（Windows EXT-L3）

`virtual-audio-driver-probe.yml` を固定SHA `6f77f3df55caae62a4175ba47562dfe613411e7c` のGitHub-hosted `windows-2025`（Windows x86_64）で逐次実行した。どちらもattempt 1。第1 runの終了時刻は `2026-12-01T17:45:00Z`、第2 runの作成時刻は `2026-12-01T18:14:26Z` で、重複していない。両runのworkflow conclusionは `success` だが、rf1034 baseline caseの結果は異なる。

| run | GitHub Actions artifact ID | probe verdict | rf1034 baseline case |
| --- | --- | --- | --- |
| [1: `46705258895`](https://github.com/scarecrow173/ruviform/actions/runs/46705258895) | [`15519500921`](https://github.com/scarecrow173/ruviform/actions/runs/46705258895/artifacts/15519500921) | `driver-wmi-control-and-callsite-decoded` | Pass: raw 3 / effective 0。mid-stream regressionは非再現。 |
| [2: `46712402863`](https://github.com/scarecrow173/ruviform/actions/runs/46712402863) | [`15521628871`](https://github.com/scarecrow173/ruviform/actions/runs/46712402863/artifacts/15521628871) | `driver-wmi-control-and-callsite-decoded` | Fail: 同一stream epochの `idx155 = -1.4981 ms` と `idx285 = -1.4949 ms` を検出。どちらもstartup grace外でeffective regressionは2件。 |

両runで `WriteEtwEvent` のcontrol-window deltaは15、identity一致7/7・payload一致7/7、helper-nullとforward-errorのdeltaはともに0だった。driver-owned WMI controlとsampled callsiteのpositive verdictを再現したが、実PortCls miniport/position event、ordinal 4/5 mirror、schema `0x2001` mirrorはいずれも0件で、position source attributionは未解決である。

証拠は各artifactの `*-wmi-control-probe.json`（probe）、`run-metadata-rf1034-audio-virtual-endpoint-render-timestamp-baseline.json`（case verdict）、`stage-os-endpoint-wiring-windows-2025.txt`（callback値と分類）にある。第1 runで非再現、第2 runで再現したことは、回帰の間欠性を示す。第2 runのcase Failはoracleが回帰を検出した結果であり、製品の合格や原因層の特定を意味しない。

## Issue 受入条件と verification matrix

実測の結果と正式な受入判定を分ける。`measured Pass` は記載した観測対象にだけ適用し、Issue全体のPassにはしない。

| 対象 | 証拠と判定 |
| --- | --- |
| Timestamp契約・責務分担 | [既存spec](../../docs/specs/issue-1034-render-timestamp-contract.md) に定義済み。同一stream epoch内のrender callback timestampは単調非減少（既存のbounded startup graceを除く）。frame position、capture timestampとの関係、およびdriver、backend/adapter、harnessの境界は本sliceで変更しない。 |
| 最小baseline caseと再現（Windows EXT-L3） | 正式再検証済み。`46705258895` はrf1034 baseline Pass（effective 0）、`46712402863` はFail（effective 2）。間欠的な違反を再現したが、製品は未受入。 |
| Probeのcontrol / callsite | 正式再検証で両runともmeasured Pass。driver-owned WMI controlとsampled `WriteEtwEvent` callsiteの観測であり、timestamp契約のPassではない。 |
| PortCls position sourceと原因層 | 実PortCls miniport/position event、ordinal 4/5 mirror、schema `0x2001` mirrorはいずれも実測0件。position source attributionおよび原因層は未解決。0件はdriver無関係の証明ではない。 |
| 修正後のregression count 0 | `NotRun`。製品修正は本sliceの対象外。第1 runのeffective 0は修正後のregression-zero証拠ではない。原因層の特定と修正後検証は [Issue 1118](https://github.com/scarecrow173/ruviform/issues/1118) で追跡する。 |
| Synvelisとの受入分離 | Synvelisのround-trip結果はRuviformの受入に転用しない。この診断結果もSynvelisの受入に転用しない。Synvelis再評価は独立gateで対象SHA（Ruviformのresolved SHAを含む）の証拠を取得する。本sliceでは `NotRun`。 |
| Canonical mise lane | 過去の `ruviform-audio-test` laneの measured Passと、runtime `NotRun` を下表で区別する。Issueが列挙する `ruviform-audio-device` のcheck/lint/testは本probeの検証として `NotRun`。 |

## 判定の制限

- [既存のround-trip診断](roundtrip-output-diagnostics.md) では、同一stream epochの途中に約 `-1.46 ms` / `-1.48 ms` の逆行と直後の追いつきを実測した。backend timestamp層のpositionとQPCのcorrelation再anchorが最有力仮説だが、原因と確定していない。
- timestamp合成、clamp、新規取得QPCへの置換、oracle緩和で逆行を隠さない。
- 本sliceはdiagnostic-onlyであり、正式再検証はprobeのpositive verdictと回帰の実在を示す。回帰解消、root cause確定、driver無関係、修正後のregression-count-zeroは主張しない。
- workflow conclusion successとcase-level resultは別である。rf1034/rf629 audioのfailをpassとは読まない。
- miniport/position event未観測は、発火条件未成立、PortCls/publication/capture visibility、kernel WMI capture非互換を単独では分けない。
- ETW clock calibrationは確立していない。ETW event timestamp、driver raw QPC、host monotonic timestampの変換・比較は未解決のままである。
- cpal conversion、adapter passthrough、consumer harness、environmentはdirect evidenceで排除されていない限りunresolvedのままである。
- 旧10 runはserialization手順不適合があるため履歴・診断入力に限る。正式再検証の2 runのみを本sliceの正式な実測証拠とする。

## `c231c15f` 版にあった過去のlocal verification記録

以下は `c231c15f` 版へ記録されていた過去の記録の復元である。scopeはfinal harness変更後のlocal検証、sourceは当時のcanonical=mise実行結果であり、本証跡訂正で再実行した結果ではない。

| verification | 当時のexit/result | 当時の解釈 |
| --- | --- | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass。os_endpoint 32 passed / 3 ignored |
| `mise run test-os-endpoint-wiring` | process exit 0 | ローカルruntime `NotRun`。プロセス成功は実OS endpoint caseのPassを示さない。 |
| `mise run build-vaudio-driver` | `NotRun` | ローカルに `WindowsKernelModeDriver10.0` がないため。実buildは過去のprovisioned driver-build stageで実測。 |
| `mise exec -- prek run --all-files` | 0 | Pass。当時のevidence追加後のhygiene |

## 検証

今回の変更は証跡とPR本文のみであり、driver/harness/unit testの再検証や追加実走は行わない。`mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` はexit 0（静的検査のみ）。`git diff --check` と `mise exec -- prek run --all-files` の今回の結果はPR本文に記録する。

## artifact inventory

run `46052251860` / `46053237700` の抽出artifact、byte size、SHA-256、artifact zip SHA-256は `evidence/rf1034/provisioned/run46052251860-attempt1/artifact-inventory.json` と `evidence/rf1034/provisioned/run46053237700-attempt1/artifact-inventory.json` に記録されている。text/XML/JSONはrepository hygieneのためLF/行末空白を正規化した抽出物であり、ETLはbyte-exactで保持されている。raw artifact zipや正規化前XMLは上書きしていない。raw artifactやinventoryは本訂正で変更していない。

## next minimum handoff

- 回帰本体の原因層の特定・修正と、修正後の連続runでのregression count 0は [Issue 1118](https://github.com/scarecrow173/ruviform/issues/1118) で追跡する。Issue #1034はその結果までcloseoutしない。
- position source-side callの発火条件未成立とcapture/emit経路を分ける最小surfaceを別sliceで設計する。
- cpal conversion、adapter passthrough、consumer harness、environmentの未排除仮説を残したまま、製品修正やIssue closeoutへ進まない。
