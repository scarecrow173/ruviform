---
id: "SPEC-Rf1200ScheduledControl01"
type: "spec"
status: "proposed"
title: "rf#1200 scheduled control contract"
created: "2026-12-05"
updated: "2026-12-06"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1200"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1200"
  verified-by:
    - "docs/test-specs/rf1200-scheduled-control-contract.md"
  references:
    - "docs/designs/rf1200-scheduled-control-contract.md"
metadata:
  issue: 1200
---

# rf#1200 scheduled control contract

## 位置づけとスコープ

本書は、plugin bridge 経由の transport command / plan install / stamped plan install に対する scheduled control contract を定義する。目的は、consumer が観測 window から確定した absolute engine frame を callback-head-relative `due_frames` へ再解釈せずに upstream へ渡し、late、epoch mismatch、control batch atomicity、receipt correlation を Exact evidence として扱えるようにすることである。

対象は `ruviform-media-core` の transport scheduling contract と `ruviform-audio-plugin-bridge` の control/report envelope である。Synvelis 側 `WindowSchedule`、staging mirror、ledger/trace、Exact evidence runner、複数 node またがりの atomicity、GUI、実 OS device、実 plugin ABI の受入基盤は対象外である。

## 語彙

| 語彙 | 定義 |
| --- | --- |
| absolute due | `apply_at: EngineFrame` として表される適用時刻。`EngineFrame` は clock epoch と epoch 内 frame を持つ。 |
| callback-relative due | 既存 legacy API の `due_frames`。次回 callback head を基準にした相対 frame であり、scheduled contract の内部表現ではない。 |
| scheduled control item | transport command、plan install、stamped plan install のいずれかに absolute due と caller-supplied correlation token を付けた control item。 |
| control group | 複数の scheduled control item を caller enqueue 順に保持する bounded group。enqueue は all-or-nothing であり、1 つの control message として RT node へ渡る。 |
| late | scheduled item の drain 時点で `apply_at < callback_start` であること。`apply_at == callback_start` は late ではない。 |
| correlation token | caller が item ごとに採番する `ScheduleCorrelationToken`。receipt、late rejection、group rejection、vault/stamp failure、および単一 item に帰属できる fault に echo される。0 は bounded receipt の absence 表現用に reserved であり、caller token としては使えない。 |
| atomic enqueue | group の一部だけを control queue、scheduler pending、vault、stamp table、apply へ入れないこと。失敗時は group 全体が拒否される。 |
| Exact evidence | consumer が観測した receipt/rejection/fault から、要求した absolute frame と実際の結果を推測なしで対応付けられる証拠。 |

## public contract

1. scheduled control public API は command/install/stamped install について `apply_at: EngineFrame` と caller-supplied `ScheduleCorrelationToken` を受け取る。scheduled path は callback-head-relative `due_frames` を public contract に露出せず、内部で `apply_at` を `due_frames` へ再解釈しない。
2. `apply_at` の epoch は scheduler/node の current epoch と照合する。異なる epoch の frame 数値だけを見て apply しない。epoch mismatch は typed error または typed receipt/report として観測する。
3. drain 時点で `apply_at < callback_start` の scheduled item は apply せず typed late rejection とする。callback head への quantize、start frame への clamp、silent fallback は行わない。late rejection は transport state、live plan、event delivery、vault/stamp table を変化させない。
4. future の `apply_at` を持つ item は scheduler pending に保持され、その exact frame で apply される。同じ frame に複数 item がある場合は stable insertion に従い enqueue 順 FIFO を維持する。
5. command/install/stamped install を混在できる group は all-or-nothing enqueue である。accepted group は同一 callback で caller enqueue 順に scheduler へ drain される。`CTRL_DRAIN_MAX` は control message 数の bound であり、1 つの group 内 item 数の cap ではない。したがって drain cap は group を分割しない。
6. group item 数は bounded である。初版の public bound は `SCHEDULED_GROUP_MAX_ITEMS = 64` とし、超過は typed `TooLarge` で拒否する。scheduler pending budget、vault、stamp table、control queue が不足する場合も typed `Full` または個別 typed failure で拒否する。
7. `Full` / `TooLarge` / `VaultExceeded` / `FrameBaseMismatch` / `CapabilityStale` で partial enqueue、partial vault install、partial apply を残さない。enqueue 前に確定する失敗は何も queue へ入れず typed error を返す。RT drain で確定する失敗は typed report/receipt とし、group 全体を拒否する。
8. caller-supplied token は transport command receipt、install receipt、late rejection、vault/stamp failure に echo される。`CommandId` は内部観測と legacy 互換のために残るが、scheduled contract の correlation owner は caller tokenである。legacy item は token absence、scheduled item は token presence を持つ。単一 pending itemに帰属する `UnrepresentableBoundary` fault はその tokenを echoし、複数 item共有または non-attributable faultでは `None` とする。
9. report channel や scheduler receipt ledger の bounded loss が起きた場合は既存の overflow counter で観測できる。loss を成功や欠損なしと読み替えない。
10. group buffer、validation scratch、receipt/fault path は bounded/prepallocated であり、RT hot path は allocation-free・non-blocking である。RT path で `Vec` growth、heap free、lock、I/O、last `Arc` drop、unbounded scan を行わない。

## core / bridge / consumer の責務境界

- `ruviform-media-core` は absolute due scheduling、pending ordering、exact-frame apply、fail-closed late rejection、receipt/fault の生成を所有する。
- `ruviform-audio-plugin-bridge` は control envelope/group transport、frame-base 検査、vault/stamp integration、RT drain、group rejection report、report channel への転送を所有する。
- consumer は window-relative prediction を upstream へ渡す前に absolute frame + epoch へ確定する責務を持つ。ruviform は consumer の prediction を現在 cursor から再計算しない。
- consumer は late rejection を成功や近似適用ではなく Exact evidence として扱わなければならない。late rejection が返った item は適用されていない。

## compatibility contract

既存 `PluginNodeControl::request` / `install_plan` / `install_plan_stamped` は callback-relative `due_frames` API として残す。legacy API は従来どおり callback head で drain され、core scheduler の legacy pending は past due を callback start で apply する既存 semantic を維持する。scheduled API は additive であり、legacy API の削除や黙った意味変更は行わない。

legacy wrapper が内部で absolute frame を計算することは許容されるが、scheduled API の late semantics と legacy の past-pending semantics は型または内部 mode で区別する。

## failure taxonomy

少なくとも次の失敗を semantic レベルで区別する。単一の untyped string や boolean に畳み込まない。

| failure | 確定境界 | 期待される表現 |
| --- | --- | --- |
| `Full` | non-RT enqueue または RT scheduler staging | typed enqueue error または typed group rejection |
| `TooLarge` | non-RT group construction/enqueue | typed error |
| `InvalidEpoch` | RT drain/staging または epoch rebase 後 | typed group rejection または rejected receipt |
| `ApplyInPast` | RT drain/callback start | typed late rejection |
| `VaultExceeded` | RT drain | typed group rejection |
| `FrameBaseMismatch` | non-RT enqueue | typed error |
| `CapabilityStale` | RT drain | typed group rejection |
| stamp generation conflict | RT drain | `CapabilityStale` と区別した typed group rejection |
| plan generation identity conflict | RT drain | vault/group 内の異なる `Arc` reuse に対する `PlanGenerationConflict`。stamp namespace にも衝突する stamped item では `ParamStampConflict` を優先 |
| stamp table full | RT drain | scheduled groupでは vault容量不足が先に確定するため独立した到達可能経路はない。legacy stamped install pathでは `ParamStampOverflow` を保持する |

## 受入条件との対応

- absolute due と correlation token: public contract test が scheduled API から receipt までの token/frame 保存を示す。
- fail-closed late: core/bridge regression test が非適用と状態非変化を示す。
- exact future frame / same-frame FIFO: core regression test が frame と ordering を示す。
- atomic mixed group / drain cap non-split: bridge regression testが FIFO drain と `CTRL_DRAIN_MAX + 1` 以上の同一 callback 処理を示す。
- failure taxonomy: table-driven regression testが partial state 無しを示す。
- token echo: mixed accepted/rejected sequence testが ledger 順 correlation を示す。
- RT contract: rustdoc と `rt_` no-alloc testが測定窓内の drain/apply/receipt production を示す。
- compatibility: 既存 test に加え、legacy past-pending semantic の明示 testを維持する。
