# Issue #1009 input xrun allocation-mode trace / driver-internal cause-isolation 証跡

## 対象と範囲

- 対象 Issue: `scarecrow173/ruviform#1009`
- branch: `test/1009-xrun-allocation-mode-trace`
- provisioned run の対象 SHA: `9ea7dd98b916dcdc46fac60eeb94c4ead4ffc7d7`（driver/controller diagnostic implementation commit。evidence/runbook更新は後続 commit）
- OS: local canonical lane は Windows、provisioned lane は GitHub-hosted `windows-2025`
- 実行日時: provisioned run `2026-11-30T07:59:51Z` 開始、`2026-11-30T08:06:24Z` 完了（UTC）
- 実施者: Orca worker `orca_session_id:6512a8b1-64bc-4691-afb7-f6a1c14c5072`
- slice: AC3 driver-internal cause-isolation / remediation-design slice。Issue #1009 全体の close ではない

本書は run `46307782111` attempt 1 で残った input xrun positive/negative Fail に対する driver 内部原因切り分けを記録する。typed Xrun、forward frame-position gap、`ClockDiscontinuity`、negative sample gap の oracle は緩めない。diagnostic event、trace capture、workflow success、registry write/readback、cleanup success は typed xrun oracle の代替にしない。

## 出発点（run `46307782111` attempt 1 の確定済み事実）

- positive `capture-overflow-drop-input` は typed xrun 0、`ClockDiscontinuity` 0、forward gap 0/max gap 0、input callbacks 299、output callbacks 302 で **Fail**。
- negative `capture-content-gap-input-negative` は sample gap false、input callbacks 298、output callbacks 303 で **Fail**。
- trace capture/decode は成立し、`EventsLost=0`、`BuffersLost=0`。両 case で `0x1001` scenario snapshot は decode できたが、`0x1002`-`0x1005` はなかった。
- H1 registry/snapshot/load timing と H2 target pin mismatch は reject、H3 suppression window/completion index は confirm、H4 OS packet skip と H6 zero-fill/detector alignment は unresolved。
- output render underrun は正式 Unsupported であり、input Fail の補完には使わない。

## 実装前の静的分析（base `c6cee58f516e285abdc043413eb0516a6132c3eb`）

行番号は実装前 base SHA `c6cee58f516e285abdc043413eb0516a6132c3eb` の `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` に対するものであり、run `46307782111` の head SHA `49f55690a37f16d1425cf07d2c28fee7a8f04294` と混同しない。

- `AllocateBufferWithNotification` では buffer map 後に `m_ulNotificationsPerBuffer = NotificationCount_` を設定し、同じ場所でだけ `m_ullXrunZeroStartByte` / `m_ullXrunZeroEndByte` を計算して `0x1002` を emit していた（base lines 700-715）。`m_ulNotificationIntervalMs` も同関数内でだけ設定されていた（base lines 719-720）。
- `AllocateAudioBuffer` では `m_ulDmaBufferSize` を設定する一方、`m_ulNotificationsPerBuffer = 0` に固定し、zero range と notification interval を計算していなかった（base lines 968-972）。
- timer は `KSSTATE_RUN` で `m_ulNotificationIntervalMs > 0` の場合だけ arm されていた（base lines 1547-1560）。completion index と packet counter は `TimerNotifyRT` でだけ進み、notification suppression も同じ completion path にだけあった（base lines 2072-2115, 2117-2120）。
- したがって、もし実 stream が non-notification の `AllocateAudioBuffer` path なら、notification interval は 0、timer は arm されず、completion index は進まず、現行 capture-overflow-drop notification suppression は構造的に発火しない。content gap についても zero range が未初期化のままなら zero-fill boundary へ到達しない。
- ただし run `46307782111` の artifact には allocation path を直接示す event がなかった。上記は static analysis に基づく strong suspect であり、allocation path が non-notification だったと確定扱いしなかった。本 slice の新しい bounded diagnostic event で confirm/reject する方針だった。

## 新 diagnostic event

driver 側の実装位置は provisioned run対象 SHA `9ea7dd98b916dcdc46fac60eeb94c4ead4ffc7d7` の `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` / `.h` である。event id、名前、payload layout、emit capは次のとおり。これらは oracleではなく、positive/negative verdict、cleanup vocabulary、`rf1009-xrun-case/v1` schema、typed Xrun/forward frame-position gap/ClockDiscontinuity/negative sample gapの意味を変えない。

| event id | 名前 | emit条件と上限 | data2 | data3 | data4 |
| --- | --- | --- | --- | --- | --- |
| `0x1006` | `allocation-mode` | `AllocateBufferWithNotification` / `AllocateAudioBuffer` の呼出ごと。stream allocation回数で bounded | bits 0-7 path（1=notification, 2=non-notification）、bit 8 capture、bit 9 injection target、bits 16-31 notification count | high32 requested size、low32 aligned actual size（失敗時 0） | high32 NTSTATUS、low32 notification interval ms |
| `0x1007` | `notification-registration` | `RegisterNotificationEvent` / `UnregisterNotificationEvent` ごと。client registration回数で bounded | bits 0-7 operation（1=register, 2=unregister）、high32 NTSTATUS | high32 count before、low32 count after | high32 notifications-per-buffer、low32 notification interval ms |
| `0x1008` | `timer-state` | `SetState` ごと。state transition回数で bounded | bits 0-7 new state、bits 8-15 old state、bits 16-23 action（0 none, 1 arm, 2 cancel, 3 skipped-zero-interval）、bit 24 timer API result、bit 25 capture、bit 26 injection target | high32 notifications-per-buffer、low32 notification interval ms | high32 `SetState` NTSTATUS |
| `0x1009` | `progression-snapshot` | RUN/STOP遷移、初回 completion、suppression entry/exit、16 completionごと、non-notification polling positionの閾値 crossing。stream runあたり最大24件 | bits 0-7 reason、bits 8-15 sequence、bits 16-39 completion index low24、bits 40-55 packet counter low16、bit 62 capture、bit 63 injection target | high32 linear position low32、low32 presentation position low32 | high32 write position low32、low32 last OS read packet low32 |
| `0x100A` | `zero-range-derivation` | allocation path評価ごと。stream allocation回数で bounded | bits 0-15 reason（0 derived, 1 non-notification, 2 scenario-not-content-gap-or-disabled, 3 non-target-pin, 4 invalid-notification-input, 5 allocation-failed）、bits 16-31 notification count、bits 32-39 scenario、bits 40-55 start packet、bits 56-63 packet count | zero start byte | zero end byte |

補足:

- `0x1009` は per-packet無制限 eventではなく、stream runあたり24件で停止する capped diagnosticである。position low32は短い provisioned caseの診断用 truncationであり、adapter oracleではない。
- notification allocationでzero rangeがactiveでない場合（non-target pin、またはscenarioがcapture content gapでない/disabled）には rangeを0に保ち、従来 `0x1002` の代わりに `0x100A` でskip reasonを観測する。activeなcapture content gap targetに対するzero-fill semanticsは変えない。
- controller `tools/virtual-audio-driver/Invoke-XrunCases.ps1` は既存 `<BinaryEventData>` / `<EventPayload>` scanを維持し、`0x1006`-`0x100A` を hit ids、qwords、decode JSON/TXT、case JSON diagnosticsへ追加した。eventが見つからない場合は payload container/provider/decode成立後の非 emissionと capture/decode不成立を区別できる。

## provisioned run

- workflow: `.github/workflows/virtual-audio-driver-probe.yml`（read-only。workflow fileは変更していない）
- run id: `46377993502`
- attempt: `1`
- url: `https://github.com/scarecrow173/ruviform/actions/runs/46377993502`
- head branch/SHA: `test/1009-xrun-allocation-mode-trace` / `9ea7dd98b916dcdc46fac60eeb94c4ead4ffc7d7`
- artifact: `virtual-audio-driver-probe-windows-2025-attempt-1` / artifact id `15358270412`
- workflow conclusion: `success`（probe機構完走。case Passとは別）
- driver build/provisioning: `driver-build=ok`、source rev `9ea7dd98b916dcdc46fac60eeb94c4ead4ffc7d7 dirty=False`、devnode `ROOT\MEDIA\0000`、endpoint pair 1
- cleanup: `cleanup=ok`、`primitive_status=ok`、`leftovers=0`、`errors=0`、unprovision `residue-check=ok leftovers=0`
- artifact copy: `evidence/rf1009/provisioned/run46377993502-attempt1/artifact-excerpt/`。GitHub artifactが正本であり、copyは検収用抜粋。ETL binary、driver binary、証明書、catalog、巨大な生 XML/ETL traceは commitしていない

### case result（workflow statusと分離）

| case | verdict | detail | typed xrun | ClockDiscontinuity | forward gap | max gap | sample gap | input/output callbacks | trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `capture-overflow-drop-input` | **Fail** | `positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero` | 0 | 0 | 0 | 0 | false | 299/303 | captured/decode `ihv-events-decoded` |
| `capture-content-gap-input-negative` | **Fail** | `negative-control-oracle-not-met:sample-gap-missing` | 0 | 0 | 0 | 0 | false | 300/302 | captured/decode `ihv-events-decoded` |

registry投入は両caseとも `applied=true`、scenario/start/countは positive `capture-overflow-drop/20/3`、negative `capture-content-gap/20/3`、cleanupは両caseとも `cleared` だった。それでもcaseはFailであり、FailをPass/Unsupported/NotRunへ読み替えない。

## driver trace decode と allocation mode 実測

両caseとも payload containerとdecodeが成立し、event非 emissionとcapture/decode不成立は区別できる。

| case | events total | payload containers | EventsLost | BuffersLost | hit ids | hit count |
| --- | --- | --- | --- | --- | --- | --- |
| positive | 980 | 976 | 0 | 0 | `0x1001`, `0x1006`, `0x1008`, `0x1009`, `0x100A` | 41 |
| negative | 981 | 977 | 0 | 0 | `0x1001`, `0x1006`, `0x1008`, `0x1009`, `0x100A` | 41 |

共通の直接観測結果:

- `0x1001` scenario snapshot: target=1、期待どおり positive scenario=1、negative scenario=2、start=20、count=3。
- `0x1006` allocation-mode: target capture streamは **`AllocateAudioBuffer` non-notification path**。requested/actual sizeは12288 bytes、notification count=0、notification interval=0 ms、status=`0x00000000`。
- `0x1007` notification-registration: decoded payload内に **0件**。notification event登録は発生しなかった。
- `0x1008` timer-state: target capture streamでは `0->1`、`1->2`、`2->3`、`3->2`、`2->1`、`1->0` の遷移を観測。RUN遷移では `skipped-zero-interval`、notification intervalは常に0 ms。timerはarmされなかった。
- `0x1009` progression-snapshot: cap 24件へ達し、最初が `run-transition`、残りは `polling-position`。completion indexとpacket counterは終始0。linear/presentation positionは進み、positiveは最後のsnapshotで65280、negativeは51840（いずれもlow32）。write positionも進んだが、`last_os_read_packet` は `0xffffffff`（`ULONG_MAX`）のままだった。
- `0x1002` zero-range: 0件。
- `0x1003` suppression-transition、`0x1004` zero-fill-boundary、`0x1005` OS packet gap: 0件。
- `0x100A` zero-range-derivation: target capture streamについて reason=`non-notification-allocation`、notification count=0、positive scenario=1、negative scenario=2、start/end byte=0。後続のnon-target allocationではscenario=0のinactive skipも見えた。

### 原因切り分けの確定

- H1/H2 reject は維持する。registryは両caseでapply/readbackされ、`0x1001` は target=1と正しいscenario/start/countを示した。
- H3 は confirm から更に強く確定する。notification interval 0でtimerがarmされず、completion index/packet counterが0のままなので、notification suppression windowへ到達する構造自体がなかった。
- H4「OS packet skip」は、少なくとも本観測経路では主因ではない。non-notification allocationでは `GetReadPacket` が先頭で `STATUS_NOT_SUPPORTED` を返す設計であり、event-driven OS packet read自体が成立していない。`last_os_read_packet=ULONG_MAX` はこの構造と一致する。
- H6「zero-fill/detector alignment」は detector alignment以前に、zero rangeがnon-notification allocationでderivationされないことが直接原因だった。negativeのsample gap未検出はdetector defectと断定する必要がない。
- static analysisのstrong suspectは実測でconfirmされた。実 streamはnon-notification allocationであり、positive/negative両方の注入機構が有効化されなかった。

## remediation 判断

### (a) notification modeを正しく有効化できるか

本sliceのdriver lease内で「できる」と断定しない。allocation methodはOS/PortCls/audio engine側が選択し、実測ではdriverが両allocation entrypointを持っていても `AllocateAudioBuffer` が選ばれた。non-notification allocationを失敗させることはshared-mode captureを壊すだけで remediationではない。event-driven/exclusive系の経路変更はadapter/cpal/harness/OS契約へ波及するため、lease内の最小bounded fixではない。

### (b) shared-mode/non-notification capture向けにposition-accountingベース等へredesignすべきか

positive capture-overflow-dropについてはredesignが必要と判断する。notification suppressionはnon-notification captureには構造的に適用できない。一方、positionを人為的に進める注入はaudio engineのcapture position、ring buffer内容、timestamp相関へ影響し、現行scenarioのnotification completion単位とも整合しない。adapter oracle、harness、schema、driver contractの意味を壊さずにlease内だけで確実実装できるとは判断できなかった。本sliceでは実装しない。

### (c) content gap zero-rangeをnotification-independent quantum/byte contractに分離できるか

概念上は分離できる可能性があるが、現行schemaの`start_packet`/`packet_count`はnotification completion単位であり、non-notification allocationからnotification count/quantumを得られない。`AllocateAudioBuffer`でnotification countが得られない場合にquantumを推測で決めないという制約に従い、本sliceでは実装しない。byte/time単位を明示するcontract設計が先に必要である。

### 最小bounded fixの判断

remediation fixは実装しなかった。実装したdriver変更はbounded diagnostic eventと、inactive scenario/non-target pinでzero rangeを0に保ってskip reasonを報告する診断上の分離に限定する。activeなcapture content gap targetのzero-fill semantics、notification suppression semantics、adapter oracle、scenario schema、cleanup vocabularyは変更していない。positive/negativeはFailのままである。

## realtime path invariant static review（AC4）

- allocation-free: streaming pathに入る `WriteXrunProgressionDiagnostic` は新規allocationを行わない。`GetPosition` / `TimerNotifyRT` / `SetState` からのemitも事前確保されたadapter commonの既存 `WriteEtwEvent` 経路だけを使う。`CountNotificationEvents` と registration diagnosticはpassive/pagedなregister/unregister pathに限定される。
- bounded: progression snapshotはstream runあたり24件で停止する。timer stateはstate transitionごと、registrationはclient registration callごと、allocation/zero-rangeはallocation callごとであり、per-packet無制限 eventではない。
- integer-only / no floating point: 新規 payload packing、threshold comparison、counter更新はintegerのみ。floating pointは追加していない。
- passive-level API / registry / file I/O: streaming pathのdiagnosticではregistry/file I/O、文字列構築、pool allocation、passive-level APIを追加していない。registry readは従来どおりstream作成時のsnapshotに限定される。
- lock順序: `GetPosition` と `TimerNotifyRT` 内のprogression emitは既存 `m_PositionSpinLock` 保持下で、既存のposition更新や従来IHV eventと同じ境界に留め、新しいlockを追加していない。loopback lockとの順序を変えていない。
- 例外/注意: polling-position diagnosticの閾値計算には `m_ulDmaMovementRate / 100` のbounded integer除算を使う。これはfloating pointではなく、注入判定やoracle計算ではなく diagnostic emit rate limiterである。allocation-free/bounded/no-floating-pointのAC4確認を覆すものではないが、将来はallocation時の事前計算へ移せる。

これはstatic reviewであり、formal proofではない。provisioned driver buildはrun `46377993502`で`driver-build=ok`だった。local driver buildはWDK toolset不在で後述のとおりNotRunである。

## capability matrix/runbook 更新

`docs/designs/issue-629-provisioning-runbook.md` の次の2行を run `46377993502` attempt 1 へ同期した。

- input capture overflow deterministic injection → typed xrun observation: **Fail** のまま。non-notification allocationによりnotification suppressionが構造的に発火しないことを記録。
- input capture content gap negative control: **Fail** のまま。zero-range derivation skip reason=`non-notification-allocation`でzero-fillへ到達しないことを記録。

output render underrunの正式 Unsupported行と historical starvation Unsupported行は維持し、input Failの埋め合わせには使っていない。

## artifact excerpt sha256 inventory

対象 directory: `evidence/rf1009/provisioned/run46377993502-attempt1/artifact-excerpt/`。inventoryは `evidence/rf1009/provisioned/run46377993502-attempt1/artifact-inventory.json` に file/bytes/sha256を保存した。hashとbytesはdownload直後のartifact excerpt原本に対する値であり、repository hookがtext copyの末尾newlineやline endingを正規化した場合でも、原本の検収値として使う。GitHub artifactが正本である。

```text
260e24621a4559d7e5de5c84258d0e00897a1185c7a6ac5753b986f3609173d9  stage-cleanup-windows-2025.txt
fe66fffc2d357c4a1a5069923977ecd14c33a3d4a48b5a57db13feaf7fbbe083  stage-driver-build-windows-2025.txt
c1b7248a332710868d1357158c50c04d3340f859542df2257494241f2dac182a  stage-env-build-surface-windows-2025.txt
fd3e69abf95c3ea9b677fcf7e5bff674b6dd321b9968343488a8d72e580d53f6  stage-xrun-cases-windows-2025.txt
394f3114f64adff7899f9733ed5f371f924a08d7a47900cd7797416375d357fc  vaudio-primitive-provision/artifact-manifest.json
5360556ea72fe862d1d5afd816fadbb559c298cecfd79fa606266cf1103d6cf3  vaudio-primitive-provision/stage-driver-build.log
97073c3b45e0eb6e2e19e8a89021caca1aaa16e56adc920eefbf67e5a14803c6  vaudio-primitive-provision/workflow-adapter-summary.txt
b618a954a6371452a6f46e0fb8ff61d799706351193da2e4b38200fab8c9cea8  vaudio-primitive-state.json
654d00cddad072efe1d4cb641952daea6ef5740817fd9d498589b588b4b3f066  vaudio-primitive-unprovision/artifact-manifest.json
f26c2b0fe5242601365cfc459c9fb6a6bf53d9fc256c63d74eb3d4bd38d1d025  vaudio-primitive-unprovision/stage-residue-check.log
ccf4d86371a1d391aa1b8bfbed085dd0d665c816a758fc161a915fbef406412a  vaudio-probe-windows-2025.json
28e4b8bffbd98f6ae7305e94d45283a77bafbce543ad6f539f28735dff7643e0  vaudio-unprovision-state.json
a76209bc506303b957ce35815d5146c5746b024e401b076a4a8ec1b07b1c9f27  xrun-cases-windows-2025/endpoint-probe-xrun-windows-2025.txt
f5aa21d0c6f5f1443195be38fc481c59f4b61a456c9332850ce24d1a1656eff6  xrun-cases-windows-2025/rf1009-xrun-case-capture-content-gap-input-negative-windows-2025.json
3063f045e9ea126ef7c9c22483592c6f95dd8563972b4d29dcf25a58c336a178  xrun-cases-windows-2025/rf1009-xrun-case-capture-overflow-drop-input-windows-2025.json
539a6e3b35010bc29413f98226a2d13e783d26d1ab86dafbf4129f992bb01c7d  xrun-cases-windows-2025/rf1009-xrun-cases-windows-2025.json
625b472e88e7ad8985de7a475814f5a66127e244952ba362e0288c07525e60f1  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.json
de819ada110489afa8c9f87b8db1305f5f64ee1e26f9d187a275f5a0f905089b  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.txt
7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025-driver-trace-provider-file.txt
d521d64d5d3e1f5615a694b796764ade4e41b07ab704eed7548be3917e8201f1  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025.result.json
1fe47c206d26cef8a8c80c4a315cfb648161d02d07ff0c0fa6b0230ddb9e3359  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025.stderr.txt
c45c6012e587311fb0bddcee0065b40abfd3167c1563b755e2d9d0ad2a085ebf  xrun-cases-windows-2025/xrun-capture-content-gap-input-negative-windows-2025.stdout.txt
9461dd0a63827caf20d2c23181576303cd5f60675f61493d0ecc768b266b25ff  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.json
17196d21d0eb1d6454038b6f651db28eca55e5275c9234c2d461f6eec5f7674c  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.txt
7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025-driver-trace-provider-file.txt
2800076ec3412211eb3eacf5df4a75ce68e970ff4849e7be4c6b8d776972760e  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025.result.json
8f06388b36a94ded7a11a44809e5afabfc71cf3c94de9a0c17293516d62c993d  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025.stderr.txt
65e6bada4ce59a699b0a8a02c24424d4b182c1956c2461d286e4e98cfdcc804f  xrun-cases-windows-2025/xrun-capture-overflow-drop-input-windows-2025.stdout.txt
75f5681ee3eb6c587b7e3d3d1c0fb089285c61801b9d8beb981896468df240f8  xrun-cases-windows-2025/xrun-controller-windows-2025.txt
```

## 検証記録

| lane | command | OS | exit code | verdict | 要点 |
| --- | --- | --- | --- | --- | --- |
| fmt | `mise run fmt-check` | local Windows | 0 | Pass | `cargo fmt --all -- --check` 成功 |
| check | `mise run check ruviform-audio-device` | local Windows | 0 | Pass | package check成功 |
| lint | `mise run lint ruviform-audio-device` | local Windows | 0 | Pass | clippy `-D warnings` 成功 |
| unit/package test | `mise run test ruviform-audio-device` | local Windows | 0 | Pass | 85 unit + integration/doc tests成功 |
| real-input lint | `mise run lint-audio-real-input` | local Windows | 0 | Pass | real-device feature clippy成功 |
| xrun local harness compile/test | `mise run test -- ruviform-audio-device --features real-device --test virtual_endpoint xrun -- --test-threads=1` | local Windows | 0 | Pass（local unit相当） | 14 passed、provisioned endpointを必要とする3 testはignored。AC3 provisioned evidenceの代替ではない |
| RT tests | `mise run test-rt` | local Windows | 0 | Pass | workspace `rt_` tests成功 |
| local driver build | `mise run build-vaudio-driver` | local Windows | 1 | NotRun（環境不足） | `WindowsKernelModeDriver10.0` toolset不在でMSBuildが開始時に失敗。driver sourceのcompile evidenceはprovisioned workflow側 `driver-build=ok` を使う |
| controller static validation | `pwsh -File tools/virtual-audio-driver/Invoke-XrunCases.ps1 -Os windows-2025 -ValidateOnly` | local Windows | 0 | Pass | static validation only。runtime evidenceではない |
| daily CI contract tests | `mise run test-ci-daily` | local Windows | 0 | Pass | 113 passed |
| tracker CI contract tests | `mise run test-ci-tracker` | local Windows | 0 | Pass | 108 passed |
| hooks | `mise exec -- prek run --all-files` | local Windows | 0 | Pass | whitespace/yaml/toml/actionlint hook成功 |
| provisioned manual lane | `gh workflow run virtual-audio-driver-probe.yml --ref test/1009-xrun-allocation-mode-trace` + foreground `gh run watch 46377993502 --exit-status` | GitHub-hosted windows-2025 | 0 | workflow success / cases Fail | probe機構完走、cleanup ok、xrun positive/negativeはFail。workflow successをcase Passと混同しない |
| actionlint対象workflow | `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | local Windows | 未実行 | NotApplicable | workflow file変更禁止かつ変更なし |

## 変更禁止範囲の確認

rf#1034 protected paths、docs index、`.github/workflows/**`、ルート `Cargo.toml`、`Cargo.lock`、`crates/**`、共有mise lane定義、hook設定は変更していない。`crates/ruviform-audio-device/tests/virtual_endpoint.rs` も変更していない。adapter oracle、output Unsupported contract、scenario schema互換性は変更していない。占有外変更は行わず、provisioned lane実行前のlane競合だけ Coordinatorへ確認した。

## 次 slice への残件

1. notification enablement: shared-mode captureでnotification modeを使えるのか、audio engine/PortCls契約上 driver側で制御不能なのかを調査する。adapter/cpal/harnessまたはOS契約へ波及する可能性が高い。
2. position-accounting redesign: non-notification captureでmissing frameを表すには、audio engine position/ring buffer/timestamp相関を壊さない注入 semanticsが必要。現行notification completion単位のscenarioと整合させる必要がある。
3. notification-independent content gap contract: zero rangeをbyte/time単位または明示的quantum契約で表す必要がある。non-notification allocationからquantumを推測しない。
4. 上記contractが確定した後で、必要なlease（driver、adapter/harness、schema/evidenceのどれを含むか）を明示し、最小bounded fixとprovisioned再測を行う。
5. AC3 Passには、確定したoracleを満たすprovisioned run evidenceが依然必要。本sliceのcaseはFailのままである。
