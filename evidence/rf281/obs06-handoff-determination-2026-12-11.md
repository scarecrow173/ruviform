# OBS-06 formal handoff determination — 2026-12-11

対象: [ruviform #281](https://github.com/scarecrow173/ruviform/issues/281)（OBS-06 Cross-Consumer 検証 Gate）の正式 Handoff 確定と有限 DoD 評価。

根拠: ワークスペース指示 `residual-closure-2026-12-11.md` §3.5〜§3.6・§8。目的は Gate 構築を継続可能な形で運用へ引き渡し、Issue を有限完了可能な状態にすることであり、将来 Revision に対する継続検証を本 Issue の終了条件にしない。

入力（すべて commit 済み evidence）:

- `evidence/rf281/obs06-acceptance-handoff-2cd871a5.json` / `.md` — `kind=obs06-cross-consumer-acceptance-handoff`、schemaVersion 2、`handoffCases` 54 行
- `evidence/rf281/obs06-case-ledger-2cd871a5.md` — 同一 tuple の case ledger
- `evidence/rf281/obs-positive-real-emitter.md` — 実 emitter positive evidence（run 48384770194）
- `evidence/rf281/obs-per-case-ingest.md` — per-case ingest の positive/negative control
- `evidence/rf281/final-head-validation/` — provenance manifest schemaVersion 3 と検証 lane 記録

## 1. Case universe と evidence 基盤

- Case 集合は payload `handoffCases` 54 行をそのまま使う（lane 47 行 + acceptance gap 7 行）。新しい Case Matrix は作成しない（directive §3.5）。`case_id` は payload の値を変更しない。
- Fixed tuple: ruviform `2cd871a5e17f0728cd93f59050b5d004e91231bf` / audio-lens `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0` / synvelis `43684a6c2dcfc398f422b19951338224f0b70a43`、contract `consumer-verify-tuple/v2`。
- Evidence run: [48384770194](https://github.com/scarecrow173/ruviform/actions/runs/48384770194)（attempt 1、`workflow_dispatch`、conclusion `success`）。consumer evidence 3 artifact（audio-lens / synvelis / cross-consumer aggregate）は `evidence/rf281/consumer-evidence-*-run-48384770194.json` として commit 済み。
- Payload 記録の verdict 分布（再解釈しない）: **Pass 38 / NotRun 10 / Unsupported 5 / Fail 1**。ownerType 別: mechanism 11 / issue 36 / acceptance-gap 7。
- `tupleCurrency.status = stale-for-reference-snapshot`: fixed tuple は 2026-12-10 snapshot の両 consumer lock pin `f72495a5`・ruviform main `e1fea42a`・両 consumer main から古い。reference-snapshot tuple の受入は `NotRun` のまま。tuple 更新時は新 candidate + 両 consumer resolved SHA を同一 run/attempt に固定して consumer-verify を再 dispatch し、本 tuple の証拠を転用しない。
- `obsEmitterEvidence` 30 行は evidence-only であり、case verdict・overall acceptance に昇格しない（payload `handoffFormat.note` の規則を維持）。

## 2. Owner landscape の実在・現行確認（2026-12-11）

全参照先を `gh` で state・title・本文を照合した。CLOSED の Issue は機構・fixture の歴史的 Owner としてのみ記し、追跡先（Tracking Issue）にはしない。

| 参照先 | state | 役割（本文照合） |
| --- | --- | --- |
| `scarecrow173/audio-lens#127` | OPEN | AL 継続追従・compat Owner。OBS logging 既定 OFF/CLI/f64/privacy、GUI headless と実 Window を分離して追跡 |
| `scarecrow173/synvelis#28` | OPEN | SV 継続 Ruviform 採用 Owner。Recording PCM/RT/Project/MIDI/Plugin GUI の独立 Oracle、consumer-verify lane 結果の管理。GUI 実操作は #114、実 Plugin は #176、Theme は #177 と本文で明記 |
| `scarecrow173/synvelis#114` | OPEN | SV-GUI-05 GPUI Native Product E2E・Plugin Dock Gate・OS/Consumer 受入。SV の最終製品 GUI E2E Owner |
| `scarecrow173/synvelis#115` | OPEN | RCD-01 実 Audio Device 録音統合（同一 Clock・Multi-track・Raw Capture Fidelity）。deterministic recording oracle と仮想 Endpoint 録音経路の製品 Owner |
| `scarecrow173/synvelis#176` | OPEN | SV-GPUI-02 実 Plugin GUI の GPUI Dock 統合・UX・OS 別受入 Gate。PD-01〜07 の製品 Owner。#114 を最終製品 E2E として明記 |
| `scarecrow173/synvelis#177` | OPEN | SV-GPUI-03 Theme/Workspace Preset。Plugin Dock 内部画素は対象外で L3 は #176 へ分離と本文明記 |
| `scarecrow173/synvelis#976` | OPEN | synvelis main CI failure tracker（`[CI failure][main] Full CI failed`） |
| `scarecrow173/ruviform#1259` | OPEN | ruviform main CI failure tracker（`[CI failure][main] Full CI failed`） |
| `scarecrow173/ruviform#281` | OPEN | 本 Issue（gate owner） |
| `.github/workflows/consumer-verify.yml` + `daily-ci.yml decide-consumer-verify` | 現行 | tuple 検証 dispatch と実行契機の運用 Gate。daily 実行中（§6 参照） |
| RF #219/#294/#598/#628/#629/#630/#631 | CLOSED | 歴史的/機構 Owner。tuple 集約・fixture・harness の機構は現存するが、追跡先としては使わない |

## 3. Case 単位 Handoff 確定表（54 行）

列の定義: Case ID / Property（保証対象）/ Requirement / Verdict（payload 記録値）/ Evidence（run・artifact）/ Primary Owner / Additional Owner / Tracking Issue / Trigger（再検証条件）/ Acceptance Impact（未達時に提供できないもの）。

Evidence 列の略記: `48384770194` = run URL + `evidence/rf281/consumer-evidence-<scope>-run-48384770194.json`（audio-lens / synvelis / cross-consumer-aggregate）。gap 行は個別に記す。

Owner 表記: `consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate）` は Issue を持たない機構 Owner で、case 単位の追跡は各 run の aggregate `owner_routing` と本表が担う。`RF #6xx（CLOSED・機構現存）` は Additional Owner の機構参照であり、単独では Handoff を構成しない。

| Case ID | Property | Requirement | Verdict | Evidence | Primary Owner | Additional Owner | Tracking Issue | Trigger | Acceptance Impact |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| audiolens-dep-access | AL dependency access の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| audiolens-manifest-pin | AL manifest pin / resolved SHA の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| audiolens-manifest-fetch | AL manifest fetch / dependency resolution の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| audiolens-lock-check | AL Cargo.lock pin 整合の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| audiolens-check-full | AL workspace check-full 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-cli-smoke-build | AL CLI smoke build 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-cli-headless | AL CLI headless 実行互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-test-full | AL test-full 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-rf628-oracle | AL deterministic recording oracle（RF #628 fixture、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | RF #628（deterministic fixture harness、CLOSED・機構現存） | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | AL 側 deterministic oracle の Pass のみ。Synvelis への転用なし |
| audiolens-obs-logging-oracle | AL OBS logging 契約 oracle（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-obs-noninterference-oracle | AL OBS 非干渉 oracle（解析/privacy、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-ui-vendor-sync | AL UI vendor sync 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-rev-vendor | AL ruviform rev vendor 整合（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-ui-setup | AL UI setup 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-ui-check | AL UI check 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-ui-test | AL UI headless test 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| audiolens-extra-aggregate | AL extra dispatch input の集約（OS-L1） | Required | NotRun | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | extra dispatch input 集約の受入を提供できない（当該 tuple で NotRun） |
| audiolens-gui-boundary | ruviform candidate GUI driver contract（boundary、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml candidate GUI contract lane（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | ruviform candidate GUI contract または consumer wiring の修正後、同一 tuple で consumer-verify を再 dispatch | candidate GUI contract の Pass は当該 fixed tuple のみ。製品 GUI 受入ではない |
| audiolens-gui-semantic | ruviform candidate GUI driver contract（semantic、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | consumer-verify.yml candidate GUI contract lane（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | ruviform candidate GUI contract または consumer wiring の修正後、同一 tuple で consumer-verify を再 dispatch | candidate GUI contract の Pass は当該 fixed tuple のみ。製品 GUI 受入ではない |
| audiolens-gui-consumer-side | AL consumer GUI headless fixture 受入（OS-L1） | Required | NotRun | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | AL consumer GUI headless fixture の実装/修正後、同一 tuple で consumer-verify を再 dispatch | AL consumer GUI headless 受入を提供できない（fixture 未実装） |
| audiolens-gui-real-window | AL Windows 実 Window GUI-L2 受入 | Required | Unsupported | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | RF #631（real-window harness、CLOSED・機構現存） | scarecrow173/audio-lens#127 | interactive Windows lane（RF #631 real-window runner 系）で exact tuple を受入後、consumer-verify を再 dispatch | AL の Windows 実 Window GUI-L2 受入を提供できない。headless Pass で代替不可 |
| audiolens-macos-os | AL macOS OS-L1 受入（native build/link/headless） | Required | Unsupported | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-audiolens-run-48384770194.json | AudioLens #127 | — | scarecrow173/audio-lens#127 | AL consumer-owned macOS CI lane を exact consumer SHA で完走後、consumer-verify を再 dispatch | AL macOS OS-L1 の consumer 受入を提供できない |
| synvelis-dep-access | SV dependency access の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| synvelis-manifest-pin | SV manifest pin / resolved SHA の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| synvelis-manifest-fetch | SV manifest fetch / dependency resolution の tuple wiring（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | consumer-verify.yml + daily-ci decide-consumer-verify（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | tuple wiring/evidence transport の回帰を検出できない。Pass は当該 fixed tuple のみ有効 |
| synvelis-rev-check | SV ruviform rev check 整合（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-check-full | SV check-full 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-test-full | SV test-full 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-test-rt | SV RT test 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-headless-deps | SV headless dependency 整合（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-rf628-oracle | SV deterministic recording oracle（RF #628 fixture、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #115 | RF #628（deterministic fixture harness、CLOSED・機構現存） | scarecrow173/synvelis#115 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | SV 側 deterministic oracle の Pass のみ。AudioLens への転用なし |
| synvelis-rf628-oracle-rt-alloc | SV RT allocation deterministic oracle（RF #628 fixture、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #115 | RF #628（deterministic fixture harness、CLOSED・機構現存） | scarecrow173/synvelis#115 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | SV RT-alloc oracle の Pass のみ。他 consumer への転用なし |
| synvelis-obs-logging-oracle | SV OBS logging 契約 oracle（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-obs-noninterference-oracle | SV OBS 非干渉 oracle（PCM/RT/project/privacy、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-ui-vendor-sync | SV UI vendor sync 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-ui-setup | SV UI setup 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-ui-check | SV UI check 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-ui-test | SV UI headless test 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-ui-build | SV UI build 互換（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-rev-full | SV ruviform rev full 整合（OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | 当該 fixed tuple の Pass のみ。current tuple・製品受入への転用なし |
| synvelis-extra-aggregate | SV extra dispatch input の集約（OS-L1） | Required | NotRun | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | extra dispatch input 集約の受入を提供できない（当該 tuple で NotRun） |
| synvelis-gui-boundary | ruviform candidate GUI driver contract（boundary、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | consumer-verify.yml candidate GUI contract lane（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | ruviform candidate GUI contract または consumer wiring の修正後、同一 tuple で consumer-verify を再 dispatch | candidate GUI contract の Pass は当該 fixed tuple のみ。製品 GUI 受入ではない |
| synvelis-gui-semantic | ruviform candidate GUI driver contract（semantic、OS-L1） | Required | Pass | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | consumer-verify.yml candidate GUI contract lane（運用 Gate） | — | 運用 Gate（Issue 追跡なし。case routing は aggregate owner_routing と本表で管理） | ruviform candidate GUI contract または consumer wiring の修正後、同一 tuple で consumer-verify を再 dispatch | candidate GUI contract の Pass は当該 fixed tuple のみ。製品 GUI 受入ではない |
| synvelis-gui-consumer-side | SV consumer GUI headless fixture / scenario 受入（OS-L1） | Required | NotRun | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #114 | Synvelis #28（consumer-verify lane 配線） | scarecrow173/synvelis#114 | 所有 consumer または ruviform の変更 merge 後、同一 tuple で consumer-verify を再 dispatch | SV consumer GUI headless fixture の受入を提供できない（fixture 未実装） |
| synvelis-gui-real-window | SV Windows 実 Window GUI-L2 製品 E2E 受入 | Required | Unsupported | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #114 | Synvelis #176（plugin dock 次元）・RF #631（real-window harness、CLOSED・機構現存） | scarecrow173/synvelis#114 | SV #114 製品 Scenario の Windows 実操作受入後、consumer-verify を再 dispatch | SV の Windows 実 Window GUI-L2 製品受入を提供できない。headless Pass で代替不可 |
| synvelis-plugin-native-dock | SV 実 Plugin Native Dock EXT-L3 製品受入（PD-01〜07） | Required | Unsupported | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #176 | Synvelis #114（最終製品 E2E）・RF #630（ABI harness、CLOSED・機構現存） | scarecrow173/synvelis#176 | RF #630 実 ABI Test Native Editor + RF #631 実 Window Runner で exact tuple を受入後、consumer-verify を再 dispatch | SV 実 Plugin Native Dock の EXT-L3 製品受入を提供できない。Floating/Generic で代替不可 |
| synvelis-macos-os | SV macOS OS-L1 受入（native build/link/headless） | Required | Unsupported | https://github.com/scarecrow173/ruviform/actions/runs/48384770194 / evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | — | scarecrow173/synvelis#28 | SV consumer-owned macOS CI lane を exact consumer SHA で完走後、consumer-verify を再 dispatch | SV macOS OS-L1 の consumer 受入を提供できない |
| ruviform-obs-feature-matrix-3os | RF OBS feature matrix 3OS native build/link/test | Required | NotRun | run lookup 記録（payload acceptanceGaps。exact SHA の ci/full CI evidence なし） | RF #281（gate owner）+ ci.yml / daily-ci（運用 Gate） | RF #1259（ruviform main CI failure tracker、失敗発生時） | 運用 Gate（ci.yml observability-verify lanes）。失敗時は RF #1259 | exact SHA で ci.yml / full CI を実行し observability 3OS job の結果を記録 | 対象 tuple の RF OBS 3OS CI 証拠を本 Issue の受入として主張できない（current main は daily-ci が継続検証） |
| audiolens-exact-consumer-full-ci | AL consumer-local Full CI（exact SHA） | Required | NotRun | run なし（lookup 記録）。evidence/rf281/consumer-evidence-audiolens-run-48384770194.json が exact SHA の consumer-local Full CI 未実施を示す | AudioLens #127 | — | scarecrow173/audio-lens#127 | AL consumer repo の daily/manual Full CI を exact または updated SHA で完走 | 該当 SHA の AL consumer-local Full CI 合格を主張できない |
| synvelis-exact-consumer-full-ci | SV consumer-local Full CI（exact SHA） | Required | Fail | synvelis run 48383058495（macOS lane cancelled で failure）+ evidence/rf281/consumer-evidence-synvelis-run-48384770194.json | Synvelis #28 | Synvelis #976（synvelis main CI failure tracker） | scarecrow173/synvelis#28 | SV consumer repo の daily/manual Full CI を exact または updated SHA で完走（macOS cancelled lane の解消を含む） | 該当 SHA の SV consumer-local Full CI 合格を主張できない（現行 Fail） |
| windows-gui-l2-final | Windows GUI-L2 final acceptance（両 consumer 横断） | Required | NotRun | payload acceptanceGaps + obs06-case-ledger-2cd871a5.md（interactive exact tuple evidence なし） | AudioLens #127 + Synvelis #114 | Synvelis #176（plugin dock 次元）・RF #631（real-window harness、CLOSED・機構現存） | scarecrow173/audio-lens#127 / scarecrow173/synvelis#114 | interactive Windows real-window acceptance を exact tuple で実施後、consumer-verify を再 dispatch | 両 consumer の Windows 実 Window GUI-L2 最終受入を提供できない |
| synvelis-plugin-native-dock-ext-l3 | SV real ABI plugin/native dock EXT-L3（横断集約 case） | Required | NotRun | evidence/rf281/consumer-evidence-synvelis-run-48384770194.json（native-dock row は capability-absent Unsupported） | Synvelis #176 | Synvelis #114（最終製品 E2E）・RF #630（ABI harness、CLOSED・機構現存） | scarecrow173/synvelis#176 | Windows real ABI/native-dock lane を exact tuple で実施 | SV 実 Plugin Native Dock EXT-L3 の横断受入を提供できない |
| virtual-os-endpoint-ext-l3 | virtual OS audio/MIDI endpoint EXT-L3（横断。SV 録音経路） | Required | NotRun | payload acceptanceGaps（consumer-verify run に endpoint case なし） | Synvelis #115（実 Audio Device 録音統合 owner） | RF #629（OS 仮想 Endpoint harness、CLOSED・機構現存）・Synvelis #28（compat lane） | scarecrow173/synvelis#115 | provisioned Windows 仮想 Endpoint lane で exact tuple を受入。AudioLens は audio/MIDI endpoint 機能を提供しないため NotApplicable | SV の仮想 OS Endpoint 経由録音 EXT-L3 受入を提供できない |
| formal-cross-consumer-handoff | OBS-06 formal cross-consumer handoff（routing 確定） | Required | NotRun | payload acceptanceGaps + 本 determination（routing 確定の履行記録） | RF #281（gate owner） | — | scarecrow173/ruviform#281 | 本 determination の merge と Issue #281 本文同期（本 slice で履行） | 本 determination + Issue 同期により責務履行。payload 上の verdict は証拠時点の NotRun を保持 |

## 4. Handoff 成立条件の評価（directive §3.5）

| 条件 | 判定 | 根拠 |
| --- | --- | --- |
| 引受先の Issue または運用 Gate が実際に存在する | 成立 | §2 の通り、全ての issue owner・運用 Gate・harness が実在。payload の owner 参照は全て実在確認済み |
| 引受先が現在有効である | 成立 | OPEN Issue は本文の現行受入条件が OBS-06 case をカバー（§2）。CLOSED Issue は機構参照に限定し追跡先にしない |
| 未達 Case と対応責務が追跡可能である | 成立 | §3 表で 54 case 全てに Primary/Additional Owner・Tracking Issue・Trigger を確定。aggregate `owner_routing` が run ごとに同じ routing を再出力するため継続追跡可能 |
| 必要な再検証条件が定義されている | 成立 | 各行 Trigger に再検証条件を記載。mechanism/compat 行は「所有 consumer または ruviform 変更 merge 後に同一 tuple で consumer-verify 再 dispatch」、GUI-L2/EXT-L3 行は対応する実環境 lane 完了後の再 dispatch |
| 検証対象が実際の CI または手動受入経路に接続されている | 成立 | consumer-verify.yml（workflow_dispatch + daily-ci decide-consumer-verify 経由）・ci.yml observability-verify lanes・consumer repo の daily/manual Full CI が経路として実在し直近まで実行されている（§6） |
| 引受先へ責務と未達条件が反映されている | 成立 | AL #127/SV #28 本文が OBS Oracle・compat 追跡を明記。SV #114/#115/#176/#177 本文が各受入 scope（製品 E2E・録音・Plugin Dock・Theme）を case 名レベルで規定。未達条件は各 Issue の standing mandate（NotRun/Fail を Pass にしない・Owner 記録）で管理 |
| Closed Issue への参照だけで完了としない | 適合 | RF #219/#294/#598/#628〜#631 は Additional Owner の機構参照に限定。追跡先は全て OPEN Issue または運用 Gate |
| 新規 Workflow を前提にしない | 適合 | 既存 consumer-verify/daily-ci/ci.yml/consumer Full CI のみを使用。新規 Workflow 追加なし |

**Handoff 判定: 成立。** payload の `formal-cross-consumer-handoff` case（gate owner が payload を消費し successor routing を確定する責務）は本 determination と Issue #281 本文同期をもって履行する。payload 上の verdict は証拠時点の NotRun を保持し、Pass へ変更しない。

## 5. Payload routing からの確定差分

payload `owner_routing` を基礎に、Issue 本文照合で以下を確定・修正した。差分は routing の精緻化であり、責務の新設ではない。

| case | payload routing | 確定 routing | 理由 |
| --- | --- | --- | --- |
| `synvelis-gui-consumer-side` | SV #176/#177 | Primary SV #114、Additional SV #28 | consumer GUI headless fixture は製品 GUI E2E（#114）と lane 配線（#28）の責務。#176 は実 Plugin Dock、#177 は Theme で範囲外 |
| `synvelis-gui-real-window` | SV #176/#177 + RF #631 | Primary SV #114、Additional SV #176・RF #631 | SV の実 Window 製品受入の最終 Owner は #114（#176/#177 本文も #114 を最終 E2E と明記） |
| `synvelis-plugin-native-dock` / `-ext-l3` | SV #176/#177 + RF #630 | Primary SV #176、Additional SV #114・RF #630 | #176 が PD-01〜07 の製品 Owner。#177 は plugin 内部画素を明示的に対象外とするため外した |
| `virtual-os-endpoint-ext-l3` | RF #629 harness + synvelis owners（不特定） | Primary SV #115、Additional RF #629・SV #28 | 仮想 Endpoint 経由録音は RCD-01（実 Audio Device 録音統合）の責務範囲。AL は audio/MIDI endpoint 機能を提供しないため NotApplicable を維持 |
| `synvelis-exact-consumer-full-ci` | SV #28 | Primary SV #28、Additional SV #976 | 現行 Fail（run 48383058495 macOS lane cancelled）の CI 失敗追跡先として #976 を併記 |
| `windows-gui-l2-final` | AL #127 + SV #176/#177 + RF #631 | Primary AL #127 + SV #114、Additional SV #176・RF #631 | SV 側の製品 E2E Owner を #114 に確定 |
| `ruviform-obs-feature-matrix-3os` | RF #281 + ci.yml/daily-ci | 同左 + Additional RF #1259 | main CI 失敗時の追跡先を明記 |

payload が既に正しい routing（AL #127 系、SV #28 compat 系、SV #115 rf628 oracle 系、mechanism 系）はそのまま採用した。

## 6. 運用 Gate の現行状態（2026-12-11 確認）

継続検証経路は実在し現在も動いているが、直近の `decide-consumer-verify` 判定は `budget-exhausted` である。

- `daily-ci.yml` `decide` job: main で `ci.yml` を起動。直近 daily-ci run 48516546262（2026-12-10）success。`ci.yml` 直近 run 48516606948（2026-12-10、`202b560c`）は attempt 1 で `observability-verify-macos` cancelled の failure、attempt 2 で全 job success。main CI 失敗の追跡は RF #1259（OPEN）が担う。
- `daily-ci.yml` `decide-consumer-verify` job: 日次で tuple 判定。直近 2 回（run 48238544320 = 2026-12-09、run 48516546262 = 2026-12-10）の判定はいずれも `budget-exhausted`（`no-covering-history; 2 auto dispatches >= limit 2`、unverifiableCount 5）。
- 原因: tuple-mode の retry budget は「当該 tuple の covering run + unverifiable auto dispatch」を数える。evidence 未回復の auto dispatch が履歴窓内に残る間は新 tuple でも auto dispatch が抑止される設計（fail-closed）。
- 影響: auto dispatch は停止中だが、`consumer-verify.yml` の `workflow_dispatch` 手動経路は有効（run 48384770194 が実績）。手動 dispatch で verified covering run が生じれば次回判定は `skip-verified` に戻る。unverifiable 履歴が走査窓（60 run）から抜けるまで auto 再開しない可能性がある。
- 判定: これは構造的な Handoff 不足ではなく運用 Gate の現在状態。継続検証の再開には (a) 手動 consumer-verify dispatch、または (b) unverifiable 履歴の経年を待つ、のいずれかが必要。Coordinator 判断事項として報告する。

## 7. 有限 DoD 評価（directive §3.6）

| # | DoD 項目 | 状態 | 根拠 |
| --- | --- | --- | --- |
| 1 | OBS-06 固有の Case Matrix が確定している | 成立 | payload `handoffCases` 54 行 + 本表で Case ID/Property/Requirement/Verdict/Evidence/Owner/Tracking/Trigger/Impact を確定。新規 Matrix の重複作成なし |
| 2 | 固定代表 tuple で両 Consumer の独立 Evidence が確認されている | 成立 | run 48384770194 で AL `3d117baf` / SV `43684a6c` の独立 consumer evidence + aggregate が commit 済み。`shaMatch=true`、両者の結果を相互転用していない |
| 3 | 実 emitter から Cross-Consumer aggregate への伝達が実証されている | 成立 | `obs-positive-real-emitter.md`: AL emitter（PR #391 merge `3d117baf`）・SV emitter（PR #943 merge の ancestor `43684a6c`）の実出力が consumer evidence → aggregate `obsCases` まで到達。30 emitter rows は evidence-only |
| 4 | Provenance 契約と必要な negative control が成立している | 条件付き成立 | 契約は design doc 追記（2026-12-11）+ manifest schemaVersion 3 + `verify-provenance.mjs`（5 recompute check）+ `final-head-validation/` で成立。ingest 系 negative control は `obs-per-case-ingest.md` / `test-ci-consumer-verify`（114 tests）で実証済み。**残件**: directive §3.3 A〜F・§3.4 の verifier hardening 受入は別 Worker の進行中 slice であり未マージ。契約層の存在と ingest negative control は成立するが、checker 自体の fail-closed 完全性は hardening 完了まで未保証 |
| 5 | OBS-06 固有の未完了実装・検証が特定されている | 成立 | §3 表の非 Pass 16 行（NotRun 10 / Unsupported 5 / Fail 1）と §9 残件表で全て Owner・Trigger・影響を特定 |
| 6 | 未達 Case の引受 Owner が確定している | 成立 | §3 表 + §4 評価の通り全 case に有効な Owner が確定 |
| 7 | 継続検証が既存 CI・Consumer Gate へ引き渡されている | 成立 | consumer-verify/daily-ci/ci.yml/consumer Full CI の既存経路に接続済み（§4・§6）。新規 Workflow なし |
| 8 | Issue 本文に現行の完了条件と残存保証範囲が反映されている | 本 PR で履行 | Issue #281 本文へ 2026-12-11 現行状態節を同期（履歴は保持） |

## 8. Close 判定

**現時点では Close 不可（条件付き）。** 理由:

- Handoff は成立し、DoD 1〜3・5〜8 は成立する。未達 Required case は全て consumer Issue / 運用 Gate / 実環境 lane の Owner に引き渡し済みであり、directive が許容する「製品受入未達の継続管理」に該当する。
- ただし DoD 4 は条件付き成立に留まる。directive §3.3〜§3.4 が要求する provenance verifier の hardening 受入（必須 Schema・Artifact 完全性・Strict-ingest 完全性・Git Object Binding・Merge 方式・検証範囲正当性 + negative control）は RF #281 自身が所有する必須 Property であり、現時点で main に未マージ。directive §3.6「OBS-06 自身が所有すべき必須 Property が未達の場合は、形式的に委譲して Close しない」に該当する。
- **Close 可能条件**: §3.3〜§3.4 hardening slice が §3.4 受入条件を満たして merge され、negative control の結果が evidence として記録された時点で、全 8 項目が成立し Close 判定へ進める。consumer 側の未達 case（GUI-L2/EXT-L3/full CI 等）は Owner で継続管理するため Close を妨げない。
- 本判定は Coordinator への報告であり、Close 実行は Coordinator 判断。

## 9. 残件一覧（directive §9.5 形式）

| Property / Case | 未達理由 | Owner | Tracking Issue | 再検証条件 |
| --- | --- | --- | --- | --- |
| provenance verifier hardening（§3.3 A〜F / §3.4 受入） | 別 Worker slice 進行中・未マージ | RF #281 | scarecrow173/ruviform#281 | hardening PR merge + §3.4 全項目の positive/negative control 記録 |
| `ruviform-obs-feature-matrix-3os` | exact SHA の ci/full CI evidence なし | RF #281 + 運用 Gate | 運用 Gate / RF #1259（失敗時） | exact SHA で ci.yml/full CI を実行し observability 3OS job を記録 |
| `audiolens-exact-consumer-full-ci` | exact SHA の consumer-local Full CI 未実施 | AL #127 | scarecrow173/audio-lens#127 | AL daily/manual Full CI を exact/updated SHA で完走 |
| `synvelis-exact-consumer-full-ci` | Fail（run 48383058495 macOS lane cancelled） | SV #28 | scarecrow173/synvelis#28 / #976 | SV Full CI を exact/updated SHA で完走 |
| `audiolens-gui-consumer-side` / `synvelis-gui-consumer-side` | consumer GUI headless fixture 未実装 | AL #127 / SV #114 | 各 Issue | fixture 実装後に同一 tuple で consumer-verify 再 dispatch |
| `audiolens-gui-real-window` / `synvelis-gui-real-window` / `windows-gui-l2-final` | Windows 実 Window lane 未実施（Unsupported/NotRun） | AL #127 / SV #114 | 各 Issue | interactive Windows lane で exact tuple 受入後に再 dispatch |
| `synvelis-plugin-native-dock` / `synvelis-plugin-native-dock-ext-l3` | 実 ABI/native dock lane 未実施 | SV #176 | scarecrow173/synvelis#176 | RF #630/#631 lane で exact tuple 受入 |
| `virtual-os-endpoint-ext-l3` | consumer-verify に endpoint case なし | SV #115 | scarecrow173/synvelis#115 | provisioned Windows 仮想 Endpoint lane で exact tuple 受入 |
| `audiolens-macos-os` / `synvelis-macos-os` | consumer macOS lane 未実施（Unsupported） | AL #127 / SV #28 | 各 Issue | consumer-owned macOS CI lane を exact SHA で完走 |
| `*-extra-aggregate`（AL/SV 各 1） | extra dispatch input 未使用で NotRun | AL #127 / SV #28 | 各 Issue | extra dispatch input を指定した consumer-verify dispatch |
| decide-consumer-verify `budget-exhausted` | unverifiable auto dispatch が retry budget を消費 | 運用 Gate | 運用 Gate（構造は ci/daily/decide.mjs） | 手動 dispatch で verified covering run を作るか unverifiable 履歴が走査窓から抜けること |

## 10. 未保証範囲

- 全 Pass verdict は fixed tuple（ruviform `2cd871a5` / AL `3d117baf` / SV `43684a6c`）に限定される。current main・将来 tuple の互換性は本 determination の保証外であり、daily-ci/consumer-verify の継続検証が担う。
- consumer-verify の lane verdict は job 集約値であり、Required case ごとの製品受入・3OS OS-L1・Windows GUI-L2/EXT-L3 を意味しない（ledger §2 の判定規則を維持）。
- `obsEmitterEvidence` は transport/schema の positive evidence であり、emitter result を acceptance verdict へ昇格しない。
- AudioLens の結果を Synvelis へ、Synvelis の結果を AudioLens へ、ruviform 共通 harness の自己検証を consumer acceptance へ転用しない。
- reference-snapshot tuple の受入は `NotRun` のまま。stale tuple の証拠を新 tuple の Pass として扱わない。

## 11. 検証記録（本 determination の確認方法）

- `gh issue view` で AL #127、SV #28/#114/#115/#176/#177、SV #976、RF #1259、RF #281 の state・title・本文を 2026-12-11 に照合。全 OPEN issue の本文が routing 先の責務を含むことを確認。
- CLOSED（RF #219/#294/#598/#628〜#631）は `gh issue view` で state を確認し、機構参照に限定。
- 運用 Gate の生存確認: `daily-ci.yml` の直近 run（decide / decide-consumer-verify）と `consumer-verify.yml` の直近 run（48384770194）を `gh run list` / artifact download で確認。`decide-consumer-verify` の最新判定 `budget-exhausted` を tuple report artifact（run 48516546262 / 48238544320）で確認。`ci.yml` 直近 run 48516606948 は attempt 別 conclusion と job 一覧を `gh api`/`gh run view` で確認し、RF #1259 の tracker state と照合。
- payload 54 行の verdict/owner は `obs06-acceptance-handoff-2cd871a5.json` を機械的に再読して転記（本表は payload の case_id・requirement・verdict をそのまま使用）。
- 文書衛生: `mise run fmt-check`（docs-only 変更のため Rust build/test は対象外、verify-workspace 準拠）。

## 12. DoD4 再評価と Close 実施（2026-12-11 追記）

§8 の Close 不可条件は「§3.3〜§3.4 hardening slice が merge され negative control が記録されること」だった。PR #1266（branch head `5056ddf8`、merge commit `184df04fd221821f8b51dfecea1ee2f8226fae64`）が main に merge されたため、DoD4 を再評価する。

### hardened verifier の確認

`evidence/rf281/verify-provenance.mjs` は directive §3.3 A〜F・§3.4 を実装する fail-closed 検証器であることを確認した。

- 必須 Schema: `verificationInputs` の非空・必須 coverage（契約文書を含む）・重複/矛盾 pattern・SHA/path 形式を検証し、欠落を既定値で補完しない。
- Artifact 完全性: 必須集合は検証器内の固定 `REQUIRED_COMMANDS` lane 表と `REQUIRED_CONTRACT_ARTIFACTS`（契約文書 `docs/designs/issue-281-obs-consumer-oracle-lanes.md` と verifier 自身）から導出され、manifest の command record 削除では縮まない。47 artifact の sha256 / git blob sha1 を head blob から再計算する。
- Strict-ingest: `strictIngestInputs` が audiolens / synvelis の両 consumer を名指すこと、各 digest の再計算、command record との整合、重複・未裏付け path の Reject を検証する。
- Git Object Binding: 既定モードは `--head` の Git object から manifest / digests を読み、working tree を証跡として扱わない。`--external` は非 authoritative の診断モードと明示する。
- Merge 方式: squash・rebase・cherry-pick・同一 tree 異 commit を merge-base と tree diff で分類し、`recordedClassification` と再計算 class の一致を要求する。`ExactHeadVerified` / `EquivalentToVerifiedSubject` / `NOT-EQUIVALENT` を区別する。
- 検証範囲: `docs/**` を一律非入力とせず、契約文書は必須 `verificationInputs` かつ必須 artifact である。

### 検証実行記録（2026-12-11、head `184df04f`）

- `mise run test-rf281-provenance`: **Pass**（`node --test evidence/rf281/tests/`、36 tests / 36 pass / 0 fail。fixture git repo 上の positive + negative control。§3.4 の 12 受入条件を網羅: 必須 field 欠落・空入力集合・必須 Artifact 欠落・consumer 入力欠落・Artifact 改変・Git object 不一致・Scope 欠落/変更・Merge 方式・Exact/Equivalent 区別を各 negative control が Reject し、対応 positive control が Pass）
- `mise run fmt-check`: **Pass**
- `node evidence/rf281/verify-provenance.mjs --head 184df04f`（repository-bound、実 manifest 対象）: manifest-schema / subject-sha / subject-tree / subject-relation / artifact-digests(4) / strict-ingest(2) は **PASS**。scope-equivalence と recorded-classification は **FAIL（NOT-EQUIVALENT）**。subject `29b05679` 以降に main へ merge された変更（hardening による `verify-provenance.mjs`・契約文書自身の変更、plugin-host 系 crates、`mise.toml` 等 24 verification-input hit）を正しく検出した結果であり、fail-closed が意図通り機能している証拠である。evidence commit は `5056ddf8`（manifest 最終 touch commit）と外部識別される。
- この NOT-EQUIVALENT は契約の欠陥ではない。Verification Subject `29b05679` の 2026-12-10 検証証跡は固定 tuple の point-in-time 記録であり、§3.4「既存の正常な証跡を無条件に再生成しない」に従い再生成しない。現行 main との差分を等価と偽ることはせず、将来 tuple の再検証は consumer-verify / daily-ci / ci.yml の運用 Gate が担う（§4・§6・§10 を維持）。

### DoD 最終評価（directive §3.6 全 8 項目）

| # | DoD 項目 | 最終判定 | 根拠 |
| --- | --- | --- | --- |
| 1 | OBS-06 固有の Case Matrix が確定している | 成立 | §3 表 54 行（変更なし） |
| 2 | 固定代表 tuple で両 Consumer の独立 Evidence が確認されている | 成立 | run 48384770194 の commit 済み evidence（変更なし） |
| 3 | 実 emitter から Cross-Consumer aggregate への伝達が実証されている | 成立 | `obs-positive-real-emitter.md`（変更なし） |
| 4 | Provenance 契約と必要な negative control が成立している | **成立** | PR #1266 merge + 本節の検証記録。§3.4 受入条件を hardened verifier と 36 contract tests が充足 |
| 5 | OBS-06 固有の未完了実装・検証が特定されている | 成立 | §3 表非 Pass 16 行 + §9 残件表（変更なし） |
| 6 | 未達 Case の引受 Owner が確定している | 成立 | 全参照先 OPEN を 2026-12-11 に再確認（AL #127、SV #28/#114/#115/#176/#177、SV #976、RF #1259） |
| 7 | 継続検証が既存 CI・Consumer Gate へ引き渡されている | 成立 | consumer-verify / daily-ci / ci.yml は現行で稼働中（daily-ci run 48768195901・ci run 48768242707 が 2026-12-11 success）。`decide-consumer-verify` の `budget-exhausted` は §6 の通り運用状態であり構造的 Handoff 不足ではない。新 POLICIES §4 により Daily CI 待ちは Close 条件でない |
| 8 | Issue 本文に現行の完了条件と残存保証範囲が反映されている | 成立 | 本追記と同期して Issue #281 本文を最終状態へ更新 |

consumer 側の未達 case（Windows GUI-L2 / EXT-L3 / consumer-local Full CI / macOS OS-L1 / extra aggregate 等）は directive §3.6 と新 POLICIES §1・§4 が定める通り各 Owner（AL #127、SV #28/#114/#115/#176）の継続管理事項であり、本 Issue の Close を妨げない。OBS-06 自身が所有する必須 Property（Case Matrix・tuple evidence・emitter 伝達・provenance 契約と negative control・handoff・有限 DoD）は全て成立した。

### Close 実施

上記により §8 の条件付き不可は解消し、全 8 DoD 項目が成立した。Issue #281 を Close する。判定根拠は Issue コメントに記録し、consumer 未達 case の Owner・Trigger・影響は §3 表・§9 残件表が引き続き正本として保持する。
