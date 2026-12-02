---
id: "SPEC-Rf1131DetachReceipt01"
type: "spec"
status: "proposed"
title: "rf#1131 L1 endpoint detach receipt"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1131"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1131"
  verified-by:
    - "docs/test-specs/rf1131-l1-detach-receipt.md"
  references:
    - "docs/specs/issue-1129-process-result-observability.md"
metadata:
  issue: 1131
---

# rf#1131 L1 endpoint detach receipt

## 位置づけとスコープ

本書は、L1 endpoint の detach 観測を non-RT consumer から検証できる公開契約を定義する。対象は endpoint object の Drop という Rust 所有権の事実ではなく、detach された L1 RT leg が、対象 instance generation の destroy 前に host 側へ受け入れられたかどうかである。

この slice が提供するのは upstream API と headless 検証である。Synvelis TIM-03 matrix の更新、製品 degradation policy、GUI、crash/hang 検出全般、rf#1132 delivery budget oracle、L0 endpoint receipt の一般化は対象外である。

## 公開型

`ruviform-plugin-host` は crate root から次を公開する。

- `EndpointDetachToken`
- `EndpointDetachReceipt`
- `EndpointDetachStatus`
- `EndpointDetachFailure`
- `EndpointDetachUnobservability`
- `EndpointDetachUnknown`
- `ENDPOINT_DETACH_RECEIPT_CAPACITY`

`EndpointDetachToken` は固定長 `Copy` の opaque な識別子である。host run identity、slot、instance generation、attach sequence を含む。slot と generation だけでは同一 generation 内の再 attach を区別できないため、attach sequence を必須要素とする。consumer は token を保持、比較、queryへ再利用できるが、内部構成へ意味論を依存させない。

`EndpointDetachReceipt` は query した token と、その token に対する `EndpointDetachStatus` を組で返す。status だけを別の attach や別の generation へ転用できない。

## receipt 語彙

| status | 意味 |
| --- | --- |
| `Success` | 同一 token の leg が、対象 instance generation の destroy 前に host 側の bounded drain で受け入れられた。endpoint object が drop されたというだけでは成立しない。 |
| `Failure(DestroyedBeforeReturn)` | 対象 instance generation が destroy された時点で、同一 token の leg はまだ host 側へ受け入れられていなかった。destroy 後に return channel へ届いた leg は teardown residue であり、成功へ書き換えない。 |
| `Unobserved(ReturnPending)` | endpoint がまだ detach されているか、leg return が host 側 drain に未到着である。将来 success へ進み得る未完の観測である。 |
| `Unobserved(FinalizedBeforeReturn)` | consumer が return 観測前に receipt を finalize した。観測窓を閉じるという意味であり、leg が戻らなかった証拠ではない。後の return は status を書き換えない。 |
| `Unknown(ForeignToken)` | token の host run identity がこの host に属さない。 |
| `Unknown(UnknownToken)` | この host が保持する receipt に該当しない。forged token、未発行 token、対象 instance/generation/attach sequence を組み替えた tokenを含む。 |
| `Unknown(Expired)` | この host が発行したが、bounded retention から evict された token。 |

`Success` 以外のいかなる variant も成功として解釈しない。特に wrong instance、wrong generation、同一 generation 内 re-attach、destroy 後 return、foreign/forged token、expired token は success にしない。

## query/finalize API

`PluginHost::endpoint_detach_receipt(&mut self, token)` は non-RT APIである。query は必要に応じて既存の bounded endpoint-channel drain を実行し、すでに endpoint Drop が bounded return channel へ入れた leg を host 側の receipt ledger へ反映する。endpoint object の生存を待たない。

`PluginHost::finalize_endpoint_detach_receipt(&mut self, token)` は non-RT APIである。terminal status を書き換えず、pending な receipt だけを `Unobserved(FinalizedBeforeReturn)` で閉じる。finalize は consumer が待つのをやめた観測境界であり、detach が失敗した証明ではない。

両 API は `&mut PluginHost` を取り、RT callback から呼ぶ契約ではない。RT callback 側では endpoint Drop が従来どおり bounded `try_push` を行うだけであり、待機、retry、allocation、blocking、ledger 更新を追加しない。

## retention

receipt は host ごとに FIFO bounded retention へ記録する。容量は `ENDPOINT_DETACH_RECEIPT_CAPACITY`（64）で固定される。容量超過時は最も古い receipt から evict し、evict 済み token の query は `Unknown(Expired)` を返す。無限 ledger にはしない。

attach sequence は host 内で単調増加する。eviction も発行順なので、この host が発行して evict した token と、そもそも発行されていない tokenを区別できる。foreign token は sequence ではなく host run identityで判定する。

## bridge surface

`ruviform-audio-plugin-bridge` は新しい RT report channel を追加しない。`attach_inner` は endpoint を `PluginNode` へ move する前に `PluginEndpoint::detach_token()` を読み、`PluginNodeControl::endpoint_detach_token()` から consumer が同じ token を読めるようにする。

L0 endpoint には L1 detach 観測対象がないため、bridge surface は `None` を返す。`None` は success でも failure でもなく、L1 receipt API の対象外という意味である。rf#1129 `ProcessOutcomeReport` と channel・語彙を混ぜない。

## 機能規則

### 規則 DR-01: success は exact leg acceptance

- 例: attach 後に endpoint object を drop し、host が return channel から leg を drain すると、同一 token の receipt は `Success`。
- 例: endpoint object の drop だけでは host 観測が未完なので、drain 前の query は `Unobserved(ReturnPending)`。
- 例: 同じ slot、同じ generation の再 attach でも attach sequence が異なり、旧 token と新 token の receipt は独立する。

### 規則 DR-02: destroy 後 return は success ではない

- 例: endpoint を生存させたまま instance generation を destroy すると、receipt は `Failure(DestroyedBeforeReturn)`。
- 例: その後 endpoint object を drop しても receipt は `Success` に変わらない。

### 規則 DR-03: unknown は forged/mismatch/evicted を吸収するが成功にしない

- 例: slot だけを別 instance の値へ変えた tokenは `Unknown`。
- 例: generation だけを別 generation の値へ変えた tokenは `Unknown`。
- 例: host run identity だけが違う tokenは `Unknown(ForeignToken)`。
- 例: retention から evict された実発行 tokenは `Unknown(Expired)`。

### 規則 DR-04: finalize は pending を閉じ、terminal を上書きしない

- 例: pending receipt を finalize すると `Unobserved(FinalizedBeforeReturn)`。
- 例: finalize 後に leg が戻っても `Success` に書き換わらない。
- 例: すでに `Success` または `Failure` の receipt は finalize で変化しない。

### 規則 DR-05: RT contract を維持する

- 例: endpoint Drop は従来どおり bounded return channel への `try_push` に留まる。
- 例: receipt ledger の更新、drain、finalise、retention eviction は non-RT host APIで行う。
- 例: RT path は新しい allocation、blocking、retry、文字列化を行わない。

## 検証入口

canonical 入口は mise とする。少なくとも次を `evidence/rf1131/summary.md` と照合する。

| lane | command |
| --- | --- |
| format | `mise run fmt-check` |
| host type check / lint / test | `mise run check ruviform-plugin-host`、`mise run lint ruviform-plugin-host`、`mise run test ruviform-plugin-host` |
| bridge type check / lint / test | `mise run check ruviform-audio-plugin-bridge`、`mise run lint ruviform-audio-plugin-bridge`、`mise run test ruviform-audio-plugin-bridge` |
| RT regression | `mise run test-rt` |

ローカル検証は変更範囲の検証であり、merge 後 main SHA の必須 CI が統合検証である。

## 非目標

- Synvelis TIM-03 matrix 更新。
- 製品 degradation policy。
- GUI、物理機材、市販 plugin。
- crash/hang 検出全般。
- rf#1132 delivery starvation/budget oracle。
- L0 endpoint receipt の一般化。
- `ProcessOutcomeReport` / `NodeReport` の意味変更。

## 残リスク

- receipt は host が観測した leg acceptance の証拠であり、endpoint object 内部で consumer がどのタイミングで drop を要求したかまでは再構成しない。
- consumer が早期に finalize すると、後続の真の return は receipt に反映されない。これは観測窓を閉じる API の明示的な意味である。
- bounded retention を超えると実発行 tokenでも `Expired` になる。consumer は容量を超えた長期保留を completeness 根拠にできない。
