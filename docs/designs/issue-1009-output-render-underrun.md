---
id: "DESIGN-034OutR1009RenderXrun"
type: "design"
status: "draft"
title: "output render underrun の観測契約（Issue #1009）"
created: "2026-11-29"
updated: "2026-11-29"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1009"
  changes:
    added:
      - type: "file"
        path: "docs/designs/issue-1009-output-render-underrun.md"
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
    - "docs/designs/issue-565-wasapi-input-frame-position-design.md"
    - "docs/designs/issue-629-provisioning-runbook.md"
    - "docs/designs/issue-952-virtual-endpoint-driver.md"
    - "evidence/rf1009/output-render-underrun-investigation.md"
  refines:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
  refined-by: []
  derives-from:
    - "docs/designs/issue-1009-virtual-xrun-injection.md"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/RustAudio/cpal/blob/99ec27f29a5c8498d21902970a66dd5233bb1653/src/host/wasapi/stream.rs"
    - "https://github.com/RustAudio/cpal/blob/99ec27f29a5c8498d21902970a66dd5233bb1653/UPGRADING.md"
    - "https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiorenderclient-getbuffer"
    - "https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/glitch-reporting-for-offloaded-audio"
  defers: []
  deferred-by: []
---

# output render underrun の観測契約（Issue #1009）

## Context

Issue #1009 では、仮想 endpoint に注入した drop/gap/underrun を adapter の確定 oracle で観測することが求められている。input capture overflow については `docs/designs/issue-1009-virtual-xrun-injection.md` が typed `DeviceError::Xrun` を中心とする契約を定めた。一方、output render underrun は同文書で後続調査へ分けられていた。本書はその output 部分の観測契約を確定する docs-only slice であり、製品コード、driver、test harness、workflow、capability matrix/runbook は変更しない。

調査の結論は、現行の ruviform output path が使う cpal/WASAPI shared-mode render には、adapter が render underrun を typed error として受け取れる backend 観測事実がないというものである。driver は write-position の停滞から underrun らしき状態を検出し、ETW glitch report を出せる。しかし、その event は WASAPI client や cpal error callback へ届く契約ではない。loopback capture PCM、callback stall、driver trace は診断には使えるが、adapter evidence に昇格できない。

したがって本書は、output render underrun を調査済みの正式な **Unsupported** として扱う。これは「output underrun が Windows では絶対に発生しない」という意味ではない。また、「どの実装でも観測不能である」という意味でもない。現行の製品境界と backend contract の下で、adapter が反証可能な typed oracle を構成できないという意味である。

## 確定事項

| ID | 決定 | 結論 |
| --- | --- | --- |
| D-OUT-1 | 観測対象の定義 | output render underrun の backend fact は、render stream が必要とする時点までに有効な frame が供給されず、backend または adapter output path がその供給不足を観測できることである。音声が欠けたらしいという downstream な印象や、callback が遅れたという事実そのものではない |
| D-OUT-2 | 現行経路の可否 | cpal 0.18.2 の WASAPI output path には `ErrorKind::Xrun` を error callback へ発火させる経路がない。upstream master `99ec27f29a5c8498d21902970a66dd5233bb1653` でも WASAPI render は `xrun: false` 固定である。ruviform の現行 output adapter では typed output xrun を観測できない |
| D-OUT-3 | 方向別契約 | `DeviceError::Xrun` の variant は方向共通のままにするが、観測 semantics は方向別にする。input capture overflow の forward frame-position gap を output render underrun へ転用しない |
| D-OUT-4 | Unsupported close 可否 | output render underrun は、現行 cpal/shared-mode WASAPI output contract では調査済みの正式な Unsupported として close 解釈に含めてよい。ただしこれは output 部分の解釈であり、input positive/negative が Fail のままの Issue #1009 全体を close できるという意味ではない |
| D-OUT-5 | implementation path | native output path、cpal replacement、cpal patch、adapter 側の padding/clock 推定、driver/OS 側表現の拡張は、現時点では typed output xrun implementation の根拠にならない。信頼できる user-mode 観測事実を新たに示せない限り実装 slice を起こさない |
| D-OUT-6 | evidence 分類 | driver 内部 glitch report、ETW trace、write-position staleness、OS event は diagnostic evidence または injection stimulus の確認に留める。loopback capture PCM と callback stall は補助 oracle に留め、Pass oracle にしない |
| D-OUT-7 | 後続 gate | capability matrix/runbook の最終更新 gate は、output render underrun 行を本書への参照付き Unsupported として記録する。implementation slice が不要になる条件は、正式 Unsupported 判定と根拠が matrix/runbook に残ることである |
| D-OUT-8 | 再評価条件 | cpal upstream が WASAPI render xrun を contract 付きで公開する、Microsoft が user-mode で信頼できる render underrun signal を提供する、または ruviform がその signal を持つ backend/native path を採用する場合にだけ本判断を再評価する |

## 観測対象と oracle の非等価性

output render underrun の観測対象は、render pipeline が消費すべき時点に valid frame がなかったという供給不足である。typed `DeviceError::Xrun` は、その供給不足が backend の観測事実として adapter error callback へ届いた場合にだけ発行できる。adapter が「間に合わなかったかもしれない」と推測しただけでは typed Xrun にしない。

補助 oracle は次のように分ける。clock/timestamp discontinuity は時刻系の join 不能性を示すが、frame 供給不足を意味しない。callback stall は callback スレッドの遅延を示すが、buffer に十分な padding があれば underrun は起きない。loopback capture PCM の無音や marker gap は render、capture、mixer、loopback copy のどこで生じたかを単独では分けられない。driver ETW trace は driver が何を検出したかの診断にはなるが、WASAPI client へ届く error contract ではない。

この区別は input と同じではない。input capture overflow では、`IAudioCaptureClient::GetBuffer` が packet ごとの device position と discontinuity flag を返し、ruviform native input path は同じ capture epoch 内の forward frame-position gap を直接観測できる。output render には対応する per-packet valid-data position や underrun flag が WASAPI render client surface にない。この非対称が方向別契約の根拠である。

## 現行 cpal output path の観測不能性

ruviform の `open_output_stream` は cpal `build_output_stream` を使い、cpal error callback を `map_error` 経由で `DeviceError` へ写す。`ErrorKind::Xrun` が error-callback path で届けば `DeviceError::Xrun` にできる。しかし cpal 0.18.2 の WASAPI output は、`GetCurrentPadding` から書込可能 frame 数を計算し、`IAudioRenderClient::GetBuffer`、user callback、`ReleaseBuffer` を行うだけである。input 側にある `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` の検査と `ErrorKind::Xrun` 発火は output 側に存在しない。

upstream でもこの差は残っている。cpal 0.18.2 の changelog は WASAPI について capture xrun の追加だけを記録する。upstream master `99ec27f29a5c8498d21902970a66dd5233bb1653` では xrun 契約が `CallbackInfo::xrun()` へ移っているが、WASAPI render path はコメントで「WASAPI exposes no render-side xrun signal」とし、`xrun: false` を固定している。UPGRADING.md も WASAPI render には xrun signal がなく `xrun()` は常に false だと説明する。

したがって、ruviform adapter 側の normalization は typed output xrun を表現できる一方、backend observable fact が存在しない。public contract を変えずに mapping だけを足しても発火しない。逆に、adapter が padding や timing から推測して `DeviceError::Xrun` を出すと、backend fact ではなく heuristic を typed error に昇格させることになる。本書はその昇格を採用しない。

## WASAPI render observability の評価

Microsoft Learn の render contract では、client が `GetBuffer` と `ReleaseBuffer` を交互に呼び、`GetCurrentPadding` は再生待ちデータ量として使う。padding は overwrite を避けて安全に書ける量を計算するための情報であり、underrun 発生を通知する flag ではない。event-driven render では、buffer が処理可能になったときに event が通知される。したがって padding が小さいことや一時的に 0 になることだけでは、供給不足が実際に発生したとはいえない。

`IAudioClock::GetPosition` は device position を返すが、単位は frequency と組み合わせて解釈するものであり、render underrun flag ではない。clock position の単調進行は stream が進んでいること示す。callback starvation 後に padding や clock を見ても、engine がどの period で silence/欠損を出力したかを shared-mode client が一意に復元できるとは限らない。padding/clock/position regression は診断には使えても、typed output xrun の反証可能な root oracle にはしない。

exclusive mode の `IAudioRenderClient::GetBuffer` には `AUDCLNT_E_BUFFER_ERROR` が文書化されている。しかし、この error は exclusive-mode buffer を取得できなかったという制御/同期失敗であり、shared-mode render underrun を表す一般の xrun contract ではない。cpal は WASAPI stream を常に shared mode で作る。ruviform が観測のためだけに exclusive mode へ移ると、device sharing、latency、format negotiation、ユーザー体験を変える。観測性のために製品動作を変える設計は採用しない。

## driver glitch report と write-position semantics の位置づけ

RvfVirtualAudio は SysVAD 由来の write-position tracking を持つ。OS/PortCls から受けた WaveRT write position を `m_ulCurrentWritePosition` に保存し、更新があったことを `m_IsCurrentWritePositionUpdated` に立てる。TimerNotifyRT は更新がないまま EoS でなければ `eMINIPORT_GLITCH_REPORT` を発行し、major code 1 を WaveRT buffer underrun として記録する。同じ write position が二度来た場合にも major code 3 の glitch report を出す。

この機構は driver 内部では意味を持つ。Microsoft の WaveRT write-position 文書も、新旧 write position が同じなら glitch として記録する例を示す。しかし glitch reporting for offloaded audio の文書が定めるのは、driver が glitch を ETW event として報告する仕組みである。WASAPI client の `IAudioRenderClient`、cpal error callback、ruviform adapter error callback へ typed error として伝播する contract ではない。

rf#1034 の evidence も、この種の event をそのまま upper-layer evidence とみなせないことを示している。miniport lifecycle marker は stream activity 後も decode できず、control IRP 到達、driver emit、ETW capture/decode のどこで失われたか未分離だった。ETW event が採取できた場合でも、それは driver 内部 fact の診断である。採取できない場合はなおさら Pass/Fail oracle に使えない。

## implementation path の比較

| path | 評価 | 理由 |
| --- | --- | --- |
| 現行 cpal output を維持し output underrun を Unsupported とする | 推奨 | backend fact がないことを隠さず、製品 semantics を変えない。input/output の観測差を contract として明示できる |
| cpal 0.19 系 upstream へ更新する | 不採用 | xrun 契約は `CallbackInfo::xrun()` へ移るが、upstream は WASAPI render の signal がないことを明示している。dependency 更新だけでは観測不能性は解消しない |
| cpal patch / upstream contribution | 現時点では不採用 | patch が発火させる根拠となる WASAPI render-side signal がない。padding/clock 推測を upstream contract 化すると false positive/false negative の責務を cpal に移すだけになる |
| native WASAPI output path | 現時点では不採用 | format negotiation、event lifecycle、device invalidation、timestamp、RT制約を ruviform 側へ移す保守コストが大きい。shared-mode のままでは typed xrun の root fact を得られない |
| exclusive-mode native output path | 不採用 | stream semantics を変え、観測のために device sharing と latency へ影響する。`AUDCLNT_E_BUFFER_ERROR` も一般的な underrun notification と同一視できない |
| adapter 側 padding/clock inference | 却下 | padding低下、position進行、callback遅延は必要十分条件を構成しない。推測を typed `DeviceError::Xrun` へ昇格すると oracle が反証不可能になる |
| driver glitch report / direct driver surface | adapter evidence としては却下 | driver 内部検査や ETW capture は診断価値があるが、WASAPI/cpal/ruviform の user-mode observation contract ではない。仮想 driver 固有 surface を製品 adapter の一般契約にしない |
| loopback PCM / callback stall を使う | Pass oracle としては却下 | 内容欠損と packet/protocol 上の underrun を混同する。無音は valid audio であり得るし、capture側 fault でも同じ見え方になり得る |

## 後続 implementation/gate 境界

本書の結論では、typed output xrun implementation slice は現時点で必要ない。必要ないのは実装コストが高いからではなく、実装しても typed oracle の root fact を構成できないからである。後続 gate は次を行う。

1. capability matrix/runbook の output render underrun 行を Unsupported として更新し、根拠に本書と `evidence/rf1009/output-render-underrun-investigation.md` を参照する。
2. input capture overflow/content-gap の Fail とは分離し、output Unsupported を input runtime failure の evidence に使わない。
3. provisioned output gate を新設しない。driver write-position staleness や glitch report を注入刺激・診断として記録する将来 case があっても、adapter Pass oracle と混同しない。
4. docs index は Coordinator が統合時に整備する。

将来、再評価条件が成立し typed output xrun implementation が必要になった場合の最小境界は次のとおりである。ただし本書はその実装を承認しない。

| 領域 | 変更候補 | 必要 evidence |
| --- | --- | --- |
| adapter output | `crates/ruviform-audio-device/src/device.rs`、必要なら新規 `wasapi_output.rs`、`src/error.rs` | backend fact を typed Xrun へ写す unit test、false positive/negative contract test、RT path allocation-free 検査 |
| core contract | `crates/ruviform-audio-core/src/device.rs` は原則変更しない。方向別 semantics の文書だけで足りるかを先に確認する | public API 互換性レビュー。`DeviceError::Xrun` variant追加は不要 |
| harness | `crates/ruviform-audio-device/tests/virtual_endpoint.rs`、必要なら `crates/ruviform-audio-test` | deterministic positive/negative case JSON、endpoint 非依存 unit test、provisioned runtime result |
| provisioning/tool/workflow | `tools/virtual-audio-driver/Invoke-XrunCases.ps1`、`.github/workflows/virtual-audio-driver-probe.yml` | scenario write/cleanup、artifact provenance、post-merge CI証拠 |
| gate/docs | `evidence/rf1009/`、capability matrix/runbook | run id、artifact hash、case result、Pass/Fail/NotRun/Unsupported の分離 |

implementation を行う場合でも RT path は allocation-free・bounded で、DISPATCH_LEVEL で floating point を使わない。ただし、この realtime invariant を満たすだけでは observability contract を満たしたことにならない。backend fact の存在が先決である。

## Issue 受入条件との対応

| 受入条件の関係部分 | 本書の判断 |
| --- | --- |
| oracle 種類と現行 adapter mapping 差分 | output については typed `DeviceError::Xrun` の受け口はあるが、cpal/WASAPI backend fact がないことを確定した |
| driver 注入面と adapter 観測契約の責務分担 | driver glitch report/write-position は診断・注入刺激に留め、adapter Pass oracle にしないことを確定した |
| provisioned 実走 evidence | output render underrun は正式 Unsupported のため、現行 backend contract で採取する typed adapter evidence は存在しない。input Fail を補う evidence にも使わない |
| capability matrix/runbook | 本 slice では更新しない。後続 gate で Unsupported として根拠付きに記録する |

## 残リスク

第一に、WASAPI shared-mode render の内部で audio engine がどの period に欠損を処理したかを、padding/clock の組合せで強く推定できる場面があるかもしれない。しかし、その推定は event-driven buffering の正常な低 padding 状態と区別する contract がなく、typed Xrun の root oracle にするには不足している。将来 Microsoft が明確な signal を公開した場合にだけ再評価する。

第二に、driver は write-position update がないことを検出できるが、virtual driver の internal fact が実在 hardware や他の WASAPI endpoint 一般へ広がるわけではない。ruviform adapter は特定仮想 driver の診断 surface を製品 contract に混入させない。

第三に、本判断は output render underrun の Unsupported を確定するものであり、input capture overflow/content-gap の provisioned Fail を改善しない。Issue #1009 全体の close は、少なくとも input 側の未解決原因と残りの acceptance evidence を別 slice で処理する必要がある。
