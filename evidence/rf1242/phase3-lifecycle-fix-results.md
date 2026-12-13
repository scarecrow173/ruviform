# RF#1316 C3.3 editor-keydown-hang starvation — two-domain split + activation/teardown race 修正 slice 実測結果

- 実施日: 2026-12-13
- 実行者: Orca Worker（round 1: task_3dbb17bcb733 / dispatch ctx_907204a42363、round 2: task_c46618ce69e9 / dispatch ctx_83cd1eb124fd、round 3: task_4cf5c9521d7c / dispatch ctx_543ee6a19ee9、round 4: task_abab05ef3ebc / dispatch ctx_039c7926e78e、round 5/6: task_64ca17fa1078 / dispatch ctx_1b3ec4095b37、round 7: task_f57e0908c166 / dispatch ctx_7a0ba964b581、round 8: task_3b83d35c54f6 / dispatch ctx_5dd340b7fc49 — judge reject round 1/2/3/4/5/6/7 対応）
- directive: Issue #1316。PR #1318 で Judge が指摘した async GUI marshal の soundness hole を、Coordinator 承認の option A（control/audio two-domain split）で根本原因から再設計し、round 2 で新たに指摘された activation/teardown race、round 3 で指摘された deferred-teardown ordering hole と VST3 rollback 失敗 path、round 4 で指摘された cross-face drop-order 不変条件と残存する soundness hole、round 5 で指摘された VST3 persistent-decline の defined leak 化・deferred `DestroyInstance` reply・shutdown quiescence・per-instance transaction serialization・deterministic test barrier・UI-thread death fail-closed を owning layer で修正する。oracle（`ruviform-plugin-dock-test`）は正しい計測として一切変更しない
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080）、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c3-lifecycle`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-split-run{1..6}.jsonl`（round 1 two-domain split、全 6 run）+ `evidence/rf1242/phase3-lifecycle-race-run{1..6}.jsonl`（round 2→4 activation/teardown race fix + deferred-teardown ordering gate + VST3 rollback fix + cross-face drop-order invariant + full-quiescence gate、round 5/6 で VST3 persistent-decline real-retention + deferred destroy reply + shutdown quiescence + per-instance serialization + UI-death fail-closed を追加、round 7 で RetireControl completion ack（`retire_id` token）+ serialization 全 instance-scoped command 拡大 + shutdown flush-before-join + UI-thread panic death 検出 + destroy-cancels-queue wire contract 文書化 を追加、round 8 で exit/death path の unacked-retire destroy `Ok` 廃止（`RetireOutcome` 3-state + `Err(Ipc)`）+ retire send-failure の teardown-unachievable 正しい分類 + exit-path error semantics の wire contract 明記 を追加し、race-run は round 8 head で再採取）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。oracle/test 側は無変更）
- 判定集計: 両 slice の 6+6 run 全てで **C3.1/C3.2/C3.4 Pass、C3.3 `class=continued` → verdict Pass**。host error は全 window・全 run で 0
- 先行 slice との関係: round 1 slice は judge round 1 で棄却された単一 `ErasedPlugin` async marshal（`DeferredGui`/`pending_gui`/`SendPluginPtr`、reader thread `rvf-l1-stdin` は踏襲）を、soundness を満たす two-domain face split に置き換えた。round 2 slice はその上で、deferred completion path の activation/teardown race を修正。round 3 slice は deferred teardown が「任意の control reply」で発火する ordering hole を lifecycle-quiescence gate で閉じ、VST3 rollback 失敗 path を phase 保持で閉じた。round 4 slice は judge が明示した所有権不変条件「audio face の teardown/hand-back が control retirement の UI thread 可視化より先に完了する」を構造的に実装し、残存する cross-face drop-order race・VST3 persistent-decline・wrong-thread drop・zombie pipelined op を全て owning layer で閉じた。round 5/6 slice は judge round 5 の 6 findings — VST3 persistent-decline の真の retention 化と descent 停止、`DestroyInstance` reply の teardown 完了までの defer、shutdown/`normalize_all` の quiescence 参加、per-instance transaction serialization（coordinator override で round 4 の pipelining 維持判断を覆す）、deterministic gate barrier、UI-thread death の fail-closed 収束 — を全て owning layer で閉じた。round 7 slice は judge round 6 の 5 findings — `RetireControl` completion ack（destroy reply が UI-side teardown を待つ、`retire_id` token で stale-ack 安全）、serialization の全 instance-scoped command への拡大（`StartProcessing`/`StopProcessing`/sequencing-sensitive reads が held queue を迂回しない）、shutdown reply の unbounded join 前 flush、UI-thread panic death の検出、destroy-cancels-queue の wire contract 文書化 — を全て owning layer で閉じた最終形。round 8 slice は judge round 7 の 2 blockers + 3 test fixes — exit/death path で unacked retire が destroy `Ok` を産み得た contract 違反（`normalize_all` の無条件 `Ok` drain + `pending_destroy_seqs`）を `RetireOutcome` 3-state（`Complete`/`Queued`/`Undeliverable`）と defined `Err(Ipc)` で閉じ、retire send-failure を「teardown 済み」でなく「teardown 達成不能」と正しく分類し、wire contract に exit-path error semantics を明記した。棄却版の機構詳細は本書では扱わない

## Judge 指摘と根本原因

round 1 の棄却理由は async GUI marshal の 2 つの soundness hole:

1. **`ErasedPlugin`/adapter が Send も process-vs-editor の thread-safe access も確立していない** — GUI verb を UI thread に marshal する一方、audio plane（`process_host`/`BlockIn`）が command thread で同じ `&mut ErasedPlugin` を触る。VST3 bridge は `Rc<RefCell>` を単一スレッド契約のまま跨いでおり、`&mut` の aliasing と `Rc` の非 `Send`/`Sync` が unsound
2. **`DestroyInstance` が in-flight `OpenGui` の raw pointer 使用中に instance を drop/normalize し得る** — `gui_handle` が deferred reply まで未設定のため teardown gating が効かない

## 修正内容（production、two-domain split）

plugin instance を **control face**（editor/state/params/init/capture/GUI — `ErasedControlPlugin: Send`）と **audio face**（`prepare_audio`/`process_host`/audio lifecycle/`drain_output_reports` — `ErasedAudioPlugin`、command thread resident、`!Send` 可）に分割し、両者の共有状態は `Arc<Mutex>`/`Arc<OnceLock>`/`Arc<Atomic>` cell のみ経由に限定した。`&mut` は各 face につき単一 thread でしか生きないため、process-vs-editor の `&mut` aliasing は構造的に消える。

- **plugin-core**: `ErasedControlPlugin`（`Send`）/`ErasedAudioPlugin`/`PluginInstanceFaces`/`FacesPlugin`/`erase_faces` + mock 向け `ControlFaceFromSendErased`/`AudioFaceFromErased` adapter を追加
- **Runner（`ruviform-plugin-export`）**: `InstanceEntry` を `control: Option<Box<dyn ErasedControlPlugin>>` + `audio: Box<dyn ErasedAudioPlugin>` に分割。全 control verb（GUI + 非 GUI control command）を UI thread に非同期 marshal（`DeferredControl`/`pending_control`/`LoopMsg::ControlReply`）。command thread は control face の `Box` を opaque storage として扱い、**`control_ptr`（create 時に一度だけ捕捉した `*mut`）を copy するだけで `&mut`/`&` を再形成しない** — in-flight marshal が UI thread に `&mut` を保持していても command-side reference が alias しない exclusivity を構造的に保証。teardown は `RetireControl` を UI FIFO に積み、全 in-flight marshal drain 後に face を drop（wedged marshal は defined leak、親の `command_timeout`→kill が収束）。reader thread `rvf-l1-stdin` + event loop + async marshal の骨格は維持
- **CLAP adapter**: `ClapControlPlugin`/`ClapAudioPlugin` face 分割。`!Send` の `PluginInstance` は thread-local `CLAP_INSTANCES` store に閉じ込め（control face の所有 thread = UI thread で born/use/drop）、`PluginAudioProcessor` は `prepare_audio` で command thread へ handoff
- **VST3 adapter**: `Vst3ControlPlugin`/`Vst3AudioPlugin` face 分割。COM object は `Send+Sync`/`&self` のため `Vst3Shared`（`Arc`、`Mutex<Vst3Objects>` + `AtomicU8 phase` + `Mutex<Vec<ParamId>>` + `Arc<LibraryInner>`）経由で共有、audio face は `prepare_audio` で `processor`/`component` clone を local に取り RT path を lock-free に。`Rc<RefCell>` notice cell は `Arc<Mutex>` 化、`*mut f32` scratch は audio face へ、`shared` field は drop order のため最後に配置（DLL unmap 後の COM release による teardown AV を解消）
- **Mock factories**: `Gain`/`Panic`/`Underwrite`/`Gui` の `create_faces` 実装（`PanicFactory` は `RUVIFORM_PANIC_CREATE` gate を `create_faces` にも移植）。round 2 で `LifecycleFactory`（`dev.ruviform.mock.lifecycle`）を追加 — control/audio 両 face trait を直接実装し、hook tag を file log に append、`RUVIFORM_LIFECYCLE_DELAY_MS` で marshaled `prepare_control`/`deactivate_control` を sleep させて in-flight window を決定的に広げる

## round 2 — activation/teardown race（deferred completion path）

round 1 の aliasing hole は解消済みと確認されたが、deferred completion path に新たな fatal race が見つかった:

1. **`prep_activate`/`prep_deactivate` は lifecycle を commit しない**（validate のみ）。commit と audio half（`prepare_audio`/`deactivate_audio`）は deferred `ControlReply` が `finish_control` で走る時点で初めて実行される。その window に `DestroyInstance` が処理されると、teardown は *pre-transaction* lifecycle（`Initialized`）を読み、entry を remove して `pending_control` を purge → 遅れて届く completion は drop され、activation の teardown が一切走らない
2. **CLAP 帰結**: `prepare_control` が instance を activate し stopped processor を `shared.activation` に stage。race では `prepare_audio` が consume せず、control retirement は deactivation 不要と判断、`ClapControlPlugin::drop` は `deactivation` のみ見て `activation` を見ない → clack の「instance drop 時に processor handle が outstanding だと leak」契約違反
3. **VST3 帰結**: `prepare_control` は `setActive(1)` するが phase は `Initialized` のまま（`Activated` への遷移は `prepare_audio` のみ）。destroy race 後 `Drop` は phase==Initialized で `setActive(0)` を skip するが `terminate` は呼ぶ → live activated component の lifecycle descent 違反

### round 2 修正内容（owning layer、3 層）

- **Runner（`ruviform-plugin-export`）**: `InstanceEntry::destroy_pending` flag を追加。`destroy_instance` は `Activate`/`Deactivate` transaction が in-flight（`pending_lifecycle_transaction` が `pending_control` の `PendingOp::Activate|Deactivate` を検出）のとき teardown を defer — entry に flag を立てて即 `Ok` を返し、`control_reply` が transaction commit（または fail-closed）後に `teardown_instance` を実行。これで destroy は post-transaction lifecycle（`Activated`/`Initialized`）から降下し、in-flight activation を leak しない。`destroy_pending` 中は新規 command（instance command・GUI verb・`BlockIn`）を `InvalidHandle` で reject — handle は host に対し既に dead
- **VST3 adapter**: `Phase` に `Activating`(2) を `Initialized`(1) と `Activated`(3) の間に追加。`prepare_control` は `setActive(1)` 成功後に `Activating` を記録、`prepare_audio` は `Activating` を要求（`Initialized` では reject）し成功で `Activated` へ、`setupProcessing` 失敗時は `setActive(0)` rollback + `Initialized` 復帰（phase を実状態に追従させ `Drop` の二重 descent を防止）。`Drop` の `setActive(0)` guard を `phase >= Activated` → `phase >= Activating` に拡大 — `Activating` で drop されても live activated component に `setActive(0)` descent を行う
- **CLAP adapter**: `ClapShared::take_stopped_processor` を追加 — `deactivation` cell を優先 drain し、空なら未 consume の `activation` hand-off（`prepare_control` が mint した `PluginAudioProcessor::Stopped`）を `into_stopped()` で回収。`deactivate_control` と `ClapControlPlugin::drop` の両方がこれを使うため、audio half が走らなかった mid-`Activate` retire でも `instance.deactivate(stopped)` に handle が必ず届き leak しない

### round 2 fail-safe の二重化

`destroy_pending`（Runner）は live process での `DestroyInstance`-during-transaction を「commit 後に post-transaction state から降下」させる主経路。`Phase::Activating`/`take_stopped_processor`（adapter）は **あらゆる** mid-activation drop — `normalize_all`（Shutdown/EOF）が in-flight transaction 中に entry を即 teardown する経路を含む — で face `Drop` 自身が必須 descent（`setActive(0)`/`instance.deactivate`）を行うことを保証する backstop。judge の要求した「transaction-aware lifecycle」+「activation-in-flight を表現できる phase/lifecycle で Drop/retire が必須 descent を skip しない」の両 prong を満たす。

## round 3 — deferred-teardown ordering hole + VST3 rollback 失敗 path

round 2 の deferral は「`Activate`/`Deactivate` が pending のとき `DestroyInstance` を defer」までを実装したが、teardown の **発火条件**に fatal な ordering hole が残っていた:

1. **`control_reply` が ANY control reply で deferred teardown を発火する** — `dispatch_control` は marshal を `pending_control` に即記録するため、同一 instance に複数の control op が outstanding になり得る。`destroy_instance` は lifecycle op pending で defer するが、`control_reply` は着弾した reply が lifecycle transaction のものかを区別せず `destroy_pending` を見て teardown を走らせていた。具体的 interleaving: slow な無関係 op `S`（例 `SaveState`）→ `Activate A` を pipeline、`S` 実行中に `DestroyInstance` → `A` pending で defer → **`S` が先に完了しその reply が teardown を誘発**（`A` は未 commit・UI thread queue に残存）→ teardown が entry を remove し `pending_control` から `A` を purge → `A` は audio face/registry 消失後に control face を activate し得て、その reply は破棄されるため lifecycle commit と paired `prepare_audio` が一切走らない。FIFO `RetireControl` は use-after-free は防ぐが、この ordering 違反は防げず、adapter `Drop` backstop は任意 face の runner lifecycle 契約の代替にならない
2. **VST3 `prepare_audio` rollback 失敗 path** — `setupProcessing` 失敗時の rollback が `component.setActive(0)` の戻り値を無視し phase を無条件 `Initialized` に reset していた。`setActive(1)` 成功後に rollback が decline されると、`Drop` の `phase >= Activating` guard が唯一の後続 `setActive(0)` retry を skip し、live activated component を `terminate` してしまう
3. **test gap** — lifecycle e2e が lifecycle op の前に無関係な先行 marshal を queue せず、上記 interleaving を再現していなかった。VST3 rollback 失敗 path の coverage も無かった

### round 3 修正内容（owning layer）

- **Runner（`ruviform-plugin-export`）— lifecycle-quiescence gate**: `control_reply` は着弾 reply を `pending_control` から remove し `finish_control` で lifecycle commit / audio half を走らせた後、**`deferred_destroy && !pending_lifecycle_transaction(instance)`** のときに限り `teardown_instance` を実行する。すなわち deferred destroy は「その reply が instance の `Activate`/`Deactivate` を全て drain し、lifecycle が quiescent になった」ときにだけ発火する — 無関係な先行 marshal の reply では絶対に teardown しない。これは「any reply で発火」という boolean 条件の継ぎ足しではなく、**teardown を lifecycle transaction 集合の枯渇（quiescence）に gate する transaction boundary** であり、reply の到着順に依らず正しい。単一 op・pipelined unrelated op・（lifecycle mirror が reply 時のみ commit するため起こり得る）多重 lifecycle op のいずれでも、最後の lifecycle reply が quiescence を確認してから post-transaction state で降下する。`Activate`/`Deactivate` を他 control op に対し exclusive 化する案は採らなかった — host の legitimate な pipelining を拒否する behavioral regression を生み、かつ quiescence gate が既に reply 順非依存の transaction boundary を与えるため不要
- **VST3 adapter**: `prepare_audio` の `setupProcessing` 失敗 rollback を `if component.setActive(0) == kResultOk { self.shared.set_phase(Phase::Initialized); }` に変更 — rollback が `kResultOk` を返したときだけ phase を `Initialized` に戻し、decline された場合は `Activating` を保持する。これで `Drop` の `phase >= Activating` guard が後続の `setActive(0)` retry を必ず走らせ、live activated component を `terminate` 前に確実に deactivate する

### round 3 regression tests（runner contract level + adapter unit）

- **`e2e_destroy_waits_for_lifecycle_transaction_not_unrelated_reply`**（`l1_runner_e2e.rs`）: `LifecycleFactory` mock の `restore_state` に pause を入れ、`RestoreState`（無関係 op `S`）を `Activate` の**前**に pipeline → `DestroyInstance` で defer → `RestoreState` の reply が `Activate` より先に land する interleaving を再現。期待 reply 系列 `[restore, activate, destroy]` 全て `Ok` を assert — restore reply が先に着いても teardown が走らず、`Activate` の commit + paired `prepare_audio` + その後の deferred teardown が正しく走ることを file-log の hook 順序で観測。**buggy code（any-reply gate）では `Activate` の reply が premature teardown に破棄され host が hang する（15 s timeout）ことを mutation 検証済み**
- **`prepare_audio_rollback_failure_keeps_phase_for_drop_retry`**（`ruviform-plugin-vst3` host tests）: scripted mock `IComponent`+`IAudioProcessor`（`events: RefCell<Vec<String>>` で call log）を `Vst3Shared` に注入し、`setupProcessing` 失敗 + `setActive(0)` rollback decline を script。実 `prepare_control`→`prepare_audio`→control `Drop` 系列を駆動し、rollback decline 後も phase が `Activating` に残り `Drop` が `setActive(0)` を retry することを assert。**buggy code（無条件 `Initialized` reset）では phase が `Initialized` に戻り assertion が fail することを mutation 検証済み**

## round 4 — cross-face drop-order 不変条件 + 残存 soundness hole

round 3 で lifecycle-quiescence gate は入ったが、judge が所有権不変条件を正確に言い当て、5 つの残存 hole を指摘した:

1. **cross-face drop-order race（不変条件違反）** — `teardown_instance` は `RetireControl` を UI thread queue に積んで**から** local `entry`（= audio face）を drop していた。UI thread が `RetireControl` を先に実行し得て、`ClapAudioPlugin::drop` が processor を deactivation cell に stage する前に `ClapControlPlugin::drop` の `take_stopped_processor` が両 cell 空を読む → clack contract「instance drop 時に processor handle が outstanding だと leak」違反。具体 shape: `prepare_control` が activation を stage、`prepare_audio` が consume するが完了前に fail/panic（runner 自身が `ActivateFailed` でサポート）→ mirror は `Activated` にならず teardown は `deactivate_audio` を skip → audio `Drop` だけが processor を返す。旧 ordering は scheduling luck でしか勝てなかった
2. **VST3 persistent-decline** — rollback decline で phase が `Activating` に残る修正は入ったが、`Drop` は retry を best-effort（`debug_assert_eq` のみ）にし、retry も decline されると live component を無条件 `terminate` していた。同じ defined failure mode が 2 度起こり得る
3. **wrong-thread drop escape** — UI channel が既に closed だと `Ui::retire_control` が failed send result（`GuiRequest::RetireControl` + boxed control face）を **command thread 上で drop** し、`gui.rs`/`lib.rs` が明記する owning-thread contract に違反
4. **zombie pipelined ops** — `Activate A` → `RestoreState R` → `Destroy D` で `A` の reply 後に teardown が走り、`R` がまだ queue/executing だと `R` の bookkeeping が purge され後続 completion が silent drop — 受理した command が観測可能に完了も defined cancellation もされない
5. **test quality** — round-3 regression test は pipeline を再現するが `a.drop`→`c.deactivate_control` の正確な順序は product guarantee ではなく（retire が audio drop より先に queue されるため）、fixture の 250 ms `deactivate_control` pause が race を隠して ordering を証明していなかった

coordinator guidance: 正しさ（lifecycle descent）は pipelining throughput に優先。実 host が instance あたり複数 outstanding control op を本当に必要とするかを正直に評価せよ — legitimate pipelining が稀/非存在なら per-instance serialization で大半の interleaving を潰せる。regression test は timing luck でなく構造的に ordering を証明せよ。

### round 4 設計判断 — multi-op pipelining 維持 + full-quiescence gate

**serialization は採らなかった。** control op は既に単一 UI thread で直列実行されるため pipelining が実 parallelism を生むわけではなく、実 host は離散的 request-response command を発行する。per-instance serialization は Finding 4 だけを直し、Finding 1/2/3 には無関係で、destroy-drain の edge case を新たに持ち込む。代わりに **full control-op quiescence** を採用 — `destroy_instance` は instance の**任ずの** `pending_control` entry が残る間 teardown を defer し、`control_reply` は `deferred_destroy && !has_pending_control(instance)`（lifecycle 限定でなく**全 op** を数える）のときだけ `teardown_instance` を走らせる。`destroy_pending` が新規 command/GUI verb/`BlockIn` を全て `InvalidHandle` で reject するため、deferred destroy 後に新 op は queue されず `pending_control` は単調に枯渇する — quiescence 到達が保証される（wedged marshal は wedge contract の defined leak）。`pending_control` と `inflight_control` は同じ marshal 集合を 1:1 で追うため、この gate は control face の raw pointer 安全（`inflight_control==0` まで face を drop しない）も同時に保証する。**orphan は構造的に不可能** — 全 accepted op が観測可能に `Ok`/`Err` で完了してから teardown が走るため、Finding 4 の「defined cancellation reply か documented purge」を定義する必要自体が消える（より強い解）。remint した handle への誤 finish も起きない（teardown 時点で pending が空なので orphan `ControlReply` が存在しない）。

### round 4 修正内容（owning layer）

- **Runner（`ruviform-plugin-export`）— cross-face drop-order invariant を構造化**: `teardown_instance`/`normalize_all` の順序を `teardown_command_side()` → **`drop(entry.audio)`** → `entry.control.take()` → `retire_control_face(...)` に変更。audio face の `Drop`（still-armed processor の hand-back = CLAP `activation`/`deactivation` cell への stage、VST3 COM descent）は `RetireControl` が UI thread に**積まれる前に command thread で同期完了**する。`retire_control_face` は `&mut InstanceEntry` でなく owned `Option<Box<dyn ErasedControlPlugin>>` を取る signature に変更し、ordering を「entry のどの field が先に drop されるか」という偶然でなく構築で固定。`pending_control` の teardown-time purge は除去（orphan が構造的に不可能になったため、wedged marshal の entry は instance と共に leak = wedge contract どおり）。`has_pending_control`（旧 `pending_lifecycle_transaction`）は `Activate|Deactivate` 限定でなく**全 `PendingOp`** を数える
- **`control_reply` orphan path**: entry が既に無い場合は bookkeeping を skip し `Err(InvalidHandle)` を返す defined reply（silent drop でなく）。full-quiescence 下では通常到達不能だが、`normalize_all`/defensive 経路のため残す
- **`gui.rs` `Ui::retire_control`**: send 失敗時に `std::mem::forget(send_error.0)` で `GuiRequest`（+ boxed control face）を **leak** — command thread 上で face の `Drop` を走らせない（owning-thread contract 違反の wrong-thread drop escape を塞ぐ）
- **VST3 adapter `Vst3ControlPlugin::drop`**: `may_terminate` flag を導入 — `setProcessing(0)`/`setActive(0)` の結果を AND し、descent が decline されたら `terminate` を skip。failed descent は live component を知らずに `terminate` せず、shared cell が最後の `Arc<Vst3Shared>` 解放まで COM object を保持する **defined leak** に収束。`debug_assert_eq!` を result check に置換
- **`LifecycleFactory` mock 拡張**: `RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS`（audio face `Drop` 内で processor hand-back 前に sleep — ordering window を構造的に拡大）、`RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL`（`prepare_audio` が processor を arm してから decline — mid-`Activate` failure で processor が audio `Drop` まで保持される shape）、`processor_returned` AtomicBool（audio→control hand-off 完了 flag）。`LifecycleAudio::drop` は still-armed processor を hand-off して `a.handoff`→`a.drop` を記録、`LifecycleControl::drop` は `entry_active` 時に hand-off 済みなら `c.deactivate_fallback`（honest descent）、未 hand-off なら `c.drop_active`（leak signature）を記録

### round 4 regression tests（構造的 ordering、timing luck でない）

- **`e2e_destroy_after_failed_prepare_audio_hands_processor_before_control_drop`**（`l1_runner_e2e.rs`）: `RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL` + `RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS` で mid-`Activate` failure shape を再現。`prepare_audio` が processor を arm して decline → `Activate` が `Err(ActivationFailed)` → mirror 非 `Activated` で `deactivate_audio` skip → audio `Drop` が processor を hand-back。assert: `a.handoff`/`a.drop` が `c.deactivate_control`/`c.drop` より**前**、control face が `c.deactivate_fallback`（honest descent）で `c.drop_active`（leak）でないこと、厳密な tag 列。**buggy ordering（retire を audio drop 前に queue）では `c.drop_active` が `a.handoff` より先に出て deterministic に fail することを mutation 検証済み**
- **`e2e_destroy_waits_for_trailing_non_lifecycle_op`**（`l1_runner_e2e.rs`）: `Activate`→`RestoreState`→`DestroyInstance` を pipeline。full-quiescence gate が `RestoreState` の `ControlReply` を待ってから teardown するため、trailing op は **`Ok` で完了**（orphan されない）→ その後 `Activated` から full descent。assert: 3 reply 全て `Ok` + 厳密 tag 列 `[c.init, c.prepare_control, a.prepare_audio, c.restore_state, a.deactivate_audio, a.processor.release, a.drop, c.deactivate_control, c.drop]`。round-3 の lifecycle 限定 gate では `RestoreState` が orphan 化する interleaving を、full-quiescence が「全 op 完了後に降下」で解くことを構造的に証明
- **`drop_persistent_deactivate_decline_skips_terminate`**（`ruviform-plugin-vst3` host tests）: `TestLifecycleComponent` に `decline_all_deactivate`/`new_persistent_decline()`/`with_deactivate_policy()` を追加し、`setActive(0)` を**全 call で decline**。`prepare_audio` rollback 失敗 + `Drop` retry 失敗の persistent-decline で descent が `Initialized` に到達不能 → `Drop` が `setActive(0)` を 2 回 retry するが `terminate` を呼ばない（defined leak）ことを assert。**`may_terminate` gate を外すと `component.terminate` が発火して fail することを mutation 検証済み**

## round 5/6 — judge round-5 reject 6 findings 対応（coordinator-directed 設計決定）

round 4 の ordering 方向（audio drop before `RetireControl`）は構造的に正しいと確認されたが、主張した correctness property は未確立で、judge round 5 が 6 findings を指摘。今回は設計レベルの決定が coordinator により下され、実装はその指示どおり（再審議せず）行った。VST3 側（Finding 1）は round 5、runner 側（Finding 2–6）は round 6 として実装した。

### Finding 1 — VST3 persistent-decline は defined leak でなく illegal transition を残していた

`Drop` descent は `setProcessing(0)` 失敗時に `may_terminate=false` にするが `component.setActive(0)` を**依然として呼んでいた** — 失敗した `setProcessing(false)` は processor が依然 `Processing` であることを保守的に意味し、`Processing` 中の `setActive(false)` は fixture/contract が reject する illegal transition そのもの。また `terminate` skip だけでは **real leak を作らない**: `Drop` 復帰後に control face の `Arc<Vst3Shared>` が解放され（audio `Arc` は production order で先に drop）、`Vst3Shared` が objects と COM pointer を解放するが component は依然 active/unterminated — **unterminated active-object の破壊**であって leak ではない。test fixture も control→audio の drop 順で production order（audio→control）と逆だった。

**directed fix（round 5、VST3 adapter）**: `setProcessing(false)` 失敗時は `setActive(false)` を含む descent の残り全てを skip するよう `descended` flag で各 step を gate（`setProcessing`→`setActive`→disconnect/`terminate` を厳密順序化）。失敗 path は **real intentional retention** — `mem::forget(Arc::clone(&self.shared))` で shared cell の strong count を永久に 1 残し、`Vst3Shared`/`Vst3Objects`/COM pointer/`library` module mapping を drop させない defined leak にする（active-object destruction でなく真の保持）。test は `Arc::strong_count == 2` で retention を実測し、drop 順を production order（`drop(plugin.audio)` → `drop(plugin.control)`）に修正。

### Finding 2 — `DestroyInstance` が wire contract の完了条件前に `Ok` を返していた

wire.rs:1103-1107 は destroy = normalize → shm detach → handle remove → `Reply::Ok`。旧実装は `destroy_pending` を立てて**即 `Ok`** を返し、instance は依然 registered・segment attached のままだった。host は reply を reclaim granularity として扱う（l1/mod.rs:843-864, 3496-3508）ため、同一 wire handle を再 mint し得て、`CreateInstance` が pending op drain 前に child へ届き duplicate handle を reject — 見える protocol に従った peer への外部的に不正な振る舞い。

**directed fix（round 6、Runner）**: `DestroyInstance` の **REPLY 自体を teardown 完了まで defer**。`destroy_instance` は in-flight op があるとき `destroy_pending` を立て `pending_destroy_seqs` に seq を park して `DeferredControl`（reply 無し）を返し、`teardown_instance` が normalize/detach/remove 完了後に `pending_destroy_seqs` を drain して各 seq に `Ok` を `ready_replies` へ emit。teardown が wedge で永遠に完了しない場合は host の既存 `command_timeout`→kill 収束が正しい失敗 semantics（protocol 違反でなく defined wedge）。

### Finding 3 — Shutdown/`normalize_all` が quiescence を bypass していた

`normalize_all` は全 entry を teardown し `pending_control` を clear するため、Shutdown 時に in-flight の marshaled op は reply も `finish_control` も得られず orphan 化 — no-orphan 主張と矛盾。deferred destroy が早期 `Ok`（Finding 2）を返していたため、host が op pending 中に Shutdown へ進むのは理にかなう経路であり malicious-peer corner ではなかった。

**directed fix（round 6）**: quiescence を **answer** する形で実装 — `normalize_all` は各 entry の `held_control`→`InvalidHandle`、`pending_destroy_seqs`→`Ok`、さらに `pending_control` 全 drain→各 `InvalidHandle` を `ready_replies` に emit してから `ui.shutdown()`。全 exit path（Shutdown/EOF/fatal/UI-death/protocol-violation/reader-spawn-failure）が `flush_ready_replies` で drain するため、受理済み command は全て defined reply を得てから exit する。EOF/fatal path も同一 semantics を共有 — 唯一 reply が落ち得るのは wedge で `Reply` が生成されない場合のみ（defined wedge contract であって orphan でない）。

### Finding 4 — per-instance serialization の却下は false premise、coordinator が override

UI FIFO は hook の **start** を serialize するのであって complete transaction を serialize しない: UI thread は `ControlReply` を送った直後に同じ `try_recv` loop で次の queued request を drain する（gui.rs:398-428）のに対し、command-thread half（lifecycle commit、`prepare_audio`）は後で `finish_control`（lib.rs:2084-2109）で走る。つまり trailing `RestoreState` が activation の audio half と lifecycle commit **より先に**実行され得た — FIFO transaction semantics でない。

**directed fix（round 6、coordinator override）**: 真の per-instance transaction serialization を実装 — instance の in-flight op がある間、後続の control/GUI marshal を **held**（`HeldCommand{seq, command}` を `held_control` VecDeque に verbatim queue、未検証・未 marshal）し、先行 op の `finish_control` bookkeeping 完了後に serialized position で再 dispatch。`is_marshal_candidate`（`#[cfg(windows)]`）は 10 control ops + 9 GUI verbs の正確な marshal 集合を網羅（`EntryDispatch::Control`/`dispatch_gui` marshal leg と 1:1）。`control_reply` は `finish_control` 後に `has_pending_control` が false なら `release_held`（held を順に再 dispatch、marshal すれば instance busy で停止、inline Answer は `ready_replies` へ）または deferred-destroy なら `teardown_instance` を実行。correctness 優先で pipelining throughput を捨てる — 実 host が instance あたり複数 outstanding control op を必要としないことは judge が既に確立。intractable ではなく実装可能だった。

### Finding 5 — regression test が timing-dependent、正しい code でも flaky

`RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS=300` は mutation detection を確率的にし、trailing-op test は `c.prepare_control`→`a.prepare_audio`→`c.restore_state` の厳密順序を期待するが `a.prepare_audio` は command thread で reply 処理後に走るのに対し `c.restore_state` は UI thread で即開始 — 250 ms sleep は scheduling を「ありそう」にするだけで同期しておらず、正しい code でも flake し得た。

**directed fix（round 6）**: sleep-based orchestration を **deterministic barrier/test seam** に置換。`LifecycleProbe::pause(tag)` を file-based gate に変更 — `RUVIFORM_LIFECYCLE_GATE_DIR` 設定時に `<dir>/armed` へ tag を append して `<dir>/go` 出現まで spin（bounded）。E2E helper `gate_dir`/`gate_armed`/`wait_armed`/`gate_open`/`gate_close` を追加。各 gated test は pipeline command 送出後に **`assert_alive`（`Scan`）を dispatch barrier** として挟む — `Scan` は serve loop で pipeline の後ろに FIFO されるため、その `Scanned` reply が「marshal in-flight・follower held/deferred」が gate release 前に dispatch 済みであることを証明する（held/deferred は reply を出さないため直接観測不能）。`wait_armed` が hook の genuine in-flight を確認してから `gate_open`。`RUVIFORM_LIFECYCLE_DELAY_MS`/`RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS`/`delay_env` は撤去。serialization により ordering assertion は構造的になり sleep は不要。

### Finding 6 — wrong-thread-drop 修正が unbounded live-process leak を導入

`gui.rs` の `Ui::retire_control` は send 失敗時に `GuiRequest`（boxed control face）を `mem::forget` で leak するが、justification「channel closed means process is exiting」は誤り: UI pump は `GetMessageW` 0/-1 で exit し得る（gui.rs:384-389, 445-449）のに command loop は audio/`Scan`/create/destroy を serve し続け、各 cycle が更に control face を leak — live process で unbounded。

**directed fix（round 6、fail-closed）**: UI-thread death を runner の **fatal convergence** として扱う。`ui_thread_main` は pump が `Shutdown` request 無しで exit（`GetMessageW` ≤0 → break）したとき `LoopMsg::UiDied` を serve loop channel（`gui_reply_tx`/`death` sender、`Ui::spawn` 経由）へ post。serve loop の `UiDied` arm は `normalize_all`（pending/held op を defined reply で fail）→ `flush_ready_replies` → `ExitCode::FAILURE` で収束 — GUI-bearing instance を正しく serve できない process は exit する。`GuiRequest::Shutdown` 経由の正常 shutdown は early return で `UiDied` を送らない。`retire_control` の `mem::forget` は「pump が既に `UiDied` を post してから `rx` が drop される」順序により、send 失敗は常に `UiDied` 先行 — leak は process 寿命で bounded。

### round 5/6 regression tests（deterministic barrier、構造的証明）

- **`e2e_destroy_during_inflight_activate_runs_full_teardown`** / **`e2e_destroy_during_inflight_deactivate_runs_full_teardown`**: gate `c.prepare_control`/`c.deactivate_control` で in-flight transaction を保持し `DestroyInstance` を pipeline。`assert_alive` barrier + `wait_armed` + `gate_open` で deterministic に in-flight destroy を再現し、deferred destroy が teardown 完了後に `Ok` を返し full descent（deactivate→release→両 face drop、順序厳密・leak signature 無し）を走らせることを assert
- **`e2e_deferred_destroy_cancels_held_lifecycle_op_and_tears_down`**（旧 `e2e_destroy_waits_for_lifecycle_transaction_not_unrelated_reply` を round-6 semantics に書換）: `RestoreState`（in-flight、gate）→ `Activate`（held）→ `DestroyInstance`（deferred）。`RestoreState` `Ok`・held `Activate` は `InvalidHandle` で cancel（`prepare_control`/`prepare_audio` は走らず lifecycle transaction を開始しない）・deferred destroy `Ok`。serialization で「unrelated earlier reply」は構造的に不可能になり、deferred destroy が in-flight quiescence のみを待ち held op（lifecycle でさえ）を run しないことを証明
- **`e2e_destroy_cancels_held_trailing_op`**（旧 `e2e_destroy_waits_for_trailing_non_lifecycle_op` を round-6 semantics に書換）: `Activate`（in-flight、gate）→ `RestoreState`（held）→ `DestroyInstance`（deferred）。`Activate` `Ok`・held `RestoreState` `InvalidHandle`（pre-marshal cancel、`c.restore_state` は log に出ない）・destroy `Ok`
- **`e2e_destroy_after_failed_prepare_audio_hands_processor_before_control_drop`**: delay env を撤去し ordering は構造的（`teardown_instance` が audio `drop` を `retire_control_face` queue より先に実行）に — `a.handoff`/`a.drop` が `c.deactivate_fallback` に先行することを assert
- **`e2e_gui_destroy_during_wedged_open_defers_reply_until_teardown`**（旧 `e2e_gui_destroy_during_wedged_open_replies_ok` を round-6 semantics に書換）: wedged `OpenGui` in-flight 中の `DestroyInstance` は reply を defer — teardown が wedged op の `ControlReply` を待つため reply は来ず、その沈黙自体が contract（host `command_timeout`→kill 収束）。env-blocked path では in-flight 無しで即 `Ok`
- **VST3 `drop_set_processing_decline_skips_active_and_terminates`**（新規、`ruviform-plugin-vst3` host tests）: `setProcessing(0)` decline で descent が `setActive(0)`/`terminate` を skip し `Arc::strong_count == 2` で real retention を実測（production drop order）

## round 7 — judge round-6 reject 5 findings 対応

round 6 head（`9d7fc577`）は serialization・quiescence・deferred destroy の骨格を入れたが、judge round 6 が teardown completion・serialization 範囲・shutdown flush 順序・UI-thread panic death・wire contract の 5 hole を指摘。全て owning layer で修正し、round 7 で自己 review が見つけた stale-ack hole も `retire_id` token で閉じた。

### Finding 1 — `RetireControl` が fire-and-forget で destroy reply が UI-side teardown を待たなかった

`destroy_instance` は audio side を teardown し、`RetireControl` を UI FIFO に積んで registry entry を remove した**後**に `Ok` を返していた。しかし `deactivate_control`/`close_gui`/control-face `Drop` は UI thread 上で**後から**走る（gui.rs `retire_control` workhorse）。UI thread が plugin の `deactivate`/`Drop` 内で wedge すると、outstanding command は無く `command_timeout` も発火せず、control plane は追跡不能な wedged retire の後ろに永久 block — live-process の無限 wedge で収束経路が無かった。host の handle remint も resource lifetime と race し得た。

**directed fix（round 7、Runner + gui）**: `RetireControl` に completion acknowledgement を往復させた。pump は `retire_control` workhorse 完了後に `LoopMsg::RetireDone { retire_id }` を serve loop へ post。`Ui::retire_control` は `bool` を返し（queued=true / send-fail=false→`mem::forget` leak、send-fail は `UiDied` 先行で bounded）、`Runner::retire_control_face` は queued のとき unique `retire_id`（`next_retire_id` 単調 counter）を mint して `pending_retires: HashMap<u64, (u32, Vec<u64>)>` に destroy seq を park。`retire_done` が ack を受けて parked seq に `Ok` を emit — **destroy reply は audio+UI 両 half の teardown 完了後にのみ出る**。wedged retire は `RetireDone` を出さないため destroy command は outstanding のまま残り、host の既存 `command_timeout`→kill 収束がそのまま効く。instance id 再利用で stale ack が別 instance の destroy reply を解放する hole を防ぐため、ack は instance id でなく `retire_id` token で pin する（self-review で発見・同 round で修正）。`normalize_all` は `pending_retires` を drain して seq に defined `Ok` を生成 — exit path では UI drain/join 前に flush される（Finding 3 と一体）。

### Finding 2 — serialization が lifecycle-affecting な非-marshal verb を bypass していた

`is_marshal_candidate` は 10 control ops + 9 GUI verbs のみを hold していたが、`StartProcessing`/`StopProcessing` は marshal しない inline `Answer` のため held queue を**迂回**していた。具体的 corruption: instance `Activated` → host が `Deactivate`→`StartProcessing` を pipeline。`deactivate_audio` は即座に processor を release、`deactivate_control` は marshal/held、`StartProcessing` は held を bypass して stale `Activated` mirror で validate を通り `Processing` に commit — `start_processing` の audio hook は processor release 済みでも `Ok` を返し得る（default `ErasedAudioPlugin::start_processing` すら `Ok`）。`deactivate_control` 完了時の `finish_control` commit は mirror が `Processing` で fail → 両 plugin half が走った**後**に deactivate reply が `Err(Lifecycle)` になり、instance は deactivation 済みなのに `Processing` に残る。`GetParameterSnapshot` が `ReenumerateParameters` の後ろに pipeline されると pre-scan status で答える ordering inversion もあった。

**directed fix（round 7、Runner）**: `is_marshal_candidate` を `is_instance_entry_command` に置換 — **child-scoped `Scan`・instance 生成 `CreateInstance`・self-quiescing `DestroyInstance`（`destroy_pending` admission gate が held work の前に線を切る）以外の全 `WireCommand`** を hold 対象に拡大。`HeldCommand` は raw `WireCommand` を verbatim に保持するため、held command は serialized position で再 dispatch され post-transaction state で**再 validate** される — 上記 `StartProcessing` は `Deactivate` 完了後の `Initialized` mirror を見て `Err(Lifecycle{IllegalTransition})` で refuse される。RT `BlockIn` data plane は別 `Message` であり設計どおり無同期のまま。hold 不能な verb は無い — 全 instance-scoped command が同一 predicate を通る。

### Finding 3 — shutdown が unbounded UI drain/join の後にしか reply を flush しなかった

`normalize_all` は `InvalidHandle`/deferred-destroy reply を `ready_replies` に生成するが、その後 `ui.shutdown()` が UI thread の drain+join を**無制限に**待ち、`flush_ready_replies` はその後にしか走らなかった — wedged UI thread では reply は生成済みなのに**書き出されない**。

**directed fix（round 7、serve loop）**: `normalize_all` から `ui.shutdown()` を除去し、新 helper `finish_exit` が **`normalize_all` → `flush_ready_replies` → `shutdown_gui`**（新 `RunnerCore` trait method、Windows-gated default no-op）の順で全 exit path を収束させる。reply emission が潜在的に無限の join の後ろに来ることは構造的に不可能になった。7 つの exit path（Shutdown/protocol-violation/Eof/IoError/DecodeError/channel-closed/reader-spawn-failure/final-write-failure）を全て `finish_exit` に統一。

### Finding 4 — UI-thread panic death が検出されなかった

`UiDied` は `ui_thread_main` の正常終端（`GetMessageW` ≤0）でのみ送られていた。pump を unwind する panic（例: `retire_control` 内の control-face `Drop` panic — `guarded` の外）は thread を静かに殺し、`UiDied` 無し・収束無しで、以後の retire は `mem::forget` で leak し続ける — round 5 item 6 が潰したはずの unbounded leak の再現。

**directed fix（round 7、gui.rs）**: pump 本体を `catch_unwind(AssertUnwindSafe(...))` で包み `bool` を返す（`true` は clean `Shutdown` のみ）。`Ok(false)`（abnormal pump exit）と `Err(_)`（panic）は同一 death path — `destroy_all`（自身も `catch_unwind` 下。face `Drop` panic がまさに報告対象の death 源であり得るため、二重 panic が `UiDied` 送信を呑まないよう境界化）→ `LoopMsg::UiDied` 送信 → panic payload は `resume_unwind` で default hook に報告し join が death を観測。serve loop の `UiDied` arm は `finish_exit(FAILURE)` で fail-closed 収束。これで abnormal exit・panic の**全 death mode** が検出される。

### Finding 5 — destroy-cancels-queue semantics が wire contract 未定義だった

`RestoreState`→`Activate`→`DestroyInstance` の順で、held `Activate` は `RestoreState` 完了時に `InvalidHandle` で cancel される — 後続 destroy が原因の、wire 順で先行する command の semantic cancellation であり、wire.rs の `DestroyInstance` contract に未定義だった。

**directed fix（round 7、wire.rs docs — judge decision）**: この cancellation semantics は**許容**（teardown 中の instance が queued lifecycle work を実行することは、この PR が直す starvation を再導入する）だが、wire contract に**明示的に文書化**する。`WireCommand::DestroyInstance` の doc を更新 — `Reply::Ok` は UI-side retire 完了を待ち、teardown 開始時に instance の pending/held command は `InvalidHandle` で cancel されること、destroy が terminal であることを記述。

### round 7 regression tests（`l1_runner_e2e.rs`、deterministic）

- **`e2e_destroy_reply_waits_for_ui_retire_ack`**: `RetireDone` ack が destroy reply に**先行**することを観測 — log gate で UI-side `retire_control` 完了を destroy reply 到着前に確認する順序 assert（judge が要求した「Shutdown join 後の log 検査だけに留めない」要件を満たす）
- **`e2e_held_start_processing_revalidates_after_deactivate`**: `Deactivate`（in-flight）→`StartProcessing`（held）→`Deactivate` 完了後に held `StartProcessing` が post-transaction `Initialized` mirror を見て `Err(Lifecycle)` で refuse — Finding 2 の corruption shape を直接再現
- **`e2e_shutdown_flushes_replies_before_ui_join`**: wedged UI thread 下で `Shutdown` しても `normalize_all` が生成した cancellation reply が join 前に flush されることを assert（Finding 3）
- **`e2e_ui_thread_panic_death_fails_closed`**: fixture の control-face `Drop` panic（`RUVIFORM_LIFECYCLE_DROP_PANIC`）で pump unwind → `UiDied` → serve loop `FAILURE` 収束を assert（Finding 4 panic death）
- **`e2e_ui_thread_abnormal_exit_fails_closed`**: fixture の `restore_state` quit trigger（`RUVIFORM_LIFECYCLE_UI_QUIT`）で pump が `Shutdown` request 無しに `GetMessageW` exit → `UiDied` → `FAILURE` 収束を assert（Finding 4 abnormal exit）

### round 7 honest note — wedge negative test の 3 秒 absence-oracle

`e2e_gui_wedged_hook_stalls_only_its_own_reply` の wedge 判定は `recv_timeout(3s)` の**沈黙**（Timeout = reply が来ない）に依存する absence-oracle であり、C3.3 lane の `editor_probe`（`answered:false` を positive に実測）ほど強くない。wedge は「3 秒以内に reply が来なかった」ことで**推定**される — これは wedge test としては許容範囲だが、reply が遅いだけの非 wedge 経路を wedge と誤認し得る限界を正直に記す。round 7 の `e2e_destroy_reply_waits_for_ui_retire_ack` 等は ack 順序を file-log gate で positive に観測するため、この absence-oracle には依存しない。

## round 8 — judge round-7 reject 2 blockers + 3 test fixes 対応

round 7 head（`ad28fd87`）は通常経路の ack 機構・serialization 拡大・flush-before-join・panic 検出を入れたが、judge round 7 が **exit/death path で destroy-completion contract が破れる** 2 blocker と 3 件の test 修正を指摘。coordinator decision に従い「unacked/unachievable retire は決して destroy `Ok` を産まない — flush 可能なら defined non-success error、`Ok` の絶対保証は絶対のまま」を全 exit path に適用した。

### BLOCKER 1 — unacked retire が exit/death path で destroy `Ok` を産んでいた

`normalize_all` は `pending_retires`（`RetireDone` 未着の parked destroy seq）を drain する際、`RetireDone` が二度と読めない exit path でも無条件に `Ok(WireReply::Ok)` を生成していた（lib.rs drain loop）。face `Drop` panic → `UiDied` → `finish_exit` → `normalize_all` の経路では、panic した face の destroy に `Ok` が返り、wedged retire + `Shutdown`/EOF でも同様だった。regression test `e2e_ui_thread_panic_death_fails_closed` がこの誤った挙動を `Ok` 期待で pin していた。

**directed fix（round 8、Runner + wire.rs — coordinator decision）**: exit/death path（`UiDied`/`Shutdown`/EOF/transport failure）で retire ack が未着または到達不能なら、reply を flush できる限り **defined non-success error** を返す。variant は既存の `HostError::Ipc`（marshal-seam completion 喪失を既に表す正直な語彙 — `control_reply` の op/result 不整合や wedged verb の timeout reply 喪失と同じ seam）。silent non-response（host が timeout まで待つ）より honest error、false `Ok` が最悪、という優先順位で `Ok` は observably-complete な retire に限定。`normalize_all` は per-entry の retire outcome を見て `pending_destroy_seqs` を `Complete`→`Ok` / `Queued`・`Undeliverable`→`Err(Ipc)` に分岐し、`pending_retires` drain も一律 `Err(Ipc)` に変更。`wire.rs` `DestroyInstance` doc に exit-path semantics を明記 — 「teardown incomplete at process exit ⇒ defined error reply, never `Ok`」。通常経路の `Ok` 保証は不変（`retire_done` が ack 着地時のみ `Ok` を emit）。

### BLOCKER 2 — `retire_control` send-failure を teardown-complete と誤読していた

`retire_control_face` は `Option<u64>` を返し、send failure → `None` → `teardown_instance` が「teardown observably finished」と解釈して即 `Ok` を返していた。実際は `Ui::retire_control` が face を**意図的に leak**（`mem::forget` — UI-owned object を wrong thread で drop しないため）しており、pump 死亡後の window で send が成功しても `RetireDone` は永遠に来ない — どちらも「teardown 未完/達成不能」であって complete ではない。

**directed fix（round 8、Runner）**: `retire_control_face` の戻り値を `Option<u64>` から 3-state `RetireOutcome`（`Complete` = inline/no-face で teardown 観測済み / `Queued(retire_id)` = UI thread に queue 済みで ack 未着 / `Undeliverable` = send 失敗で face leak、UI thread 死亡で teardown 達成不能）に分割。`teardown_instance` と `normalize_all` の両方が outcome で分岐 — `Undeliverable` の destroy seq は `Err(Ipc)`、`Queued` は `pending_retires` に park（exit path では drain が `Err(Ipc)` に変換）、`Complete` のみ `Ok`。send-failure が「完了」を意味しないことが型で強制される。

### round 8 test fixes

- **(a) `e2e_ui_thread_panic_death_fails_closed` 修正**: destroy reply の期待を `Ok(WireReply::Ok)` から `Err(HostError::Ipc)` に変更 — panic death で `RetireDone` が来ない以上、unconfirmed teardown は defined error が正しい（BLOCKER 1 が pin していた誤挙動を修正）
- **(b) `e2e_wedged_retire_shutdown_never_answers_ok` 新規**: `deactivate_control` を file-gate で wedge した retire + `Shutdown` で、parked destroy seq が `Err(Ipc)` に drain され flush が unbounded join 前に行われることを assert — reply が wedged pump の裏で到着し child が生存したままであることも確認（`Ok` 不在の直接証明）
- **(c) `e2e_snapshot_query_held_behind_reenumerate` 新規**: `LifecycleControl` mock に `enumerate_parameters` を追加（call #1 = `Initialize` scan は ungated、call #2+ = `ReenumerateParameters` が `c.enumerate_parameters` gate を通過）。`ReenumerateParameters` を gate で in-flight に保持し、その後ろに pipeline した `GetParameterSnapshot` が held され、post-scan revision（2）を読むことを assert — pre-scan revision（1）を返さない ordering regression

### round 8 non-blocking observations（正直な記録）

- **ack-after-instance-forgotten の tombstone 不在**: `RetireDone` が instance entry 削除後に届いても `pending_retires` は `retire_id` token で pin されているため stale ack は release しないが、destroy reply 前に host が handle を remint する経路を tombstone で防ぐ仕組みは無い。conforming host は destroy reply を待つため production では到達不能 — 設計上の既知の隙間として記録する
- **`retire_id` correlation 設計は judge が sound と評価** — instance id 再利用への免疫は round 7 self-review で導入済み
- **exit-path `Err(Ipc)` は「teardown が実際に失敗した」ではなく「reply 時点で未確認」**を意味する — `Queued` retire が `shutdown_gui` の drain で実際に完了しても、reply は flush 済みの `Err(Ipc)` のまま。coordinator decision の「unconfirmed ⇒ error, never Ok」を exit path で一貫適用した結果であり、instance はどちらにせよ消えるため host の handle は dead — error は過剰報告になり得るが false `Ok` より正直

## fail-fast 判定

中止条件はいずれも不発: C3.3 の wedge は `command_timeout` 内に defined 収束（`Failed{Timeout}` → kill → `Terminated{HostLost}`）、C3.4 の open failure は `Err(PluginFailed)` で局所収束。全 case を全 run で実施した。

## 判定サマリ（canonical = split-run1 / race-run1、両 slice 6 run 全て同一結論）

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit、host 生存。post-crash 全 block defined substitution（audio error 0・host error 0） |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一 |
| C3.2 | process-hang | **Pass** | process hang wedge 確認、during-wedge defined pass-through（host error 0）、`SaveState` probe `Err(Ipc)` → `Failed{Timeout}` + kill |
| C3.3 | editor-keydown-hang | **Pass（`class=continued`、6/6 run で安定）** | `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` + `SendGuiKey` → editor/UI thread wedge を `editor_probe` が実測（`alive: true` / `answered: false` / ~251–265 ms）。**during-trigger の `Observed` が native zone で 47–56 件の実 render を記録**。`hang_key_result: Err(Ipc)`（wedged verb 自身の `Reply` は設計どおり timeout で失われる）、`dsp_continued: true`、orphan 0、session `Terminated{HostLost}` |
| C3.4 | docked-gate-context | **Pass** | docked attach gate は `Err(Unsupported)` — wire gate が `GUI_DOCKED` を広告しない defined refusal（変更なし） |
| C3.4 | attach-fail-open | **Pass** | `RVF_TEST_EDITOR_ATTACH_FAIL=1` → `OpenGui` が `Err(PluginFailed)` で局所収束、audio/sibling への伝播なし |

## 中核的な実測知見

### 1. C3.3 — starvation mechanism の解消を `Observed` provenance で実証

旧 mechanism（starved として 6+6 run 安定再現）: `SendGuiKey` marshal → wedged `onKeyDown` を待って park → serve loop 全体が停止 → `BlockIn` doorbell が処理されず `submit_dropped` 多数・`observed_native: 0` → `class=starved` → Fail。

修正後の 6 run 全てで、during-trigger window（`SendGuiKey` block 中に完了した pump call）の `Observed` provenance が **native zone で 47–56 件**に達し、`class=continued`（`observed_native >= 8` かつ `>= native_zone_calls / 4`）→ `dsp_continued: true` → verdict Pass。`Observed` は実 `process_host` render のみを数える provenance であり、oracle は一切変更していない — 計測が正しく「直った」ことを示した。audio face が command thread で `process_host` を継続するため、control face の wedged editor hook は data plane を starving しない。

同時に wedge 自体は健在: `editor_probe` が `wedged: true`（`answered: false`、~251–265 ms で probe timeout 使い切り）、`hang_key_result: Err(Ipc)` — wedged verb 自身の `Reply` は非同期化により「失われる」のではなく「届かないまま」親の `command_timeout` が defined 収束させる、という設計どおりの振る舞い。session は `Terminated{HostLost}` で収束、orphan 0、host error 0。

### 2. run 別の C3.3 audio_plane 分類

| run | class | dsp_continued | observed_native | native_zone_calls | observed_carryover | carryover_calls | editor_probe wedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| split-run1 | continued | true | 54 | 82 | 5 | 8 | true（258.8 ms） |
| split-run2 | continued | true | 48 | 67 | 5 | 8 | true（253.9 ms） |
| split-run3 | continued | true | 56 | 86 | 4 | 8 | true（265.3 ms） |
| split-run4 | continued | true | 47 | 60 | 6 | 8 | true（251.5 ms） |
| split-run5 | continued | true | 47 | 74 | 4 | 8 | true（259.4 ms） |
| split-run6 | continued | true | 52 | 76 | 6 | 8 | true（259.2 ms） |

round 4（cross-face drop-order invariant + full-quiescence gate + VST3 persistent-decline fix 適用後、race-run を round 4 head で再採取）の 6 run も同一結論 — `observed_native` 50–60、全 run `continued`:

| run | class | dsp_continued | observed_native | native_zone_calls | observed_carryover | carryover_calls | editor_probe wedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| race-run1 | continued | true | 58 | 88 | 5 | 8 | true（265.1 ms） |
| race-run2 | continued | true | 56 | 88 | 6 | 8 | true（251.6 ms） |
| race-run3 | continued | true | 55 | 88 | 6 | 8 | true（257.6 ms） |
| race-run4 | continued | true | 60 | 91 | 6 | 8 | true（260.4 ms） |
| race-run5 | continued | true | 50 | 89 | 6 | 8 | true（257.6 ms） |
| race-run6 | continued | true | 55 | 90 | 5 | 8 | true（263.4 ms） |

round 5/6（VST3 persistent-decline real-retention + deferred destroy reply + shutdown quiescence + per-instance serialization + UI-death fail-closed 適用後、race-run を round 6 head で再採取）の 6 run も同一結論 — `observed_native` 54–60、全 run `continued`、orphans 0:

| run | class | dsp_continued | observed_native | native_zone_calls | observed_carryover | carryover_calls | editor_probe wedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| race-run1 | continued | true | 57 | 90 | 5 | 8 | true（260.2 ms） |
| race-run2 | continued | true | 60 | 90 | 6 | 8 | true（260.5 ms） |
| race-run3 | continued | true | 57 | 90 | 7 | 8 | true（255.5 ms） |
| race-run4 | continued | true | 55 | 87 | 4 | 8 | true（252.8 ms） |
| race-run5 | continued | true | 58 | 89 | 6 | 8 | true（260.6 ms） |
| race-run6 | continued | true | 54 | 89 | 7 | 8 | true（255.4 ms） |

round 7（RetireControl completion ack + serialization 全 instance-scoped command 拡大 + shutdown flush-before-join + UI-thread panic death 検出 + destroy-cancels-queue wire contract 適用後、race-run を round 7 head で再採取）の 6 run も同一結論 — `observed_native` 52–61、全 run `continued`、orphans 0:

| run | class | dsp_continued | observed_native | native_zone_calls | observed_carryover | carryover_calls | editor_probe wedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| race-run1 | continued | true | 61 | 90 | 6 | 8 | true（250.2 ms） |
| race-run2 | continued | true | 53 | 89 | 6 | 8 | true（261.0 ms） |
| race-run3 | continued | true | 57 | 88 | 5 | 8 | true（255.6 ms） |
| race-run4 | continued | true | 58 | 88 | 5 | 8 | true（255.9 ms） |
| race-run5 | continued | true | 59 | 90 | 6 | 8 | true（263.8 ms） |
| race-run6 | continued | true | 52 | 87 | 6 | 8 | true（255.3 ms） |

round 8（exit/death path の unacked-retire destroy `Ok` 廃止 + `RetireOutcome` 3-state + wire contract exit-path error semantics 適用後、race-run を round 8 head で再採取）の 6 run も同一結論 — `observed_native` 54–58、全 run `continued`、orphans 0:

| run | class | dsp_continued | observed_native | native_zone_calls | observed_carryover | carryover_calls | editor_probe wedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| race-run1 | continued | true | 56 | 89 | 5 | 8 | true（259.8 ms） |
| race-run2 | continued | true | 58 | 88 | 4 | 8 | true（252.2 ms） |
| race-run3 | continued | true | 57 | 90 | 3 | 8 | true（262.2 ms） |
| race-run4 | continued | true | 56 | 90 | 6 | 8 | true（258.7 ms） |
| race-run5 | continued | true | 57 | 89 | 6 | 8 | true（260.7 ms） |
| race-run6 | continued | true | 54 | 88 | 6 | 8 | true（251.2 ms） |

`observed_native` の絶対値は run 間で 50–61 と揺れるが、`continued` 閾値（`>= 8` かつ `>= native_zone_calls/4` ≈ 21–23）を全 run で十分に上回り、分類は安定。pre-trigger baseline と同じ regime に復帰したことを示す。round 2/3/4/5/6/7/8 の activation/teardown・ordering・quiescence・serialization・retire-ack・exit-path error semantics 変更は activate/deactivate/destroy/rollback/retire/hold/reply-flush/exit-reply の順序と reply timing のみで `process` の RT hot path に触れないため、data plane の継続性は round 1 と同等に保たれた。

### 3. 回帰 — C3.1/C3.2/C3.4 は全 run で Pass 維持

two-domain split は control/audio の verb 経路のみを変更し、crash/hang/attach-fail の収束系列・wire gate・substitution policy は無変更。6 run 全てで C3.1（abort/exit-42）・C3.2（process-hang）・C3.4（docked-gate/attach-fail-open）が Pass を維持し、host error は全 case・全 window で 0。

## 検証（正規入口）

| task | 結果 |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --locked --all-targets -p ruviform-plugin-core -p ruviform-plugin-export -- -D warnings` | Pass |
| `cargo clippy --locked -p ruviform-plugin-clap -p ruviform-plugin-vst3 -p ruviform-plugin-test-vst3 -p ruviform-plugin-test-clap --all-targets --features …/host,…/l1-runner -- -D warnings` | Pass |
| `cargo clippy --locked --all-targets -p ruviform-plugin-host -- -D warnings` | Pass |
| `cargo test -p ruviform-plugin-core` | Pass |
| `cargo test -p ruviform-plugin-export` | Pass（lib 11 + l1_runner_e2e 42 + l1_video_runner_e2e 20 + doctest 2） |
| `cargo test -p ruviform-plugin-clap -p ruviform-plugin-vst3 --features host` | Pass（CLAP 103 + VST3 107、`control_face_is_send` + round 3/4/5 rollback・persistent-decline・setProcessing-decline real-retention test 含む） |
| `mise run test-l1-real-plugin` | Pass（real CLAP/VST3 adapter + fixture の全 `#[ignore]` e2e suite、30 suite・589 test・0 failure） |
| `cargo check --workspace --all-targets` | Pass |
| `plugin-dock-c3-lifecycle` × 6 run（split） | Pass（C3.1–C3.4 全 case、C3.3 `class=continued`） |
| `plugin-dock-c3-lifecycle` × 6 run（race、round 8 head で再採取） | Pass（C3.1–C3.4 全 case、C3.3 `class=continued`、`observed_native` 54–58、orphans 0） |

regression test（`l1_runner_e2e.rs`）: round 1 の `e2e_gui_wedged_hook_stalls_only_its_own_reply`（wedged `open_gui` 中に `Scan`+`BlockIn` が応答）と `e2e_gui_destroy_during_wedged_open_replies_ok`（in-flight wedged `OpenGui` 中の `DestroyInstance` が `Ok` を即返し、UI FIFO 経由の `RetireControl` teardown が marshal drain を待つことを pin）に加え、round 2 で **`e2e_destroy_during_inflight_activate_runs_full_teardown`** と **`e2e_destroy_during_inflight_deactivate_runs_full_teardown`** を追加。`LifecycleFactory` mock が両 face trait を直接実装し hook tag を file log に記録、`RUVIFORM_LIFECYCLE_DELAY_MS` で marshaled control hook を sleep させて `Activate`/`Deactivate`+`DestroyInstance` を pipeline — deferred destroy が transaction commit 後に full teardown descent（`prepare_control`→`prepare_audio`→`deactivate_audio`→processor release→`deactivate_control`→両 face drop、順序厳密・leak signature なし）を走らせることを log で assert する（responsiveness だけでなく teardown 正しさを観測）。round 3 で **`e2e_destroy_waits_for_lifecycle_transaction_not_unrelated_reply`** を追加 — `restore_state` に pause を入れて無関係 op `S` を `Activate` の前に pipeline し、`S` の reply が先に land しても lifecycle-quiescence gate が teardown を抑止し `[restore, activate, destroy]` 全 `Ok` + commit/paired audio half が走ることを assert（buggy any-reply gate では `Activate` reply 破棄→host hang を mutation 確認）。VST3 側に **`prepare_audio_rollback_failure_keeps_phase_for_drop_retry`** を追加 — scripted mock component/processor で `setupProcessing` 失敗 + `setActive(0)` rollback decline を再現し、phase が `Activating` に残り `Drop` が retry することを assert（buggy 無条件 reset では `Initialized` に戻り fail を mutation 確認）。両 adapter に `control_face_is_send` の `Send` pin test を追加。round 4 で **`e2e_destroy_after_failed_prepare_audio_hands_processor_before_control_drop`** を追加 — `RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL`+`RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS` で mid-`Activate` failure shape を再現し、audio `Drop` の processor hand-back（`a.handoff`/`a.drop`）が control retirement（`c.deactivate_control`/`c.drop`）より前に完了し control face が `c.deactivate_fallback`（honest descent・`c.drop_active` leak でない）であることを厳密 tag 列で assert（buggy ordering では `c.drop_active` が `a.handoff` より先に出て deterministic fail を mutation 確認）。**`e2e_destroy_waits_for_trailing_non_lifecycle_op`** を追加 — `Activate`→`RestoreState`→`DestroyInstance` pipeline で full-quiescence gate が trailing op の `ControlReply` を待ち、`RestoreState` が `Ok` で完了（orphan されない）してから `Activated` から full descent することを 3 reply 全 `Ok` + 厳密 tag 列で assert。VST3 側に **`drop_persistent_deactivate_decline_skips_terminate`** を追加 — `setActive(0)` を全 call で decline し、descent が `Initialized` に到達不能な persistent-decline で `Drop` が `terminate` を skip して defined leak に収束することを assert（`may_terminate` gate 除去で `component.terminate` 発火→fail を mutation 確認）。round 5/6 で sleep-based orchestration を deterministic gate barrier（`RUVIFORM_LIFECYCLE_GATE_DIR` + `armed`/`go` file rendezvous + `assert_alive` の `Scan` dispatch barrier）に置換し、delay env（`RUVIFORM_LIFECYCLE_DELAY_MS`/`RUVIFORM_LIFECYCLE_AUDIO_DROP_DELAY_MS`）を撤去。per-instance serialization + deferred destroy reply に合わせて **`e2e_deferred_destroy_cancels_held_lifecycle_op_and_tears_down`**（旧 unrelated-reply test を書換 — held lifecycle op が `InvalidHandle` で cancel され deferred destroy が in-flight quiescence のみ待つことを assert）と **`e2e_destroy_cancels_held_trailing_op`**（旧 trailing-op test を書換 — held op が pre-marshal で `InvalidHandle`、in-flight `Activate` は `Ok`、destroy は teardown 後 `Ok`）を round-6 semantics に再定義し、**`e2e_gui_destroy_during_wedged_open_defers_reply_until_teardown`**（旧 replies_ok test を書換 — wedged marshal 中の destroy は reply を defer し沈黙自体が contract）を追加。VST3 側に **`drop_set_processing_decline_skips_active_and_terminates`** を追加 — `setProcessing(0)` decline で descent が `setActive(0)`/`terminate` を skip し `Arc::strong_count == 2` で real retention を実測（production drop order audio→control に修正）。round 7 で **`e2e_destroy_reply_waits_for_ui_retire_ack`**（`RetireDone` ack が destroy reply に先行することを file-log gate で観測 — Shutdown join 後の log 検査に留めない）・**`e2e_held_start_processing_revalidates_after_deactivate`**（held `StartProcessing` が post-`Deactivate` `Initialized` mirror を見て `Err(Lifecycle)` で refuse — Finding 2 corruption の直接再現）・**`e2e_shutdown_flushes_replies_before_ui_join`**（wedged UI thread 下でも `normalize_all` の cancellation reply が join 前に flush）・**`e2e_ui_thread_panic_death_fails_closed`**（control-face `Drop` panic → pump unwind → `UiDied` → `FAILURE`）・**`e2e_ui_thread_abnormal_exit_fails_closed`**（`GetMessageW` abnormal exit → `UiDied` → `FAILURE`）を追加。round 8 で **`e2e_wedged_retire_shutdown_never_answers_ok`**（wedged retire + `Shutdown` で parked destroy seq が `Err(Ipc)` に drain され、reply が unbounded join 前に wedged pump の裏で到着 — `Ok` 不在の直接証明）と **`e2e_snapshot_query_held_behind_reenumerate`**（`ReenumerateParameters` を gate で in-flight に保持し、後続 `GetParameterSnapshot` が held されて post-scan revision を読む ordering regression）を追加し、**`e2e_ui_thread_panic_death_fails_closed`** の期待を round-8 semantics の `Err(Ipc)` に修正した。

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| `sporadic`/`inconclusive` class の実 run 例 | 修正後は `continued` のみ観測。分類器の他分岐は oracle 側の単体テストで固定済み（本 slice は oracle 無変更） | 中間 regime 出現時の正直なラベルとして oracle が維持 |
| CLAP 実 fixture での C3.3 | 本 lane は VST3 `test_editor` のみを駆動。CLAP adapter の face split は `test-l1-real-plugin` の CLAP suite + `control_face_is_send` で検証済みだが、C3.3 wedge の実 window 計測は VST3 のみ | 同一 runner/face 機構のため CLAP も同じ分離を共有。CLAP 専用 C3 lane が必要なら別途 |
| `LoopMsg::UiDied` の spontaneous 実 pump 死亡 | round 7 で両 death mode を fixture で e2e 再現済み — panic death（`RUVIFORM_LIFECYCLE_DROP_PANIC`、control-face `Drop` panic → pump unwind → `UiDied`）と abnormal exit（`RUVIFORM_LIFECYCLE_UI_QUIT`、`GetMessageW` が `Shutdown` request 無しに return）。round 8 で両 test の destroy reply 期待を `Err(Ipc)` に修正し、`UiDied` → `normalize_all` → `FAILURE` + unacked retire の defined error 収束を実測。fixture を介さない自発的 pump 死亡（実 plugin の UI thread が外部要因で死ぬ経路）は e2e seam が無く code path review のみ | UI thread 死亡は実運用で稀な abnormal 経路。発火時は fail-closed で process exit し GUI-bearing instance を serve しない — defined wedge より厳しいが leak を生まない |
| exit-path `Err(Ipc)` の「実際に teardown 失敗」との区別 | `Queued` retire が `shutdown_gui` drain で完了しても reply は flush 済み `Err(Ipc)` のまま — coordinator decision の「unconfirmed ⇒ error」を一貫適用した設計上の選択であり、実 teardown 成否を reply が区別しない | instance はどちらにせよ消え host handle は dead — error は過剰報告になり得るが false `Ok` より正直（coordinator decision） |
