---
id: "IMPLIR-Rf1118RemovalPositivePath01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 removal positive path harness 実装記録"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-removal-positive-path.md"
    - "docs/designs/rf1118-removal-positive-path.md"
  verifies:
    - "docs/test-specs/rf1118-removal-positive-path.md"
metadata:
  issue: 1118
---

# rf#1118 removal positive path harness 実装記録

## 実装範囲

- `tools/virtual-audio-driver/Invoke-FaultCases.ps1`
  - `Restart-FaultAudioServicesDetailed` を追加し、AudioEndpointBuilder / Audiosrv の restart timing、exit classification、before/after status、error を structured object として返すようにした。
  - `remove-recreate` stimulus で、observed file 検出後、`during-disable` audio endpoint invalidation probe 後、lifecycle gate wait 前に post-measurement handle-release phase を実行するようにした。
  - removal gate artifact schema を `rf1118-removal-quiescence/v3` に更新し、`post_measurement_handle_release` を追加した。
- `tools/virtual-audio-driver/RvfRemovalQuiescence.psm1`
  - `rf1118-post-measurement-handle-release/v1` schema validator `Get-RvfRemovalHandleReleaseValidation` を追加した。
  - phase が走らなかった場合の explicit object を作る `New-RvfRemovalHandleReleaseNotRun` を追加した。
- `tools/virtual-audio-driver/Test-RemovalQuiescenceGate.ps1`
  - 既存の positive/negative lifecycle gate selftestを維持したまま、handle-release schema の positive、negative、not-run caseを追加した。

## 実装上の判断

service restart は gate predicate の外側に置いた。`recovery_allowed` の計算は `Resolve-RvfRemovalGateDecision` に残り、restart の有無・成否を参照しない。artifact の `interpretation` flags は `causal_evidence_for_quiescence=false`、`product_recovery_contract=false`、`gate_predicate_changed=false` に固定し、schema validator がこれらの flag を欠測または真値化した場合を invalid として検出する。

`exit_code` は Win32 service control の生 exit code ではなく、harness operation の classification である。`0` は restart/query が例外なく完了したこと、`1` は restart または query に失敗したことを示す。service status が `Running` に戻らない場合は `problems` と harness log に残し、製品 Pass/Fail には写像しない。

phase object は最初に validator へ通し、trigger fields を追加した後に再度 validator へ通す。artifact へ phase が渡されなかった場合は `attempted=false` の not-run object を書く。これにより、observed file や invalidation observation が欠けて phase自体が走らなかった場合と、走って失敗した場合を区別できる。

既存の permission recovery / post-recreate surface recovery の restart helper は detailed implementation を再利用するが、post-measurement artifact に入るのは gate wait 前の phase だけである。post-recreate restart は recovery surface observation の補助であって quiescence evidence ではない。

## gate を弱めていないこと

次の既存条件は変更していない。

- weak terminal: 旧 root devnode absence と render/capture endpoint interface absence
- E1: `AdapterGuardReleaseEnd RemainingInstances=0`
- E2: same FDO の `PcDispatchIrpReturn Minor=IRP_MN_REMOVE_DEVICE Status=success`
- E2 after E1 の order
- real-time/deferred lifecycle observability がない場合の `observability_unsupported`
- positive sequence がない場合の recreate block

event 832、devnode absence、fixed delay への fallback は追加していない。

## 変更しなかった範囲

driver production semantic、audio core/device production semantic、Rust test、CPAL/vendor、workflow YAML、consumer repository、timestamp contract、docs index、Issue は変更していない。

## 残余

- EXT-L3 evidence は manual branch run の artifact に依存する。positive sequence が得られない場合は、service restart phase、ETW capture、lifecycle facts、PnP veto timeline の欠測分類を evidence summary に残す。
- docs index は Coordinator が統合時に整備する。
