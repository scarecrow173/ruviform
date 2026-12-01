---
id: "IMPL-rf1090stalewritenegativematrix"
type: "impl"
status: "completed"
title: "rf#1090 stale write の bridge 回帰試験と実 ABI 検証の着手条件"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implements:
    - "docs/designs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
  depends-on:
    - "docs/impl/ir/rf1090-bridge-generation-validation.md"
    - "docs/impl/ir/rf1090-dynamic-fixture.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# stale write の bridge 回帰試験と実 ABI 検証の着手条件

## Bridge の回帰試験

`validated_writes_distinguish_removal_from_same_id_readd` は、attach 済みの
in-process recorder に A・B・C 相当の合成 snapshot を順に渡す。A で発行した ID 1 の
token に対し、同名の ID 2 だけが残る B では `ParamRemoved`、同じ ID 1 が戻る C では
`CapabilityGenerationMismatch` を要求する。どちらも `validate_token_write` と
`install_validated_plan` の拒否型を照合し、直後の処理ブロックで recorder がイベントを
受け取らないことを確認する。

未列挙 ID 99 は `bind_with_capability` が `UnknownParam` として拒否するため、token を発行しない。
token なしで raw ID を plan に入れても `NoTokenForParam` として拒否し、処理ブロックには届かない。
C の新規 token による書き込みは stamped install を通り、ID 1、値 `0.5`、オフセット
64 のイベントだけが recorder に届くことを確認する。製品コードの変更はない。

この試験は bridge の補助証拠であり、plug-in ABI、wire snapshot、PCM の証拠ではない。

## 実 ABI で不足している lifecycle

正規の `attach` は `Processing` を要求する。一方、既存 RFDP fixture は未 activate の
`Initialized` で A→B→C を実行する。audio L1 runner の `Deactivate` は lifecycle の記録を更新するが、
`ErasedPlugin` 経由で ABI adapter を非 active に戻す hook を持たない。

| ABI | 現状 | 必要な upstream 対応 |
| --- | --- | --- |
| CLAP | `StopProcessing` だけでは ABI 上は active のまま。fixture は active 中の RFDP 変更を拒否する。 | 停止後に CLAP の `deactivate` を呼び、同一 instance を再 activate できる audio lifecycle hook。 |
| VST3 | `StopProcessing` は `setProcessing(false)` まで。`setActive(false)` が呼ばれず、fixture の `setState` は `Initialized` を要求する。 | 停止後に `setActive(false)` を呼び、adapter と component を `Initialized` に戻す audio lifecycle hook。 |

両 ABI の N1–N5 と AC3/AC4 の実 ABI 部分は `Blocked`（検証結果 `NotRun`）。
先に ABI を B/C へ変更してから attach し、A の snapshot を再生して token を発行すると、
token 発行と実際の mutation の因果順が逆になるため、受入証拠には使わない。

hook が整備された後は、同一 instance の attach と A token 発行を先に行い、停止・非 active 化後に
RFDP を復元する。通知の drain と再列挙結果を bridge に反映した後、再開して
`v0 + 2*v1 + 4*v2` の PCM を検証する。VST3 の結果は fixture 固有の fault injection に限り、
動的再列挙 capability や市販プラグインとの互換性を示さない。

N6–N10、RT callback の直接計測、最終証跡、consumer 移行、merge 後の CI は対象外。

## ローカル検証

Windows x64（`10.0.26300.9974`）、Rust `1.99.1`、main `4ad7e1e1` を基点とする。
`mise run fmt-check` と bridge の `mise run check` / `lint` / `test`
（引数 `ruviform-audio-plugin-bridge`）はいずれも exit 0。`param_delivery` の
13 件に追加した回帰試験が含まれ、skip はない。これは bridge に限ったローカル結果であり、
実 ABI の N1–N5 や merge 後の CI 判定ではない。
