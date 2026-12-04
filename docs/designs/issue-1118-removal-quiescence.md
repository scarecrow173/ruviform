# rf#1118 removal quiescence contract 再設計

## 1. 目的と範囲

この文書は、Windows fault-case harness が旧 devnode removal 後に新しい generation を recreate してよい条件を再設計する。対象は Issue #1118 の tracking scope であり、この文書だけで製品要求や Issue の完了を確定しない。

この slice の範囲は設計と evidence のみである。driver production semantic、audio core/device production semantic、fault-case harness implementation、CI workflow は変更しない。

前提となる観測は PR #1179（merge commit `7dce4ae1`、workflow run `47282705800`）である。run では removal wait が `strong=observed / weak=terminal` で satisfied になり、recreate は実行されたが、新しい `ROOT\MEDIA\0001` の `StartDevice` が `STATUS_DEVICE_BUSY` (`0x80000011`) で失敗した。endpoint re-enumeration と capture reopen は失敗または未検証のままだった。

## 2. 用語と非目標

### 2.1 removal quiescence

ここでいう removal quiescence は、devnode が列挙面から消えることではない。旧 generation を構成する driver-owned shared state が、新しい generation の start を妨げない状態へ到達することを指す。

現行 driver に関係する共有状態は少なくとも次のとおりである。

- `CAdapterCommon::m_AdapterInstances` の singleton guard
- `CSaveData` が保持する static device object / stream・work item lifetime
- WMI probe singleton
- endpoint identity と interface lifetime

厳密に全 object destructor の完了を待つ必要はない。必要なのは、これらの blocker が新しい generation へ混線しないことを、causal evidence から判断できることである。

### 2.2 overlap recreation は未決定の製品判断

即時 overlap recreation は、現時点で確認済みの製品要求ではない。fault-case harness が endpoint loss 後の recovery surface を観測するための仮定である。この文書は、その仮定を製品契約へすり替えない。

したがって、quiescence が観測できない場合に recreate しないことは製品 Fail ではない。timeout も製品 latency contract ではない。gate timeout は conservative な `NotRun` / `Unsupported` であり、製品 Pass/Fail へ読み替えない。

### 2.3 非目標

- 複数 generation の同時共存を設計しない。
- driver の remove path を高速化しない。
- event log / ETW の欠損を製品不具合として扱わない。
- `bounded settle delay` を完了証拠として採用しない。

## 3. PR #1179 evidence から確定した因果関係

curated correlation は [evidence/rf1118/removal-quiescence-contract/README.md](../../evidence/rf1118/removal-quiescence-contract/README.md) と `removal-lifecycle-correlation-47282705800.json` に記録した。ここでは設計判断に必要な因果関係だけを整理する。

### 3.1 event 832 は vetoed query-removal round でも発火する

`ROOT\MEDIA\0000` では、少なくとも 3 回の query-removal round で `audiodg.exe` が veto した。各 round では veto の直後に `End removal` を示す event 832 が発火した。

PR #1179 の removal wait が match した event 832 も、veto 直後の round の終了イベントだった。つまり event 832 は removal round が閉じたことは示しても、remove IRP が driver へ到達したことや teardown が完了したことは示さない。

### 3.2 devnode deletion は driver lifecycle barrier ではない

`ROOT\MEDIA\0000 was deleted` は weak terminal evidence を成立させた。しかし、この時点では Ruviform driver lifecycle ETW に remove / surprise-removal IRP の入口イベントがなかった。

実際に旧 driver が `PnpEnter Minor=23`（`IRP_MN_SURPRISE_REMOVAL`）を観測したのは、devnode deletion から約 14.2 s 後であり、recreate begin より約 206 ms 後だった。devnode の列挙面からの消失と driver object lifetime の終了は別の状態であり、前者は後者を含意しない。

### 3.3 gate satisfied は adapter guard release より早かった

時系列の核心は次の順序である。

1. removal wait `satisfied`、`recovery_allowed=true`
2. recreate begin
3. 新しい `ROOT\MEDIA\0001` の `StartDevice` が `STATUS_DEVICE_BUSY` で失敗
4. 旧 FDO で `IRP_MN_SURPRISE_REMOVAL` が初めて driver へ到達
5. 旧 root の最後の event 832
6. `AdapterGuardReleaseEnd RemainingInstances=0`
7. 旧 FDO の `PcDispatchIrpReturn Minor=2 Status=0`

`AdapterGuardDecision` は `PreviousInstances=1` を示した。つまり新しい adapter を作ろうとした時点で singleton guard はまだ旧 generation に所有されていた。start failure は guard release の約 5.6 ms 前に起きている。run evidence では、guard release と最後の remove dispatch return は同じ旧 FDO (`0xFFFFA285B0342810`) に相関している。

### 3.4 最後の event 832 でも不足する

旧 root の最後の event 832 は surprise-removal round の終了イベントであり、`AdapterGuardReleaseEnd` より約 4.0 ms 早く、後続の `PcDispatchIrpReturn Minor=2 Status=0` より約 6.4 ms 早い。成功した `IRP_MN_REMOVE_DEVICE` dispatch は最後の event 832 の後に入る。したがって、「最初に match した event 832 ではなく最後の event 832 を待つ」に変えても、adapter lifecycle quiescence の sound な predicate にはならない。

### 3.5 stream close は必要だが十分ではない

test-owned stream は recreate 前に close されていた。それでも `audiodg.exe` / OS audio surface が参照を保持している間は query removal が veto され、実際の teardown は遅延した。harness は自分が所有する stream を閉じる責務を持つが、OS audio service の参照解放タイミングを所有しない。

また、既存 MMDevice object の `GetState` は PnP endpoint devnode 削除後もしばらく active を返し、`GetDevice` failure は recreate 後に観測された。endpoint object state は stale/cache を含む user-mode surface であり、driver lifecycle barrier ではない。

## 4. recreate gate predicate 候補の比較

| 候補 | soundness | observability | Windows version 依存 | production coupling | harness-only 実装 | 判定 |
| --- | --- | --- | --- | --- | --- | --- |
| A. lifecycle ETW composite live gate | 現行 blocker に対して最も高い。driver 自身が発行する guard release と remove dispatch completion を直接条件にする。controlled singleton 環境では FDO 相関も可能。formal proof ではなく EXT-L3 で検証する contract | 中。real-time ETW consumer が必要。既存 TraceLogging event を利用できる | ETW 自体の依存は小さい。event schema は driver diagnostic schema に依存 | 診断 surface のみ。audio/production semantic には触れない | できる | 推奨 |
| B. 最後の event 832 を待つ | 不十分。最後の event 832 も guard release / remove dispatch return より早い | event log query は容易 | event 832 の semantics は OS 実装依存 | なし | できる | 不採用 |
| C. devnode problem/start state | 不十分。problem/start state は start result や列挙面の状態で、旧 adapter teardown の原因事実ではない | `pnputil` / SetupAPI で容易 | OS/device manager 表示に依存 | なし | できる | 必要条件には使えるが gate には不採用 |
| D. endpoint surface stable absence/presence | absence は不十分。presence は recovery oracle にはなるが quiescence barrier ではない | MMDevice/pnputil で観測可能 | audio endpoint enumeration と service timing に強く依存 | なし | できる | 補助証拠に限定 |
| E. bounded settle delay | evidence ではない。遅延は分布を隠すだけで causal relation を作らない | 実装は容易 | 負荷・OS version で変動 | なし | できる | gate として不採用。causal gate 後の pacing だけには使える |
| F. driver 側 explicit quiescence signal | 最も owner-aligned。blocker 監査後に単一 contract event を定義できるなら最も明確 | 良い。ただし event 定義と meaning を設計する必要がある | driver diagnostic schema に依存 | driver production binary へ diagnostic surface を追加する | できない | 将来の contingency。現段階では過剰 |

### 4.1 評価の要点

event 832、devnode state、endpoint state、固定 delay はいずれも adapter lifecycle の原因事実ではない。これらを組み合わせても、因果的に不足した観測を多数集めるだけである。

一方で、現行 driver は既に lifecycle ETW として `AdapterGuardReleaseEnd` と `PcDispatchIrpReturn` を発行している。TraceLogging event payload には `Event`、`Fdo`、`Adapter`、`Minor`、`Status`、`RemainingInstances` が含まれる。したがって、新しい production diagnostic event を追加しなくても、controlled singleton fault case に限定すれば harness-only で causal gate を構成できる。

explicit quiescence signal は所有境界としては最も明確だが、現時点で必要な blocker 契約が未確定であり、driver binary へ test 専用の意味論を追加する cost が大きい。overlap recreation が製品要求として採用され、multi-instance や coexistence が必要になった時点で再評価する。

## 5. 所有境界

| owner | responsibility | recreate gate との関係 |
| --- | --- | --- |
| OS PnP | devnode tree、query/remove/surprise-removal IRP dispatch、devnode deletion、problem state | removal の配送経路を提供するが、driver-owned shared state の quiescence は保証しない |
| audio service / audiodg.exe / endpoint surface | audio endpoint object、client handle、endpoint enumeration/invalidation | removal timing に影響する。endpoint state は recovery oracle だが lifecycle barrier ではない |
| driver / PortCls adapter | adapter object、singleton guard、WMI probe、`CSaveData` lifetime、remove dispatch success | quiescence の原因事実を所有する。gate はこの層が発行する evidence を必要とする |
| harness | fault stimulus の timing、test-owned stream close、evidence capture、recreate を行うかどうかの判定 | quiescence を推測で成功扱いしない。driver evidence がない限り recreate しない |
| product API / test | stream open/close、device loss 後の recovery 観測 | stream close は必要 hygiene。OS service handle の解放タイミングは制御しない |

blocker との関係は次のとおりである。

- singleton guard: `PreviousInstances=1` で直接失敗した blocker。`RemainingInstances=0` を必須 evidence にする。
- `CSaveData` static device object: object identity は generation ごとに混線してはいけない。旧 stream/work item lifetime が残っている間に新 generation が static state を上書きするべきではない。harness は remove dispatch completion まで待ち、causal evidence がない timeout を成功扱いしない。
- WMI probe singleton: adapter destructor / cleanup で unregister される。guard release は singleton/shared-state release の直接 evidence として必要である。
- endpoint identity: endpoint surface absence は recreate 前の必要条件として残すが、十分条件ではない。endpoint reappearance は recreate 後の recovery oracle であり、removal quiescence の条件にしない。

## 6. 推奨 predicate

### 6.1 primary predicate

recreate を許可する条件を、次の composite predicate に絞る。

```text
recreate_allowed =
  weak_terminal(old root devnode absent AND old render/capture endpoint devnodes absent)
  AND exists old-generation lifecycle evidence after remove invocation:
      E1 = AdapterGuardReleaseEnd(RemainingInstances = 0, Fdo = F)
      E2 = PcDispatchIrpReturn(Fdo = F, Minor = IRP_MN_REMOVE_DEVICE, Status = success)
  AND E2 is observed after E1
```

implementation slice では、event payload の FDO 値で `E1` と `E2` を相関させる。current driver は singleton なので controlled harness 内では global stream でも実装可能だが、artifact には FDO 相関を記録し、instance id の推測には依存しない。

`E2 after E1` は現行 run で観測された順序を厳密化した conservative な条件である。将来的にこの順序が成立しない valid teardown があることが evidence で示された場合は、gate を弱めるのではなく、quiescence contract を再設計する。

event 832 は primary predicate から外す。event log record は foreground/corroborating evidence として残してよいが、recreate を許可する根拠にしない。

### 6.2 fallback

fallback は heuristic predicate ではなく、同じ causal predicate の deferred decode 版にする。

```text
fallback_recreate_allowed =
  dedicated lifecycle-only ETW capture を bounded horizon まで取得し、
  decode 後に primary と同じ E1/E2/FDO/order 条件を満たす場合のみ recreate する
```

real-time consumer が runner 環境で Unsupported の場合でも、専用の小さな lifecycle-only file trace を removal 観測期間だけ capture し、期限後に decode できる。decode できない、event loss がある、必要 event が欠けている場合は recreate しない。fixed delay、最後の event 832、devnode absence だけへの fallback は設けない。

どちらの経路も使えない場合は `Unsupported` とし、その fault case の recreate/recovery leg は `NotRun` とする。既存 forensic ETW とは別 session にすることで、gate 用 consumer の停止が post-recreate forensic capture を失わせないようにする。

## 7. 失敗分類

implementation slice では、少なくとも次の verdict を区別する。

| classification | 条件 | 後続 |
| --- | --- | --- |
| `gate_satisfied` | weak terminal と E1/E2/order/FDO 条件を満たす | recreate 実行 |
| `quiescence_timeout` | bounded horizon 内に必要 lifecycle evidence が揃わない | recreate しない。`NotRun`。製品 Fail にしない |
| `observability_unsupported` | real-time/file ETW の start/query/decode が環境上できない、event loss、artifact malformed | recreate しない。`Unsupported` |
| `harness_gate_defect` | gate satisfied なのに event correlation/malformed schema/実装誤りで誤判定した | harness defect として修正 |
| `gate_positive_start_busy` | gate satisfied 後に `PreviousInstances != 0` または guard-busy start failure | gate の soundness を再検証する blocking evidence。安易に retry しない |
| `start_failed` | gate satisfied 後、guard 以外の理由で StartDevice が失敗 | driver/device lane の失敗 evidence として分類。timeout と混同しない |
| `endpoint_recovery_incomplete` | start は成功したが endpoint surface が bounded horizon 内に復旧しない | recovery leg `NotRun` または investigating evidence。製品 latency Fail にしない |
| `capture_reopen_unsupported` | capture endpoint/input feed が存在しないなど測定不能 | 現行どおり `Unsupported` |

## 8. implementation slice 計画（この slice では実装しない）

### 8.1 変更候補ファイル

primary change:

- `tools/virtual-audio-driver/Invoke-FaultCases.ps1`
  - removal wait の strong predicate を event 832 中心から lifecycle ETW composite へ置き換える
  - gate artifact schema を v2 化し、E1/E2 の event payload、FDO 相関、order、decode/source mode、event loss、timeout を記録する
  - recreate decision を fail-closed にする
  - real-time consumer unsupported 時の deferred decode fallback を実装する

supporting evidence/docs:

- `evidence/rf1118/<implementation-validation>/`（次 slice で追加）
  - synthetic event selftest result
  - EXT-L3 run summary
  - gate artifact sample
- `docs/designs/issue-1118-removal-quiescence.md`（必要時に status/結果を追記）

変更しないもの:

- `drivers/rvf-virtual-audio/` production semantic
- `CSaveData` / singleton / WMI probe semantics
- workflow YAML
- docs index

### 8.2 implementation 上の注意

- real-time consumer は `logman -rt` / `tracerpt -rt` を使う候補だが、コマンドライン形式と CSV field stability は implementation slice で最小 selftest により確認する。未確認の CLI 挙動を前提実装しない。
- TraceLogging custom event の `Event` field と RenderingInfo task name は posthoc decode で確認済みである。real-time CSV で同等に識別できることを確認する。
- consumer crash や partial line を quiescence とみなさない。
- gate artifact には raw event ではなく normalized fact（event name、UTC、QPC、FDO、minor、status、remaining instances）と raw artifact path を残す。
- removal wait timeout 内に weak terminal だけが揃った場合は `quiescence_timeout` であり、recreate はしない。

### 8.3 検証手順

1. PowerShell parser validation: `Invoke-FaultCases.ps1` の parse error が 0。
2. Harness-only synthetic selftest:
   - positive ordered sequence（E1 → E2、same FDO、status success）
   - missing guard release
   - missing remove dispatch
   - wrong order
   - different FDO
   - non-success status
   - malformed/partial CSV line
   - real-time unsupported → deferred decode path
   - neither path available → `observability_unsupported` / no recreate
3. 文書・script lint に応じた lightweight validation: `mise exec -- prek run`。必要なら `mise run fmt-check`。
4. EXT-L3 validation: `virtual-audio-driver-probe.yml` manual dispatch on Windows 2025。
   - gate satisfied までの event sequence が artifact に記録されること
   - recreate が guard release / remove dispatch completion 後に開始されること
   - `ROOT\MEDIA\0001` start が `STATUS_DEVICE_BUSY` で失敗しないこと
   - endpoint surface re-enumeration と capture reopen が測定可能な範囲で実行されること

### 8.4 EXT-L3 budget

最大 2 回の manual dispatch を budget とする。

- 1 回目: real-time primary path の validation
- 2 回目: harness implementation defect を修正した場合、または deferred decode fallback の representative validation が必要な場合だけ

製品側の失敗、observability unsupported、flake が未分類のまま再実行はしない。再実行する場合は前回失敗の分類と修正/切り分け根拠を evidence に残す。

## 9. 決定

- 推奨設計: **lifecycle ETW composite gate + weak terminal**。event 832 は corroborating evidence に格下げする。
- fallback: **同じ predicate の lifecycle-only deferred decode**。causal evidence のない heuristic fallback は採用しない。
- driver 側 explicit quiescence signal は、overlap recreation が製品要求になる、multi-instance/coexistence が必要になる、または composite gate の soundness が実証で崩れた場合に限り再評価する。
- overlap recreation 自体は未決定の製品判断として分離し、この設計は harness の fault-case recovery observation を安全にするための境界である。

## 10. Open questions

- `E2 after E1` の順序が、負荷や Windows version の違いでも常に観測されるか。観測されない場合は gate を弱めず、driver/PortCls teardown contract を再分析する。
- `CSaveData` static device object と stream/work item lifetime を、remove dispatch completion だけで十分に封じ込められているか。今後 blocker が顕在化した場合は explicit accounting / explicit signal が必要になる。
- endpoint surface re-enumeration に製品 latency contract を置くか。置くまでは bounded harness horizon の timeout を製品 Pass/Fail にしない。
- overlap recreation を製品要求にするか。要求にする場合は generation identity、endpoint identity、coexistence blocker を別設計で扱う。

## 11. removal positive-path implementation evidence（2026-12-04）

post-measurement handle-release phase を追加した implementation slice の結果は `docs/impl/exp/rf1118-removal-positive-path.md` と `evidence/rf1118/removal-positive-path/` に記録した。run `47374667605` では、observed file と invalidation observation の後、lifecycle gate wait の前に AudioEndpointBuilder / Audiosrv を restart し、same-FDO E1/E2 positive sequence、recreate、endpoint surface recovery、capture reopen を得た。

この結果は composite gate design を弱める理由にはならない。service restart は causal evidence ではなく、recreate を許可した事实は引き続き weak terminal と lifecycle ETW sequence だけである。また、initial query removal が `audiodg.exe` に veto された後、service restart 中に successful removal round が始まった時間相関は residual OS audio-service handle hypothesis と整合するが、因果証明ではない。typed stream invalidation が surface しなかった gap と、pre-existing の `capture-overflow-drop-input` positive-oracle failure は product recovery contract の承認とは別に残る。
