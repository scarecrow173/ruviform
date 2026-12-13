---
id: "DESIGN-rf1319-midi-state-reconstruction"
type: "design"
status: "approved"
title: "rf#1319 transport discontinuity MIDI state reconstruction 設計"
created: "2026-12-13"
updated: "2026-12-13"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1319"
  depends-on:
    - "docs/designs/issue-253-midi-event-contract.md"
    - "docs/designs/issue-190-transport-span-scheduler.md"
metadata:
  issue: 1319
---

# rf#1319 transport discontinuity MIDI state reconstruction 設計

## 決定

transport discontinuity の先頭 physical call では、旧コンテキストで配送済みの note をまず解体し、新位置での MIDI 1.0 channel state を deterministic に再構成する。再構成するのは Control Change、Pitch Bend、および still-sounding note のみである。生成列の意味論は `crates/ruviform-plugin-core/src/transport_bridge.rs` の `chase_span_events` API 文書と同じであり、本メモはその採用理由と bridge 側の配送順を固定する。

## duplicate-pitch 契約

採用契約は **defined-loss normalization** である。

- identity `(group, channel, key)` ごとに、generation が一致する plan prefix 中の effective Note On 数から Note Off 数を引いた active count が 1 以上なら、その identity は sounding とみなす。
- chase が生成するのは position より前の最新 Note On 1 件だけである。velocity や channel 状態の代表値はこの Note On から取る。position ちょうどの Note On は通常の span event window が配送するため、chase の生成イベントとしては複写しない。
- position ちょうどの attack は chase の再構成対象ではなく、通常 window の authored event である。したがって chase はそれらを書き換えず、複数の exact-position Note On があれば通常配送どおり両方 wire に出る。それらを `duplicate_pitch_collapsed` に計上してはいけない。
- reconstruction normalization の計上対象は position より前の active attack のうち再構成で suppress されたものだけである。chase が 1 件を生成する場合は超過分 `pre_position_active - 1` を計上し、active で終わる exact-position subsequence が通常 window の attack を所有して chase を suppress する場合は、残っていた pre-position attack すべてを計上する。これにより exact-position の通常配送を二重に畳んだという偽の report と、pre-position survivor の silent loss の両方を防ぐ。
- discontinuity 解体時の `release_all` も identity ごとに 1 件の synthetic Note Off を生成する。merge の same-key note-off priority により、この Note Off は同 offset の再発火 Note On より先に配送される。

multiplicity re-fire は採用しない。MIDI 1.0 の Note Off は overlapping Note On のどれを終了させたかを識別できず、bridge が複数の Note On を再発火しても後続の Note Off 列を同じ voice multiplicity へ一意に対応づけられない。保持できる wire 表現は identity あたり 1 つの論理 note なので、再発火時にだけ multiplicity を復元すると解体不能な状態を作る。

silent boolean collapse も採用しない。1 件だけ再発火して超過分を何も記録しなければ、入力 plan が重複 attack を含んでいた事実と、再構成で失われた attack 数が観測できない。defined-loss normalization は wire 表現に合わせて 1 件へ正規化しつつ、失った multiplicity を `duplicate_pitch_collapsed` と bridge の `NodeReport::ChaseDuplicatePitchCollapsed` で観測可能にする。

## position ちょうどの note ordering

controller state と違い、Note On は冪等な状態値ではなく attack である。したがって position ちょうどの note event があるときの suppress 判定を「最新 Note On が position ちょうどか」だけで行ってはいけない。identity ごとに position ちょうどの subsequence だけを空 ledger に適用したときの終了状態で決める。

- subsequence が active で終わる場合（`On` 単独、`Off → On` など）: 通常の span event window が 1 つの論理 attack を残すので、chase は Note On を生成しない。pre-position に active overlapping Note On があっても、それらは exact-position attack に代表される normalized state へ畳まれ、`duplicate_pitch_collapsed` だけは計上する。
- subsequence が active で終わらない場合（`On → Off` の dead-note ordering、Note Off のみなど）: whole-prefix の active count が残っていれば、position より前の最新 Note On を chase する。exact-position の通常イベントは authored order を保ったまま適用され、generated chase は衝突回避のためにそれらの後ろへ移動し得る。例えば pre-position sustained note に対する `On → Off` では、wire は release、exact On、exact Off、pre-position note の chase の順になる。dead pair の authored causal order は保たれ、chase はその exact Off より後なので survivor が残る。
- pre-position の overlapping note が exact-position の Note Off だけを差し引いても残る場合も同様に chase する。exact Off は authored event なので移動させず、generated chase の再発火をその Off の後ろへ移動する。結果として exact Off は chase の再発火より前にあり、正規化後の 1 論理 note が残る。

same-offset collision の優先順位は greedy な局所移動ではなく、deterministic な topological sort で固定する。constraint は 4 種類である。(1) same-source authored order は unrelated key を含め hard causal constraint とし、いかなる event についても崩さない。(2) bridge が synthesize する release / eviction / chase source には source-wide の authored causality を置かないが、同一 note identity の note-state order は hard constraint とし、generated `On → Off` を反転しない。(3) source が異なり note identity が一致する Note Off → Note On を fail-safe constraint とする。(4) 同じ parameter/control target を持つ event 間では固定 source 順を precedence constraint とし、wire の last-wins semantics が plan/chunk/live の優先順位を反転しないようにする。parameter/control precedence edge は note event を endpoint に持たず、常に input order 前向きなので、それ単独で unsatisfiable cycle を作ることはない。未制約の ready event は stable merge input order、つまり固定 source 順と source 内 sequence 順で選ぶ。fail-safe edge は真の ordering constraint なので、valid order が存在する通常 playback でも cross-source の same-frame tie は変わり得る。これは intentional な round-4 契約であり、same-source authored order 自体は常に保存される。key 非依存の global frontier は存在せず、独立 key 同士の constraint が互いの解決を阻害することはない。

hard edge は input order に対して前向きだけなので単独では cycle を作らない。fail-safe edge が hard edge と cycle を閉じる degenerate case（典型は generated/authored 双方の同一 identity `On → Off` pair）では、ready event が残らない時点で stable input order 上最初の hard-ready unresolved event を emit し、topological sort を再開する。この defined cyclic-subset fallback が犠牲にするのはその event を blocking していた fail-safe edge だけであり、authored order や generated same-identity order は反転しない。bridge が実際に生成する eviction/release は off-only、chase の note 再発火は on-only なので、この degenerate cycle は node path には現れず、exact dead-pair を含む discontinuity constraint は authored order を崩さずに jointly satisfiable である。

solver の作業領域は `Event::reserved` に置かない。`reserved` は wire-visible な将来拡張領域なので、merge caller が確保した explicit scratch 上の side array だけを使う。generated event と cross-source collision candidate のどちらもない same-offset run は stable input order がすべての constraint を既に満たすため、solverへ入らず線形 scan のまま通す。constrained run では dense な all-pairs scan を行わず、same-source、note identity/source、control target で group 化した sparse constraint だけを構築する。

非線形 solver に入れる same-offset run の上限は `MAX_SOLVED_SAME_OFFSET_RUN = 512` とする。これは `NOTE_LEDGER_CAPACITY = 128` の key cohort 4 つ分が 1 つの frame に集まっても収まる大きさであるが、authored input がこの上限を超えないという意味契約ではない。上限は deadline budget であり、超えた constrained run は event を落とさず stable input order で配送し、その run の全 event 数を `MergeOutcome::ordering_overflow` に計上する。これは fail-safe/precedence 求解だけを諦める typed degradation であり、silent loss ではない。犠牲にした fail-safe edge 数も `MergeOutcome::fail_safe_sacrificed` に出し、node は両者を status counter へ反映する。bridge 側はさらに `max_events_per_span > 1024` を typed attach rejection にするので、任意の `u32` budget が RT merge path へ入ることはない。

この規則により、exact-position event の二重配送を避けつつ、same-position ordering で状態が終了するかどうかを whole-prefix の sounding semantics と一致させる。

## controller state 契約

再構成対象は MIDI 1.0 channel message のうち次の 2 種類である。

- Control Change: `(group, channel, controller)` を key に最新値を保持する。
- Pitch Bend: `(group, channel)` を key に最新値を保持する。

plan prefix を新位置から backward に走査し、各 key について最初に見つかったイベントだけを最新状態として採用する。position ちょうどにある最新状態は chase しない。そのイベントは通常の span event window が offset 0 で配送するため、chase で重複させない。older value も newer value に置き換えられているので chase しない。

Channel Pressure、Program Change、Poly Pressure は本 slice では再構成しない。Program Change には bank 選択との組合せ、Poly Pressure には note identity との結合、Channel Pressure には利用側の reset semantics があり、CC/Pitch Bend と同じ「最新値をそのまま再送する」契約へ安全に畳めないためである。これらは未対応として無視する。MIDI 2.0 per-note controller、registered controller、banked program change も対象外である。

## 配送順

1 回の discontinuity span の先頭 physical call での source 順は次で固定する。

1. ledger eviction による owed synthetic Note Off
2. 旧コンテキストの `release_all` synthetic Note Off
3. chase による controller state（chase source 内では CC/Pitch Bend が note より先）
4. chase による still-sounding note の再発火（同じ chase source 内で controller の後）
5. scheduled plan window の通常イベント
6. control chunk の held-value priming
7. control chunk の in-window chunk
8. live input

controller と note は 1 つの chase source に入るため source 間 tie-break ではなく、`chase_span_events` が返す category 順で並ぶ。category 内は backward-scan discovery order であり、同じ plan と position に対して deterministic である。bridge は `merge_call_events_with_generated_sources` を使い、eviction / release / chase だけを generated source として指定する。stable k-way merge 順は topological solver の入力と deterministic tie-break であり、same-key collision がある same-offset run では前述の constraint を満たす順へ再構成される。authored plan/chunk/live source の same-source order は崩れず、node path が生成する通常の discontinuity constraint では owed Note Off が再 attack に先行する。

## bounded loss と観測

走査は `CHASE_SCAN_BUDGET = 2048` events で打ち切る。note identity table は `NOTE_LEDGER_CAPACITY = 128`、controller state table は `CHASE_CONTROL_CAPACITY = 128`、chase 出力の最大数は `CHASE_EVENT_CAPACITY = 256` である。

loss は silent truncation にしない。

- `ChaseStats::untracked`: note table full で追跡できなかった note event 数
- `ChaseStats::controller_untracked`: controller table full で追跡できなかった CC/Pitch Bend event 数
- `ChaseStats::truncated`: caller scratch に入らず配送されなかった確定 chase event 数
- `ChaseStats::incomplete`: scan budget 未到達の可能性を示す incident flag
- `ChaseStats::duplicate_pitch_collapsed`: defined-loss normalization で再発火しなかった excess active Note On 数

bridge は capacity/budget 系の loss を `NodeReport::ChaseOverflow` に集約する。`incomplete` は失われた event 数ではなく incident なので 1 として数える。duplicate-pitch normalization は capacity/budget overflow ではないため `NodeReport::ChaseDuplicatePitchCollapsed` に分離し、両者を混同しない。

## generation と RT 契約

chase は `event_generation_matches` を通過した plan event だけを使う。bridge は span context の `plan_generation` を `PlanVault` から引き、その generation の plan prefix だけを再構成する。`PlanVault` は scheduler への install が受け入れられた plan を bridge 側で保持する authoritative keep-alive なので、due install が `run_callback` 内で適用されても、その最初の post-install span では新しい valid generation を chase できる。callback head の active-plan snapshot に依存すると、この install boundary が常に stale 判定になり、`last_ctx` 更新後は再試行されず silent loss になるため、その契約は採用しない。

retired generation の event を新 generation の再構成に混ぜない fail-closed 規則は変えない。generation が一致しない event は scan 内で除外し、vault に該当 generation がなければ chase set は空である。vault lookup は固定 capacity `PLAN_VAULT_CAPACITY = 64` の bounded linear scan で、allocation しない。

plan generation は node lifetime を通じた plan identity とする。`PlanVault` が hold-forever である以上、retired plan が残っていると generation だけでは plan を一意に決められない。したがって generation reuse は **同一 `Arc` の再 install に限り valid** とし、異なる `Arc` が既に vault へ保持された generation を再利用する install は scheduler へ渡す前に拒否する。legacy/unstamped install は `NodeReport::PlanGenerationConflict`、atomic scheduled group は `ScheduledControlRejectionKind::PlanGenerationConflict` を返し、どちらも Applied receipt を出さない。stamped install または stamped group item が同じ generation で既存 stamp namespace にも衝突する場合は、従来のより具体的な `ParamStampConflict` を優先する。いずれの typed rejection でも scheduler/vault/stamp へ partial effect を残さない。同一 `Arc` の再 install は vault 上 idempotent で追加 slot を消費せず、reactivation 後は同じ plan prefix を chaseできる。scheduler が live plan に対して行う same-generation different-plan rejection は残すが、bridge の vault-global rejection が retired generation collision を含む authoritative contract である。`PlanVault::install_checked` はこの identity rule を強制する唯一の install API であり、capacity full と generation conflict を区別できる。所有 `Arc` を consume して rejection 理由を失う legacy boolean API は公開面に残さない。checked API は input を borrow するので、rejection が caller の最後の参照を RT path で drop することもない。

stamp namespace は vault identity より厳しい。parameter write validation provenance を表す stamp は plan generation ごとに 1 件だけなので、同一 `Arc` の re-stamp であっても `ParamStampConflict` で拒否する。これは vault reuse を認める同一 `Arc` rule への例外ではなく、capability generation と plan generation の組を後から差し替えて RT gating の意味を変えないための intentional な制約である。変更済み dynamic-parameter plan は新しい plan generation を使う。

direct install の retry semantics も generation-strict である。control drain 後は vault clone が scheduler staging より先に行われ、scheduler staging が後で失敗しても hold-forever vault は rollback しない。したがって再試行は同一 `Arc` を使うか、新しい plan generation を mint しなければならず、別 `Arc` の同 generation rebuild は永久に conflict である。atomic scheduled group は core staging validation を vault/stamp commit より前に行うので、accepted 前に reject された group は vault/stamp effect を持たず、修正した新 group として retry できる。

`chase_span_events` は fixed-size table と caller-provided scratch だけを使い、allocation しない。走査 cost は `O(min(prefix, CHASE_SCAN_BUDGET) * (NOTE_LEDGER_CAPACITY + CHASE_CONTROL_CAPACITY))` で bounded である。scan は discontinuity span ごとに最大 1 回で、生成された release/chase は先頭 physical call にだけ乗る。bridge の merge scratch は `ChaseStats::EVENT_CAPACITY` を含む worst-case union で確保し、well-formed な chase が construction 上 truncate しないようにする。
