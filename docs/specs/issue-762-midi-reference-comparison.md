# MIDI ループバック比較仕様（rf762）

Ruviform 独自 Audio/MIDI ドライバーを検証の基本とする。Windows MIDI Services の Basic Loopback（BLOOP）は、同じ WinMM バックエンドが別の仮想エンドポイントで示す挙動を確認するための比較対象に限る。比較結果は、製品の受入判定や他の環境の期待値には使わない。

## 比較の対象

手動の `midi-reference-comparison` workflow が、同一コミットの `loopback_round_trip` を以下の環境で実行する。必須 CI と `ci-summary` の判定には接続しない。

| 表 | エンドポイント | GitHub-hosted runner | プロセス |
| --- | --- | --- | --- |
| 主表 | rvfmidi | `windows-2025`（x64） | x64 ネイティブ |
| 主表 | BLOOP（比較用） | `windows-11-arm` | x64 エミュレーション |
| 補助表 | BLOOP（比較用） | `windows-11-arm` | ARM64 ネイティブ |

既存の固定 oracle は Note On、Control Change、Pitch Bend、Note Off の 4 イベントを照合する。列挙、配送、順序、宣言された clock domain との一致、`Carried` provenance、tick 単調性および隣接 tick 差を記録する。tick は同一入力の開始を基準とするため、異なる実行間の絶対時刻や送信からの遅延には換算しない。

記録する状態は `confirmed`（oracle で確認済み）、`unconfirmed`（未実施または観測が契約を満たさない）、`unsupported`（対象 runner 上で確認した技術上の制約）とする。主表と補助表の差自体は workflow の失敗条件にしない。未実測を確認済みとして扱わない。

関連文書: [設計](../designs/issue-762-midi-reference-comparison.md) / [テスト仕様](../test-specs/issue-762-midi-reference-comparison.md)
