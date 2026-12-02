---
id: "IMPLEXP-Rf1131DetachReceipt01"
type: "impl-experience"
status: "proposed"
title: "rf#1131 L1 endpoint detach receipt 実装経験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/designs/rf1131-l1-detach-receipt.md"
metadata:
  issue: 1131
---

# rf#1131 L1 endpoint detach receipt 実装経験記録

## 境界判断で効いたこと

最初に「endpoint object の Drop」と「host が leg を受け入れたこと」を分けたことが重要だった。Drop は RT側で起こる所有権イベントで、host ledger からは直接観測できない。既存の return channel drain を authority にすると、destroy 前後の意味を一箇所で決められた。

同一 generation re-attach は slot/generation だけでは表現できない。attach sequence を入れたことで、receipt ledger を exact match のまま単純化できた。

## テストで効いたこと

ledger を内部操作で叩くより、public attach/drop/query だけで capacity+1 回の eviction を起こす方が oracle として強い。今回は実行時間も短く、実経路のまま bounded retention を検証できた。

bridge は package boundary 上 `CARGO_BIN_EXE_l1-test-worker` を使えない。production `attach()` を諦めずに `cargo run` を fixture child command に使うことで、control token取得から node drop、host receipt success までを end-to-end で確認できた。ただしこれは test fixture の起動技法であり、production API design に持ち込むべきではない。

## 残りの注意点

receipt query が drain を行うため、query は観測を進める副作用を持つ。これは契約として明示したので、RT callback から呼べる read-only query と混同してはいけない。

finalize は truth ではなく observation window の closureである。consumer が早く finalize すると、後で真に return しても success にはならない。この非対称性を docs と test の両方で固定した。
