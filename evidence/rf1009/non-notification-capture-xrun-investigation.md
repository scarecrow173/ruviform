# Issue #1009 non-notification capture xrun contract 調査証跡

## 対象と範囲

- 対象 Issue: `scarecrow173/ruviform#1009`
- branch: `docs/1009-nonnotification-xrun-contract`
- 対象 SHA / base `origin/main`: `85a5397761cebc4a5d2e80534e14d105bc1fa844`（PR #1084 merge `36867def`、PR #1092 merge `8fcaa773` を含む。本 slice の変更は docs/evidence のみでコード差分なし）
- OS: Windows（local。canonical lane のみ実施）
- 実行日時: 2026-11-30（UTC）
- 実施者: Orca worker `orca_session_id:ada09c1d-0b67-4cc7-b99b-b614992927d8`、task `task_933ca6a3893f`、dispatch `ctx_02ec20850140`
- slice 区分: AC3 remediation contract design の partial docs/evidence-only slice。driver/harness/controller/schema の実装変更、provisioned workflow_dispatch、manual CI、capability matrix/runbook の実測値更新は行っていない。Issue #1009 を close せず、AC3/AC4/AC5/AC6 の完了を主張しない

本書は調査 evidence と検証記録だけを記録する。typed Xrun、forward frame-position gap、`ClockDiscontinuity`、negative sample gap の oracle は緩めていない。driver trace、workflow success、registry write/readback、cleanup success、diagnostic event presence を typed xrun oracle の代替にしない。output render underrun は正式 Unsupported であり、input capture の結論を output へ流用しない。

## 出発点（確定済み前提として扱う事実）

- run `46377993502` attempt 1 で positive/negative は両方 Fail（typed xrun 0、`ClockDiscontinuity` 0、forward frame-position gap 0、negative sample gap なし）。
- target capture stream は non-notification `AllocateAudioBuffer`（requested/actual 12288 bytes、notification count 0、notification interval 0 ms、`STATUS_SUCCESS`）を使い、notification registration 0、timer skipped-zero-interval、completion/packet counter 0、zero-range non-derivation が `0x1006`-`0x100A` で直接観測された。一次記録は `evidence/rf1009/input-xrun-allocation-mode-trace.md`。
- remediation fix は未実装であり、notification enablement、position-accounting redesign、notification-independent content gap contract が残件だった。本書はその 3 残件に対する調査 evidence である。

## 参照一次資料

### repo 内（read-only。行番号は base SHA `85a5397761cebc4a5d2e80534e14d105bc1fa844` 時点）

| 資料 | 参照箇所 | 用途 |
| --- | --- | --- |
| `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` | `AllocateBufferWithNotification`（:829 以降）、zero range 導出（:938-:965）、`m_ulNotificationsPerBuffer = NotificationCount_`（:935）、non-notification `AllocateAudioBuffer`（:1214 以降、`:1207`-`:1209` の range 0 初期化、`:1283` の `m_ulNotificationsPerBuffer = 0`）、notification 専用 packet interface の `STATUS_NOT_SUPPORTED`（:1413、:1514、:1605、:1624）、capture reset（:1700-:1719）、timer arm/skipped-zero-interval（:1895-:1945 付近）、`WriteBytes` の byte-range zero-fill（:2092 以降、:2115、:2142-:2176） | driver 内部機構の fact |
| `crates/ruviform-audio-device/src/wasapi_input.rs` | `IAudioClient::Initialize` が `AUDCLNT_SHAREMODE_SHARED` + `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` で呼ばれる箇所、`buffer_duration_100ns`（:352-:368） | N1 の client contract fact |
| `crates/ruviform-audio-device/tests/virtual_endpoint.rs` | xrun oracle counters（:1271-:1284）、positive/negative verdict 評価（:1336-:1397 付近）、`rf1009-xrun-observation/v1`（:1149）、`run_rf1009_xrun_case`（:2999 以降） | oracle 非緩和の境界確認 |
| `tools/virtual-audio-driver/Invoke-XrunCases.ps1` | schema 検証（:722-:739）、`injection.start_packet`/`packet_count` の emit（:759-:763）、oracle counter（:764-:775）、cleanup vocabulary 検証（:736） | schema/単位の現行意味 |
| `docs/designs/issue-1009-virtual-xrun-injection.md` | D1-D9、allocation-mode cause-isolation 節、run `46377993502` 記録 | 既存設計との整合 |
| `docs/designs/issue-1009-output-render-underrun.md` | 正式 Unsupported 判断 | output への流用禁止確認 |
| `evidence/rf1009/input-xrun-allocation-mode-trace.md` | run `46377993502` の直接観測 | 出発点 |
| `evidence/rf1009/input-xrun-portcls-trace.md` | H1/H2 reject、H3 confirm、H4/H6 unresolved | 前段調査 |
| `evidence/rf1009/xrun-driver-injection.md` | realtime invariant review | invariant 制約 |

### 外部公開契約（access date はすべて 2026-11-30）

| 資料 | URL / 該当箇所 | 用途 |
| --- | --- | --- |
| `IMiniportWaveRTStream::AllocateBufferWithNotification` | `https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/portcls/nf-portcls-iminiportwavertstream-allocatebufferwithnotification`。NotificationCount の有効値は 1 または 2。client が `KSPROPERTY_RTAUDIO_BUFFER_WITH_NOTIFICATION` で notification 付き buffer を要求し、event notification が不要なら `AllocateAudioBuffer` が使われる | N1。allocation method は OS/audio engine 側 client が選択し、miniport が選ぶ契約ではないことの根拠 |
| `IAudioCaptureClient::GetBuffer` | `https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer`。`pu64DevicePosition` は stream 先頭からの audio frame 数、`AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` は Windows 7 以降で glitch detection に使用可能 | N2/N4。adapter の frame_position oracle の公開根拠 |
| shared-mode event-driven capture（Microsoft Learn の capture shared event driven 系トピック） | shared-mode capture は `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` で event-driven にできるが、これは client 側の待機契約であり kernel allocation mode を指定するものではない | N1。client contract と kernel contract の分離 |
| `KSPROPERTY_AUDIO_POSITION` | capture では PlayOffset が record position、WriteOffset が read position。looped buffer では buffer-relative offset として wrap する | N2。利用可能な position surface |
| `KSPROPERTY_RTAUDIO_GETREADPACKET` 系 | packet ベースの読取 interface。capture overflow 時に driver は最古データの drop/overwrite と内部 packet counter 前進が許容されるが、この packet interface 自体は notification mode の契約 | N2。completion/packet progression が non-notification では使えないことの根拠 |
| cpal upstream source | cpal 0.18.2（`src/host/wasapi/stream.rs`、既存設計書で引用済みの commit 系）。WASAPI input は `DATA_DISCONTINUITY` を `ErrorKind::Xrun` に写す portable path を持つが ruviform は native path を使う。cpal は kernel allocation mode を選択する surface を持たない | N1/N4 |

## N1: notification mode 利用可否

### fact

1. ruviform adapter の WASAPI native input はすでに shared-mode + `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` で初期化している（`wasapi_input.rs` の `Initialize` 呼出）。それでも run `46377993502` では kernel 側が non-notification `AllocateAudioBuffer` であった。
2. Microsoft 契約では、notification 付き buffer は OS 側 client が `KSPROPERTY_RTAUDIO_BUFFER_WITH_NOTIFICATION` を要求した場合にだけ使われ、どちらを要求するかは client（shared-mode では Windows audio engine）が決める。miniport driver は両方を実装する必要があり、選択権を持たない。
3. shared-mode ではアプリケーションは kernel stream の直接の client ではない。アプリケーションの EVENTCALLBACK は engine→client 間の契約であり、driver→engine 間の DMA notification 契約とは別層である。

### inference

1. shared-mode capture で notification allocation を得る公開 contract surface は adapter/cpal/harness 側に存在しない。WASAPI initialize flags、buffer duration、cpal の利用形態を変えても engine の allocation-mode 選択は変わらない。
2. driver が non-notification `AllocateAudioBuffer` を失敗させることは shared-mode capture そのものを壊すだけであり、notification へ fallback する公開契約上の保証はない。remediation ではない。
3. exclusive mode/raw/offload 系では allocation mode が変わり得るが、それは stream contract 自体の変更であり「adapter/cpal/harness/OS contract を変えずに」という前提を満たさない。

### unresolved

1. Windows のバージョン/構成（low-latency shared mode、offload 等）で shared-mode capture が notification allocation を使う事例があるか。公開契約では確定できない。ただし仮に存在しても engine 内部の選択であり外部制御契約ではないため、N1 の結論を変えない。後続で実測する価値は低い（不要命題に近いが、positive remediation の方向次第では参考実測になり得る）。
2. non-notification allocation 失敗時に OS が notification path へ fallback するか。公開契約に根拠なし。実測しても undocumented 挙動への依存になるため remediation の根拠にしない（不要命題）。

### 結論

shared-mode capture では kernel WaveRT notification mode を adapter/cpal/harness/OS contract を変えずに利用**できない**。阻止層は Windows audio engine/PortCls の allocation-mode 選択である。cpal、ruviform harness、driver lease のいずれにも、公開契約に基づく有効化手段がない。

## N2: non-notification position accounting

### fact

1. non-notification では completion/packet progression が存在しない。`GetReadPacket`/`SetWritePacket`/`GetPacketCount`/`GetOutputStreamPresentationPosition` は `m_ulNotificationsPerBuffer == 0` で `STATUS_NOT_SUPPORTED` を返す（`minwavertstream.cpp:1413`、`:1514`、`:1605`、`:1624`）。packet interface は notification mode 専用である。
2. 残る公開 surface は `KSPROPERTY_AUDIO_POSITION`（capture: PlayOffset=record position、WriteOffset=read position、looped buffer では wrap する buffer-relative offset）、ring buffer 内容、presentation position/timestamp correlation である。
3. run `46377993502` では completion index/packet counter が 0 のまま linear/presentation position だけが進んだ（`0x1009`）。position は進むが、それはデータ欠損を意味しない。
4. capture overrun は本質的に consumer-side loss であり、source clock が進む間に consumer が読み損なうことで配送 frame position 系列に前方 gap が生じる。notification mode では completion notification 抑止が client pacing を止めてこれを決定的に作れた。

### inference（各方式の反証。採用しなかった解釈を含む）

1. **zero-fill/write-through**: 内容欠損であり position gap を生じない。drop/loss ではなく content gap（negative control の領域）。positive の表現には使えない。
2. **position stall（report を一時停止して後で jump）**: report 中の position が真の record position でない時点で `KSPROPERTY_AUDIO_POSITION` 契約と矛盾する。audio engine が position を polling するか自前 timeline で外挿するかは undocumented であり、consumer の読取停滞を決定的に作れない。engine が backlog を overrun とみなす条件も公開契約にない。
3. **forward position jump**: skipped 区間の ring 内容が未記入/stale になり position-ring 対応が壊れる。jump に timestamp を伴わせればそれは時間経過であって drop ではなく、伴わせなければ position/timestamp correlation が壊れる。
4. **backward jump/regression**: clock regression は `ClockDiscontinuity` の領域であり overrun ではない。ring 内容の重複/上書きで sample 列も壊れる。
5. **duplicate/overlap**: missing frame の意味を持たない。そもそも loss を表さない。
6. **consumer の自然な遅延への依存**: driver は consumer pacing を制御できず deterministic でない。

### unresolved

1. audio engine が forward position jump（特に buffer size を超える jump）を overrun として検出し、`AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` や client 観測可能な device_position gap を出すか。公開契約だけでは確定できず、positive remediation の方向が実験的経路を含む場合にだけ後続 provisioned 実験で測定する必要がある（条件付きで実測必要命題）。
2. shared-mode capture の `GetBuffer` device_position が driver の presentation position/linear byte position のどれにどう写像されるか。現行 evidence は連続進行だけを示し、jump 時の写像は未測定（同上の条件付き命題）。

### 結論

non-notification shared-mode capture では、audio engine position・ring buffer position・timestamp correlation のどの組合せでも、それらを壊さずに missing frame/drop を表すことは**できない**。deterministic な positive capture-overflow-drop 注入は contract 上成立しない。これは公開契約に基づく設計判断であり、undocumented 挙動の実測可能性を否定するものではないが、その採用は Coordinator 判断とする。

## N3: notification-independent content gap contract

### fact

1. zero-fill の実行系はすでに position/byte-range 駆動である。`WriteBytes` は `m_ullXrunWriteBytePosition` と `m_ullXrunZeroStartByte`/`m_ullXrunZeroEndByte` の比較だけで zero chunk を切り替え、notification count/completion index を参照しない（`minwavertstream.cpp:2092` 以降、`:2115`、`:2142`-`:2176`）。
2. notification 依存なのは range の**導出**だけである。`packetBytes = RequestedSize / NotificationCount` から `start_packet`/`packet_count` を byte 換算する処理は `AllocateBufferWithNotification` 内にだけあり（`:948`-`:965`）、non-notification `AllocateAudioBuffer` では range は 0 のまま（`:1207`-`:1209`）。
3. `m_ullXrunWriteBytePosition` は byte displacement から進み allocation mode に依存しない。capture の STOP/reset では xrun state とともに 0 へ戻る（`:1700`-`:1719`）。

### inference

1. 単位比較: byte は driver 表現と一致するが schema 意味が format 依存になる。time は rate 依存の除算と丸め規則を要し、stream 時間と壁時計の混同を招く。明示 frame quantum は format 非依存で adapter の frame_position と同じ量子であり、frame→byte は `nBlockAlign` の整数乗算だけで端数が出ない。
2. したがって schema 単位は明示 frame quantum（`start_frame`/`frame_count`、半開区間）が適切で、driver 内部表現は allocation 時に変換済みの byte range とする。quantum を notification completion 数や byte から推測しない既存原則と整合する。
3. frame index は 32bit を超え得るため、registry 幅（DWORD では不足し得る）と schema 幅は implementation slice で設計する必要がある。

### unresolved

1. zero-fill された byte が shared-mode の processing（format conversion 等）を経て client PCM でそのまま無音として観測されるか。negative case の Pass 判定に必要であり、implementation 後の provisioned 実走で確認する（実測必要命題）。
2. v1/v2 併記期間の schema 解釈の具体的な移行形（新版 `rf1009-xrun-case/v2` か v1 additive か）。design 上は両方を候補として残し、implementation slice で確定する。

### 結論

content gap zero-fill は notification count/interval から分離**できる**。schema 単位は明示 frame quantum とし、`rf1009-xrun-case/v1` の `start_packet`/`packet_count`（notification completion 単位）の意味は変えない。移行は後続 implementation slice の作業であり、cleanup vocabulary（`cleared`/`clear_failed`/`not_applicable`）、case result 語彙、control surface、reload boundary は変えない。

## N4: typed oracle との整合

### fact

1. positive verdict は typed Xrun >= 1、forward frame-position gap >= 1、`ClockDiscontinuity` >= 1、callback 継続、unexpected error なしを同時に要求する（`virtual_endpoint.rs:1336`-:1397 付近）。negative verdict は sample gap 検出かつ typed Xrun 0 / discontinuity 0 を要求する。
2. controller の schema 検証は cleanup vocabulary と case result 語彙を固定し（`Invoke-XrunCases.ps1:735`-:737）、diagnostic event は `diagnostics` セクションに隔離される（`:780`-:789）。

### inference / 結論

1. 本 slice の結論は oracle の緩和ではなく注入経路の存否の確定である。positive case が contract 上成立しないことは AC3 を Pass にしない理由であり、Pass 条件を下げる理由ではない。
2. position/diagnostic/zero-fill observability、driver trace、workflow success、registry write/readback、cleanup success を Pass oracle に昇格しない。driver trace は cause-isolation diagnostics であり、typed xrun の代替にしない。diagnostic を Pass oracle にしない理由は、それらが adapter/consumer 契約への到達を示さず、注入機構の内部事実でしかないためである。

## N5: 最小 bounded fix 境界

### fact / inference

1. content gap negative case については、rf#1034 protected paths（`adapter.cpp`、`common.cpp`、`common.h`、`RvfVirtualAudio.vcxproj`、`WmiControlProbe.*`、`crates/ruviform-audio-test/tests/os_endpoint.rs`、`evidence/rf1034/**`）を避けた最小 bounded fix が contract 上存在する。候補ファイル: `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp`/`.h`（non-notification path での zero range 導出）、`tools/virtual-audio-driver/Invoke-XrunCases.ps1`（schema/単位移行・registry 投入）、`crates/ruviform-audio-device/tests/virtual_endpoint.rs`（harness 側の単位移行。`os_endpoint.rs` ではない）。
2. positive overflow case については、N2 のとおり contract 上成立する bounded fix が存在しない。存在し得る経路は stream contract 変更、undocumented 挙動への依存、positive case の再定義のいずれかであり、すべて scope 外/Coordinator 判断である。
3. RT invariant: zero range 等の派生値計算・frame→byte 変換・範囲検証は allocation/初期化時（PASSIVE_LEVEL）にだけ行い、RT path では整数比較のみ・allocation-free・O(1)・DISPATCH_LEVEL で floating point を使わない。byte/frame 変換は乗算のみで除算を RT path に入れない。

### unresolved / escalation 条件

1. positive remediation の方向（stream contract 変更 / undocumented 挙動の実測採用 / positive case 再定義）は Coordinator escalation。Worker 判断で undocumented 挙動に依存する実装を進めない。
2. 将来の調査で protected paths の変更が必要と判明した場合は実装せず SERIAL-AFTER 相当として Coordinator へ返す。

### 結論

content gap negative case の partial remediation は bounded fix が存在する。positive overflow case は存在せず escalation / SERIAL-AFTER 条件。negative のみの修正は AC3 全体を Pass にしない。

## N6: public contract の不確実性の分類

### 後続で実測が必要な命題

1. implementation 後、frame quantum で zero-fill された区間が client PCM で sample gap として観測され、typed Xrun/`ClockDiscontinuity` を伴わないこと（negative case Pass 判定そのもの。provisioned 実走で確認）。
2. positive remediation の方向に実験的経路が選ばれた場合に限り: audio engine の overrun 検出閾値、`DATA_DISCONTINUITY` 発火、device_position jump の client 観測可能性。

### 実測不要な命題（公開契約または本調査で確定済み/判断不要）

1. client 側 EVENTCALLBACK と kernel notification mode の関係 — run `46377993502` と公開契約で確定済み。
2. non-notification allocation 失敗時の OS fallback — 公開契約に根拠がなく、仮に動いても undocumented 依存になるため remediation の根拠にしない。
3. packet interface（`GetReadPacket` 等）の non-notification での利用 — driver 実装と公開契約の両方で notification 専用と確定。

## schema/単位移行方針と後続 slice のファイル境界

- 現行 `rf1009-xrun-case/v1` の `start_packet`/`packet_count` は notification completion 単位のまま維持。frame quantum（`start_frame`/`frame_count`）への移行は `v2` 新設か v1 additive 拡張かを implementation slice で確定し、単一 slice で driver/controller/harness/schema を原子的に移行する。併記期間の暗黙換算は禁止。
- 後続 implementation/gate slice で必要な evidence: branch-ref `virtual-audio-driver-probe.yml` 実走の run id/attempt/artifact/case JSON/driver trace decode（`0x1001`-`0x100A`）/cleanup provenance。content gap implementation slice では negative case Pass を typed oracle で確認する。positive remediation slice は escalation 回答後にだけ起こす。

## canonical 検証レーン記録

対象 OS: Windows。いずれも docs/evidence-only slice の正規検証。ローカル検証であり、merge 後 CI による統合検証とは別である。

| lane | コマンド | exit code | verdict | 要点 |
| --- | --- | --- | --- | --- |
| fmt-check | `mise run fmt-check` | 0 | Pass | rustfmt 差分なし。docs/evidence-only で Rust 差分はないが lane は完走 |
| prek | `mise exec -- prek run --all-files` | 0 | Pass | 全 hook pass。Markdown/frontmatter/構成の軽量検査を含む |

## pstack Verification の分類

- Runtime Verification: canonical 2 lane（`mise run fmt-check` exit 0 Pass、`mise exec -- prek run --all-files` exit 0 Pass）。docs/evidence-only の変更範囲に対する runtime 検証はこの 2 本が正規である。
- Formal Verification: NotApplicable。docs/evidence-only であり、形式検証の対象となる実装・モデル変更がない。
- pstack session subagent review: NotRun。本 slice のユーザー指定で direct worker が必須であり、subagents/swarm/poteto-agent/cheaper/`run_subagent` が禁止されているため、session subagent review は実施できない。

## 実施しなかった検証

| lane | 区分 | 理由 | 後続 |
| --- | --- | --- | --- |
| `mise run check/lint/test ruviform-audio-device`、`lint-audio-real-input` | NotApplicable | Rust/adapter/harness 実装非変更 | implementation slice |
| `mise run test -- ruviform-audio-device --features real-device --test virtual_endpoint xrun -- --test-threads=1` | NotRun | harness/test 実装非変更かつ provisioned/manual execution 禁止 | implementation/gate slice |
| `mise run test-ci-daily`、`test-ci-tracker` | NotApplicable | workflow/CI 設定非変更 | workflow 変更が必要になった場合のみ再評価 |
| `mise run build-vaudio-driver` | conditional NotApplicable | driver source 非変更。local WDK 不在の確認をもって pass/fail とみなさない | implementation slice |
| actionlint `virtual-audio-driver-probe.yml` | conditional NotApplicable | workflow 非変更 | workflow 変更時のみ |
| branch-ref provisioned 実走 | NotRun（本 slice では禁止） | docs/evidence-only のため workflow_dispatch/manual CI 禁止 | implementation merge candidate branch |

## 次 slice への残件

1. content gap frame quantum implementation slice: `minwavertstream.cpp`/`.h`、`Invoke-XrunCases.ps1`、`virtual_endpoint.rs`、schema 移行を lease に取り、negative case を provisioned で Pass へ持ち込む。AC3 の negative 部分の evidence 採取。
2. positive overflow remediation slice: Coordinator escalation への回答（stream contract 変更 / undocumented 挙動の実測採用 / positive case 再定義）に基づき方向確定後に起こす。実測なしに実装しない。
3. gate slice: capability matrix/runbook の xrun 行を provisioned 実測値で最終更新し、未対応部分を NotRun/Unsupported と区別する。docs index は Coordinator が統合時に整備する。
