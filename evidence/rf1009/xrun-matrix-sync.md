# Issue #1009: xrun 実測値と capability matrix の同期

[Issue #1009](https://github.com/scarecrow173/ruviform/issues/1009) の AC5 のうち、[runbook](../../docs/designs/issue-629-provisioning-runbook.md) の入力 2 ケースを実測値に同期した。作業開始は 2026-12-01 03:12 JST、環境は Windows、ブランチは `chore/1009-xrun-matrix-sync`。作業開始時に fetch して確認した base は `origin/main` の `6d1a121acfcd788dd323719f7ad5d4765c64a14e`。

## 転記元とケース判定

[run `46441303988` attempt 1](https://github.com/scarecrow173/ruviform/actions/runs/46441303988/attempts/1) の artifact は `virtual-audio-driver-probe-windows-2025-attempt-1`。[既存の実測記録](content-gap-zero-fill-implementation.md) から転記した。workflow job の success は、次のケースの判定とは別である。

| 入力ケース | 判定 | adapter 側の観測 |
| --- | --- | --- |
| `capture-content-gap-input-negative` | Pass | `sample_gap_detected=true`。typed `DeviceError::Xrun`=0、`ClockDiscontinuity`=0、forward frame-position gap=0。input callback 298 回、output callback 303 回で stream は継続した。 |
| `capture-overflow-drop-input` | Fail | typed `DeviceError::Xrun`=0、`ClockDiscontinuity`=0、forward frame-position gap=0。positive oracle を観測しなかった。 |

negative の注入範囲は `scenario=2`、`unit=capture-frame`、`start_frame=9600`、`frame_count=1440`。registry readback は `applied=true`、cleanup は `cleared`。registry の書込み・読戻し、cleanup、driver trace、zero-fill diagnostic は、いずれも adapter 側の観測に代わる Pass 条件ではない。

[NN3 の設計](../../docs/designs/issue-1009-non-notification-capture-xrun.md) と[調査記録](non-notification-capture-xrun-investigation.md)では、non-notification shared-mode capture の公開契約を保ったまま position accounting で drop を表せないことを確認している。対応方針は Coordinator の未決事項であり、positive の Fail を Pass / Unsupported に再分類しない。output render underrun は出力側の観測契約に基づく Unsupported、bounded user-mode starvation probe は過去の実測に基づく Unsupported のままとした。

## 変更範囲

docs/evidence-only の AC5 部分同期であり、positive の修正、AC3 全体・AC5 の最終判定、Issue の完了判断は対象外。[設計索引](../../docs/designs/README.md) には `issue-1009-virtual-xrun-injection.md`、`issue-1009-non-notification-capture-xrun.md`、`issue-1009-output-render-underrun.md` の 3 行があり、索引の編集・再生成はしていない。変更先は runbook と本記録のみで、rf#1034 の保護対象との重複はない。workflow、driver、adapter、harness、provisioned runner は変更・実行せず、artifact も新規採取していない。

## ローカル検証

| コマンド | OS | exit | 判定 | 要点ログ |
| --- | --- | ---: | --- | --- |
| `mise run fmt-check` | Windows | 0 | Pass | `cargo fmt --all -- --check`、差分なし |
| `mise run test-ci-daily` | Windows | 0 | Pass | 113 tests、pass 113 / fail 0 |
| `mise run test-ci-tracker` | Windows | 0 | Pass | 108 tests、pass 108 / fail 0 |
| `mise exec -- prek run --all-files` | Windows | 0 | Pass | 空白・EOF・改行・YAML・TOML・BOM・秘密鍵・actionlint は Passed。Windows 名検査は対象ファイルなしで Skipped |

crate・製品・テストコードの変更がないため `mise run check ruviform-audio-device`、`mise run lint ruviform-audio-device`、`mise run test ruviform-audio-device`、`mise run lint-audio-real-input` は NotRun。workflow に変更がないため `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` の個別実行も NotRun。

driver build、virtual endpoint runtime、xrun filtered provisioned/runtime、`workflow_dispatch` は新規実走の対象外につき NotRun。以前のローカル driver build は WDK toolset 不在で NotRun/Unsupported、転記元の provisioned driver build は Pass であり、この違いは変更していない。統合検証は merge 後の main SHA に対する必須 CI で別途確認する。
