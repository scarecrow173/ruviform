---
id: "SPEC-Rf1118RemovalPositivePath01"
type: "spec"
status: "proposed"
title: "rf#1118 removal positive path harness evidence"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-removal-positive-path.md"
  references:
    - "docs/designs/issue-1118-removal-quiescence.md"
metadata:
  issue: 1118
---

# rf#1118 removal positive path harness evidence

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の removal positive path harness slice の仕様を定める。対象は virtual-audio-driver fault-case harness の post-measurement handle-release phase と removal gate artifact schema であり、driver production semantic、audio core/device production semantic、workflow YAML、consumer repository、timestamp 契約は変更しない。Refs #1118。

この slice は sequential recovery measurement を成立させるための harness 切り分けである。overlap recreation や bounded recovery latency の製品要求はここで確定しない。AudioEndpointBuilder / Audiosrv restart は OS audio service が保持する残存参照を解放させる harness 操作として記録するが、removal quiescence の因果証拠にも製品 recovery contract にもしない。

## 前提観測

EXT-L3 run `47300558606` では weak terminal（旧 root devnode と render/capture endpoint interface の absence）は成立したが、lifecycle ETW の `AdapterGuardReleaseEnd RemainingInstances=0` と `PcDispatchIrpReturn Minor=IRP_MN_REMOVE_DEVICE success` が 0 件で、gate は `quiescence_timeout`、recreate は fail-closed に blocked された。

同 run の forensic ETW では `ROOT\MEDIA\0000` に対する query removal が少なくとも 3 round 観測され、各 round で Kernel-PnP event 225 が `audiodg.exe` pid 1280 による removal/ejection veto を、event 1000 が `Vetoed By: ROOT\MEDIA\0000\Driver\RvfVirtualAudio` を記録した。test-owned stream の `WaveStreamDestroy` はその後に観測された。したがって、OS audio service 側の残存参照が removal の pending/veto に寄与した仮説は run evidence と一致する。ただし、この観察は service restart が positive sequence を必ず生むことを証明しない。

## 要求

1. test-owned streams close を示す observed file が書かれ、`during-disable` invalidation 観測が終わった後、lifecycle gate wait を始める前に、AudioEndpointBuilder と Audiosrv を 1 回ずつ restart する post-measurement handle-release phase を実行する。
2. phase の trigger、sequence、開始/終了 UTC、duration、service ごとの before/after status、restart begin/end UTC、duration、exit classification、error、overall exit を removal gate artifact に記録する。
3. phase を実行できなかった場合は、黙って省略せず `attempted=false` と理由を artifact schema に記録する。
4. artifact には、restart が quiescence の causal evidence でないこと、製品 recovery contract でないこと、gate predicate を変更しないことを boolean flag で記録する。
5. lifecycle gate は weak terminal と same-FDO E1 `AdapterGuardReleaseEnd RemainingInstances=0` → E2 `PcDispatchIrpReturn Minor=IRP_MN_REMOVE_DEVICE success` の composite predicate を維持する。event 832、devnode absence、fixed delay への fallback を復活させない。
6. positive sequence が得られた場合だけ recreate し、start busy classification、endpoint surface re-enumeration、capture reopen、timestamp/xrun 非回帰、cleanup を同一 run の evidence として記録する。
7. positive sequence が得られない場合は、service restart phase、weak terminal、ETW capture/decode、lifecycle facts、PnP veto/timeline のどの事実が欠けたかを分類する。製品失敗・timeout・観測不能だけを理由に rerun しない。
8. EXT-L3 は `virtual-audio-driver-probe.yml` manual branch run を最大 2 本、同時 1 本、foreground `gh run watch --exit-status` で実行し、対象 SHA・run id・artifact・trigger成立・欠測・rerun 判断を記録する。

## 受入条件

- service restart phase が removal gate artifact schema `rf1118-removal-quiescence/v3` に実装され、synthetic positive/negative selftest と PowerShell parser validation が Pass する。
- EXT-L3 evidence で、positive sequence が得られた場合は recreate、endpoint re-enumeration、capture reopen、timestamp/xrun 非回帰を artifact 間で照合できる。得られない場合は欠けた事実の分類を追跡できる。
- lifecycle gate、same-FDO/order/status 条件、fail-closed recreate decision が弱められていない。
- 最大 2 本の EXT-L3 run、対象 SHA、欠測、cleanup leftovers/errors、rerun 判断が記録され、production driver semantic と workflow YAML が未変更であることが diff で確認できる。

## 非目標

- driver production semantic の変更
- audio core/device production semantic の変更
- CPAL/vendor の変更
- workflow YAML の変更
- consumer repository の変更
- timestamp 契約の弱化
- overlap recreation や bounded recovery latency の製品要求確定
- docs index の更新
- Issue close
