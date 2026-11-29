# output render underrun observability 調査 evidence（Issue #1009）

## 調査条件

| 項目 | 値 |
| --- | --- |
| 調査種別 | docs/evidence-only。製品コード、driver、harness、workflow、provisioned run は変更・実行していない |
| 対象 Issue | https://github.com/scarecrow173/ruviform/issues/1009 |
| 作業ブランチ | `docs/1009-output-render-underrun` |
| 対象 SHA / base `origin/main` | `0cd61a315f3aa8d2fe66613a656c4319dd186605` |
| OS | Microsoft Windows NT 10.0.26300.0 |
| 実行日時 | 2026-11-29 UTC |
| Worker / Dispatch run id | `run_e9e66b833704` |
| 既存 evidence の前提 | run `45837299116` の input positive/negative は Fail、output render underrun は Unsupported。run `45932170760` は H5/input adapter mapping を反証したが H1-H4/H6 は未解決 |

本 evidence は output render underrun の観測契約だけを記録する。input xrun の cause investigation、rf#1034 の PortCls probe、capability matrix/runbook 更新は扱わない。`evidence/rf1034/portcls-event-split.md` は read-only input として参照したが変更していない。

## 参照した一次資料

### リポジトリ内 source/docs/evidence

| 対象 | 参照箇所 | 用途 |
| --- | --- | --- |
| `crates/ruviform-audio-core/src/device.rs` | 1065-1150 など | `DeviceError::Xrun` / `ClockDiscontinuity` の public contract |
| `crates/ruviform-audio-device/src/error.rs` | 38-60, 127-132 | cpal `ErrorKind::Xrun` を error-callback path で `DeviceError::Xrun` へ写す現行 normalization |
| `crates/ruviform-audio-device/src/device.rs` | 270 付近 | output stream 構築と cpal output callback/error callback 接続 |
| `crates/ruviform-audio-device/src/wasapi_input.rs` | 47-50, 895-951 | input native path で per-packet position/flag を取得し forward gap を検出する非対称の確認 |
| `docs/designs/issue-1009-virtual-xrun-injection.md` | 61-70, 119-126, 187-190, 224-230, 307-314 | 既存 D1-D9、render underrun 保留理由、後続境界 |
| `evidence/rf1009/xrun-provisioned-evidence.md` | run `45837299116` 記録 | input positive/negative Fail、output Unsupported の既存判定 |
| `evidence/rf1009/xrun-cause-investigation.md` | run `45932170760` 記録 | H5 反証、driver ETW evidence 不成立、H1-H4/H6 未解決 |
| `evidence/rf1034/portcls-event-split.md` | 全体 | PortCls event decode/control path の診断 evidence。adapter evidence ではないことの確認 |
| `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` | 382-386, 2037-2154 | notification timer、position update、simple underrun/glitch report |
| `drivers/rvf-virtual-audio/EndpointsCommon/MiniportStreamAudioEngineNode.cpp` | 392-435, 797-883, 1005-1024 | `KSPROPERTY_AUDIO_WAVERT_CURRENT_WRITE_POSITION` handler と write-position 更新 |
| `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.h` | 61-62, 246-255 | `m_ulCurrentWritePosition`、更新 flag、read/consume helper |

### cpal source/upstream

| 対象 | 所在 | access date | 用途 |
| --- | --- | --- | --- |
| cpal 0.18.2 | `C:\Users\akiyoshi\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\cpal-0.18.2`。`Cargo.lock` は version `0.18.2`、checksum `6f02e8d0327b42d3e2e4ab2119af397344eb9fc54a34bf0ddeaa1277af8681f1` | 2026-11-29 | 現行 dependency の WASAPI input/output path |
| upstream cpal master | commit `99ec27f29a5c8498d21902970a66dd5233bb1653`、read-only clone `C:\Users\akiyoshi\AppData\Local\Temp\cpal-upstream-inspect` | 2026-11-29 | upstream contract の確認 |
| upstream cpal PR | https://github.com/RustAudio/cpal/pull/1268 / commit `f944636add228a83c58469019b9d2ee63b3c826a` | 2026-11-29 | 0.18.2 の xrun 追加が WASAPI capture 限定であることの確認 |

重要な source 箇所は次のとおりである。

- cpal 0.18.2 `src/host/wasapi/device.rs:55` は `DEFAULT_FLAGS` を `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` とする。同 `:867-879` は `AUDCLNT_SHAREMODE_SHARED` で `Initialize` する。
- cpal 0.18.2 `src/host/wasapi/stream.rs:819-826` は input capture で `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` を `ErrorKind::Xrun` へ写す。
- cpal 0.18.2 `src/host/wasapi/stream.rs:866-914` は output で `GetBuffer`、user callback、`ReleaseBuffer` を行うが xrun flag/error 発火はない。`run_output` は同 `:701-708` で `process_output` の error を error callback へ送るだけである。
- upstream master `src/host/wasapi/stream.rs:923-927` は input xrun を data-callback info に入れる。同 `:1011-1018` は output xrun を `false` 固定し、「WASAPI exposes no render-side xrun signal」と明記する。
- upstream master `UPGRADING.md:69-94` は xrun reporting を data callback へ移す変更を説明し、WASAPI render には xrun signal がなく `xrun()` は常に false と明記する。

### Microsoft Learn

| 文書 | URL | access date | 使った論点 |
| --- | --- | --- | --- |
| `IAudioRenderClient::GetBuffer` | https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiorenderclient-getbuffer | 2026-11-29 | render client の責務、`AUDCLNT_E_BUFFER_ERROR`、glitch を防ぐ責務は client にあること |
| `IAudioCaptureClient::GetBuffer` | https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer | 2026-11-29 | capture 側の `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` と device position |
| `IAudioClient::Initialize` | https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-initialize | 2026-11-29 | shared endpoint buffer、event-driven buffering、glitch を避ける buffer sizing |
| `IAudioClock::GetPosition` | https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclock-getposition | 2026-11-29 | device position の意味と単位の制約 |
| Glitch Reporting for Offloaded Audio | https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/glitch-reporting-for-offloaded-audio | 2026-11-29 | driver glitch を ETW event として報告する仕組み |
| `KSPROPERTY_AUDIO_WAVERT_CURRENT_WRITE_POSITION` | https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/ksproperty-audio-wavert-current-write-position | 2026-11-29 | write position と duplicate/stale write position glitch の意味 |
| `EPcMiniportEngineEvent` | https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/portcls/ne-portcls-epcminiportengineevent | 2026-11-29 | `eMINIPORT_GLITCH_REPORT` 等の event ID |
| Audio Position Property | https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/audio-position-property | 2026-11-29 | render stream の play/write position の意味 |

## O1: cpal output error surface

### fact

cpal 0.18.2 の WASAPI input path は capture discontinuity を `ErrorKind::Xrun` として error callback へ発火できる。同じ 0.18.2 の WASAPI output path には対応する発火がない。`process_output` は buffer 取得失敗や `ReleaseBuffer` 失敗を制御エラーとして返せるが、render underrun/stall/glitch を `ErrorKind::Xrun` へ分類する経路はない。

upstream master では xrun reporting の形が error callback から data-callback `CallbackInfo::xrun()` へ移っている。しかし WASAPI render では `xrun: false` 固定であり、upstream が signal 不在を明示している。cpal 0.18.2 の changelog でも WASAPI について追加されたのは capture xrun であり、render xrun ではない。

### inference

cpal 0.18.2 に実装がないだけではなく、upstream も WASAPI render-side xrun signal がないと判断している。したがって、cpal の version upgrade や error surface の形の変更だけでは output render underrun observability は生じない。

### unresolved

upstream の判断が Microsoft 未公開 API や将来 OS version を網羅するかは不明である。ただし、ruviform が依存できる公開 contract の範囲では反証がない。

## O2: ruviform output adapter abstraction

### fact

ruviform は public `DeviceError::Xrun` を持ち、`map_error` は cpal `ErrorKind::Xrun` を allocation-free の `DeviceError::Xrun` へ写せる。`open_output_stream` は cpal output stream を作り、cpal error callback を adapter error callback へ橋渡ししている。data callback には output timestamp が渡るが、frame position/xrun flag は渡らない。

native input path では `GetBuffer` が返す device position と flags を使い、同じ capture epoch での forward gap を typed Xrun に写している。output path は cpal portable output のままで、同様の per-packet device position を取得していない。

### inference

public contract 変更なしで typed output xrun を表現する受け口は既にある。不足しているのは backend observable fact であり、`DeviceError` の型や `map_error` ではない。native output path/cpal replacement/patch が必要になるのは、信頼できる backend fact を取得する方法が先に確立された場合だけである。

### unresolved

adapter が padding/clock/timing を組み合わせて統計的に疑わしい状態を検出することは技術的には可能かもしれない。しかし、その heuristic を typed Xrun と同一視できるかは未証明であり、本調査では採用しなかった。

## O3: WASAPI render observability

### fact

WASAPI render client は `GetCurrentPadding` で再生待ち frame 数を取得し、`GetBuffer` で空き領域を確保して書き込み、`ReleaseBuffer` で engine へ渡す。Microsoft Learn は client が glitch を防ぐのに十分な data を書く責任を負うと説明する。`IAudioRenderClient::GetBuffer` の error には `AUDCLNT_E_BUFFER_TOO_LARGE`、out-of-order、device invalidated、service not running、exclusive/event-driven の size error などがある。render-side `DATA_DISCONTINUITY` のような per-packet underrun flag は文書にない。

capture 側の `IAudioCaptureClient::GetBuffer` には `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` があり、Windows 7 以降で glitch detection に使えると明記されている。render 側の `GetBuffer` にはそのような flags out-param がない。

cpal は WASAPI client を shared mode/event-driven buffering で作る。shared mode では endpoint buffer を client と audio engine が共有し、engine が mix を行う。event-driven render では event 通知時点の padding が小さいこと自体は正常な運用状態であり得る。

### inference

padding、clock position、callback starvation、timestamp discontinuityは診断情報にはなるが、render underrun の必要十分条件を構成しない。特に callback が遅れても padding が十分あれば glitch は起きず、padding が 0 に近くても event-driven の正常境界と区別できない。loopback PCM の無音や marker gap は、render underrun以外の原因（valid silence、capture側欠損、mixer/loopback経路の問題）でも生じるため typed xrun に昇格できない。

exclusive mode の buffer error は shared-mode render underrun の notification ではない。cpal は shared mode固定であり、observability のためだけに exclusive modeへ移すことは stream semantics を変える。

### unresolved

タイミングを厳密に制御した native shared-mode client で、padding/clock の組合せから一部の重度 underrun を高確率で推定できる可能性は残る。ただし、それが誤検出なく typed oracle に使えることを示す公開 contract または実測設計は見つからなかった。

## O4: driver glitch report/write-position semantics

### fact

RvfVirtualAudio は `KSPROPERTY_AUDIO_WAVERT_CURRENT_WRITE_POSITION` の set handler で write position を保存し、更新 flag を立てる。`TimerNotifyRT` は high-resolution timer と notification interval に基づいて走り、write position が更新されず EoS でもない場合に `eMINIPORT_GLITCH_REPORT` を major code 1（WaveRT buffer underrun）で発行する。同じ write position が再通知された場合は major code 3 の glitch report を出す。

Microsoft の offloaded-audio glitch reporting 文書は、この種の報告を ETW event と定義する。`EPcMiniportEngineEvent` も miniport driver が PortCls callback 経由で報告する event ID の列挙である。write-position 文書は driver が valid data 量を知るための write position と、duplicate write position glitch の記録方法を説明する。

rf#1034 evidence では、miniport lifecycle marker が stream activity 後も decode されず、control IRP 到達、driver emit、ETW capture/decode のどこで失われたか未分離だった。provider GUID や manifest の問題も含め、driver ETW evidence は容易に不成立になり得る。

### inference

driver internal glitch report は adapter evidence ではない。それが ETW として採取できても、WASAPI client/cpal error callback へ typed error として伝播する公開 contract は確認できなかった。write-position staleness は endpoint/engine レベルの供給状態を driver 側で診断する手掛かりであり、特定 application の callback starvation と同一ではない。

### unresolved

仮想 driver 専用の direct observability surface を追加すれば test observability を改善できる可能性はある。しかし、その surface を製品 adapter の一般 contract に混入させる設計根拠はなく、本 slice では driver変更自体も scope外だった。

## O5: upstream cpal contract/patch 可能性

### fact

cpal 0.18.2 の changelog は WASAPI capture xrun の追加を記録する。PR 1268 の patch も WASAPI capture path に discontinuity 検査を足すが、output path には同様の変更がない。upstream master は xrun を data callback info へ移しながら、WASAPI render では常に false とする。

upstream master の public stream builder API は error callback を必須とする方向に変わり、callback info 契約も変わっている。ruviform が upstream master を取り込むには API migration が必要になる。

### inference

cpal upstream contribution で解決できるのは、backend signal があるのに cpal が拾っていない場合である。WASAPI render については upstream が signal不在を明示しているため、patch/replacement は root cause に届かない。native output path を採っても shared-mode のままでは同じ制約が残る。

### unresolved

cpal upstream が padding/clock inference を backend-specific heuristic として採用する可能性はゼロではない。ただし、それを typed xrun の contract と呼ぶには false positive/false negative の責務を明確にする必要があり、現行 upstream 方針は逆に signal不在を明示している。

## O6: close 解釈

### fact

既存 AC3 evidence では output render underrun は Unsupported だった。本調査は、その Unsupported が未調査の保留ではなく、cpal 0.18.2、upstream cpal、ruviform adapter、WASAPI public contract、driver glitch report の突合せから導かれた設計判断であることを示した。

### inference

output render underrun については、現行 cpal/shared-mode WASAPI output contract の範囲で正式な Unsupported として close 解釈に含めてよい。typed output xrun implementation は、現時点では必要としない。これは issue 全体を close できるという意味ではない。input positive/negative は Fail であり、input側 H1-H4/H6 や provisioned evidence は別 sliceの未解決課題である。

正式 Unsupported を採用する場合、capability matrix/runbook の最終更新 gate は output render underrun を「調査済み Unsupported」として記録しなければならない。単に NotRun のまま残すことはできない。

### unresolved

Issue owner が AC3 の「underrun」を output typed adapter evidence が必須と厳格に解釈する場合、Issue 全体の close は backend/platform contract の変更を待つことになる。ただし現行設計判断としては、公開 backend に signal がない以上、その解釈を満たす実装を ruviform 側だけで反証可能に構成できない。

## driver/OS evidence と adapter evidence の分類

| evidence | 分類 | Pass oracle にしない理由 |
| --- | --- | --- |
| driver write-position staleness | diagnostic evidence / injection stimulus | driver内部 state であり、WASAPI client へ届く error ではない。特定 application の starvation とも同じではない |
| `eMINIPORT_GLITCH_REPORT` / ETW trace | diagnostic evidence | ETW への報告であり、cpal/ruviform adapter error callbackへの伝播 contract がない。ETW capture/decode 自体も失敗し得る |
| loopback capture PCM の無音/gap | auxiliary oracle / downstream content evidence | valid silence、capture側 fault、mixer/loopback copy fault と区別できない |
| callback stall / timing jitter | auxiliary oracle | buffer padding が十分なら underrun にならない。stall は必要十分条件ではない |
| `GetCurrentPadding` / clock position | diagnostic evidence | shared-mode event-driven render の正常状態と供給不足を一意に分けられない |
| typed `DeviceError::Xrun` on output | 本来の adapter evidence | ただし backend fact を受け取る経路が存在しないため現行は観測不能 |

## 結論と後続境界

結論は次の複合である。

1. 現行 cpal output では output render underrun を typed adapter error として観測できない。
2. その Unsupported は正式に維持できる。ただし output 部分に限った close 解釈であり、Issue #1009 全体の close ではない。
3. driver/OS 内部 evidence は adapter evidence とみなせない。diagnostic evidence または injection stimulus に留める。
4. typed output xrun implementation は、信頼できる backend fact を示せない限り必要としない。padding/clock inference や exclusive-mode化だけを根拠に implementation slice を起こさない。

後続 slice 対応は次のとおりである。

| 後続候補 | 本調査の結論との対応 |
| --- | --- |
| `rf1009-h4-output-implementation-if-contract-requires` | 現時点では不要。D-OUT-8 の再評価条件が成立した場合だけ検討する |
| `rf1009-g2-output-provisioned-evidence-if-implemented` | implementation をしないため新設しない。diagnostic output case を将来追加しても Pass oracle にしない |
| `rf1009-g4-final-matrix-runbook-and-integration-evidence` | output render underrun 行を Unsupported とし、本 evidence と design を根拠に記録する。input Fail と混ぜない |

## canonical verification

conditional verification は実施しなかった。workflow file を変更していないため `test-ci-daily`、`test-ci-tracker`、`actionlint` の条件を満たさない。harness/test 実装も変更していないため real-device `virtual_endpoint xrun` lane の条件も満たさない。これらは NotRun であり、失敗ではない。

| lane | command | exit code | verdict | 要点 |
| --- | --- | ---: | --- | --- |
| fmt-check | `mise run fmt-check` | 0 | Pass | `cargo fmt --all -- --check` が完了 |
| check ruviform-audio-device | `mise run check ruviform-audio-device` | 0 | Pass | `ruviform-audio-device` の check が 40.87s で完了 |
| lint ruviform-audio-device | `mise run lint ruviform-audio-device` | 0 | Pass | `clippy -D warnings` が完了 |
| test ruviform-audio-device | `mise run test ruviform-audio-device` | 0 | Pass | unit/integration/doctest 計 107 passed、0 failed。real-device feature test 0 件は conditional lane 非対象 |
| lint-audio-real-input | `mise run lint-audio-real-input` | 0 | Pass | `cargo clippy -p ruviform-audio-device --all-targets --features real-device -- -D warnings` が完了 |
| prek all files | `mise exec -- prek run --all-files` | 0 | Pass | trim trailing whitespace、EOF、YAML/TOML、mixed line ending、BOM、private key、actionlint changed workflows が Pass |

## 残件

- input xrun H1-H4/H6、driver ETW/WMI/PortCls probe、input provisioned evidence は本 slice の scope外であり、未解決のまま残る。
- capability matrix/runbook の更新は本 slice では行わない。後続 gate が output render underrun を調査済み Unsupported として記録する必要がある。
- docs index（`docs/**/README.md`）は Coordinator が統合時に整備する。
- Microsoft/cpal upstream に render-side xrun signal が追加された場合、本 evidence の O1/O3/O5 を再評価する。
