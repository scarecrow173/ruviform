---
id: "DSC-281OBS001"
type: "discovery"
status: "final"
title: "Issue #281 OBS consumer oracle lanes — 調査記録"
created: "2026-11-30"
updated: "2026-11-30"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/281"
    - "POLICIES.md"
    - "docs/specs/issue-281-obs-feature-matrix.md"
  related:
    - "../specs/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — 調査記録

## 調査範囲と開始点

本調査は Issue `scarecrow173/ruviform#281`（OBS-06 Cross-Consumer Gate）のうち、ruviform 側で実施できる headless consumer oracle lane wiring に限定する。consumer repo 側の製品 oracle 本体、workflow_dispatch 実走、exact cross-consumer tuple 採取、3OS/Windows GUI-L2/EXT-L3 証拠採取は範囲外である。

開始時に `origin/main` を fetch し、base SHA `6367c6f7244b0abf3dafc8f3286b91b8fc4f3929` を確認した。open PR `#1057`・`#1079` の変更ファイルと本 slice の編集範囲に重複はなかった。`#1080` は merge 済みで、base SHA に取り込まれている。

## 既存 lane と evidence schema

`.github/workflows/consumer-verify.yml` の rf628 oracle lane は、consumer checkout 内の canonical test file を file 単位で probe し、存在すれば `mise run test <package> --test <target>` を実行し、record 側で run・owner 付き `not_run`・probe 未完了の 3 分岐を記録する。run step は fetch 成功と probe 結果にのみ依存し、`check` や `test` の広い lane には依存しない。本 slice はこの構造を再利用するが、rf628 lane の case_id・oracle・意味を変更しない。

`ci/consumer-verify/evidence.mjs` は schema v2 で `oracle`・`fixture_version`・`resolved_ruviform_sha`・`expected`・`observed` の optional field を受理する。したがって schema 変更は不要である。

## consumer canonical test の観測

調査時点の consumer checkoutで、AudioLens 側には `crates/al-cli/tests/observability.rs` と `crates/al-cli/tests/obs_noninterference.rs` が存在し、Synvelis 側には `crates/synvelis-app/tests/logging.rs` が存在した。両 repo の `mise run test <package> [cargo flags]` は raw args を cargo test へ渡すため、指定された canonical command は既存 task 契約で実行できる。

AudioLens `observability.rs` は logging 既定 OFF、CLI stdout 保護、sink failure、metadata-only invariant を検査する。`obs_noninterference.rs` は logging OFF/ON/degraded の各状態で f64・CLI/export・privacy 非干渉を検査する。Synvelis `logging.rs` は host logging integration、既定 OFF、CLI/env 優先順位、sink 構成、subscriber 系の振る舞いを検査する。

一方、Synvelis の PCM/RT/Project logging/privacy non-interference oracle に対応する canonical test file と command は確認できなかった。ruviform 側で製品 oracle を実装することはできないため、この oracle は owner 付き `not_run` として記録する必要がある。

## fixture・expected/observed の境界

3 つの既存 canonical test からは、versioned fixture として `ruviform-audio-test` を利用していることを確認できなかった。AudioLens の non-interference test は test 内で PCM fixture を生成し、Synvelis logging test は tempfile と in-process state を使う。したがって rf628 lane の `ruviform-audio-test` 版情報を OBS lane へ転用する根拠はない。

また、これらの test は per-case の machine-readable expected/observed 値を emit しない。通常の Rust assertion は人が読む失敗メッセージを持つが、証拠 JSON の `expected`・`observed` field を機械的に埋める emitter/ingest 契約ではない。値を捏造せず、emitter/ingest 未接続の境界を明記する必要がある。

## 設計上の固定事項

以上の観測から、本 slice では次を固定する。

- AL logging: case_id slug `obs-logging-oracle`、oracle `observability`、canonical file `crates/al-cli/tests/observability.rs`、command `mise run test al-cli --test observability`。
- AL non-interference: case_id slug `obs-noninterference-oracle`、oracle `obs_noninterference`、canonical file `crates/al-cli/tests/obs_noninterference.rs`、command `mise run test al-cli --test obs_noninterference`。
- SV logging: case_id slug `obs-logging-oracle`、oracle `logging`、canonical file `crates/synvelis-app/tests/logging.rs`、command `mise run test synvelis-app --test logging`。
- SV PCM/RT/Project non-interference: case_id slug `obs-noninterference-oracle`、oracle `obs_noninterference`、canonical file/command 未定義、static owner `not_run`。

case_id は consumer prefix付きで一意になる。oracle field は test target 名を記録する軸であり、単独で cross-consumer 一意性を持たせるものではない。SV non-interference の `obs_noninterference` は将来実装される canonical target を表す論理名であり、現行 run では command を実行しない。
