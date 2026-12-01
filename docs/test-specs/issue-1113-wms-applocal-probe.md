---
id: "TSPEC-Rf1113WmsAppLocal01"
type: "test-spec"
status: "proposed"
title: "WMS app-local probe の検証仕様"
created: "2026-12-01"
updated: "2026-12-01"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/issue-1113-wms-applocal-probe.md"
  related:
    - "docs/designs/issue-1113-wms-applocal-probe.md"
---

# WMS app-local probe の検証仕様

| ケース | レベル・要求 | 記録と判定 |
| --- | --- | --- |
| 配布物と native ビルド | OS-L1 / Required | archive とパッケージ内ファイルの SHA-256、版、ライセンス、実行ファイルと DLL の PE machine、ビルド結果を記録する。 |
| `windows-11-arm` | EXT-L3 / Required | native ARM64 プロセスで app-local DLL に解決したか、サービス開始前後の状態、BLOOP と WinMM の段階別結果を記録する。失敗時は最初に成立しなかった段階を採録する。 |
| `windows-2025` | EXT-L3 / Required（対照） | SCM のサービス不在とクライアントの activation・出自を独立に評価し、WMS route は成功扱いしない。 |
| `ruviform-midi-device` の回帰 | OS-L1 / Required | Windows で `mise run fmt-check` と `mise run check/lint/test ruviform-midi-device`（各タスクを個別に実行）。workflow は `mise exec -- actionlint .github/workflows/virtual-endpoint-probe.yml` で検査する。 |
| GUI・実機 MIDI | NotApplicable | CLI と OS API の probe であり、GUI・物理機材は使わない。 |

`gh workflow run virtual-endpoint-probe.yml --ref <branch>` を実行し、両ジョブの `wms-applocal-<runner>-attempt-<attempt>` artifact を回収する。観測した SHA、run ID、attempt、OS build、stage、終了コードを [証跡](../../evidence/rf1113/verification.md) に照合する。raw WinMM の一致判定は、既存の Rust `tests/loopback.rs` の時刻・queue・変換契約の検証を代替しない。
