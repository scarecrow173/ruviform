---
id: "DESIGN-Rf1131DetachReceipt01"
type: "design"
status: "proposed"
title: "rf#1131 L1 endpoint detach receipt 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1131"
  implements:
    - "docs/specs/rf1131-l1-detach-receipt.md"
  verified-by:
    - "docs/test-specs/rf1131-l1-detach-receipt.md"
metadata:
  issue: 1131
---

# rf#1131 L1 endpoint detach receipt 設計

## 設計上の責務境界

detach 観測の authority は `PluginHost` に置く。endpoint object は RT側所有物であり、Drop 時には host ledger を触れない。host だけが、leg return channel からの受け入れ、instance generation の destroy、receipt retention を結び付けられる。

bridge は観測 authority を持たない。bridge の責務は、endpoint が `PluginNode` へ move する前に token を読み、non-RT control surface へ受け渡すことだけである。

## token 設計

`EndpointDetachToken` は次の 4 要素を持つ固定長 `Copy` 値である。

| 要素 | 役割 |
| --- | --- |
| host run identity | 別 host の token を foreign として除外する |
| slot | 統一 slot table 内の対象を識別する |
| instance generation | slot reuse 後の wrong generation を除外する |
| attach sequence | 同一 generation 内の再 attach を区別する |

token は capability ではなく観測対象の名前である。したがって consumer が保持・比較・query できることが要件であり、secret として扱わない。一方で receipt は exact match にだけ記録されるため、組み替えた token は success にできない。

## host 内部状態

`L1Instance` は per-attach token を 2 つの事実に分けて保持する。

- `active_detach_token`: 現在 detach 中の attach。
- `accepted_detach_token`: destroy 前に return channel から受け入れた attach。

leg restore は既存の bounded drain で行われる。restore 時点で `accepted_detach_token` を残すため、consumer が query せずに再 attach しても、次の `prepare_endpoint` 入口で receipt ledger へ収穫できる。destroy 後 return を restore しない既存 gate はそのまま使う。

`PluginHost` は FIFO bounded ledger を持つ。内部状態は `Pending`、`Succeeded`、`Failed`、`ClosedUnobserved` の state machine であり、terminal state は後から書き換えない。公開 status への写像は次のとおり。

| 内部状態 | 公開 status |
| --- | --- |
| `Pending` | `Unobserved(ReturnPending)` |
| `Succeeded` | `Success` |
| `Failed(DestroyedBeforeReturn)` | `Failure(DestroyedBeforeReturn)` |
| `ClosedUnobserved(FinalizedBeforeReturn)` | `Unobserved(FinalizedBeforeReturn)` |

ledger は容量 64 の FIFO で evict する。発行 sequence と eviction がともに順序付くため、eviction high-water mark によって `Expired` を返せる。boundedness を優先し、無限 ledger や consumer ごとの複雑な保持期限は導入しない。

## finalize と destroy の意味

finalize は pending receipt を consumer 側の観測打ち切りとして閉じる。これは証明ではないため `Failure` にしない。terminal receipt は変更しない。

destroy は強い証拠である。destroy 開始前に return 済みなら drain で `Succeeded` になる。destroy 時点で未 return なら、その generation ではもう成功できないので `Failed(DestroyedBeforeReturn)` になる。destroy 後に endpoint object が drop されても、return は teardown residue であり terminal failure を上書きしない。

## RT contract

RT callback 側の変更は token を endpoint に保持する `Option<Copy>` だけである。Drop の動作は既存の bounded `try_push` で、ledger 更新を行わない。query/finalize/prepare/destroy だけが drain と ledger を触る non-RT boundary である。

`ProcessOutcomeReport` とは channel も語彙も分ける。process outcome は block ごとの plugin response provenance、detach receipt は attach ごとの lifecycle observability であり、ordering を互いの根拠にしない。

## bridge 実装

`attach_inner` は endpoint move 前に `endpoint.detach_token()` を取得し、`PluginNodeControl` へ渡す。control は `endpoint_detach_token()` で `Option<EndpointDetachToken>` を返す。L0 では `None` であり、fake token を作らない。

bridge の positive oracle は production `attach()` を使う。この package からは `CARGO_BIN_EXE_l1-test-worker` を使えないため、test fixture は `cargo run --locked -p ruviform-plugin-host --bin l1-test-worker` を child command として起動する。cargo の診断は stderr、wire protocol は worker の stdin/stdout に残る。これは test fixture の起動方法であり、production API の要件ではない。

## 却下した設計

- endpoint Drop で ledger を直接更新する案: RT object に host 共有状態と同期を持たせるため却下。
- Drop 発生を success とする案: leg が host へ戻る前に destroy される経路を区別できないため却下。
- eviction を receipt なしで `UnknownToken` へ潰す案: 実発行 token の retention 切れを監査できないため却下。
- generation/slot のみの token: 同一 generation 内 re-attach を区別できないため却下。
