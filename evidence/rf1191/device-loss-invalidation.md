# rf#1191 device loss typed invalidation — eject veto と remove/recreate recovery の分離記録

- 対象 Issue: https://github.com/scarecrow173/ruviform/issues/1191
- branch: `fix/1191-device-loss-typed-invalidation`
- 診断 base `origin/main`: `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`
- OS/Arch: Windows 2025 x64（EXT-L3 runner）/ ローカル検証 Windows x64
- 実行日: 2026-12-05
- probe 対象 SHA: `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce`
- fresh EXT-L3 run: [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810), attempt 1, job conclusion `success`, `vaudio-probe (windows-2025)` 7m46s
- fresh artifact: `virtual-audio-driver-probe-windows-2025-attempt-1`, artifact id `15924584135`, size 14,454,591 bytes, expired=false
- 直前の eject-only run: [47481573995](https://github.com/scarecrow173/ruviform/actions/runs/47481573995) @ `1e89cbdffa1ce4f7f083770e7f3b445a16e1e9d4`、artifact id `15916981458`
- 従来 remove/recreate run: [47475862191](https://github.com/scarecrow173/ruviform/actions/runs/47475862191) @ `0d97222eab349694534e2a4043114ea97cd6edb4`、artifact id `15914323105`

## 1. 結論

open-stream typed invalidation は **正式 Unsupported** を維持する。ただし round 1 のように stimulus 不成立の raw NotRun を分類根拠に使うのではない。round 2 の fresh run では、eject precheck が veto された後に従来の remove/recreate fallback へ進み、実際の stimulus `remove-recreate` が成立した。そのうえで raw case verdict は `Unsupported`、`detail` は `stimulus=remove-recreate; eject_precheck=cr23-veto6; typed-invalidation-not-surfaced` だった。

typed invalidation が surface しない第一境界は、cpal/native adapter の error mapping ではなく、open audio handle を保持したままでは PnP removal が removal IRP 完了へ進まない virtual driver/OS removal semantic である。eject は device veto で開始すら拒否され、remove fallback は API invocation こそ成功したものの、endpoint removal notification と removal lifecycle は stream close 後の handle-release phase 以降へ移った。adapter mapping は recovery 中の transient stream で `0x88890004` を `StreamInvalidated` へ写像したため、OS error fact が届けば surface できる傍証がある。それでも original live stream にはその fact が届かなかった。

device recreation + endpoint re-enumeration + manual clean reopen は、open-stream invalidation とは別の bounded recovery capability として **Pass** である。manual reopen の成功を既存 stream の自動復旧や透過的 recovery とみなさない。

## 2. probe 対象 SHA と measurement surface

probe 対象 SHA `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce` では、round 1 の capability/eject 評価に加えて次を変更した。

- `tools/virtual-audio-driver/Invoke-FaultCases.ps1` — disable 失敗後に eject を precheck として記録し、`CR_REMOVE_VETOED` などで removal が成立しなかった場合は従来の remove/recreate fallback へ進む。case detail では `eject_precheck` と実際の `stimulus` を分離する。
- `tools/testsigned-driver/TestDevice.ps1` — eject 失敗時でも capability bitmask、`CM_Request_Device_Eject` の CONFIGRET、veto type、veto name を出力してから fail-closed に終了する。
- `Invoke-TestDeviceState` — 子スクリプトが途中で throw しても、それまでに出力された capability/veto 行を破棄せず harness log へ残す。
- `.github/workflows/virtual-audio-driver-probe.yml` と `tools/testsigned-driver/README.md` — 上記の制御経路の説明を更新した。

この SHA を checkout 対象にした targeted `workflow_dispatch` は 1 本だけ実行した。dispatch 前に同 workflow の queued/in-progress run が 0 件であることを確認し、`gh run watch 47501354810 --exit-status` を foreground で完了まで監視した。

## 3. fresh EXT-L3 artifact の device-loss fact

| 項目 | 値 |
| --- | --- |
| endpoint identity | render `{0.0.0.00000000}.{0a5df667-0692-4130-a62c-d61573de36df}`、capture `{0.0.1.00000000}.{fb421818-7551-4c0e-886c-64ad6538495e}`、parent devnode `ROOT\MEDIA\0000` |
| raw file result | `case=device_loss_audio result=unsupported expected=streaminvalidated-or-control-device-not-found+reopen observed=invalidated_0;-control_error_kind_0;-discontinuities_0;-recovery_re-enumerated-device__Ruviform-Cable-Output-(Ruviform-Virtual-Audio-Device)_;-clean-open-start-stop;-callbacks_38 detail=typed-invalidation-not-surfaced` |
| controller detail | `stimulus=remove-recreate; eject_precheck=cr23-veto6; typed-invalidation-not-surfaced` |
| stimulus file | `stimulus=remove-recreate instance_id=ROOT\MEDIA\0000 completed_utc=2026-12-05T08:59:53.2765013Z` |
| removal wait | `verdict=gate_satisfied`、`lifecycle=satisfied`、`weak=observed`、`recovery_allowed=True`、22 polls |
| recreate | 2026-12-05T09:00:22.511–09:00:22.722 UTC に成功、`instance_id=ROOT\MEDIA\0000`、status `OK`、problem code 0、`start-not-busy-observed` |
| manual reopen | endpoint re-enumeration 後の clean open/start/stop 成功、capture callbacks=38 |
| MIDI observation | Pass。`before=True/0; during=False/0; after=True/0`。audio typed invalidation evidence には使わない |
| cleanup | driver-store/cert/consent/service/residue-check を含む cleanup stage `status=ok`、`leftovers=0`、`errors=0` |

### 3.1 eject precheck と実 stimulus の分離

fresh artifact の fault log は、capability bitmask を含む eject 結果を次の通り保持している。

```text
eject-precheck: device_capabilities=0x00000084
eject-precheck: cap_removable=True
eject-precheck: cap_surprise_removal_ok=True
eject-precheck: method=CM_Request_Device_Eject
eject-precheck: eject_invocation=failed
eject-precheck: configret=23 veto_type=6 veto_name=ROOT\MEDIA\0000
```

`configret=23` は `CR_REMOVE_VETOED`、`veto_type=6` は `PNP_VetoDevice` である。したがって eject は removal preparation へ進まず、実 stimulus にはならなかった。harness はこの context を actual stimulus と混同せず、4 ms 後に remove fallback を呼び、`removed=True` を得て `stimulus=remove-recreate` を書いた。これにより round 1 で失われていた recovery measurement が同一 current probe SHA で復元された。

### 3.2 open stream が受け取らなかった invalidation

| 時刻（UTC） | fact |
| --- | --- |
| 08:59:51.903 | live stream ready。`in_callbacks=1`、`out_callbacks=4` |
| 08:59:52.498 | `Disable-PnpDevice` / `pnputil /disable-device` は open stream 状態で失敗 |
| 08:59:53.073–08:59:53.189 | eject precheck は `CR_REMOVE_VETOED/PNP_VetoDevice` で失敗 |
| 08:59:53.193–08:59:53.275 | remove fallback は API invocation 成功。実 stimulus は `remove-recreate` |
| 08:59:53–09:00:03 | original stream は live のまま観測。`after_pnp_live` endpoint state は render/capture 各 100 sample、すべて `DEVICE_STATE_ACTIVE (1)` |
| 09:00:03.699 | stream close。`in_callbacks=1149`、`out_callbacks=1184`、`in_errors=0`、`out_errors=0`、`invalidated=0`、`discontinuities=0` |

original capture stream `stream=1` は close までに `GetNextPacketSize` 2300 回、`GetBuffer` 1149 回、`ReleaseBuffer` 1149 回を実行し、すべて HRESULT `0x00000000` だった。summary は `records=4598`、`dropped=0` であり、nonzero HRESULT は stream=1 に 0 件だった。control-path probe の `input.stop`、`output.stop`、`input.start`、`output.start` もすべて `Ok(())` で、`control_error_kind=0` だった。

endpoint observer registration/unregistration はともに `Ok(())`、`dropped_notifications=0` だった。render/capture endpoint の `state_changed`/`removed` notification は stream close 後の handle-release phase に現れた。つまり notification delivery が欠落したのではなく、open stream が live の間に invalidation/removal event が発生しなかった。

### 3.3 recovery-time incidental invalidation の区別

recreate 後の audio-service restart 中に、recovery reopen 系の transient stream `stream=2` が `GetNextPacketSize hr=0x88890004` を返し、native adapter はこれを `mapped=Some(StreamInvalidated)`、`adapter_callback flow=capture error=StreamInvalidated` として surface した。これは adapter mapping capability の傍証であるが、removal-time original live stream `stream=1` の invalidation ではない。AC2 の証拠には使わない。manual reopen に使われた stream `stream=3` は `GetNextPacketSize` 78 回、`GetBuffer` 38 回、`ReleaseBuffer` 38 回、すべて成功だった。

## 4. 境界別評価

| 境界 | verdict | 根拠 |
| --- | --- | --- |
| virtual driver PnP/removal semantic | 第一境界。正式 Unsupported | eject は device veto で開始せず、remove fallback も open handle が残る間は removal lifecycle を完了しなかった。driver に fake invalidation を生成させることは device loss fact の偽装なので採用しない |
| WASAPI/MMDevice | Unsupported を維持 | endpoint observer registration/unregistration は `Ok(())`、drop 0。notification が落ちたのではなく、live window 中に invalidation event が発生しなかった |
| cpal/native adapter mapping | defect evidence なし | original live stream には OS error fact が届かなかった。recovery-time transient `stream=2` の `0x88890004 → StreamInvalidated` は mapping capability の傍証だが AC2 証拠ではない |
| fault harness stimulus/control | 修正済み | eject precheck の veto context と actual stimulus `remove-recreate` を detail で分離し、veto 後も recreation/manual reopen measurement へ進むことを fresh run で確認した |

## 5. capability 分離

| capability | verdict | evidence |
| --- | --- | --- |
| open-stream typed invalidation | **正式 Unsupported** | fresh run 47501354810。stimulus は成立したが、original stream `stream=1` は invalidated 0、control error kind 0、nonzero HRESULT 0、endpoint active のまま close された |
| recreation + endpoint re-enumeration + manual clean reopen | **Pass** | 同一 fresh run。removal gate satisfied、recreate成功、endpoint surface recovery、manual clean open/start/stop callbacks=38 |
| MIDI disappearance/reappearance | **Pass（別 capability）** | 同一 fresh run。remove/recreate で消失と再出現を観測。audio typed invalidation evidence には昇格しない |
| permission denial | **Pass** | `capture-open-error_permission_denied`、restore 後 reopen callbacks=39 |
| bounded stall xrun probe | **Pass** | `in_xruns=1`、callback resume。`in_callbacks=211`、`out_callbacks=302` |
| negative injection `capture-content-gap-input-negative` | **Pass** | sample gap 検出、typed xrun/discontinuity/backend error 0、injection cleanup `cleared` |
| positive overflow `capture-overflow-drop-input` | **正式 Unsupported** | rf#1186 の分類どおり。`blocked-by-non-notification-allocation`、typed xrun/discontinuity/forward gap は 0 |
| PCM render→capture round-trip | **Pass** | `render_capture_round_trip` を含む 7 tests passed。stereo preserve oracle も Pass |
| cleanup | **Pass** | cleanup stage `status=ok`、`leftovers=0` |

PCM round-trip の stereo preserve oracle は、`captured_frames=157920`、left 440 Hz ratio 0.9571676121756445、left 880 Hz ratio 0.0001237105073796443、right 440 Hz ratio 0.000000026314477805968456、right 880 Hz ratio 0.9962726418908657 で、`independent-left-right-content-preserved` だった。positive overflow を Unsupported から Pass へ繰り上げていない。

## 6. Removable / SurpriseRemovalOK の production-adjacent semantic 審査

`drivers/rvf-virtual-audio/common.cpp` の capability 変更は Rust production semantic ではないが、OS に見える kernel driver semantic である。単なる harness log の差分として扱わない。

Microsoft contract では `Removable` は device が immediate parent から動的に外せるかを示し、通常は bus driver が決める値であり、function driver は変更しない。したがって root-enumerated function driver がこの bit を立てることは、製品 equivalent な一般契約としては無条件に正当化できない。一方でこの measurement topology には物理 bus device がなく、root-enumerated devnode の動的な作成・削除は harness 自身が行う software-defined lifecycle である。`Removable` を立てなければ documented eject path の適用対象として評価できないため、今回の bit は test-signed measurement driver に限定した明示的な measurement exception とする。`0x00000084` は `CM_DEVCAP_REMOVABLE (0x4)` と `CM_DEVCAP_SURPRISEREMOVALOK (0x80)` が OS 側 property へ反映されたことを示し、`EjectSupported (0x2)` は含まない。eject が veto された事実は API が対象を認識した傍証にはなるが、物理 eject 可能性を意味しない。

`SurpriseRemovalOK` は function driver 側の責務に近い。driver は `IRP_MN_REMOVE_DEVICE`、`IRP_MN_SURPRISE_REMOVAL`、`IRP_MN_STOP_DEVICE` で同じ cleanup/release 経路へ入り、永続化すべき物理 device state を持たない。loopback data は memory 上の test signal であり、消失時に flush すべき hardware state はない。この範囲では bit を立てること自体は妥当である。ただしこれは root-enumerated virtual endpoint が実際に asynchronous surprise removal を発生させられることを意味しない。今回の artifact が示すとおり、open stream 状態では OS 側の removal negotiation が先へ進まない。

この capability を merge し続ける意味は、documented eject path の否定根拠を再現可能にし、capability bitmask と veto detail を artifact で監査できることにある。production adapter の挙動改善を主張するためではない。rollback は `common.cpp` の 2 行を戻し、eject precheck を削除するだけでよい。rollback すると measurement driver は従来の root-enumerated baseline へ戻るが、eject negative path の再現性は失われる。round-trip、permission、xrun、cleanup は fresh run で退行なく、capability 変更によってこれらの oracle を弱めていない。

## 7. production semantic 変更分類

本 branch は production Rust adapter semantic、cpal vendor semantic、test oracle、consumer repository を変更していない。変更したのは test-signed virtual audio driver の capabilities、EXT-L3 harness の stimulus/control、artifact への capability/veto 出力、workflow/README の説明である。これらは measurement surface であり、positive production fix ではない。typed invalidation oracle の success 条件、manual reopen と open-stream invalidation の区別、Unsupported/NotRun/Fail の語彙は変更していない。

## 8. lease / scope bookkeeping

round 2 task spec は lease を `tools/testsigned-driver/`、`tools/virtual-audio-driver/`、`drivers/rvf-virtual-audio/`、`evidence/rf1191/`、`.github/workflows/virtual-audio-driver-probe.yml`、rf1191 docs 3 ファイルへ明示的に拡張した。今回の `tools/testsigned-driver/README.md` と `TestDevice.ps1` の変更はこの拡張済み lease に含まれる。`crates/`、`vendor/`、docs index、他 workflow、lockfile、consumer repository は変更していない。並列占有との実競合は確認されていないが、lease clean の記録は拡張済み範囲を前提とする。

## 9. evidence-only commit 例外と SHA chain

probe 対象 SHA は measurement-surface commit `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce` である。fresh run 47501354810 はこの SHA を checkout して実行された。本 evidence を記録する後続 commit は evidence-only 例外とする。evidence-only commit SHA は自分自身を参照できないため、probe SHA から final head まで `tools/`、`drivers/`、`crates/`、`.github/workflows/` の diff がゼロであることの確認コマンドと結果は PR 本文に記録する。measurement surface commit を probe 後に追加した場合は chain が切れるため、その場合は再probeなしに Pass としない。

## 10. 検証コマンド記録

| コマンド / lane | exit / verdict | 要点 |
| --- | --- | --- |
| `mise run fmt-check` | 0 / Pass | rustfmt 差分なし |
| `mise run check ruviform-audio-device` | 0 / Pass | locked all-target check pass。Rust crate は round 2 で非変更 |
| `mise run lint ruviform-audio-device` | 0 / Pass | clippy `-D warnings` pass。Rust crate は round 2 で非変更 |
| `mise run test ruviform-audio-device` | 0 / Pass | unit/integration/doc tests pass。Rust crate は round 2 で非変更 |
| `mise run lint-audio-real-input` | 0 / Pass | real-device feature lint pass。`crates/ruviform-audio-device/**` は round 2 で非変更 |
| PowerShell parser validation | 0 / Pass | `TestDevice.ps1`、`Invoke-FaultCases.ps1` parser-ok。runtime evidence には使わない |
| `Test-RemovalQuiescenceGate.ps1` selftest | 0 / Pass | synthetic selftest 12/12 pass。EXT-L3 evidence には使わない |
| `actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 / Pass | workflow syntax pass |
| `mise exec -- prek run --files <changed files>` | 0 / Pass | whitespace/YAML/private-key/actionlint hooks pass |
| `mise run build-vaudio-driver` locally | environmental fail / NotRun 相当 | ローカル host に `WindowsKernelModeDriver10.0` build tools/WDK がなく MSB8020。Pass にはしない |
| EXT-L3 driver-build stage | Pass | probe runner で `driver-build ok`、`RvfVirtualAudio.sys` build済み |
| EXT-L3 `virtual-audio-driver-probe` targeted dispatch | lane success / `device_loss_audio` Unsupported | probe SHA `413f8a3a...`、直列 1 本、active run 0 を確認後 dispatch、`gh run watch 47501354810 --exit-status` foreground watch 完了 |

ローカル検証は変更範囲の検証であり、統合受入の成功ではない。統合検証は merge 後の対象 SHA に対する必須 CI/probe 証拠で判定する。

## 11. 残リスク

1. 真の物理 USB removal や、root-enumerated ではない virtual bus が生成する asynchronous disappearance では別結果になり得る。本 Unsupported は現行 root-enumerated virtual endpoint architecture と documented user-mode removal API の範囲である。
2. service-stop-first は service restart 自体が stream invalidation/close を起こしうるため、open-stream device-loss stimulus として使えない。真の virtual bus/asynchronous disappearance は別アーキテクチャであり residual risk として残す。
3. `PNP_VetoDevice` を作った OS 内部判定（audio service handle、PortCls、root enumerator）の分解は公開 artifact だけでは確定できない。ただし open-stream invalidation が進まないという結論には影響しない。
4. output stream は cpal portable path、input stream は native pathであり、真の surprise removal で error kind が異なる可能性は残る。現行 stimulus ではどちらにも OS error fact が届かなかった。
5. `Removable` を function driver が立てる点は measurement exception であり、production-equivalent contract の証明ではない。test-signed driver を product-like baseline として使う判断が変われば rollback 対象である。

## 12. pstack Verification

- Runtime Verification: 実行。canonical mise lanes、PowerShell parser/selftest/actionlint/prek、fresh EXT-L3 artifact id 15924584135 の download/展開、raw/controller detail、eject capability/veto output、endpoint/capture counters、recovery、AC4/AC5 artifact を照合した。ローカル `build-vaudio-driver` は WDK toolset 不在の MSB8020 で Pass にせず、runner の driver-build success を EXT-L3 evidence として使う。
- Formal Verification: NotApplicable。proof target/formal harness/依存/検証境界を変更していない。`mise run test-formal` は実行していない。
- session-subagent / independent review: NotRun。worker dispatch は helper worker/sub-dispatch を使わない指示であり、round 2 task spec も独立 review の実行を要求していない。独立 review を Pass 扱いにはしない。
