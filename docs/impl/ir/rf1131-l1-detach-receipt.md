---
id: "IMPLIR-Rf1131DetachReceipt01"
type: "impl-record"
status: "proposed"
title: "rf#1131 L1 endpoint detach receipt 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/designs/rf1131-l1-detach-receipt.md"
  verified-by:
    - "docs/test-specs/rf1131-l1-detach-receipt.md"
metadata:
  issue: 1131
---

# rf#1131 L1 endpoint detach receipt 実装記録

## 実装したもの

- `EndpointDetachToken` / `EndpointDetachReceipt` / `EndpointDetachStatus` と failure/unobserved/unknown の理由 enum を `ruviform-plugin-host` に追加した。
- L1 attach 成功時に host run identity、slot、instance generation、attach sequence を含む tokenを発行し、`PluginEndpoint::detach_token()` から読めるようにした。
- `PluginHost` に FIFO 64 件の bounded receipt ledger、query API、finalize API を追加した。
- `L1Instance` に active/accepted token tracking を追加し、leg restore と destroy boundaryを receipt へ接続した。
- bridge の `attach_inner` が endpoint move 前に tokenを取得し、`PluginNodeControl::endpoint_detach_token()` で公開するようにした。
- host integration oracle matrix と bridge production attach oracle を追加した。

## 主要な判断

1. endpoint Drop を success としない。success は destroy 前の exact leg acceptance に限定した。
2. finalize を failure ではなく観測打ち切り `Unobserved(FinalizedBeforeReturn)` とした。
3. retention を無限にせず、発行順 eviction と high-water mark によって `Expired` を返すようにした。
4. token は capability ではなく観測名とした。negative oracle のため hidden constructor を残し、receipt authority は host ledger だけに置いた。
5. RT path には ledger・allocation・blocking を増やさず、non-RT `&mut PluginHost` で drain/finalize/query を行うようにした。

## 変更ファイル

- `crates/ruviform-plugin-host/src/l1/data.rs`
- `crates/ruviform-plugin-host/src/l1/mod.rs`
- `crates/ruviform-plugin-host/src/endpoint.rs`
- `crates/ruviform-plugin-host/src/composite.rs`
- `crates/ruviform-plugin-host/src/lib.rs`
- `crates/ruviform-plugin-host/tests/l1_detach_receipt.rs`
- `crates/ruviform-audio-plugin-bridge/src/attach.rs`
- `crates/ruviform-audio-plugin-bridge/src/control.rs`
- `crates/ruviform-audio-plugin-bridge/src/lib.rs`
- `crates/ruviform-audio-plugin-bridge/tests/detach_receipt.rs`

## 未対応

- Synvelis TIM-03 matrix 更新は別 slice。
- docs index は Worker が編集せず、Coordinator が統合時に整備する。
- `ruviform-plugin-l1-runner` を必要とする既存 host tests は cross-package binary を事前に build する必要がある。これは今回導入した制約ではない。
