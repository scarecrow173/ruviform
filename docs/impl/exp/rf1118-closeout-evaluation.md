---
id: "IMPLEXP-Rf1118CloseoutEvaluation01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 closeout evidence evaluation 実験・検証報告"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/impl/ir/rf1118-closeout-evaluation.md"
  references:
    - "docs/test-specs/rf1118-closeout-evaluation.md"
    - "evidence/rf1118/closeout-evaluation.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence evaluation 実験・検証報告

## 実験/audit の性質

本 slice は追加測定ではなく evidence audit である。新規 EXT-L3 run、upstream SysVAD build、consumer test、production test は実行していない。artifact audit と文書検証を分けて記録する。

## artifact audit

| 対象 | 方法 | 結果 |
| --- | --- | --- |
| run `47023326737` | `gh run view --log` と artifact JSON を照合 | baseline callbacks 332、raw/effective/playback regressions 0。roundtrip output callbacks 331、raw/effective/playback regressions 0。input/output errors/xruns/discontinuities 0、lifecycle events 10。 |
| run `47024616213` | 同上 | baseline callbacks 333、raw/effective/playback regressions 0。roundtrip output callbacks 332、raw/effective/playback regressions 0。input/output errors/xruns/discontinuities 0、lifecycle events 10。 |
| driver position source | `backend-os-trace-*-output-position-source-correlation.json` | raw QPC/linear/presentation negative steps は両 run とも 0。run `47023326737` roundtrip の play/write modulo negative steps 2 は modulo cursor reset であり defect evidence ではない。 |
| CPAL scheduling probe | `cpal-wasapi-summary-*.json` | post-fix 両 run の 14 case で CPAL raw regressions 合計 0、adapter regressions 合計 0。Pass は bounded series 取得成功を意味し、仮説証明ではない。 |
| fault cases | `fault-cases-results-windows-2025.json` | `permission_denial_audio` Pass、`midi_device_loss_observation` Pass、`xrun_probe` Unsupported、`device_loss_audio` Unsupported（両 run同じ）。 |
| 修正後 runtime series | workflow log の `roundtrip_output_timestamp_event` | run `47023326737` で index 0/1/2 が同一 `callback_ns=432130973500`、playback が +10ms/+20ms で進行し、index 3 で次 backend callbackへ正方向遷移。regression なし。 |

## consumer static audit

| 対象 | 方法 | 結果 |
| --- | --- | --- |
| AudioLens | dependency/use site の静的検索 | `ruviform-audio-core`/`analysis`/`test` 利用はあるが、`ruviform-audio-device` timestamp / live output callback production use は見つからなかった。 |
| Synvelis output | `ruviform-audio` session output callback の静的確認 | `OutputCallbackInfo` は `_info` として未使用。graph rendering への direct impact はない。 |
| Synvelis input | recording placement の静的確認 | Windows production placement は `frame_position` 優先、capture stamp fallback/validation。output fix の direct impact ではないが input path 残件は Deferred。 |

これらは静的評価であり、consumer repository の独立 test/EXT-L3 evidence ではない。

## 文書検証

最終検証前に最新 main `e205df668029ebe383ab4fa5071f8c5a065b895e`（docs index sync only）を fast-forward で取り込んだ。`Cargo.lock` 差分はなく、本 branch の差分に docs index は含まれない。

| 検証 | コマンド/方法 | 結果 |
| --- | --- | --- |
| 変更範囲 | `git status --porcelain` + Python scope check | exit 0。変更は許可された 6 件のみ。docs index・production code・driver・vendor の変更なし。 |
| Markdown/構成軽量確認 | `mise run fmt-check` | exit 0（`cargo fmt --all -- --check`）。docs-only のため Rust build/test は対象外。 |
| docs index 非編集 | `git status --porcelain` に `docs/**/README.md` がないこと | exit 0。docs index 変更なし。 |
| production code 非変更 | `git status --porcelain` に `crates/`・`driver/`・`vendor/` がないこと | exit 0。production/vendor/driver 変更なし。 |
| prek staged-file checks | `mise exec -- prek run --files <6 files>` | exit 0。trailing whitespace/end-of-file/mixed line ending/BOM/private key checks pass。YAML/TOML/actionlint は対象ファイルなしで skipped。 |

## acceptance verdict 要約

- Issue #1118 受入条件 1/2/4/5/6: Pass
- 受入条件 3: NotRun（upstream SysVAD comparison evidence 未実行）
- 受入条件 7: Unsupported（xrun/device-loss fault 子証拠が unsupported）
- 受入条件 8: NotRun（3OS OS-L1 / independent consumer evidence 未実行）
- strict close: 現時点では不可

詳細な根拠は `evidence/rf1118/closeout-evaluation.md` を正本とする。
