---
id: "DESIGN-281OBS003"
type: "design"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — 設計"
created: "2026-11-30"
updated: "2026-12-11"
owners: ["scarecrow173"]
relations:
  source:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
  implemented-by:
    - "docs/plans/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — 設計

## 方針

OBS lane は rf628 oracle lane と同じ責務境界に置く。workflow は consumer checkout の file presence だけを probe し、canonical command の実行可否を判断する。証拠行の意味付けは record step に集約し、実行可否と verdict を混ぜない。

この境界を選ぶ理由は、file 不在と test 失敗を別の事象として記録するためである。file 不在は consumer ref が canonical test を含まないことを意味し、owner 付き `not_run` にする。test が実行されて失敗した場合は `fail` にする。probe 自体が走らなかった場合は probe outcome を引き継ぎ、どちらの事象とも区別する。

## workflow 構造

AudioLens job では `obs_oracle_probe` が 2 つの file presence output（`obs_logging`・`obs_noninterference`）を出す。`obs_al_logging` と `obs_al_noninterference` は、gate が run・tuple guard が true・fetch 成功・対応する probe output が `1` のときだけ実行される。

Synvelis job でも `obs_oracle_probe` が 2 つの file presence output（`obs_logging`・`obs_noninterference`）を出す。`obs_sv_logging` と `obs_sv_noninterference` は、AudioLens と同じ条件に workspace presence を加えて実行される。canonical command はそれぞれ `mise run test synvelis-app --test logging` と `mise run test synvelis-app --test obs_noninterference` であり、dispatch ref checkout や別 crate/broad lane で代用しない。

各 run step の if 条件には `steps.check.outcome` と `steps.test.outcome` を入れない。これにより、広い workspace lane が失敗しても OBS oracle が skipped へ隠れず、逆に広い lane の成功を OBS oracle の成功と読み違えない。

## evidence 写像

record step の Case spec は `${CONSUMER_NAME}-<slug>|OS-L1|deterministic-backend|Required|$RUVIFORM_REV|<oracle>` とする。workflow 内では既定分類 `$DEF` を使う。`$RUVIFORM_REV` は tuple guard 済みの候補 SHA であり、declared/expected 値を resolved と偽らない。

`oracle` には canonical test target 名を入れる。lane-level `expected`・`observed`・`fixture_version` は lane outcome や通常 stdout、rf628 の Cargo.lock 版情報から推測して埋めない。2026-12-09 の follow-on では、consumer emitter が `RUVIFORM_OBS_CASE_RESULTS_OUT` に書く strict JSONL artifact だけを finalize が ingest し、検証済み値を lane の additive `case_results` に保持する。emitter artifact がない場合は lane-level 値を null、`case_results` なしのままにする。malformed output、schema version 不一致、consumer/lane/oracle/run/attempt/tuple identity 不一致、case_id 重複は finalize 失敗である。aggregate は `case_results` を `obsCases` に flatten するが、`cases`・`caseVerdicts`・overall acceptance へ昇格しない。

record は各 lane 3 分岐である。probe output が `1` なら run step の outcome、`0` なら owner・canonical file・再実行条件・代用禁止を含む `not_run`、それ以外なら probe outcome を写す。file 不在、probe 未完了、test 失敗を同一の事象として潰さない。

## contract test 構造

`consumer-verify-yml-contract.test.mjs` は次を固定する。

- canonical file path・canonical command・step id・probe output。
- 実行 lane が fetch+probe にのみ依存し、check/test に依存しないこと。
- 3 分岐 record が resolved SHA と oracle を持ち、rf628 由来 fixture_version を継承しないこと。
- AL `#127`・SV `#28` の owner、再実行条件、代用禁止。
- SV non-interference が static row ではなく probe→run→record に接続されたこと。
- doc chain の canonical map と workflow の対応。
- candidate-bound row 数の根拠。GUI boundary/semantic の 2 lane × 3 分岐、rf628 oracle file rows、OBS oracle file rows を分けて数える。

既存の rf628、GUI、tuple、summary contract は弱めない。Case schema 検証では rf628 の oracle+fixture pair を維持しつつ、OBS の oracle-only tail を個別に許可する。汎用 regex を広げて fixture 省略を一般化しないのは、fixture を持つべき lane まで省略を許さないためである。

## リスクと対応

oracle field は consumer 間で重複し得る。これは test target 名を記録する設計であり、一意性は consumer name と case_id が担う。canonical file や target が consumer 側で移動・改名された場合は、probe が file 不在を検出して `not_run` に落ちる。workflow 側で別 target へ推測で追随せず、canonical map を consumer owner と合意して更新する。

workflow_dispatch 実走 artifact がない段階で local contract test green を実 lane Pass と誤認する危険がある。このため spec・evidence・PR 本文で、local 検証は変更範囲の検証、統合検証は merge 後の対象 SHA の CI 証拠と分離する。

## 追記: #294 handoff 形式（2026-12-09）

この追記は設計変更ではなく、fixed tuple `8ed7cd7d` の OBS-06 evidence を後続 candidate tuple gate へ引き渡すための記録形式である。対象 tuple は ruviform `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、audio-lens `7e1203765bd9b2f89760f824176c960dc010795d`、synvelis `64116fc51fb1c9dd386b20c26db961ab2792b5ab` に固定する。RF #294 と RF #219 は CLOSED なので、この形式を用意しても formal handoff 完了にはしない。後述の successor routing では、両 issue を歴史的 owner として記録し、現行 owner は closed issue に戻さない。

### handoff unit

1 行 = 1 Case とし、consumer repo、ruviform 共通契約、cross-cutting acceptance row を混ぜない。既存 lane record schema v2 との対応を保つ。

| field | 必須 | 内容 |
| --- | --- | --- |
| `case_id` | yes | repo 内一意の Case 識別子。例: `al-obs-logging-oracle` |
| `evidence_scope` | yes | `ruviform-common` / `audio-lens` / `synvelis` / `cross-cutting` |
| `repo` / `sha` | yes | 証拠が帰属する repo と 40-hex SHA。consumer-verify 行は consumer SHA、ruviform candidate SHA、必要なら wiring source SHA を別 field に保持する |
| `os` / `feature` | yes | runner OS と feature/case 範囲。headless 限定を必ず含める |
| `level` | yes | `OS-L1` / `GUI-L2` / `EXT-L3` |
| `environment_kind` | yes | schema v2 の5値。headless oracle は `deterministic-backend`、real window/plugin は `real-window` / `test-plugin` |
| `requirement` | yes | `Required` / `Deferred` / `NotApplicable` |
| `outcome` | yes | lane/artifact が観測した `pass` / `fail` / `not_run` / `unsupported` / `skipped` |
| `verdict` | yes | 受入判定の `Pass` / `Fail` / `NotRun` / `Unsupported`。capability-absent の `unsupported` は acceptance では原則 `NotRun` と区別する |
| `expected` / `observed` | yes or explicit null | 独立 Oracle の期待値と観測値。未接続なら null として ingest gap を記録し、他 lane の値を転用しない |
| `run_url` / `artifact` | yes | GitHub run/job URL と artifact path。Job Summary だけを正本にしない |
| `oracle` / `fixture_version` | yes or explicit null | canonical test target と fixture version。未接続なら null |
| `owner_routing` | yes | Consumer owner（AL #127 / SV #28、GUI は SV #176/#177）、ruviform 側の現行 mechanism owner（candidate tuple wiring は consumer-verify workflow、scheduling は daily-ci、Virtual-first lane は RF #628〜#631）と再検証条件。CLOSED の RF #294/#219 は歴史的 owner としてのみ記録する |
| `reverification` | yes | 再実行条件。workflow 再 dispatch、consumer-local Full CI、interactive Windows lane、GUI/EXT 実機確認などを区別する |

### 集約規則

- consumer 間で verdict を移譲しない。Synvelis の pass を AudioLens の pass にしない。
- Ruviform 共通契約の pass を consumer 製品 Oracle の pass にしない。
- current main reference CI を fixed tuple acceptance の証拠にしない。
- `status=pass` は workflow 集約値であり、case verdict ではない。case verdict は個別 expected/observed、run URL、requirement/outcome を見て決める。
- `unsupported` は capability absent の事実記録であり、Required acceptance を満たさない。handoff 表では `verdict` に acceptance 判定を残し、`outcome` に artifact 値を残す。
- tuple currency は独立 row とする。fixed tuple が current main から古い場合、re-pin は `NotRun`、owner は tuple gate owner、再検証条件は新 tuple の pin と両 consumer resolved SHA の実走である。

### #294 への引き渡し最小 payload

#294 側で再 pin・再実行判定に使う最小 payload は次の3層である。

1. tuple identity: 3 repo の fixed SHA、current main SHA、ahead/behind、workflow wiring source、consumer-verify contract/schemaVersion。
2. case rows: 上記 handoff unit の配列。少なくとも Ruviform 3OS feature matrix、AL/SV OBS logging/non-interference oracle、consumer-side GUI、real window GUI、plugin/native dock、macOS OS-L1、failure/degradation 分離、consumer-local Full CI を含める。
3. gap routing: `NotRun` / `Unsupported` ごとの owner、blocking capability、再検証条件、代用禁止の注記。

この payload の fixed tuple 実例は `evidence/rf281/obs06-case-ledger-8ed7cd7d.md` にある。cross-consumer lane evidence の機械可読集約は `evidence/rf281/consumer-evidence-cross-consumer-aggregate-run-47486605668.json` にある。これは handoff 表全体の formal ingest schema ではなく、同一 consumer-verify run の lane evidence を写した aggregate である。写像時に evidence source と verdict を再解釈しない。

## 追記: successor routing と cross-consumer aggregate schema v1（2026-12-09）

RF #294 と RF #219 は CLOSED である。両者は candidate tuple wiring と cross-repo contract の歴史的 owner であり、現行の再実行先ではない。現行 routing は次の3層に固定する。

| 責務 | 現行 owner |
| --- | --- |
| candidate tuple の dispatch・pin・per-consumer evidence 生成 | `.github/workflows/consumer-verify.yml` |
| daily 候補の scheduling / dispatch 判定 | `.github/workflows/daily-ci.yml` の `decide-consumer-verify` |
| 両 consumer evidence の集約と successor routing の記録 | `ci/consumer-verify/evidence.mjs aggregate` |

consumer 製品 owner は従来どおり AL `scarecrow173/audio-lens#127`、SV `scarecrow173/synvelis#28`、Synvelis GUI/native dock は `scarecrow173/synvelis#176` / `#177` とする。case ごとの owner routing は aggregate JSON の `cases[].owner_routing` に入れ、consumer owner が primary owner、共有基盤 lane が `additionalOwners` に残る。closed issue 番号を現行 owner へ再利用しない。

`aggregate` artifact は `schemaVersion: 1`、`kind: consumer-verify-cross-consumer-aggregate` とする。入力は AudioLens/Synvelis 両方の schema v2 evidence であり、同一 `runId`・同一 `runAttempt`・同一 ruviform candidate・同一 contract を満たさない場合は fail-closed にする。consumer 内の `case_id` 重複も拒否する。workflow が複数の extra task を記録する場合、case_id は `<consumer>-extra-task-<task>` とし、task 名をそのまま suffix に使って一意かつ安定に区別する。同一 task が同じ evidence 内で重複した場合は区別せず、従来どおり真正の `case_id` 重複として拒否する。

`cases[].key` は次の境界で verdict を一意に帰属させる。

- `consumer` / `case_id`
- `candidate_tuple`（ruviform candidate SHA、consumer resolved SHA、contract）
- `fixture_version`
- `os` / `arch` / `os_ver`

`verdict` の写像は evidence outcome をそのまま case verdict 語彙へ移すだけであり、意味を書き換えない。`pass` は `Pass`、`fail` は `Fail`、`unsupported` は `Unsupported`、`not_run` と lane-derived `skipped` は `NotRun` とする。これは最終 acceptance 判定ではなく、overall acceptance では capability-absent `Unsupported` を別途 `NotRun` と区別して扱う。workflow 集約の `status=pass` を個別 case の `Pass` に使わず、一方の consumer の verdict を他方へ移譲しない。fixture/OS metadata が入力 artifact に無い場合は推測せず explicit null にする。workflow は今後の run で `arch` と `os_ver` を lane row へ記録するが、既存 run 47486605668 の artifact には `arch` / `os_ver` がないため、fixed tuple aggregate では null が残る。

`caseVerdicts` は consumer 別の `Pass` / `Fail` / `NotRun` / `Unsupported` 件数だけを数える。overall acceptance や cross-consumer tuple acceptance の Pass はここで導出しない。summary job は両 consumer artifact を download し、`aggregate` JSON を attempt-unique artifact `consumer-evidence-cross-consumer-aggregate-attempt-N` として upload する。download や validation が失敗した run は aggregate artifact を出さず、成功扱いにしない。

## 追記: fixed tuple 2cd871a5 の handoff payload（2026-12-10）

2026-12-10 の immutable reference snapshot 照合では、PR #1250 の positive real emitter evidence（consumer-verify run `48384770194`、ruviform `2cd871a5e17f0728cd93f59050b5d004e91231bf`、audio-lens `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`、synvelis `43684a6c2dcfc398f422b19951338224f0b70a43`）を上記 handoff unit へ正規化した。正本は `evidence/rf281/obs06-acceptance-handoff-2cd871a5.json` の `handoffCases`（47 lane rows + 7 acceptance gap rows）であり、人向け索引は `evidence/rf281/obs06-acceptance-handoff-2cd871a5.md`、case-level 台帳は `evidence/rf281/obs06-case-ledger-2cd871a5.md` とする。

この payload は formal handoff の routing input であり、handoff completion や overall acceptance Pass ではない。`obsEmitterEvidence` は evidence-only rows であり、`handoffCases` / lane verdict / overall acceptance へ昇格しない。fixed tuple は 2026-12-10T07:00:26Z snapshot の両 consumer lock pin `f72495a5`、ruviform main `e1fea42a`、AudioLens main `20926460`、Synvelis main `72beaecd` から古いため、reference-snapshot acceptance は `NotRun` のままである。この snapshot は immutable provenance であり、後続 main/lock 更新で書き換えない。再検証は新しい ruviform candidate と両 consumer resolved SHA を同一 run/attempt に固定した consumer-verify 再 dispatch を必要とする。

## 追記: provenance 契約（2026-12-11）

本 Issue の検証証跡は、検証対象（Verification Subject）と証跡保存 Commit（Evidence Commit）を分離する。Commit 自身の確定 SHA を当該 Commit 内へ埋め込むことは要求しない。これは Git の構造上成立せず、証跡追記のたびに要求が再発するためである。

```text
Immutable Verification Subject
    |  Execute verification
    v
Verification Result
    |  Persist evidence
    v
Evidence Commit
    |  Verify equivalence / delta externally
    v
Final-head Attestation
```

- **Verification Subject**: 検証時点で固定された対象。`evidence/rf281/final-head-validation/verification-manifest.json` の `verificationSubject` が repository、commit SHA、tree SHA、検証 scope、検証器、検証入力の識別情報を保持する。
- **Verification Result**: `verificationResult` が実行コマンド、exit code、CI run id/attempt、case 別結果、Artifact SHA-256、git blob SHA、検証環境、未実施範囲を保持する。
- **Evidence Commit**: Verification Result を永続化する Commit。manifest を含む Commit の SHA は内部に記録せず、`git log -1 --format=%H -- evidence/rf281/final-head-validation/verification-manifest.json` または PR head で外部から識別する（`evidence/rf1248/manifest.json` と同じ方式）。
- **Final-head Attestation**: Subject と最終 HEAD の関係は Commit 外部で確定する。第一の根拠は `evidence/rf281/verify-provenance.mjs` が実行する再計算可能な検証記録（subject の祖先関係、scope 交差、Artifact digest を機械検査する）。第二は Evidence Head に対する `ci.yml` workflow_dispatch run であり、GitHub Check Run / Artifact として外部に残る。PR 本文は人間向け参照に留め、機械的契約の唯一の根拠にしない。Attestation のためだけの Commit 連鎖は作らない。
- **Verification Equivalence**: Subject 検証後の Commit は `verificationSubject.verificationInputs` との交差で判定する。対象には production code、build config、Cargo dependency resolution、workflow、検証 script、fixture、期待値、入力 Artifact、集約・判定ロジックを含む。`evidence/**` 配下でも strict-ingest の入力 Artifact（両 consumer evidence JSON・保存済み aggregate）や `verify-provenance.mjs` 自身は検証対象であり、ledger・説明文・検証出力のみが非対象である。交差が空なら `EquivalentToVerifiedSubject`、HEAD が Subject と一致すれば `ExactHeadVerified` と区別して記録し、交差があれば等価としない。

negative control は既存の `ci/consumer-verify` contract test（`mise run test-ci-consumer-verify`）と `verify-provenance.mjs` の digest/scope 検査で担保する。検証対象 SHA の不一致、入力 Artifact 改変、検証器・Oracle 変更（`ci/consumer-verify/**`・`verify-provenance.mjs` は verificationInputs）、Case identity 不一致、必須 Artifact 欠落、古い結果の誤転用（run/attempt・tuple identity の fail-closed 照合）を検出できる。

## 追記: formal handoff determination（2026-12-11）

上記 handoff payload（`handoffCases` 54 行）を正式 Handoff として確定した。正本は `evidence/rf281/obs06-handoff-determination-2026-12-11.md` であり、Case 単位の Case ID / Property / Requirement / Verdict / Evidence / Primary Owner / Additional Owner / Tracking Issue / Trigger / Acceptance Impact を確定し、Handoff 成立条件 6 項目と有限 DoD 8 項目の評価、Close 判定を記録する。

- Handoff は成立する。全 case の Owner は実在する OPEN Issue または運用 Gate（`consumer-verify.yml` + `daily-ci.yml decide-consumer-verify`、`ci.yml` observability-verify lanes、consumer repo の Full CI）に接続され、CLOSED Issue（RF #219/#294/#598/#628〜#631）は機構参照に限定する。
- payload `owner_routing` からの確定差分（SV #114 を SV 製品 GUI E2E の Primary に、SV #115 を deterministic recording oracle・仮想 Endpoint 録音の Primary に、SV #976/RF #1259 を CI 失敗追跡の Additional に確定）は determination §5 に記録する。
- `formal-cross-consumer-handoff` case の責務（gate owner が payload を消費し successor routing を確定する）は本追記と Issue #281 本文同期をもって履行する。payload 上の verdict は証拠時点の NotRun を保持し、Pass に変更しない。
- Issue #281 の Close 判定は determination §8 の通り条件付き不可。provenance verifier の hardening（residual-closure 指示 §3.3〜§3.4、別 slice 進行中）が merge され受入が記録された時点で再評価する。consumer 側の未達 case（GUI-L2/EXT-L3/full CI 等）は各 Owner で継続管理し、本 Issue の終了条件にしない。
- 運用 Gate の現行状態（`decide-consumer-verify` の `budget-exhausted`）は determination §6 に記録する。構造的な Handoff 不足ではなく、手動 dispatch または unverifiable 履歴の経年で再開する。

## 追記: provenance 検証器の fail-closed 化（2026-12-12）

上記契約を実装する `evidence/rf281/verify-provenance.mjs` は fail-closed に hardening された。設計（Immutable Verification Subject / Verification Result / Evidence Commit / Equivalence / External Attestation / Fixed Tuple）と manifest schema は変更しない。検証は `--head <sha>`（既定 HEAD）の Git object に束縛された manifest / digests を `git cat-file` / `git rev-parse` で読み、working tree の内容を対象 Commit の証跡として扱わない。`--external` は filesystem の manifest / digests を読む診断モードであり、出力に非 authoritative と明示する。検査項目は manifest schema（必須 field・SHA 形式・`verificationInputs` の妥当性・重複/矛盾・必須入力集合・`strictIngestInputs` が audiolens / synvelis の両方を名指すこと・`provenanceContract` が契約文書を参照すること・`verificationEquivalence.recordedClassification` が既知 class であること）、subject SHA / tree / 祖先関係、scope 等価（`EquivalentToVerifiedSubject` / `ExactHeadVerified` を区別し、squash・rebase・cherry-pick・同一 tree 異 commit は merge-base と tree diff で判定）、`recordedClassification` と再計算 class の一致、artifact digests（必須 Artifact 集合は検証器内の固定 lane/artifact 表 `REQUIRED_COMMANDS` と固定契約 surface（`REQUIRED_CONTRACT_ARTIFACTS`: 契約文書と検証器自身）から導出し、manifest の command record 削除では縮まない。欠落 lane・想定外 lane・log 差し替え・digest 欠落・改変・件数のみの Pass を拒否）、strict-ingest の digest 再計算と command 記録との整合（同一 path の重複・strictIngestInputs に対応しない入力を明示 Reject）を含む。`docs/**` は一律非入力ではなく、本契約が参照する `docs/designs/issue-281-obs-consumer-oracle-lanes.md` は必須 `verificationInputs` であり scope 等価の対象であり、かつ必須 artifact（digest entry の削除は `artifact-coverage` が Reject する）である。契約テストは `mise run test-rf281-provenance`（`evidence/rf281/tests/verify-provenance.test.mjs`）が一時 git fixture で positive / negative control を実行する。
