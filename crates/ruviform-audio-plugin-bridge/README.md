# ruviform-audio-plugin-bridge

Issue #196 (Migration M4) — hosted-plugin → typed multi-bus graph adapter.

## 責務

非 RT `PluginHost` 制御面と RT `PluginEndpoint` 処理面を typed multi-bus
graph（`ruviform-audio`/`ruviform-graph`）へ接続する。3 つの継ぎ目だけを所有する:

- **bus → port**: 宣言済み `BusDescriptor` 表を typed `PortDef` へ射影
  (`bus_to_port_def`) し、host の bus report が得られる層では突合する
  (`validate_buses`)。`Unavailable` は失敗ではなく「未検証」として記録する。
- **logical span → physical call**: `PluginNode` が
  `TransportScheduler<EventKind>` を内蔵し、deliverable span を
  `BlockContract` (`min_frames`/`max_frames`) の合法分割へ写像する。
  `EventList` の `frame_offset` は各 physical call 開始相対。
  undeliverable span は silent 化 + `NodeReport::UndeliverableSpan` で監査。
- **lifecycle ownership**: nonRT verb は `PluginHost`、RT 脚は node が
  単独所有。transport 制御は bounded SPSC (`PluginNodeControl`)、
  `Arc` plan は `PlanVault` が寿命を保持し RT 側で destructor が走らない。

## 層・依存

利用側層（consumer）— このクレートに依存するものはない。
`ruviform-plugin-host → ruviform-audio` は dev-dependency のまま (TA-005)。

## RT 制約

`PluginNode::process` は確保/ブロック/`unsafe` なし。per-bus view は
`MAX_BUSES`/`MAX_CHANNELS` の固定配列、event scratch・silent slab は
attach 時の `ScheduleBudget`/`EndpointBounds` で事前確保。

## Frame ring diagnostics（rf#1226）

frame-indexed PCM v1 の host-owned ring に対する opt-in observer は、rf#1220 の musical transport diagnostics とは別 surface である。canonical spec は `docs/specs/rf1226-frame-ring-diagnostics.md`。consumer の最小手順:

1. attach 後の非 RT control plane で `PluginNodeControl::set_frame_ring_diagnostics_enabled(true)` を呼ぶ。通常運用では default disabled のままにする。
2. 非 RT diagnostics pump から `drain_frame_ring_diagnostics_with_loss()` を定期実行し、`len`、`dropped_before`、`dropped_after`、`had_loss()` を記録する。loss counter が進んだ区間は欠損 evidence であり、record 列の連続性だけで complete とみなさない。
3. record の `version`、endpoint/node identity、`activation_generation`、physical geometry、stream cursor、production/output source span、coverage、completion/transpose/output を diagnostics として読む。PCM sample 本体は record に含まれない。
4. endpoint reattach では observer session が reset され、旧 control は reused leg を有効化できない。reattach 後は新しい `PluginNodeControl` を取得して再度 opt-in し、counter は新しい attach session の累计として読む。
5. contract v1 は additive で、public data struct/enum は将来の field/variant 追加に備えて `#[non_exhaustive]`。未知 version/variant は positive evidence にせず、理解できる field だけを診断に使う。
6. diagnostics は positive output、capability `Verified`、attestation、real ABI exactness の根拠へ昇格しない。fallback attribution と root cause analysis に限定し、positive evidence は独立 oracle/attestation lane から取る。

## Capability matrix

`capability_for(Backend)` が L0/L1/CLAP/VST3 各行の
Verified/Declared/Unsupported/Unavailable を宣言する。L1 の bus
enumeration は wire verb 未実装のため `Unavailable` — 推測しない。
