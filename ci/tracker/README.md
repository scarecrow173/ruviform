# Full CI の障害 Issue

[ci-issue-tracker.yml](../../.github/workflows/ci-issue-tracker.yml) の `track` だけが本番の書き込み担当。固定 SHA の [共通 Action](https://github.com/scarecrow173/actions/tree/4f9b1f8aab04f18d69cfc0da1246f4b8954f6923/actions/track-ci) が、`main` の `ci` 実行を対象に `ci-failure` ラベルと既存の `ci-issue-tracker` マーカー（repo・workflow・branch）で障害を同定する。従来の Issue を作り直す必要はない。

- **完了通知**: `workflow_run` 完了をきっかけに履歴を確認する。監視対象 run のコードや artifact は取得・実行しない。
- **通知漏れの回復**: UTC `23 */6 * * *` の定時照合、または Actions → **ci-issue-tracker → Run workflow → main**（入力なし）で再照合する。手動で Full CI を起動する必要はない。public repo の非活動でスケジュールが無効になった場合は workflow を再有効化してから照合する。
- **macOS**: 現行v2（19レーン）では指定4ジョブ、旧v1（22レーン）では5ジョブの `cancelled` / `abandoned` は未実行扱いで、回復の証明ではない。実際の失敗やタイムアウトを免除しない。成功と `startup_failure` が矛盾する証跡だけでは Issue を書き換えない。
- **結果**: 完了通知の artifact は `ci-issue-tracker-report-attempt-N`、定時・手動は `ci-issue-tracker-reconcile-report-attempt-N`。いずれも中の名前は `ci-issue-tracker-report.json` だが、中身は共通版の `actions`（判断）と `applied`（適用結果）を含む。Tracker が成功しても Full CI が合格したとは限らない。共通 Action 自体が失敗してレポートを出せなかった場合は、そのステップのログを調べる。
- **復旧**: 切替を戻す場合は、切替コミットを revert して旧版のみを本番に戻す。2系統を同時に書き込み可能にしない。手動で障害 Issue を閉じても tracker は reopen しない。新たな失敗で別の Issue が起票され得る。

`mise run test-ci-tracker` はワークフロー配線・証跡プロファイル・保存している旧判定器をオフライン検証する。旧 `ci/tracker/tracker.mjs` は本番から呼ばない。Daily の判定器はこの切替の対象外。

## Issue の同定と集約

- 同定は label `ci-failure` + body 先頭の
  `<!-- ci-issue-tracker:{json} -->` marker（`v`・`scope{repo,workflow,
  branch}`）の両方。一覧は `GET /issues?labels=…&state=open`（list
  endpoint — 検索 index 遅延を受けない）。label のみで marker の無い
  Issue・marker 破損・scope 不一致の Issue は foreign として一切触れない。
- managed open が複数ある場合、最小 Issue 番号を canonical とし、残りは
  「superseded by #N」comment + close で 1 件に集約する。**重複を閉じる
  前に全 marker の最新状態を保全**し、最も新しい失敗記録を持つ marker
  の状態を canonical Issue に引き継ぐ — duplicate が最新障害を握って
  いても失われない。
- 失敗更新はその run が記録済み失敗 run より新しい場合のみ — 完了順
  逆転で古い run が新しい状態を上書きしない（ordering は後述）。

## Evidence reconciliation（通知の喪失・逆転への対策）

イベント payload は「トリガ」であり真実ではない。GitHub Actions の
concurrency group は running 1 + pending 1 に制約され、**新しい pending
run はキュー中の pending を置き換える**ため、`cancel-in-progress: false`
でも tracker 側の workflow_run 通知が間に落ち得る（out-of-order 配送・
eventual consistency も同様）。そこで非 skip イベントごとに
`GET /actions/workflows/{workflow-file}/runs?branch=main&exclude_pull_requests=true`
でこの workflow・branch・有効 event の最新 run 一覧を取得し、payload
と marker 状態と突き合わせてから判断する。

- 履歴により新しい失敗 run が見つかれば、その通知が落ちていても新しい
  失敗で状態を更新する（dropped notification の自己修復）。
- 履歴の最新が成功（coverage 充足）なら、遅延到着した古い失敗通知は
  Issue を起票しない — 到着順が事実にならない。
- 履歴 API 自体の失敗・非配列レスポンスは伝播して job を落とす —
  証跡欠損で黙って成功・close しない（fail-closed）。
- 履歴 record は 3 分類される。**対象外**（他 repo・fork head・他
  branch・許可外 event・他 workflow の `path`/`name`）だけが除外され、
  **対象内**は completed → conclusion 分類、非 completed
  （`queued`/`in_progress`/`requested`/`waiting`/`pending`/未知 status）
  → `pending` evidence として残る。pending run の完了は**未来**にある
  ため、どれだけ古い `updated_at` を持っていても実質最新であり、
  success 昇格も close もしない。
- 対象か非対象か識別できない record（repo/branch/event/workflow 同一性・
  `id`/`head_sha`/`run_attempt`/`updated_at`/`status` のいずれか欠落、
  または record 自体が不正）は `unknown` evidence として残り、close と
  resolved-suppression（stale failure の起票抑止）の両方を止める。
  「識別不能を黙って捨てる」はしない — 欠落項目は常に安全側に扱う。
- イベント payload 側も同様に `status === "completed"` 必須であり、
  `action: completed` と矛盾・欠落する status は skip される。

## Ordering（順序キーは一つの atomic tuple）

- 同一 run id: `run_attempt` で順序づく（attempt は厳密に逐次）。rerun
  は同 id・高 attempt なので失敗 run の rerun 成功は正しく回復になる。
  runs 一覧は各 run の**最新 attempt の状態**だけを返すため、marker に
  記録された失敗 attempt は `(runId, attempt)` 単位の独立した証拠とし
  て保持する — 同 id の新しい attempt（成功・operational・in_progress）
  が一覧に現れても記録済み失敗 attempt は消えず、rerun 成功は自分の
  失敗 attempt を `identical` coverage で close できる（attempt 別の
  実 record が存在する時だけ marker 参照を実 record で上書きする）。
- 異なる run id: `updated_at`（最終更新＝完了時刻）で順序づく。**古い
  run の新しい attempt が新しい run より後に完了し得る**ため、
  `(run.id, run_attempt)` だけでは過小評価する。
- `run_started_at` は attempt の「開始」時刻で完了順の証跡にならず使わ
  ない。`actor`/`triggering_actor` は「誰が」であって順序証跡ではない。
- `updated_at` が欠損、または異なる run で同一値 → `ambiguous`。**曖昧な
  まま成功・close には使わない**（記録は残し、issue は open のまま保持）。
  状態更新のみ run id 単調性で保守的に解決する。
- `latest`/`failure` の run 参照は `{runId, attempt, updatedAt}` の
  tuple をまるごと採用する — 別 run の値を Math.max で混ぜて実在しない
  順序キーを捏造しない。

## 自動 close の条件（多重 guard）

以下を **全て** 満たす時のみ close（回復 SHA・Run URL を comment に記録）:

1. 最新 evidence が成功であること（最新が cancelled/unknown 等の
   operational なら close しない — main は未検証）
2. その成功が記録済み最新失敗より**曖昧でなく新しい**こと
3. `compare(失敗 sha → 成功 sha) ∈ {identical, ahead}`（失敗 revision を
   履歴に含む）
4. `compare(現在の main head → 成功 sha) ∈ {identical, ahead}`（**現在の
   main tip をカバー** — 古い失敗 revision の検証だけでは閉じない）
5. evidence が完全であること — live な `pending` run も識別不能な
   `unknown` 履歴 record も存在しない（live run の完了は未来にあり、
   欠損 record は新しい失敗を隠し得るため）

`behind`（古い revision の成功）・`diverged`（main 履歴書換えで失敗 sha
が残っていない）・順序 ambiguous・branch head 取得不能・compare 不能・
pending/unknown 証跡の残存は**close しない**。close 候補で branch head
が取れない場合は job を失敗させて誤 close を防ぐ。

## 運用ポリシー

- **手動 close**: tracker は closed Issue を再 open しない。人間が
  close した後の失敗は新規 Issue として起票する（新しい障害
  エピソード）。誤 close による連続起票を避けるため、解決前の手動
  close は避けること。
- **`diverged` の手動対応**: main への force push 等で失敗 sha が履歴
  から消えると compare が永久に `diverged` となり自動 close しない。
  失敗が無関係になったことを人間が確認して手動 close する。
- **`stale` / `action_required` の継続**: run が queue で滞留・承認待ち
  の場合は operational のまま。scheduler（Issue #367）の retry で次の
  run が完了するのを待つ。
