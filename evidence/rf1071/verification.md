# rf#1071 render program digest runtime verification evidence

対象: `feature/1071-render-digest-runtime` の working tree。base/merged `origin/main` は `36867defc8db395768ddf397bfe746466dcb8542` であり、検証開始時点で最新 main との差分はなかった。環境は Windows x86_64 MINGW64、rustc 1.99.1、mise 2026.11.2。これはローカル変更範囲の検証であり、merge後CI/3OS/full laneの統合検証ではない。

## Final-head identity

- implementation/docs verification head: 未コミット working tree（`source_file_sha256` で内容を特定）
- base `origin/main`: `36867defc8db395768ddf397bfe746466dcb8542`
- run started: `2026-11-30T05:10:35Z`
- run completed: `2026-11-30T05:13:17Z`
- raw logs: `local/digest-runtime-windows-x86_64/`
- evidence note: implementation/docs/evidenceは同一論理変更として後続コミットへ含める。lane実行後の変更は evidence aggregationと docs wording修正だけであり、implementation/test codeは変更していない。

## 判定マトリクス（canonical = mise）

| lane | command | verdict | exit | started UTC | completed UTC | raw log |
| --- | --- | --- | ---: | --- | --- | --- |
| `fmt-check` | `mise run fmt-check` | Pass | 0 | 2026-11-30T05:10:35Z | 2026-11-30T05:10:47Z | `local/digest-runtime-windows-x86_64/fmt-check.txt` |
| `check-ruviform-audio-plugin-bridge` | `mise run check ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T05:10:47Z | 2026-11-30T05:10:51Z | `local/digest-runtime-windows-x86_64/check-ruviform-audio-plugin-bridge.txt` |
| `lint-ruviform-audio-plugin-bridge` | `mise run lint ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T05:10:51Z | 2026-11-30T05:10:54Z | `local/digest-runtime-windows-x86_64/lint-ruviform-audio-plugin-bridge.txt` |
| `test-ruviform-audio-plugin-bridge` | `mise run test ruviform-audio-plugin-bridge` | Pass | 0 | 2026-11-30T05:10:54Z | 2026-11-30T05:11:03Z | `local/digest-runtime-windows-x86_64/test-ruviform-audio-plugin-bridge.txt` |
| `check-ruviform-plugin-test-vst3` | `mise run check ruviform-plugin-test-vst3` | Pass | 0 | 2026-11-30T05:12:56Z | 2026-11-30T05:12:57Z | `local/digest-runtime-windows-x86_64/check-ruviform-plugin-test-vst3.txt` |
| `lint-ruviform-plugin-test-vst3` | `mise run lint ruviform-plugin-test-vst3` | Pass | 0 | 2026-11-30T05:12:57Z | 2026-11-30T05:12:59Z | `local/digest-runtime-windows-x86_64/lint-ruviform-plugin-test-vst3.txt` |
| `test-ruviform-plugin-test-vst3` | `mise run test ruviform-plugin-test-vst3` | Pass | 0 | 2026-11-30T05:12:59Z | 2026-11-30T05:13:05Z | `local/digest-runtime-windows-x86_64/test-ruviform-plugin-test-vst3.txt` |
| `check-ruviform-plugin-test-clap` | `mise run check ruviform-plugin-test-clap` | Pass | 0 | 2026-11-30T05:13:05Z | 2026-11-30T05:13:07Z | `local/digest-runtime-windows-x86_64/check-ruviform-plugin-test-clap.txt` |
| `lint-ruviform-plugin-test-clap` | `mise run lint ruviform-plugin-test-clap` | Pass | 0 | 2026-11-30T05:13:07Z | 2026-11-30T05:13:09Z | `local/digest-runtime-windows-x86_64/lint-ruviform-plugin-test-clap.txt` |
| `test-ruviform-plugin-test-clap` | `mise run test ruviform-plugin-test-clap` | Pass | 0 | 2026-11-30T05:13:09Z | 2026-11-30T05:13:17Z | `local/digest-runtime-windows-x86_64/test-ruviform-plugin-test-clap.txt` |
| `check-l1-real-plugin` | `mise run check-l1-real-plugin` | Pass | 0 | 2026-11-30T05:11:41Z | 2026-11-30T05:11:44Z | `local/digest-runtime-windows-x86_64/check-l1-real-plugin.txt` |
| `lint-l1-real-plugin` | `mise run lint-l1-real-plugin` | Pass | 0 | 2026-11-30T05:11:44Z | 2026-11-30T05:11:46Z | `local/digest-runtime-windows-x86_64/lint-l1-real-plugin.txt` |
| `test-l1-real-plugin` | `mise run test-l1-real-plugin` | Pass | 0 | 2026-11-30T05:11:46Z | 2026-11-30T05:12:38Z | `local/digest-runtime-windows-x86_64/test-l1-real-plugin.txt` |

13 laneはすべて exit 0。補助的な cargo direct実行は検証根拠に使っていない。

## real ABI outcome matrix

| ABI | baseline confirmation | runtime digest positive | digest mismatch negative | split probe | capture negative |
| --- | --- | --- | --- | --- | --- |
| vst3 | Pass / verified_issued=true | match=true | Fail / render_program_digest_mismatch / verified_issued=false | Fail / verified_issued=false / digest_match=true | Pass / verified_issued=false |
| clap | Pass / verified_issued=true | match=true | Fail / render_program_digest_mismatch / verified_issued=false | Fail / verified_issued=false / digest_match=true | Pass / verified_issued=false |

- positive confirmationは両ABIとも `Pass` かつ `verified_issued=true`。render直前に actual `RenderSpec`、driver transport command、install済み event plan、feeder input programから再計算した digestは attestation/evidence digestと一致した。
- `render_program_digest_mismatch` は両ABIとも `Fail`、failure kind `render_program_digest_mismatch`、`transport_program_digest_match=false`、`verified_issued=false`。digestは attach時に観測できないため `preflight_rejected=false` だが、runtime gateが render前に停止し generated outputを作らなかった。
- measurement/confirmation/split/crash-timeout legsでは runtime digestと attested digestが一致した。callback chunk 128 probeは digest一致にもかかわらず既存の sub-`max_frames` 非不変性により `Fail`、`verified_issued=false` であり、この sliceで positive化していない。
- AC8 matrixは後退させていない: missing artifact、scope mismatch、crash abort/exit42、timeout hangが両ABIに記録され、failure kindを digest mismatchへ潰していない。capture provenance negative matrixも両ABIで negative validationとして `Pass`。

## schema v4

`RF1071_OUTCOME_JSON` case schemaは `rf1071-offline-outcome/4`。v3の capture provenance/artifact/failure分類を維持しつつ、`runtime_transport_program_sha256` と `transport_program_digest_match` を追加した。digest gate非到達の synthetic classifier controlでは両fieldが `null` であり、positive/negative実走と区別できる。

## pstack Verification 分類

### Runtime Verification — Pass

指定13 canonical laneが Windows x86_64で exit 0。real ABI VST3/CLAP production scan/load/instantiate/activate/start/attach/graph/render経路で、positive baseline confirmationが bit-exact oracle一致かつ runtime digest一致、digest mismatch fixtureが render前に fail-closedで停止した。callback chunk 128の既存 failureは維持し、crash/timeout/missing artifact/scope mismatchの既存分類も維持した。

### Formal Verification — NotRun

この sliceに実行すべき formal verification laneや機械証明 artifactは定義されていない。constructor/projection regressionと real ABI runtime evidenceを Formal Verificationの Passとはみなさない。

### pstack session subagent review — NotRun

Coordinatorのタスク契約が session subagents/swarm/poteto-agent を禁止し、親セッション direct作業を指定したため起動していない。

## NotRun / residual

- `*-full`、Feature Matrix、MSRV、3OS横断はローカル必須検証では NotRun。branch CI / merge後 CI / Daily CIへ委譲する。
- host provenance query、sub-`max_frames` positive化、consumer利用、Created boundary、echo-mismatch/expiry real ABI拡張は未対応。
- docs indexは Coordinator-ownedであり、本 Workerは編集・再生成していない。
