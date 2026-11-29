---
id: "DESIGN-281OBS003"
type: "design"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — 設計"
created: "2026-11-30"
updated: "2026-11-30"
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

Synvelis job では `obs_oracle_probe` が `obs_logging` を出し、`obs_sv_logging` が同じ条件に workspace presence を加えて実行される。SV non-interference oracle は canonical file/command が未定義なので probe/run step を持たず、record step が static owner `not_run` 行を書く。

各 run step の if 条件には `steps.check.outcome` と `steps.test.outcome` を入れない。これにより、広い workspace lane が失敗しても OBS oracle が skipped へ隠れず、逆に広い lane の成功を OBS oracle の成功と読み違えない。

## evidence 写像

record step の Case spec は `${CONSUMER_NAME}-<slug>|OS-L1|deterministic-backend|Required|$RUVIFORM_REV|<oracle>` とする。workflow 内では既定分類 `$DEF` を使う。`$RUVIFORM_REV` は tuple guard 済みの候補 SHAであり、declared/expected 値を resolved と偽らない。

`oracle` には canonical test target 名を入れる。`fixture_version` は OBS canonical test が versioned fixture を使うことを確認できないため付けない。`expected`・`observed` も emitter/ingest 契約がないため付けない。これらの省略は情報欠落を隠すためではなく、未接続の値を捏造しないための境界である。

SV non-interference static row の command は `-` とする。実行していない command を command field に書くと、未実行の検証を実施したように見えるためである。owner・再実行条件・代用禁止は reason に入れる。

## contract test 構造

`consumer-verify-yml-contract.test.mjs` は次を固定する。

- canonical file path・canonical command・step id・probe output。
- 実行 lane が fetch+probe にのみ依存し、check/test に依存しないこと。
- 3 分岐 record が resolved SHA と oracle を持ち、fixture_version を持たないこと。
- AL `#127`・SV `#28` の owner と再実行条件。
- SV static row の command `-` と代用禁止。
- doc chain の canonical map と workflow の対応。

既存の rf628、GUI、tuple、summary contract は弱めない。Case schema 検証では rf628 の oracle+fixture pair を維持しつつ、OBS の oracle-only tail を個別に許可する。汎用 regex を広げて fixture 省略を一般化しないのは、fixture を持つべき lane まで省略を許さないためである。

## リスクと対応

oracle field は consumer 間で重複し得る。これは test target 名を記録する設計であり、一意性は consumer name と case_id が担う。将来 SV non-interference test が別名で実装された場合は、canonical map を consumer owner と合意して更新する必要がある。

workflow_dispatch 実走 artifact がない段階で local contract test green を実 lane Pass と誤認する危険がある。このため spec・evidence・PR 本文で、local 検証は変更範囲の検証、統合検証は merge 後の対象 SHA の CI 証拠と分離する。
