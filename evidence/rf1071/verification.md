# rf#1071 host provenance query verification evidence

対象: `feature/1071-host-provenance-query`。implementation commit `4dbf373c` に最新 `origin/main` `8fcaa773b8ceab010078317f13c06a0b245533f1` を merge した `5c66463a55e4eec57bc553a02a132c36de238535` を検証した。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。これはローカル変更範囲の canonical mise 検証であり、merge後CI/3OS/full laneの統合検証ではない。

## Final-head identity

- implementation/docs verification head: `5c66463a55e4eec57bc553a02a132c36de238535`
- merged `origin/main`: `8fcaa773b8ceab010078317f13c06a0b245533f1`
- run started: `2026-11-30T10:02:20Z`
- run completed: `2026-11-30T10:10:28Z`
- raw logs: `evidence/rf1071/local/*.txt`
- evidence note: canonical lane 実行時点で implementation/test code は merge commit に固定されていた。lane 後の変更は evidence aggregation と test-spec wording の証拠整合修正だけであり、production/implementation code は変更していない。

## 判定マトリクス（canonical = mise）

| lane | command | verdict | exit | started UTC | completed UTC | raw log |
| --- | --- | --- | ---: | --- | --- | --- |
| `fmt-check` | `mise run fmt-check` | Pass | 0 | 2026-11-30T10:02:20Z | 2026-11-30T10:02:34Z | `evidence/rf1071/local/fmt-check.txt` |
| `check-ruviform-plugin-core` | `mise run check ruviform-plugin-core` | Pass | 0 | 2026-11-30T10:02:35Z | 2026-11-30T10:02:37Z | `evidence/rf1071/local/check-ruviform-plugin-core.txt` |
| `lint-ruviform-plugin-core` | `mise run lint ruviform-plugin-core` | Pass | 0 | 2026-11-30T10:02:38Z | 2026-11-30T10:02:45Z | `evidence/rf1071/local/lint-ruviform-plugin-core.txt` |
| `test-ruviform-plugin-core` | `mise run test ruviform-plugin-core` | Pass | 0 | 2026-11-30T10:02:45Z | 2026-11-30T10:02:53Z | `evidence/rf1071/local/test-ruviform-plugin-core.txt` |
| `check-ruviform-plugin-export` | `mise run check ruviform-plugin-export` | Pass | 0 | 2026-11-30T10:02:53Z | 2026-11-30T10:02:56Z | `evidence/rf1071/local/check-ruviform-plugin-export.txt` |
| `lint-ruviform-plugin-export` | `mise run lint ruviform-plugin-export` | Pass | 0 | 2026-11-30T10:02:57Z | 2026-11-30T10:03:01Z | `evidence/rf1071/local/lint-ruviform-plugin-export.txt` |
| `test-ruviform-plugin-export` | `mise run test ruviform-plugin-export` | Pass | 0 | 2026-11-30T10:03:01Z | 2026-11-30T10:03:17Z | `evidence/rf1071/local/test-ruviform-plugin-export.txt` |
| `check-ruviform-plugin-host` | `mise run check ruviform-plugin-host` | Pass | 0 | 2026-11-30T10:03:18Z | 2026-11-30T10:03:44Z | `evidence/rf1071/local/check-ruviform-plugin-host.txt` |
| `lint-ruviform-plugin-host` | `mise run lint ruviform-plugin-host` | Pass | 0 | 2026-11-30T10:03:46Z | 2026-11-30T10:04:17Z | `evidence/rf1071/local/lint-ruviform-plugin-host.txt` |
| `test-ruviform-plugin-host` | `mise run test ruviform-plugin-host` | Pass | 0 | 2026-11-30T10:04:17Z | 2026-11-30T10:04:52Z | `evidence/rf1071/local/test-ruviform-plugin-host.txt` |
| `check-ruviform-audio-plugin-bridge` | `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T10:04:52Z | 2026-11-30T10:04:55Z | `evidence/rf1071/local/check-ruviform-audio-plugin-bridge.txt` |
| `lint-ruviform-audio-plugin-bridge` | `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T10:04:55Z | 2026-11-30T10:05:00Z | `evidence/rf1071/local/lint-ruviform-audio-plugin-bridge.txt` |
| `test-ruviform-audio-plugin-bridge` | `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T10:05:00Z | 2026-11-30T10:05:08Z | `evidence/rf1071/local/test-ruviform-audio-plugin-bridge.txt` |
| `check-ruviform-audio` | `mise run check ruviform-audio` | Pass | 0 | 2026-11-30T10:05:08Z | 2026-11-30T10:05:10Z | `evidence/rf1071/local/check-ruviform-audio.txt` |
| `lint-ruviform-audio` | `mise run lint ruviform-audio` | Pass | 0 | 2026-11-30T10:05:10Z | 2026-11-30T10:05:12Z | `evidence/rf1071/local/lint-ruviform-audio.txt` |
| `test-ruviform-audio` | `mise run test ruviform-audio` | Pass | 0 | 2026-11-30T10:05:12Z | 2026-11-30T10:05:18Z | `evidence/rf1071/local/test-ruviform-audio.txt` |
| `check-l1-real-plugin` | `mise run check-l1-real-plugin` | Pass | 0 | 2026-11-30T10:05:18Z | 2026-11-30T10:05:23Z | `evidence/rf1071/local/check-l1-real-plugin.txt` |
| `lint-l1-real-plugin` | `mise run lint-l1-real-plugin` | Pass | 0 | 2026-11-30T10:05:23Z | 2026-11-30T10:05:28Z | `evidence/rf1071/local/lint-l1-real-plugin.txt` |
| `test-l1-real-plugin` | `mise run test-l1-real-plugin` | Pass | 0 | 2026-11-30T10:05:28Z | 2026-11-30T10:10:28Z | `evidence/rf1071/local/test-l1-real-plugin.txt` |

19 laneはすべて exit 0。`ruviform-plugin-export` と `ruviform-audio` の check/lint/test は wire v12 child runner と offline consumer failure surface を直接触る変更に対する比例検証として追加した。補助的な cargo direct実行は検証根拠に使っていない。

## real ABI outcome matrix

| ABI | positive confirmation | host provenance positive | provenance instance mismatch | provenance binary mismatch | render digest mismatch | split probe | capture negative |
| --- | --- | --- | --- | --- | --- | --- | --- |
| vst3 | Pass / verified_issued=true | descriptor/artifact/ABI/host mode/adapter revision/instance binding all true | Fail / `provenance_instance_mismatch` / instance_binding=false / verified_issued=false | Fail / `provenance_binary_mismatch` / artifact=false / verified_issued=false | Fail / `render_program_digest_mismatch` / digest_match=false / verified_issued=false | Fail / oracle_mismatch / digest_match=true / verified_issued=false | Pass / verified_issued=false |
| clap | Pass / verified_issued=true | descriptor/artifact/ABI/host mode/adapter revision/instance binding all true | Fail / `provenance_instance_mismatch` / instance_binding=false / verified_issued=false | Fail / `provenance_binary_mismatch` / artifact=false / verified_issued=false | Fail / `render_program_digest_mismatch` / digest_match=false / verified_issued=false | Fail / oracle_mismatch / digest_match=true / verified_issued=false | Pass / verified_issued=false |

- positive confirmationは両ABIとも `Pass` かつ `verified_issued=true`。production scan/load/instantiate/activate/start/attach/graph/render経路で、child/adapterが観測した descriptor identity/version、実 artifact SHA-256、ABI、host mode `OutOfProcess`、adapter crate revision `0.1.0`、parent-authoritative instance bindingがすべて一致した。
- `provenance_instance_mismatch` は measurement instance と target instanceを分け、bridge projectionを `Unknown` に fail-closedさせた。`verified_issued=false` で generated outputは作らなかった。
- `provenance_binary_mismatch` は同一instanceのまま測定後の binaryを別内容へ差し替え、artifact mismatchを `Unknown` に fail-closedさせた。`verified_issued=false` で generated outputは作らなかった。
- `render_program_digest_mismatch` は既存AC6の runtime digest gateを維持し、`preflight_rejected=false` ながら render前に停止した。
- callback chunk 128 probeは provenance/digest一致にもかかわらず既存の sub-`max_frames` oracle mismatchで `Fail`、`verified_issued=false`。この sliceで positive化していない。
- AC8 matrixは後退させていない: missing artifact、scope mismatch、crash abort/exit42、timeout hangが両ABIに記録され、failure kindを provenance/digest mismatchへ潰していない。capture provenance negative matrixも両ABIで negative validationとして `Pass`。

## schema v5

`RF1071_OUTCOME_JSON` case schemaは `rf1071-offline-outcome/5`、aggregate schemaは `rf1071-offline-run/5`。v4の capture provenance/artifact/failure分類と runtime transport digest fieldsを維持しつつ、`provenance` object（`query_status`、descriptor/artifact/ABI/host mode/adapter revision/instance bindingの一致結果、detail）を追加した。legacy caseには `provenance=null` を明示し、host provenance query非対応経路と区別できる。top-level `adapter_revision` は adapter crate versionであり、旧schemaの git revision semanticとは別物として記録する。

## pstack Verification 分類

### Runtime Verification — Pass

指定19 canonical laneが Windows x86_64で exit 0。real ABI VST3/CLAP production scan/load/instantiate/activate/start/attach/graph/render経路で、positive baseline confirmationが bit-exact oracle一致・runtime digest一致・host provenance全次元一致かつ `verified_issued=true`。instance/binary mismatch fixtureは production L1経路で fail-closedし、Verifiedへ昇格しなかった。callback chunk 128の既存 failureと crash/timeout/missing artifact/scope mismatch分類も維持した。

### Formal Verification — NotRun

この sliceに実行すべき formal verification laneや機械証明 artifactは定義されていない。constructor/projection regressionと real ABI runtime evidenceを Formal Verificationの Passとはみなさない。

### pstack session subagent review — NotRun

Coordinatorのタスク契約が session subagents/swarm/poteto-agent を禁止し、親セッション direct作業を指定したため起動していない。

## NotRun / residual

- `*-full`、Feature Matrix、MSRV、3OS横断はローカル必須検証では NotRun。branch CI / merge後 CI / Daily CIへ委譲する。
- host provenance queryは adapterが実際に観測できる fixture sliceで Verified。任意の市販plugin、macOS bundle表象、Created boundaryのabi captureへ一般化しない。
- sub-`max_frames` positive化、consumer利用、Created boundary、echo-mismatch/expiry real ABI拡張は未対応。
- docs indexは Coordinator-ownedであり、本 Workerは編集・再生成していない。
