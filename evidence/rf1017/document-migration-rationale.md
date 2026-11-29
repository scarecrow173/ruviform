# rf#1017 文書差分の根拠と移行記録

## 対象 SHA と変更範囲

- 作業開始時 `origin/main` / base SHA: `d3565506eb0ff3bfbea7afefcc749497bda6e746`
- 作業 branch: `docs/1017-formal-verification-spec`
- 編集範囲: `docs/specs/formal-verification.md`、`.agents/skills/verify-ruviform/SKILL.md`、`evidence/rf1017/`
- 編集しなかったもの: `docs/specs/README.md` を含む docs index、`POLICIES.md`、`AGENTS.md`、`mise.toml`、Cargo ファイル、CI、製品コード、proof/test/model、`evidence/rf806/`、`evidence/rf1015/`
- proof / Property Test / mutation / consumer 回帰の再実行: なし

evidence は自分自身を含む最終 commit SHA を固定点として記録できない。したがって本書は base SHA と作業時の検証対象を記録し、最終 head SHA は PR 本文で追跡する。docs-only diff であり、`Cargo.lock` の再生成は不要と判断する。

## 再構成の根拠

旧 `docs/specs/formal-verification.md` は rf#806 の導入 inventory に、rf#1015 の redesign 記録、lane 手順、Kani provisioning、mutation 手順、harness/bound 表、判定語彙、手法適合候補が混在していた。この構造では、現行の検証仕様、操作方法、歴史的証跡、共通方法論のどれが有効な指示かを判別しにくい。

rf#1017 では次の責務へ分けた。

| 責務 | 移行後の正本 |
| --- | --- |
| 方法論、共通原則、独立軸、Proof Pass会計 | `POLICIES.md` §6。複製しない |
| Ruviform 固有の現行検証仕様、Property catalog、保証範囲、実行予算、証跡参照 | `docs/specs/formal-verification.md` |
| 対象固有の実行・保守・provisioning・mutation-fail 手順 | `.agents/skills/verify-ruviform/SKILL.md` `## Formal` |
| Property 詳細、実測、mutation、verdict、sync state | `evidence/rf1015/property-ledger.md`、`runs.jsonl`、`verification-slice*.md` |
| rf#806 当時の計測、反例、Timeout/OOM、legacy exception、WAV residual | `evidence/rf806/` |
| rf#1017 の移行対応・整合レビュー・本文書 | `evidence/rf1017/` |

## 移行元 / 移行後の構造対応

| 移行元（旧 spec） | 移行後 | 扱い |
| --- | --- | --- |
| frontmatter の rf#806 title/status | 新 frontmatter。現行仕様書の title、`status: approved`、`updated: 2026-11-29` | 現行化。id は既存参照を壊さないため維持 |
| `## rf#1015 — Property ledger、legacy exception、wire/archive/structured redesign` | 新 spec §1、§3、§4、§5、§8 | 現行設計に必要な内容だけを仕様化し、詳細は rf#1015 ledger/evidence 参照へ分離 |
| `## 対象と検証する契約` と slice 1-4 | 新 spec §2、§3.1〜§3.4 | 製品契約参照と Property catalogへ再編。slice 叙述は仕様の構造から外した |
| `## Lane 構成` | 新 spec §6 + skill `### Lane entry points` | 正規 mise 入口と実行契機は spec、selector/harness の操作詳細は skill |
| `## Kani の bound と仮定`、harness/bound 表 | 新 spec §3、§4。詳細は ledger §3/§5/§6 | 全 harness 表の複製はやめ、Property 単位で追跡可能な索引へ整理 |
| `## Legacy exception` | 新 spec §4.1、§5 + skill `### Legacy exceptions and historical results` | 旧結果を現行 Proof Passに計上しない区別を維持 |
| `## Kani 環境のプロビジョニング` | skill `### Environment detection and Kani provisioning` | 操作手順として skill へ集約。spec §6 から導線を残す |
| `## Mutation-fail 証跡` | skill `### Mutation-fail evidence procedure` + 新 spec §7 | 手順は skill、保守責務は spec。実行済み mutant の履歴は evidence 参照 |
| `## 判定語彙と fail-closed` | 新 spec §5、§6。共通語彙は POLICIES.md §6.5 参照 | 共通規則の複製をやめ、Ruviform 固有の適用だけ残す |
| `## 手法適合候補（固定昇格路ではない）` | 新 spec では独立節を置かない | 手法選定は POLICIES.md §6 が正本。旧固定昇格路に読み替えられる構造を残さない |

## 参照化した情報と未保存情報の判定

次の情報は削除ではなく参照化した。

- Property ごとの risk、Subject、依存、仮定、Bound、抽象化、除外、補完検証、予算、実測コスト、mutation、Sync Commit: `evidence/rf1015/property-ledger.md`
- 実行記録、対象 SHA、環境、exit code、consumer/CI 記録: `evidence/rf1015/runs.jsonl` と `verification-slice*.md`
- rf#806 の旧計測、反例、Timeout/OOM、resource-caused `not_run`、mutation 未検出、WAV residual: `evidence/rf806/verification.md`、`residual/`、`slice3/`、`slice4/`
- 旧 proof と現行検証の対応: [property-evidence-map.md](./property-evidence-map.md)

移行時点で、現行仕様の維持に必要だが既存 evidence に未保存の情報は確認しなかった。旧 spec にあった mutation の例示のうち実行済み mutant の証拠は rf#1015 slice evidence にあり、手順として必要な部分は skill へ一般化して移した。旧 spec の slice 叙述と harness 表は現行指示としては複製せず、ledger/evidence と git 履歴で追跡する。

## docs index と参照整合

`docs/specs/README.md` は Coordinator-owned であり、rf#1017 では編集・再生成していない。frontmatter の title/status を現行化したため、index 行の題名/status は一時的に未同期である。これは許容済みであり、PR 本文の未対応作業に「docs index は Coordinator が統合時に整備」と記載する。

`mise.toml` は Kani provisioning guidance を `docs/specs/formal-verification.md` に向けたままである。`mise.toml` は lease 外なので変更せず、spec §6 に skill の provisioning/runbook への明示導線を残した。crates 側テストコメント、POLICIES.md、evidence/rf1014 からの `docs/specs/formal-verification.md` 参照はファイルパスを変えていないため有効である。

## 実行した検証

対象は docs-only の working tree であり、base / HEAD は `d3565506eb0ff3bfbea7afefcc749497bda6e746` だった。どちらも正規コマンドであり、直接コマンドによる代替ではない。

| コマンド | 実行時刻（UTC） | exit code | 結果 |
| --- | --- | ---: | --- |
| `mise run fmt-check` | 2026-11-29T07:25:39Z–07:25:52Z | 0 | Pass。`cargo fmt --all -- --check` は差分なし。Windows の `os error 206` は発生しなかった |
| `mise exec -- prek run --all-files` | 2026-11-29T07:26:03Z–07:26:09Z | 0 | Pass。trailing whitespace、EOF、YAML、TOML、line ending、BOM、private key、actionlint hookが Pass。Windows names hookは対象なしで Skipped |
| `mise exec -- prek run --all-files`（`runs.jsonl` 追加後） | 2026-11-29T07:27:12Z–07:27:15Z | 0 | Pass。追加した rf1017 evidence を含めて同じ hook が Pass。結果の自己参照行だけは実行後に追記した |
| `mise run fmt-check`（最終文書更新後） | 2026-11-29T07:29:38Z–07:29:50Z | 0 | Pass。最終 spec 更新後も rustfmt 差分なし |
| `mise exec -- prek run --all-files`（最終文書更新後） | 2026-11-29T07:29:58Z–07:30:00Z | 0 | Pass。最終 spec 更新後も全 configured hook が Pass。結果の自己参照行だけは実行後に追記した |

機械可読記録は `evidence/rf1017/runs.jsonl` に記録する。`runs.jsonl` 追加後の最終 prek 実行は、evidence が自分自身を固定点として記録できないため、実行後に結果だけを本表と `runs.jsonl` へ追記する。その追記以外に製品・設定・文書本文の差分はない。

## 実行しなかった lane

| lane / 検証 | state / verdict | 理由 |
| --- | --- | --- |
| `mise run test-formal` / `mise run test-formal-kani` / selective Kani | NotRun | docs-only slice。proof/test/model の意味論、mise lane、製品契約を変更していない。rf#1015 evidence を再利用し、文書移行のために再実行しない |
| mutation 実走 | NotRun | 一時的な製品 mutation を伴う操作であり、docs-only の本 slice の受入条件にない |
| Workspace full lane、Feature Matrix、MSRV、3OS 横断 | NotApplicable | 製品コード・依存・公開 API・CI を変更していない。POLICIES.md §5 の比例原則に従う |
| GUI-L2 / EXT-L3 / consumer 回帰 | NotApplicable | UI 実行面、外部実機、consumer 契約を変更していない |
| merge 後 main SHA の必須 CI / 統合検証 | NotRun | Worker ローカルでは実行できない。Coordinator が merge 後に確認する |
