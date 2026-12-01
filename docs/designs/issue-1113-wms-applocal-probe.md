---
id: "DESIGN-Rf1113WmsAppLocal01"
type: "design"
status: "proposed"
title: "WMS app-local probe の設計"
created: "2026-12-01"
updated: "2026-12-01"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/issue-1113-wms-applocal-probe.md"
  related:
    - "docs/test-specs/issue-1113-wms-applocal-probe.md"
---

# WMS app-local probe の設計

既存の `midi_wms_api_probe` は OS に登録された WinRT クラスを調べる。その観測を残し、配布 DLL を使う試行は、別ジョブでクリーンな hosted runner 上から始める。既存の試行がサービス状態を変えても、app-local 試行の開始前状態には影響しない。

`tools/wms-applocal` はテスト専用の C++/WinRT probe とする。Microsoft の配布物と同じ `.winmd` から型付きの projection を生成するため、プレビュー ABI の vtable を手書きせずに済む。`.winmd` はコンパイル入力だけに使い、`.dll` と `.pri` は実行ファイルと同じディレクトリに置く。`MidiApi` の factory を取得した後、`IsSystemProvided()` と隣接 DLL のロードを合わせて出自を判定する。システム DLL に解決した場合は app-local 成功とせず、後続の WMS 操作に進まない。

BLOOP endpoint は一意な名前で作成し、同じプロセスで WinMM の列挙と短メッセージ往復を実行する。往復の成功条件は送信 API の成功だけではなく、入力コールバックが期待したパック済みメッセージを順に受信することとする。往復が失敗しても endpoint の削除を試み、削除の結果は別段階として記録する。プロセスの強制終了時は削除を保証しないため、実行対象は使い捨ての runner とする。

製品の MIDI backend、Cargo 依存、driver、サービス設定は変更しない。Microsoft の配布物自体はリポジトリや成果物に含めない。
