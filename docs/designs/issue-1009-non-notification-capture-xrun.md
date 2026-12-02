---
id: "DESIGN-1009NnCapXrunK3mQwZ"
type: "design"
status: "draft"
title: "non-notification capture における xrun 注入契約（Issue #1009）"
created: "2026-11-30"
updated: "2026-12-02"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1009"
  changes:
    added:
      - type: "file"
        path: "docs/designs/issue-1009-non-notification-capture-xrun.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "POLICIES.md"
    - "docs/designs/issue-1009-output-render-underrun.md"
    - "docs/designs/issue-565-wasapi-input-frame-position-design.md"
    - "evidence/rf1009/non-notification-capture-xrun-investigation.md"
    - "evidence/rf1009/input-xrun-allocation-mode-trace.md"
    - "docs/designs/issue-1009-positive-overflow-redefinition.md"
  refines:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
  refined-by:
    - "docs/designs/issue-1009-positive-overflow-redefinition.md"
  derives-from:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "POLICIES.md"
  defers: []
  deferred-by: []
---

# non-notification capture における xrun 注入契約（Issue #1009）

## Context

run `46377993502` attempt 1 で、target capture stream が non-notification の `AllocateAudioBuffer` を使い、notification registration 0、timer skipped-zero-interval、completion/packet counter 0、zero-range non-derivation が直接観測された。positive `capture-overflow-drop-input` と negative `capture-content-gap-input-negative` は両方 Fail のままである。`docs/designs/issue-1009-virtual-xrun-injection.md` は、この実測に対して (a) notification enablement の契約調査、(b) position-accounting redesign、(c) notification-independent content gap contract の 3 件を残件として明示した。

本書はその 3 残件に対する判断の正本である。docs/evidence-only slice の設計文書であり、driver/harness/controller/schema の実装、provisioned 実走、capability matrix/runbook の更新は行わない。typed Xrun、forward frame-position gap、`ClockDiscontinuity`、negative sample gap の既存 oracle、`rf1009-xrun-case/v1`、cleanup vocabulary の意味は変えない。output render underrun の正式 Unsupported 判断（`docs/designs/issue-1009-output-render-underrun.md`）も変えず、input capture の結論を output へ流用しない。

## 確定事項

| ID | 決定 | 結論 |
| --- | --- | --- |
| NN1 | 出発点の固定 | run `46377993502` で観測された non-notification `AllocateAudioBuffer` 原因と positive/negative Fail を覆さない。本書の判断はすべてこの実測を前提とする |
| NN2 | notification mode の結論 | shared-mode capture では kernel WaveRT notification mode を adapter/cpal/harness/OS contract を変えずに利用できない。阻止層は Windows audio engine/PortCls の allocation-mode 選択であり、client 側の `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` は kernel allocation mode を決定しない。公開契約だけでは確定できない残余は unresolved として evidence に分類する |
| NN3 | positive overflow の結論 | non-notification shared-mode capture では、公開契約上矛盾なく missing frame/drop を表す position-accounting semantics を定義できない。deterministic な positive capture-overflow-drop 注入は contract 上成立しない。position stall/jump/duplicate/regression のいずれも、position・ring buffer・timestamp correlation の少なくとも 1 つを破るか、driver が制御できない consumer 側の読取停滞を前提とする |
| NN4 | content gap の結論 | content gap zero-fill は notification count/interval から分離できる。schema 上の単位は明示 frame quantum（`start_frame`/`frame_count`）とし、driver 内部では allocation 時に byte range へ整数変換する。現行 `rf1009-xrun-case/v1` の `start_packet`/`packet_count` は notification completion 単位のまま変えず、frame quantum への移行は後続 implementation slice の schema/単位移行作業とする |
| NN5 | oracle 非緩和 | typed Xrun、forward frame-position gap、`ClockDiscontinuity`、negative sample gap の役割を維持する。position/diagnostic/zero-fill observability、driver trace、workflow success、registry write/readback、cleanup success を Pass oracle に昇格しない |
| NN6 | realtime invariant | frame quantum implementation でも、zero range 等の派生値を allocation 時（PASSIVE_LEVEL）にだけ計算し、RT path では整数比較のみ・allocation-free・bounded・DISPATCH_LEVEL で floating point を使わない。frame→byte 変換や端数検証を RT path に入れない。RT invariant の実装証拠は implementation slice の review/provisioned evidence で記録する |
| NN7 | 最小 bounded fix 境界 | content gap negative case については、rf#1034 protected paths を避けた最小 bounded fix が contract 上存在し、implementation slice で frame quantum として実装された。positive overflow case については contract 上成立する bounded fix が存在しない。2026-12-02 の判断で、non-notification shared-mode capture の positive case は正式 Unsupported へ再分類された。正本は `docs/designs/issue-1009-positive-overflow-redefinition.md` |
| NN8 | escalation 条件 | positive overflow の remediation に stream contract 変更（exclusive mode 等）、adapter/cpal/harness 契約変更、または undocumented な OS 挙動への依存が必要になる場合は実装しない。この escalation は 2026-12-02 に Option 3（positive case 再定義）の採用で解消され、production contract を変えず正式 Unsupported とする判断へ収束した。`drivers/rvf-virtual-audio/adapter.cpp`、`common.cpp`、`common.h`、`RvfVirtualAudio.vcxproj`、`WmiControlProbe.*`、`crates/ruviform-audio-test/tests/os_endpoint.rs`、`evidence/rf1034/**` の変更は引き続き本 slice の範囲外とする |

## NN2: notification mode 利用可否の根拠

### fact

- adapter の WASAPI native input はすでに `AUDCLNT_SHAREMODE_SHARED` + `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` で `IAudioClient::Initialize` している（`crates/ruviform-audio-device/src/wasapi_input.rs` の `Initialize` 呼出）。それにもかかわらず run `46377993502` では kernel 側が non-notification `AllocateAudioBuffer` であった。client 側 event-driven shared mode は kernel WaveRT notification mode を意味しない。
- Microsoft の `IMiniportWaveRTStream::AllocateBufferWithNotification` 契約では、notification あり buffer は client が `KSPROPERTY_RTAUDIO_BUFFER_WITH_NOTIFICATION` で要求した場合に使われ、notification が不要な場合は `AllocateAudioBuffer` が使われる。NotificationCount の有効値は 1 または 2 である。どちらを要求するかは OS/audio engine 側の client が選択し、miniport driver が選択する契約ではない。
- shared-mode では kernel stream の直接の client は Windows audio engine であり、アプリケーションではない。アプリケーションの EVENTCALLBACK は engine→client 間の event 契約であり、driver→engine 間の DMA notification 契約とは別層である。

### inference

- shared-mode capture で notification allocation を得る公開 contract surface は client 側に存在しない。cpal や ruviform harness が WASAPI initialize flags を変えても engine の allocation-mode 選択は変わらない。
- non-notification `AllocateAudioBuffer` を driver が失敗させることは shared-mode capture そのものを壊すだけであり remediation ではない。notification へ fallback する保証は公開契約にない。
- exclusive mode や low-latency/offload 系の経路では allocation mode が変わり得るが、それは stream contract 自体の変更であり、「adapter/cpal/harness/OS contract を変えずに」という前提を満たさない。

### unresolved

- Windows のバージョン・構成（low-latency shared mode、offload、raw 等）の組合せで shared-mode capture が notification allocation を使う事例があるか。公開契約だけでは確定できないが、仮に存在しても engine 内部の選択であり外部から制御する契約ではないため、本判断を変えない。
- non-notification allocation の失敗に対し OS が notification path へ fallback するか。公開契約に根拠がなく、実測しても undocumented 挙動への依存になるため remediation の根拠にしない。

## NN3: non-notification position accounting の検討と反証

capture overrun は本質的に consumer-side の loss である。source（driver）の capture clock が進み続ける間に consumer（audio engine/client）がデータを読み損ない、配送される frame position 系列に前方 gap が生じる。notification mode では、completion notification の抑止が client の pacing を止め、この状況を決定的に作れた。non-notification mode では completion/packet progression 自体が存在しない。`GetReadPacket`/`SetWritePacket`/`GetPacketCount`/`GetOutputStreamPresentationPosition` は `m_ulNotificationsPerBuffer == 0` で `STATUS_NOT_SUPPORTED` を返し（`drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp:1413`、`:1514`、`:1605`、`:1624` 付近）、packet interface は notification mode 専用の契約である。

残る公開 surface は `KSPROPERTY_AUDIO_POSITION`（capture では PlayOffset=record position、WriteOffset=read position、looped buffer では buffer-relative offset）、ring buffer 内容、presentation position/timestamp correlation だけである。この組合せで missing frame/drop を表す各方式を検討する。

| 方式 | 意味 | 破るもの / 限界 | 採否 |
| --- | --- | --- | --- |
| zero-fill/write-through（内容を零または有効データで埋め、position は連続） | 内容欠損。position gap は生じない | forward frame-position gap が生じないため drop/loss ではない。これは content gap であり negative control の領域 | drop 表現として不採用 |
| position stall（GetPosition の report を一時停止し、後で真の位置へ jump） | consumer に「新データなし」を偽装して読取を止め、後で overrun を誘発する意図 | report 中の position が真の record position でない時点で `KSPROPERTY_AUDIO_POSITION` 契約違反。audio engine が position を polling するか自前の timeline で外挿するかは undocumented であり、読取停滞を決定的に作れない。engine が backlog を overrun とみなす閾値（buffer size 超過等）も公開契約にない | 不採用 |
| forward position jump（position を余分に進める） | 欠損 frame 分だけ位置を前へ進める | skipped 区間の ring buffer 内容が未記入または stale になり、position と ring 内容の対応が壊れる。jump 分を timestamp が伴わず進めると position/timestamp correlation が壊れ、伴わせるなら jump は「時間経過」であって drop ではない | 不採用 |
| backward jump / regression で再 anchor | 一度巻き戻して読み直しを促す | clock regression は `ClockDiscontinuity` の領域であり overrun ではない。ring 内容の重複/上書きで sample 列も壊れる | 不採用 |
| duplicate/overlap（同じ ring 領域を再配送させる） | 重複は gap の反対であり loss を表さない | そもそも missing frame の意味を持たない | 不採用 |
| consumer の自然な遅延への依存 | buffer が小さく engine が遅れれば自然 overrun が起きる | driver は consumer の pacing を制御できず、決定的注入の要件を満たさない | 不採用 |

結論として、non-notification shared-mode capture では、audio engine position・ring buffer position・timestamp correlation のどの組合せでも、それらを壊さずに missing frame/drop を表すことはできない。completion/packet progression は利用できず、position 系列を人為的に操作するすべての方式は position-ring-timestamp correlation の少なくとも 1 つと矛盾するか、driver が制御できない consumer 側の読取停滞を前提とする。したがって positive capture-overflow-drop case の deterministic 注入は contract 上成立しない。

この結論は「不可能であることの数学的証明」ではなく、公開契約に基づく設計判断である。 undocumented な audio engine 挙動（例: report position の jump に対する overrun 検出と `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` の発火）に依存する実験的経路は否定しないが、それを contract として採用するかどうかは実測のうえ Coordinator 判断とする（NN8）。

## NN4: notification-independent content gap contract

### fact

- zero-fill の実行系はすでに position/byte-range 駆動である。`WriteBytes` は `m_ullXrunWriteBytePosition`（stream 先頭からの byte 位置）と `m_ullXrunZeroStartByte`/`m_ullXrunZeroEndByte` の比較だけで zero chunk を切り替え、notification count や completion index を参照しない（`minwavertstream.cpp:2092` 以降の `WriteBytes`、特に `:2115`、`:2142`-`:2176`）。
- notification 依存なのは zero range の**導出**だけである。現行の導出は `AllocateBufferWithNotification` 内にだけあり、`packetBytes = RequestedSize / NotificationCount` から `start_packet`/`packet_count` を byte へ換算する（`minwavertstream.cpp:948`-`:965`）。non-notification `AllocateAudioBuffer` では range は 0 のままである（`:1207`-`:1209`）。
- `m_ullXrunWriteBytePosition` は byte displacement から進み、allocation mode に依存しない。

### 結論: 明示 frame quantum への分離

content gap zero-fill は notification-independent な contract へ分離できる。単位の比較は次のとおり。

| 単位 | 長所 | 短所 | 採否 |
| --- | --- | --- | --- |
| byte | driver の position 表現と一致し変換不要 | format（channel/block align）依存で schema 意味が読みにくい。frame 境界への align 検証が schema 利用者へ漏れる | 内部表現として採用、schema 単位として不採用 |
| time（ms/100ns） | 人間が読みやすい | sample rate 依存の除算と端数処理が必要。丸め規則を schema に埋め込む必要があり、stream 時間と壁時計の混同を招く | 不採用 |
| 明示 frame quantum（`start_frame`/`frame_count`） | format 非依存で意味が明確。adapter の frame_position と同じ量子。byte 変換は `nBlockAlign` の整数乗算だけで端数が出ない | frame index が 32bit を超え得るため schema/registry 幅の設計が必要 | schema 単位として採用 |

設計判断:

1. schema 上の注入区間は stream 開始からの capture frame index の半開区間 `[start_frame, start_frame + frame_count)` で表す。quantum を notification completion 数や byte から推測しない。この方針は implementation slice で確定し、negative case の authoritative unit は `capture-frame` である。
2. driver は allocation 時（PASSIVE_LEVEL）に `start_frame * nBlockAlign`、`frame_count * nBlockAlign` を整数で計算し、内部の byte range へ変換する。overflow・`nBlockAlign == 0`・範囲外入力は fail-closed に zero-fill を無効化し、RT path では既存どおり byte 位置の整数比較だけを行う。
3. zero-fill の内容・target pin（`eMicInDevice` + `KSPIN_WAVEIN_HOST` loopback capture pin）・negative control としての意味は変えない。position/notification/timestamp を content gap が変えてはいけない。

### schema/単位の移行方針

- 現行 `rf1009-xrun-case/v1` の `injection.start_packet`/`packet_count` は notification completion 単位としての意味を維持し、本書では変更しない。
- frame quantum への移行は implementation slice で `rf1009-xrun-case/v1` additive 拡張として確定した。positive case では `authoritative_unit="notification-completion"` と `start_packet`/`packet_count`、negative case では `authoritative_unit="capture-frame"` と `start_frame`/`frame_count` を持ち、反対側 unit の field は null とする。packet 単位と frame 単位を暗黙に換算しない。
- registry surface は `REG_QWORD` の `RvfXrunStartFrame`/`RvfXrunFrameCount` で確定した。`start_frame <= 2^40-1`、`1 <= frame_count <= 2^20` とし、型不一致・0 count・範囲外・frame end overflow は partial injection を行わず disabled に正規化する。controller は scenario 1/2 で必要な単位だけを書き込み、反対側値を消去する。readback/cleanup は legacy packet values と frame values の両方を対象にする。
- cleanup vocabulary（`cleared`/`clear_failed`/`not_applicable`）、case result 語彙、`injection.control_surface`、reload boundary は変えない。

## NN5: oracle 非緩和の境界

- typed `DeviceError::Xrun` は input capture overflow の必須 Pass oracle のままである。positive case が contract 上成立しないという本書の結論は、oracle の緩和ではなく注入経路の不存在の確定である。AC3 を Pass にしない。
- zero-fill が byte range で発火したという driver diagnostic、position progression snapshot、cleanup success、registry readback はいずれも cause-isolation diagnostics であり、Pass/Fail を決めない。negative case の Pass は従来どおり sample gap 検出かつ `Xrun=0`/`ClockDiscontinuity=0` の adapter 観測でだけ判定する。
- position-accounting 実験が将来行われても、driver trace や controller 側の注入成功だけをもって typed xrun を主張しない。`Xrun` 判定の根拠は adapter が観測する forward frame_position gap と error callback だけである。

## NN6: realtime invariant の contract 制約

後続 implementation が満たすべき制約を contract として固定する。

1. zero range 等の派生値の計算、frame→byte 変換、範囲検証、registry 値の snapshot 解釈は allocation/初期化時（PASSIVE_LEVEL）にだけ行う。RT path（`WriteBytes`/`UpdatePosition`/`TimerNotifyRT`、DISPATCH_LEVEL 相当）では行わない。
2. RT path の注入判定は整数比較のみ・allocation-free・O(1)。除算・浮動小数点・文字列構築・ログフォーマットを入れない。ETW diagnostic emit は既存の bounded cap 付き経路に倣い、per-byte/per-frame の無制限 event を出さない。
3. floating point state を DISPATCH_LEVEL で使わない。byte/frame 変換は整数乗算で除算を伴わない形に設計する（frame→byte は乗算のみ。byte→frame の逆変換は RT path に不要）。
4. stream close/open の reset で xrun state を既存どおり初期化し、position clock の既存不変条件（render の monotonic clock 等）を壊さない。

本書はこれらの実装証拠を主張しない。実装の invariant 証拠は後続 implementation slice の exit condition である。

## NN7: 最小 bounded fix 境界

### content gap negative case（contract 上 fix が存在する）

rf#1034 protected paths を避けた最小 bounded fix の候補ファイル境界:

| ファイル | 変更内容（候補） | protected か |
| --- | --- | --- |
| `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` | non-notification allocation path で zero range を frame quantum から導出。notification path では notification 単位のまま維持するか frame 単位へ移行するかは schema 移行と整合させる | いいえ（lease 候補） |
| `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.h` | 必要なら導出用の保持フィールド追加 | いいえ（lease 候補） |
| `tools/virtual-audio-driver/Invoke-XrunCases.ps1` | schema/単位移行、registry 値の投入・cleanup、artifact 解釈の更新 | いいえ |
| `crates/ruviform-audio-device/tests/virtual_endpoint.rs` | negative case の注入 env/schema 解釈の移行。oracle 判定は緩めない | いいえ（`crates/ruviform-audio-test/tests/os_endpoint.rs` ではない） |

この fix は negative case の zero-fill を non-notification capture で発火可能にするものであり、positive overflow を直さない。negative case のみの部分 remediation であり、AC3 全体を Pass にしない。

### positive overflow case（contract 上 fix が存在しない）

non-notification shared-mode capture のままでは、NN3 のとおり contract 上矛盾のない注入 semantics が存在しない。存在し得る経路はいずれも scope 外である。

1. stream contract の変更（exclusive mode、raw/offload 等）— adapter/cpal/harness/OS 契約の変更を伴い本 slice の前提を満たさない。
2. undocumented な audio engine 挙動への依存（position report 操作による overrun 誘発）— 公開契約に根拠がなく、実測で動いたとしても契約として採用するかは Coordinator 判断。
3. positive case の再定義（non-notification shared-mode capture では deterministic positive 注入を Unsupported とし、AC3 の positive 観測方法そのものを見直す）— 2026-12-02 に採用された。正本は `docs/designs/issue-1009-positive-overflow-redefinition.md`。

### escalation / SERIAL-AFTER 条件

- positive overflow remediation の方向決定（上記 1-3 の選択）は、2026-12-02 に Option 3 へ確定した。Worker 判断で undocumented 挙動に依存する実装を進めない方針は変わらない。
- 調査の結果、loopback fill（`common.cpp`）、adapter 初期化（`adapter.cpp`）、device interface（`common.h`/`RvfVirtualAudio.vcxproj`）、`WmiControlProbe.*`、`crates/ruviform-audio-test/tests/os_endpoint.rs`、`evidence/rf1034/**` の変更が必要だと判明した場合は実装せず、rf#1034 との順序関係を SERIAL-AFTER 相当として Coordinator へ返す。

## 後続 implementation/gate slice の境界

1. content gap frame quantum implementation slice: 上表の候補ファイルを lease に取り、schema/単位移行、driver の non-notification zero range 導出、harness/controller の移行を実装する。exit evidence は対象 crate の check/lint/test lane、driver build lane、branch-ref `virtual-audio-driver-probe.yml` provisioned 実走の run id/attempt/artifact/case JSON/driver trace decode/cleanup provenance。negative case Pass（sample gap 検出かつ Xrun=0/ClockDiscontinuity=0）を typed oracle で確認する。
2. positive overflow remediation slice: NN8 の escalation は 2026-12-02 に Option 3 へ確定し、non-notification shared-mode capture の positive case は正式 Unsupported へ再分類された。正本は `docs/designs/issue-1009-positive-overflow-redefinition.md`。stream contract 変更や undocumented 挙動の利用は行わない。
3. gate slice: capability matrix/runbook の xrun 行を provisioned 実測値で更新し、未対応部分を NotRun/Unsupported と区別する。本 slice では更新しない。

## 検証 lane の区分

本 docs/evidence-only slice の正規検証は `mise run fmt-check` と `mise exec -- prek run --all-files` の 2 本である。cargo lane、driver build、actionlint、CI workflow、provisioned lane は実装非変更のため NotApplicable または後続 slice とし、実行しないものを Pass と書かない。実測値は evidence と PR 本文に記録する。

## 残リスク

- 第一に、NN3 の結論は公開契約に基づく設計判断であり、audio engine の内部実装が変われば成り立たない可能性がある。ただし undocumented 挙動に依存する design を contract にしない限り、このリスクは判断を変えない。
- 第二に、frame quantum への移行は schema/registry/harness/controller の同時更新を要し、v1/v2 混在期間の解釈ミスが negative control の信頼性を損ない得る。移行は単一 implementation slice で原子的に行い、併記期間の暗黙換算を禁止する。
- 第三に、positive case は 2026-12-02 に正式 Unsupported へ再定義された。これは Issue #1009 の AC3（決定的注入の provisioned evidence）の解釈変更であり、evidence 内の Issue コメント文案を Coordinator が投稿して記録する。正本は `docs/designs/issue-1009-positive-overflow-redefinition.md`。
