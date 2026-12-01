---
id: "SPEC-Rf1113WmsAppLocal01"
type: "spec"
status: "proposed"
title: "WMS app-local probe の観測仕様"
created: "2026-12-01"
updated: "2026-12-01"
owners:
  - "scarecrow173"
relations:
  implemented-by:
    - "docs/designs/issue-1113-wms-applocal-probe.md"
  related:
    - "docs/test-specs/issue-1113-wms-applocal-probe.md"
---

# WMS app-local probe の観測仕様

`scarecrow173/ruviform#1113` は、配布クライアントだけを追加した GitHub-hosted runner で、Windows MIDI Services（WMS）を使う仮想 MIDI 往復が成立する条件を調べる。製品の受入や、システム全体へのインストールの可否は判定しない。

| 段階 | `Pass` の条件 |
| --- | --- |
| `provision` / `build` | 公式パッケージの SHA-256 が一致し、参照用 `.winmd` と実行ファイル隣の `.dll` / `.pri` が揃う。続いて、指定の native アーキテクチャでビルドが成功する。 |
| `apartment` / `activation` / `origin` | WinRT を初期化し、`MidiApi` factory を取得する。出自は `IsSystemProvided() == false` かつ隣接 DLL がロード済みの場合だけ `Pass`。 |
| `service` / `start` | SCM で `midisrv` を確認する。`EnsureServiceAvailable()` が `true` で、事後状態が `Running` の場合に限り `start` を `Pass` とする。開始前から稼働中の場合は demand-start の実証としない。 |
| `transport` / `creation` | `IsTransportAvailable()` と transient BLOOP の作成に成功し、作成された endpoint ID を取得する。 |
| `winmm` / `round-trip` | 新規 endpoint の名前に完全一致する入出力が各 1 件あり、Note On → CC → Pitch Bend → Note Off を WinMM 入力で順に受信する。 |
| `cleanup` | 作成時に得た association ID を使い、同じプロセスで transient endpoint を削除する。 |
| `negative-control` | `windows-2025` の SCM がサービス不在を示す 1060 を返す。クライアント導入・activation とは独立に記録する。 |

実行して失敗した段階は `Fail`、前提を満たさず実行しなかった段階は `NotRun` とする。`midisrv` 不在時は WMS route を `NotRun` とし、`negative-control` の成功を WMS route の成功に読み替えない。workflow の完走や artifact upload の成功も WMS route の成功を意味しない。
