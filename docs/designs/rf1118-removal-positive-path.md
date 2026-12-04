---
id: "DESIGN-Rf1118RemovalPositivePath01"
type: "design"
status: "proposed"
title: "rf#1118 removal positive path harness 設計"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-removal-positive-path.md"
  references:
    - "docs/designs/issue-1118-removal-quiescence.md"
metadata:
  issue: 1118
---

# rf#1118 removal positive path harness 設計

## 設計の中心

post-measurement handle-release phase は、fault 測定と recovery 判定の境界に置く harness-only operation である。順序は次のとおりである。

1. Rust test が input/output stream を drop し、observed file を書く。
2. harness が observed file を観測する。
3. harness が `during-disable` audio endpoint invalidation 観測を完了する。
4. harness が AudioEndpointBuilder と Audiosrv を 1 回ずつ restart する。
5. harness が lifecycle gate wait を開始する。

この順序により、test-owned stream close と invalidation measurement を service restart より先に固定する。restart は OS audio service の残存参照を解放するための操作だが、E1/E2 lifecycle predicate の一部ではない。restart が成功しても quiescence は成立せず、restart が失敗しても製品 Fail ではない。gate は引き続き lifecycle evidence と weak terminal だけで判定する。

## artifact schema

removal gate artifact は `rf1118-removal-quiescence/v3` とし、v2 の weak/lifecycle/capture/decision fields を維持したまま `post_measurement_handle_release` を追加する。phase object の schema は `rf1118-post-measurement-handle-release/v1` とする。

主な field は次のとおりである。

- `attempted`: phase を実行したかどうか
- `reason` / `sequence`: 実行理由と測定順序
- `trigger`: observed file、invalidation observation file/exit/pair count、gate wait 前であること
- `timing`: phase begin/end UTC と duration
- `services[]`: service 名、before/after status、restart begin/end UTC、duration、exit classification、error
- `overall_exit` / `problems`: harness operation 結果。0/1 は製品 Pass/Fail ではない
- `interpretation.causal_evidence_for_quiescence=false`
- `interpretation.product_recovery_contract=false`
- `interpretation.gate_predicate_changed=false`
- `validation`: schema validator が不足 field を列挙した結果

`attempted=false` の場合も同じ schema で `reason` を記録する。これにより、phase が走らなかったのか、走って失敗したのか、artifact 利用者が区別できる。

## gate との独立性

E1/E2 positive sequence は引き続き次の条件だけで判定する。

```text
weak_terminal(old root devnode absent AND old render/capture endpoint devnodes absent)
AND same-FDO AdapterGuardReleaseEnd(RemainingInstances=0)
    before PcDispatchIrpReturn(Minor=IRP_MN_REMOVE_DEVICE, Status=success)
```

service restart はこの predicate を満たす evidence ではない。restart の有無や成否で `recovery_allowed` を変更しない。event 832、devnode absence、fixed delay は引き続き recreate 根拠にしない。

positive sequence が得られた場合のみ recreate する。negative の場合は recreate せず、欠測を次の境界で分類する。

- service restart phase が未実行または schema invalid
- weak terminal が未成立
- lifecycle ETW real-time/deferred capture が unsupported または event loss/malformed
- lifecycle facts が 0 件または E1/E2/order/status/FDO 条件を満たさない
- Kernel-PnP query removal veto など OS timeline 上の阻害事実

## service restart の記録責務

`Restart-FaultAudioServicesDetailed` は AudioEndpointBuilder、Audiosrv の順に restart し、各 service の query/restart/after-query を分けて記録する。`exit_code=0` は harness operation が例外なく完了したこと、`exit_code=1` は restart または query に失敗したことを示す。service status が `Running` へ戻らない場合も harness problem として記録するが、製品 Pass/Fail へ写像しない。

既存の permission recovery 用・post-recreate surface recovery 用 restart helper はこの detailed implementation を内部で再利用するが、post-measurement artifact に記録されるのは gate wait 前の phase だけである。post-recreate restart は recovery observation の補助操作であり、quiescence gate の evidence ではない。

## 仮説と反証可能性

run `47300558606` の Kernel-PnP event 225/1000 は、audiodg.exe が removal/ejection を veto した直接事実である。したがって残存参照仮説は「agent stream close 後も audio service が参照を保持する」という説明と整合する。しかし query removal veto が initial removal 中に発生しているため、post-measurement restart が後続の remove/surprise-remove dispatch を必ず解放するとは限らない。EXT-L3 evidence は次を区別する。

- restart 後に E1/E2 positive sequence が得られ、recreate 以後を測定できた
- restart は成功したが lifecycle facts が得られず、残存参照以外または removal dispatch 未再開が疑われる
- restart 自体が失敗し、仮説検証は inconclusive

この設計は causal hypothesis を検証する harness instrumentation であり、製品 recovery 手順を定義しない。
