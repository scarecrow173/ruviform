# rf#1186 positive xrun injection — non-notification allocation 第一境界と正式 Unsupported 分類

- 対象 Issue: https://github.com/scarecrow173/ruviform/issues/1186
- branch: `fix/1186-xrun-positive-injection`
- base `origin/main`: `cdabcbfd`（`docs: index rf1118 removal positive path records (#1190)`）
- 対象 branch head SHA（EXT-L3 対象 SHA）: `9c9860f28c66af0930035c3f421607c2116d3731`
- OS/Arch: Windows 2025 x64（EXT-L3 runner）/ ローカル検証 Windows x64
- 実行日: 2026-12-05
- Worker: Orca dispatched worker（task_586a50f959fd / dispatch ctx_b68d9be3f626）
- 参照 artifact: 既存 run [47300558606](https://github.com/scarecrow173/ruviform/actions/runs/47300558606) @ `2962787998372d21ca4d7eadf8cae8f5cb6e27a6`（artifact `virtual-audio-driver-probe-windows-2025-attempt-1` id `15823748458`）、fresh EXT-L3 run は §4

## 1. AC1 — 第一境界の判定（artifact × 現行コード照合）

結論: **第一境界は virtual driver の notification-completion suppression 経路ではなく、その上流の stream allocation mode 決定点にある。shared-mode capture は audio engine が non-notification で `AllocateAudioBuffer` を呼ぶため notification interval が 0 となり、positive injection の suppression 機構が一度も発火しない。これは client 側 flag や driver 実装の欠陥ではなく、NN2/NN3 で確定済みの公開契約上の限界である。**

### 1.1 virtual driver

| 種別 | 内容 |
| --- | --- |
| artifact fact（run 47300558606 positive case json） | `target_allocation.allocation_path_name=allocate-audio-buffer-non-notification`、`notification_count=0`、`notification_interval_ms=0`、`status=0x00000000`、requested/actual size=12288。`notification_registration_events=[]`（notification event 登録ゼロ）。`target_timer_state_events` に arm がなく interval 0。`target_progression_events` は 24 件全て `reason_name=polling-position` または `run-transition` で、`completion_index=0`・`packet_counter_low16=0` のまま linear/presentation/write position のみ進行（1920→3840→…）。suppression-entry/exit イベント 0 件。zero-range derivation は `scenario-not-content-gap-or-disabled`（positive scenario では zero-fill を派生しない正常動作） |
| コード fact（現行 SHA `9c9860f2`） | suppression 判定は `TimerNotifyRT`（`drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp:2724`）内にのみ存在し、`bufferCompleted` かつ `KSSTATE_RUN` のときだけ completion index を進め `m_ulXrunStartPacket..+PacketCount` 範囲で `suppressNotification=TRUE` にし、`KeSetEvent` を抑止する（同 2783-2789, 2889-2891 行付近）。timer は `m_ulNotificationIntervalMs > 0` のときだけ arm され、0 なら `RVF_XRUN_TIMER_ACTION_SKIPPED_ZERO_INTERVAL`（同 2207-2225 行付近）。notification interval は `AllocateBufferWithNotification` 経路でのみ `ulBufferDurationMs / NotificationCount` から設定される（同 1185 行付近）。non-notification `AllocateAudioBuffer`（同 1430 行）は notification interval・event 登録を行わない |
| 推論 | non-notification allocation では notification interval=0 → notification timer は一度も arm されない → `TimerNotifyRT` の suppression ブロックは実行されない → completion index/packet counter は進まず suppression-entry に到達しない。driver の suppression 実装自体は contract どおり notification-capable stream でのみ成立する設計であり、ここで false になるのは suppression ロジックより前の **allocation mode** が第一境界 |
| 未解決 | なし（この境界については artifact とコードが完全に一致する） |
| 責務所有者 | allocation mode の決定は kernel streaming / audio engine 側の公開契約（driver が変更不能）。suppression 実装の責務は driver だが、non-notification stream で suppression を偽造することは contract 違反（疑似修正禁止事項に該当） |

### 1.2 fault harness / controller（`tools/virtual-audio-driver/Invoke-XrunCases.ps1`）

| 種別 | 内容 |
| --- | --- |
| artifact fact | positive case は `injection.applied=true`・`cleanup=cleared`・`reload_boundary=stream-open` で registry scenario は正しく適用・回復された。`trigger_status=blocked-by-non-notification-allocation` は driver trace 実測（non-notification allocation 1 件・interval 0・skipped-zero-interval・completion/packet 進行なし）と一致し、導出ロジックは正しい。しかし case verdict は `Fail`（`positive-oracle-not-met:...`）だった |
| コード fact | 変更前の controller は raw harness result をそのまま final verdict に通し、`Unsupported` は schema 語彙（`Test-XrunFinalSchema`、line 826）と result 語彙チェック（line 1188）には存在したが、発生させる経路がなかった。trigger 導出 `Get-XrunTriggerStatus`（line 851-873）は正しく blocked を識別できていた |
| 推論 | 計測・registry 制御・trigger 導出は正確で、欠けていたのは「公開契約上成立しない case を Fail と Unsupported に分類するポリシー」だけだった。setup failure と oracle failure の混同はなく、oracle 失敗の原因が contract 限界か製品欠陥かの分類が不足していた。本 slice で修正した境界 |
| 未解決 | なし |
| 責務所有者 | `tools/virtual-audio-driver`（test/supporting harness）— lease 内で修正済み |

### 1.3 WASAPI adapter（lease 外 read-only: `crates/ruviform-audio-device/src/wasapi_input.rs`）

| 種別 | 内容 |
| --- | --- |
| artifact fact | adapter 観測は typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0・max_forward_gap_frames=0・sample_gap_detected=false・stream_invalidated=0・backend_errors=0、input_callbacks=299・output_callbacks=302・max_callback_stall_ms=20。stream は健全に動いていたが typed signal は何も surface しなかった |
| コード fact | adapter は shared-mode capture を `AUDCLNT_SHAREMODE_SHARED` + `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` で Initialize している（`wasapi_input.rs:1361-1362`）。**それでも driver 側では non-notification allocation が観測された** — これは NN2（shared-mode capture では client 側の event callback flag が kernel notification allocation を決定しない）の現行 SHA での直接的再確認である。position sequence → typed error への mapping（`PositionTracker::classify_and_reanchor`/`handle_packet`、forward gap → `DeviceError::Xrun`+`ClockDiscontinuity`）は proptest/unit test で検証済みで、`mise run test ruviform-audio-device` で全件 pass（lib 91 tests）。adapter 自体のコメント（`wasapi_input.rs:2362-2366`）も「shared-mode capture の実 overrun が forward device-position gap または `DATA_DISCONTINUITY` として surface するかは未検証」と記録している |
| 推論 | adapter は WASAPI surface が返した事実（連続 position・flag なし）を正確に報告しており、adapter-visible fact の落失はない。injection が発火しなかった以上、drop は存在せず、gap/discontinuity が観測されないのは正しい動作。NN3 も再確認: non-notification shared-mode capture では position-ring-timestamp correlation を壊さず missing frame/drop を表現できない |
| 未解決（残リスク） | production の自然な shared-mode capture overrun が forward device-position gap または `DATA_DISCONTINUITY` として surface するかは引き続き未検証。mapping 層は検証済みだが、OS がその信号を生成するかどうかは仮想 driver では確かめられない |
| 責務所有者 | adapter 欠陥なし。変更不要（lease 外・production semantic 非変更） |

### 1.4 test harness（`crates/ruviform-audio-device/tests/virtual_endpoint.rs` + lease 外 helper）

| 種別 | 内容 |
| --- | --- |
| artifact fact | raw harness は positive oracle 定義どおり `Fail` + 欠損 signal の詳細列挙を emit し、observation schema `rf1009-xrun-observation/v1` は intact。counters も欠損なく記録されている |
| コード fact | positive oracle は typed xrun / clock discontinuity / forward frame-position gap の少なくとも 1 つを要求する。これは製品契約の oracle であり弱化してはならない。harness は driver 側 allocation contract を知らないが、それは正しい分離 — 契約知識による分類は controller の責務 |
| 推論 | test harness に欠陥はなく、typed signal counter の落失も NotRun/Fail/Unsupported の混同もない。変更不要 |
| 未解決 | なし |
| 責務所有者 | 変更なし（`virtual_endpoint.rs` 非変更） |

## 2. AC2 — 結論: 正式 Unsupported（contract 維持 fix は存在しない）

### 2.1 判定

positive `capture-overflow-drop-input` は **正式 Unsupported**（fail-closed な根拠付き技術的非対応。Pass ではない）。理由:

1. **NN2 の現行再確認**: adapter は `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` 付きで Initialize しているにもかかわらず（`wasapi_input.rs:1361-1362`、SHA `9c9860f2`）、fresh artifact では `allocate-audio-buffer-non-notification`・notification_count=0 が観測された。shared-mode capture で client 側 flag は kernel notification allocation を決定しない。
2. **NN3 の現行再確認**: positive oracle が要求する typed signal（xrun/discontinuity/forward gap）を adapter へ届けるには、driver が position 進行・ring buffer 内容・timestamp の相関を壊さずに「欠損」を表現する必要がある。non-notification shared-mode capture では OS engine が polling position で進行を所有し、driver が欠損を偽造する契約上の手段はない。position stall/jump/duplicate を overrun と偽る修正は contract 違反の疑似修正として明示禁止されている。
3. **rf#1009 Option 3（ユーザー決裁済み）** と一致: positive overflow の正式 Unsupported 再分類 + mapping 層 property 検証強化 + AC 解釈変更記録。本 slice はその決裁を現行コードと fresh artifact で再確認した上で、harness 側の verdict 分類を実装した。

### 2.2 実装（tools/ test harness のみ。production semantic 非変更）

`tools/virtual-audio-driver/Invoke-XrunCases.ps1` に `Resolve-XrunPositiveFinalVerdict` を追加した。controller は final case JSON 生成前に、以下の **全て** が成立する場合に限り positive case を `Fail` から `Unsupported` へ再分類する:

- case が `capture-overflow-drop-input` で raw result が `Fail`
- `trigger_status=blocked-by-non-notification-allocation`（driver trace 実測に基づく導出。unverified や suppression-observed では再分類しない）
- detail が `positive-oracle-not-met*`（oracle 未達が唯一の失敗理由。harness-nonzero-exit 等の混入時は再分類しない）
- oracle counters が typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0・max_forward_gap_frames=0
- stream_invalidated=0・backend_errors=0（error 混在は製品疑いとして Fail のまま）
- input_callbacks>0・output_callbacks>0（stream 不通の setup 失敗と区別）

再分類後の detail は `unsupported-positive-overflow-non-notification-allocation;original=<raw detail>` で、**raw oracle counters・trigger_status・driver diagnostic summary は artifact から消えない**。suppression が観測された場合（notification-capable stream が将来現れた場合）や typed signal が 1 つでも検出された場合は従来どおり Pass/Fail 判定が残り、Unsupported へのすり替えは起きない。negative case・NotRun ケースは一切再分類しない。`Unsupported` は Pass に繰り上げず、stage verdict の `ok` は lane の実行健全性を示すだけで case verdict とは区別する。

ValidateOnly 静的検証に `positive-unsupported-reclassification` チェック（再分類成立 + negative untouched + signal 検出時/ backend error 時/ callback ゼロ時/ suppression-observed 時/ unverified trigger 時/ detail 不一致時は非再分類 + Pass 非変更）と Unsupported result の schema 適合チェックを追加した。

### 2.3 代替観測（positive end-to-end evidence には昇格しない）

- negative control `capture-content-gap-input-negative` Pass — zero-fill が sample gap として観測され typed false positive がないこと。
- bounded stall `xrun_probe` Pass — consumer pacing ではなく callback stall 後に in_xruns=1・forward_gaps=1 が観測される既存経路。
- allocation/trigger diagnostic — non-notification allocation・timer skip・polling progression の driver trace fact。
- adapter mapping 層の proptest/unit 検証 — forward gap → typed xrun/clock discontinuity の変換は `mise run test ruviform-audio-device` で検証済み（position_tracker / handle_packet 系 21 test 含む lib 91 tests pass）。

これらは positive `capture-overflow-drop-input` の end-to-end 再現を代替しない。positive oracle の製品契約は弱化していない。

### 2.4 残リスク

- production の自然な shared-mode capture overrun が forward device-position gap または `DATA_DISCONTINUITY` として surface するかは未検証のまま（adapter コメント `wasapi_input.rs:2362-2366` と同じ認識）。mapping 層が正しくても OS が信号を生成しなければ typed xrun は surface しない。
- exclusive-mode capture を製品機能として採用するかは独立の製品判断であり、本 slice では扱わない。

## 3. 診断用 artifact 抜粋（run 47300558606 positive case）

| 項目 | 実測値 |
| --- | --- |
| allocation_path | `allocate-audio-buffer-non-notification`（notification_count=0, interval=0ms, status=0x0, size 12288/12288） |
| notification registration | 0 件 |
| timer | zero-interval のため arm なし（`notifications_per_buffer=0`） |
| progression | 24 件全て polling-position/run-transition、completion_index=0・packet_counter_low16=0 で linear position は 1920 刻みに進行 |
| suppression | entry/exit とも 0 件 |
| zero-range derivation | `scenario-not-content-gap-or-disabled`（positive で zero-fill を派生しない正常動作） |
| trigger_status | `blocked-by-non-notification-allocation` |
| oracle | typed=0/discontinuity=0/forward_gap=0/max_gap=0/sample_gap=false、invalidated=0/backend_errors=0、callbacks in=299/out=302 |

## 4. fresh EXT-L3 run（Required targeted manual lane）

| 項目 | 値 |
| --- | --- |
| 対象 SHA | `9c9860f28c66af0930035c3f421607c2116d3731`（branch head。run の headSha と artifact 内 `run.sha` が一致することを確認） |
| run | [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202) attempt 1、`workflow_dispatch`（`gh workflow run virtual-audio-driver-probe.yml --ref fix/1186-xrun-positive-injection` で 1 本起動、同時実行なし、rerun なし） |
| workflow conclusion | `success`（2026-12-05T00:27Z 開始、約 13 分。**workflow job conclusion と case verdict は区別する**） |
| artifact | `virtual-audio-driver-probe-windows-2025-attempt-1` id `15904860223`（`gh run download 47454491202` で取得・展開して照合） |
| OS/Arch | windows-2025 x64、test-signed `RvfVirtualAudio` |
| SHA 一致の範囲 | run は commit `9c9860f2`（`Invoke-XrunCases.ps1` 変更のみを含む）で実走した。本 evidence と `evidence/rf251-audio-input/report.md` の記録 commit は run 完了後に追加されるため branch head は進むが、`git diff 9c9860f2..<evidence commit> -- drivers tools crates .github mise.toml Cargo.toml Cargo.lock` はゼロであり、測定対象（driver/tools/test/workflow）は run SHA と同一。code 変更を含む追加 commit は dispatch 後に行っていない |

### 4.1 stage verdict（`vaudio-probe-windows-2025.json`）

全 stage `ok`: env-build-surface / driver-build / catalog-create / cert-create / store-register / sign / sign-verify / pnputil-add-driver / enum-verify / devnode-create / endpoint-probe（pair_count=1）/ midi-endpoint-probe / stream-roundtrip（test_exit=0）/ midi-loopback / os-endpoint-wiring（baseline/audio/midi 全 pass）/ native-wasapi-scheduling-probe / cpal-wasapi-scheduling-probe / os-endpoint-midi-e2e / xrun-cases / fault-cases / cleanup（`primitive_status=ok`、leftovers=0、errors=0、driver package と test certificate 除去）。

### 4.2 `capture-overflow-drop-input`（positive）

| 項目 | 実測値 |
| --- | --- |
| case verdict | **Unsupported** — detail=`unsupported-positive-overflow-non-notification-allocation;original=positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero` |
| injection | applied=true、cleanup=`cleared`、scenario `capture-overflow-drop`、authoritative_unit=`notification-completion` |
| trigger_status | `blocked-by-non-notification-allocation` |
| oracle（raw counter は消えていない） | typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0・max_forward_gap_frames=0・sample_gap_detected=false・stream_invalidated=0・backend_errors=0・input_callbacks=299・output_callbacks=302・max_callback_stall_ms=20 |
| driver diagnostic | allocation=`allocate-audio-buffer-non-notification`（notification_count=0・interval=0ms・status=0x0）・decode_status=decoded・progression 24 件全て polling-position/run-transition で completion_index=0 のみ・suppression event なし・zero-range derivation=`scenario-not-content-gap-or-disabled` |

run 47300558606 と同一の allocation/trigger 実測で、verdict だけが契約どおり Unsupported へ分類された。これは AC2 の正式 Unsupported 確定の fresh 実測根拠である。

### 4.3 `capture-content-gap-input-negative`（negative）

| 項目 | 実測値 |
| --- | --- |
| case verdict | **Pass** — detail=`sample-gap-without-typed-xrun-or-discontinuity` |
| trigger_status | `driver-zero-fill-observed` |
| oracle | sample_gap_detected=true・typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0（false positive なし）・stream_invalidated=0・backend_errors=0・input_callbacks=299・output_callbacks=303 |

### 4.4 artifact 参照方法

`gh run download 47454491202` → `virtual-audio-driver-probe-windows-2025-attempt-1/xrun-cases-windows-2025/rf1009-xrun-case-<case>-windows-2025.json`（schema `rf1009-xrun-case/v1`）、`fault-cases-results-windows-2025.json`（schema `rf1002-fault-case/v1`）、stage record は `vaudio-probe-windows-2025.json`。

## 5. negative injection / xrun_probe 非退行

fresh run 47454491202 で非退行を確認した。

| case | fresh run 47454491202 | 旧 run 47300558606 | 判定 |
| --- | --- | --- | --- |
| `capture-content-gap-input-negative` | **Pass** — sample_gap_detected=true、typed/discontinuity/forward gap 全て 0（false positive なし）、detail=`sample-gap-without-typed-xrun-or-discontinuity` | Pass（同 detail、in=300/out=303） | 非退行 |
| `xrun_probe` | **Pass** — stall_ms=900・in_xruns=1・pre_stall_xruns=0・out_xruns=0・discontinuities=2・forward_gaps=1・max_gap_frames=42624・invalidated=0・errors=3・in_callbacks=211・out_callbacks=302、detail=`capture-xrun-observed-after-stall` | Pass（in_xruns=1・forward_gaps=1・同 detail） | 非退行 |
| `permission_denial_audio` | Pass — detail=`os-consent-deny-mapped-exactly-and-allow-restored` | Pass（同 detail） | 非退行 |

controller の変更は positive case の verdict 分類のみに作用し、negative case と `xrun_probe` の測定経路には触れていない。退行は観測されなかった。endpoint round-trip（stream-roundtrip test_exit=0、os-endpoint-wiring baseline/audio/midi pass）と cleanup（leftovers=0）も退行なし。

## 6. production driver semantic

**非変更。** 変更は `tools/virtual-audio-driver/Invoke-XrunCases.ps1`（test/supporting harness）のみ。`drivers/rvf-virtual-audio/`・`crates/ruviform-audio-device/src/`・`crates/ruviform-audio-test/` には一切触れていない。driver の allocation/notification/position/ring/timestamp/loopback/ETW 観測・install/sign/cleanup の production semantic は不変であり、rollback 考慮は不要。endpoint round-trip / cleanup への影響は fresh EXT-L3 run の stage verdict で確認する（§4）。

## 7. ローカル検証記録

| コマンド | OS | exit | verdict | 要点 |
| --- | --- | --- | --- | --- |
| `mise run fmt-check` | Windows x64 | 0 | Pass | `cargo fmt --all -- --check` 差分なし |
| `mise run check ruviform-audio-device` | Windows x64 | 0 | Pass | `cargo check --locked --all-targets` 成功 |
| `mise run lint ruviform-audio-device` | Windows x64 | 0 | Pass | clippy `-D warnings` 通過 |
| `mise run test ruviform-audio-device` | Windows x64 | 0 | Pass | lib 91 + mock_backend 4 + mock_input_backend 13 + doctest 6、全 pass。position_tracker/handle_packet mapping 検証を含む |
| `mise exec -- pwsh -NoProfile -File tools/virtual-audio-driver/Invoke-XrunCases.ps1 -Os windows-2025 -ValidateOnly` | Windows x64 | 0 | Pass（static validation のみ。runtime evidence ではない） | `validate-only: Pass`。新規 `positive-unsupported-reclassification` チェック pass、Unsupported result schema 適合 pass |
| `mise exec -- prek run --files tools/virtual-audio-driver/Invoke-XrunCases.ps1` | Windows x64 | 0 | Pass | trailing whitespace/end of file/private key 等 pass |
| `mise run lint-audio-real-input` | — | — | NotRun | `virtual_endpoint.rs` 非変更のため対象外（タスク spec の条件付き指定） |
| `mise run build-vaudio-driver` | — | — | NotRun | driver 非変更のため対象外（タスク spec の条件付き指定）。MSBuild/WDK 未装備環境でもある |

補足: ローカル検証は変更範囲（controller のみ）に比例したもの。統合検証は merge 後の対象 SHA の CI 証拠であり、本 evidence の EXT-L3 は AC が要求する targeted manual lane であり full CI ではない。

## 8. pstack Verification

- Runtime Verification: Pass。§7 の canonical mise lane（fmt-check / check / lint / test）と ValidateOnly 静的検証、prek を Windows x64 で実行し全て Pass。EXT-L3 run 47454491202（対象 SHA `9c9860f2`）を foreground watch で完了まで待ち、artifact を展開して case verdict / trigger_status / oracle counter / stage verdict を照合した（§4-5）。
- Formal Verification: NotRun。この slice の spec は formal verification を Required に含めず、proof target・依存・workflow の変更もない（controller PowerShell と evidence のみ）。
- 独立 session-subagent review: NotRun。worker 契約で sub-dispatch は禁止されており、調査・実装・検証は単独で実施した。bulk-read 補助は読解のみでコード判断には使っていない。
