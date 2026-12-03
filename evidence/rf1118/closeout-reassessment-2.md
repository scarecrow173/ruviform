---
id: "EVIDENCE-Rf1118CloseoutReassessment02"
type: "evidence"
status: "proposed"
title: "rf#1118 closeout 再評価 2 の証跡"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  references:
    - "evidence/rf1118/closeout-reassessment.md"
    - "docs/specs/rf1118-closeout-reassessment-2.md"
    - "docs/test-specs/rf1118-closeout-reassessment-2.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 2 の証跡

**現時点では Issue #1118 の close 条件に未達がある。** 初回再評価の B-01 は比較証跡がそろった。B-02 では capture stall の typed xrun と再作成時の busy の帰属が確認できた。残るのは rf1009 の drop 注入、稼働中の audio stream の失効、endpoint 復旧、対象 SHA の 3OS と両 Consumer の証跡である。

2026-12-04 JST の基準は `origin/main` の `0d798bd7fcca4ce15ca3c4841f2c99f63ec9a2a5`（PR #1174）。以下の Branch EXT-L3 は表の実測 SHA に対する証拠である。Issue の要求状態と判定は [POLICIES.md](../../POLICIES.md) に従う。[Issue #1118](https://github.com/scarecrow173/ruviform/issues/1118)・[前回の再評価](closeout-reassessment.md)

## Issue 本文の受入条件

| # | 要求状態 | 受入条件 | 判定と根拠 |
| --- | --- | --- | --- |
| 1 | Required | 旧 5 run の再集計と最新 baseline の独立評価。R01〜R04/R08 で trigger の生成・未生成、条件付き逆行、非 burst 対照、残差と反証を記録 | **Pass**。旧ログと再集計コード、最新 baseline の個別照合、および 14 case の有限な探索がある。自然発生の決定的な誘発条件は未確立。[旧 run の照合](adapter-chunk-attribution/old-run-correlation.md)・[再集計コード](analyze_adapter_chunk_attribution.py)・[baseline 照合](adapter-chunk-attribution/run46988650530-correlation.md)・[Native 探索](native-wasapi-scheduling-probe.md) |
| 2 | Required | Native/CPAL の raw position、QPC、padding、供給 frames、API status、callback/playback、adapter 値を追跡し、IAudioClock2 と driver/ETW の有無を明示 | **Pass**。Native と CPAL の raw 診断に加え、比較 12 行で IAudioClock2 が available。Native は CPAL 固有の値を持たず、独立した補正前 playback 値と比較 stream の driver/ETW は欠測。順次 API 呼び出しの同時性は保証されない。[raw 診断](cpal-wasapi-raw-probe.md)・[比較 JSON](upstream-sysvad-comparison/run47203600510-audio-comparison.json) |
| 3 | Required | 固定条件で RVF/Upstream SysVAD × CPAL/Native WASAPI を比較し、欠測と代替切り分けを記録 | **Pass（比較証跡）**。R01/R03/R08 の各 4 leg、12/12 を取得。旧 B-01 の Native 欠測は解消。比較 run での同一異常 event の原因帰属は NotRun。原因層には条件 5 の pre-fix 同一 event を使う。[比較結果](upstream-sysvad-comparison.md) |
| 4 | Required | 自然発生の再現条件、試行母数、観測時間、誘発探索と限界を記録 | **Pass（記録要件）**。旧 roundtrip の 5 run 中 1 run、正式 baseline の 2 run 中 1 run で自然発生。実行条件が異なるので母数は個別に扱う。探索の条件、観測数・時間、未誘発と非再現の限界を記録済み。[初回評価](closeout-evaluation.md)・[Native 探索](native-wasapi-scheduling-probe.md) |
| 5 | Required | 同一 regression event の最初の逆行層と、原因・伝播・誘発候補を特定 | **Pass（観測した adapter 回帰）**。pre-fix run `46988650530` の R01/R03 では対応する CPAL callback/playback、raw QPC、stream/device position が単調で、adapter callback のみ逆行。backend callback の分割時に chunk offset を invocation instant に加算したことが原因。大きな write window は誘発条件、Consumer から見える逆行は結果。旧自然発生 4 event は write window 欠測のため同型のパターン照合まで。今回の busy の帰属は timestamp event から独立。[adapter 帰属](adapter-chunk-attribution.md) |
| 6 | Required | 修正後の固定条件・同等観測で rf1034 baseline が複数の連続 run で effective regressions 0。raw、startup grace、前後比較、成功基準を記録 | **Pass（固定 SHA の実測）**。output 修正後 `68d89b6a` の 2 run と input 診断後 `7937f696` の 2 run で baseline/roundtrip の raw/effective regressions 0。修正前後の観測量、grace 分類と deterministic test を併記。[output 修正](output-callback-timestamp-fix.md)・[初回評価](closeout-evaluation.md)・[input 実測](input-live-attribution.md) |
| 7 | Required | raw observation、原因 Property の回帰テスト、Windows EXT-L3 と、roundtrip・format/PCM・lifecycle・xrun/fault の非回帰 | **Unsupported（必須 fault が未達）**。timestamp source の契約テストと連続 EXT-L3、48 kHz F32 stereo roundtrip、通常の lifecycle、permission、MIDI 消失、rf1009 negative、capture stall の typed xrun は実測範囲で Pass。rf1009 positive と audio device loss/reopen が残る。MIDI 再出現も今回の bounded recovery 内では未観測。[output 修正](output-callback-timestamp-fix.md)・[最新 fault run](driver-remove-busy-attribution/README.md) |
| 8 | Required | 共通実装の canonical mise、必要な 3OS OS-L1、AudioLens/Synvelis の互換性・精度・RT の個別影響評価 | **NotRun（基準 SHA）**。修正 PR の crate 検証と `f9985c4c` の 3OS・両 Consumer は実測済み。基準 SHA では CI と両 tuple を取得していない。製品固有の受入は各 Consumer の Issue と resolved SHA で管理する。[前回の再評価](closeout-reassessment.md)・[証跡の対象 SHA](#3os-os-l1-と-consumer) |

## 新規 merge と実測の対応

次表の Windows run は Windows Server 2025 x64（build 26100）の GitHub-hosted runner で実行した。artifact の SHA-256、driver と endpoint の識別情報、取得条件は各証跡に記録されている。

| PR と merge SHA | Run と実測 SHA | Artifact | 判定に使った観測 |
| --- | --- | --- | --- |
| [#1168](https://github.com/scarecrow173/ruviform/pull/1168) `8f955b6e` | [47203600510](https://github.com/scarecrow173/ruviform/actions/runs/47203600510) `be0118f2ca680319c9c5b2a77d3a74f254dbff74` | [15772764001](https://github.com/scarecrow173/ruviform/actions/runs/47203600510/artifacts/15772764001) | 比較取得 Pass。旧 CPAL-only run `47139955001` の Native 欠測が解消。 |
| [#1169](https://github.com/scarecrow173/ruviform/pull/1169) `f00be6fa` | [47210279567](https://github.com/scarecrow173/ruviform/actions/runs/47210279567) `9242ea00e015a196ed1c88756d259a5844e83b5e` | [15778075382](https://github.com/scarecrow173/ruviform/actions/runs/47210279567/artifacts/15778075382) | 900 ms stall による typed capture xrun 1、discontinuity 2、forward gap 43,104 frames、callback 再開。元 audio endpoint は active。 |
| [#1170](https://github.com/scarecrow173/ruviform/pull/1170) `337b9a17` | [47214994749](https://github.com/scarecrow173/ruviform/actions/runs/47214994749) `30cf227fbe18b155c5e120e2b144ef536158bbf2` | [15777983112](https://github.com/scarecrow173/ruviform/actions/runs/47214994749/artifacts/15777983112) | remove 成功から stream 解放まで capture 3 API は全件 `S_OK`、成功 packet flags 0。元 ID の removed 通知は解放後。 |
| [#1172](https://github.com/scarecrow173/ruviform/pull/1172) `334c1b0d` | [47219484243](https://github.com/scarecrow173/ruviform/actions/runs/47219484243) `579ba46285a2155f23fdb1efdd05d8716bd256cf` | [15781372091](https://github.com/scarecrow173/ruviform/actions/runs/47219484243/artifacts/15781372091) | 元 SWD と MMDevice ID を照合。interface 無効化から `OnDeviceRemoved` まで約 12.5 秒。新 devnode の INF bind は成功、start は Code 10。PortCls の対象 IRP はこの run では欠測。 |
| [#1173](https://github.com/scarecrow173/ruviform/pull/1173) `ced89e58` | [47223689267](https://github.com/scarecrow173/ruviform/actions/runs/47223689267) `01be7737ca2ef7931419d8a04235f2dd6bee28b9` | [15783616970](https://github.com/scarecrow173/ruviform/actions/runs/47223689267/artifacts/15783616970) | driver 側の IRP 到達、PortCls dispatch return と新 start の guard 拒否を採取。元 adapter の guard 解放より拒否が約 2.81 ms 早かった。 |

### upstream 比較

同じ run 内で RVF と pinned upstream SysVAD `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` を順に provision した。48 kHz、stereo f32、要求 480 frames、各 1.2 秒で、R01 control、R03 初期 25 ms と burst 後 8.47 ms、R08 API ごとの raw baseline を比較した。全 12 行で IAudioClock2 の device position/QPC を取得し、raw QPC と stream/device position の逆行は観測範囲で 0。RVF CPAL の R03/R08 には available frames が 0 の callback がそれぞれ 3 件/6 件あり、当該 callback の clock/write 値は対象外。Native は period 単位、CPAL は available frames を一度に drain する。別 stream の比較と修正後の非再現から旧逆行の原因を判定することはできない。[比較条件と raw artifact](upstream-sysvad-comparison.md)

### input path

PR #1147 の deterministic attribution は、backend raw 値が単調でも split 後の callback に `-9,780,200 ns` の逆行が出ることを示した。PR #1149 は同じ invocation の chunk に同じ callback instant を使い、capture/frame position を chunk ごとに進める。PR #1151 は backend が位置を報告しない場合に `None` を維持する fixture を追加した。固定 SHA `7937f696` の [47046795838](https://github.com/scarecrow173/ruviform/actions/runs/47046795838) と [47050204797](https://github.com/scarecrow173/ruviform/actions/runs/47050204797) は各入力 329 callbacks、157,920 frames、raw/effective regressions 0。非ゼロ offset chunk の capture provenance 再分類は Deferred。Consumer 固有の判断は各製品の oracle で確認する。[input 帰属](input-chunk-attribution.md)・[input 修正](input-callback-timestamp-fix.md)・[input 実測](input-live-attribution.md)

### xrun と device loss

| 対象 | 製品契約 | 注入・操作の到達 | 観測と verdict |
| --- | --- | --- | --- |
| capture stall の `xrun_probe` | bounded stall 後の型付き capture xrun と callback 再開 | 初期の CPU 負荷方式は packet loss 到達を確認できず Unsupported。後続 4 run で 900 ms の callback stall を実測。 | **Pass**。最新 run で typed xrun 1、discontinuity 2、forward gap 1（42,624 frames）、callback 再開。 |
| rf1009 `capture-overflow-drop-input` | driver drop、typed `Xrun`、`ClockDiscontinuity`、正の position gap と callback 再開 | registry `applied=true`。対象 capture は非通知 `AllocateAudioBuffer`、通知数・間隔 0、24 progression で completion index と packet counter が 0。通知完了に依存する trigger は `blocked-by-non-notification-allocation`。 | controller の元 verdict は **Fail**。現行方式の注入は **Unsupported**、成立した drop に対する製品 oracle は **NotRun**。headless の gap 分類テストと、EXT-L3 の stall は製品経路の部分証拠。 |
| rf1009 `capture-content-gap-input-negative` | PCM 内容欠落と position discontinuity を識別する | frame 9,600 から 1,440 frames の zero-fill を観測。 | **Pass**。typed xrun、clock discontinuity、forward gap は各 0。 |
| `device_loss_audio` の live 失効 | 稼働中に `StreamInvalidated` または control 側の typed device-not-found を観測 | disable は veto。fallback remove、PnP 列挙からの削除、SWD interface 無効化は成立。元 MMDevice は最新 run の live sample 各 100/100 で active、callback も継続。 | **Unsupported**。最初に途切れた境界は PnP remove から稼働中の endpoint 失効まで。capture HRESULT/flags と CPAL adapter 入り口に失効材料を観測せず、CPAL 内部 render HRESULT は未取得。通知は元 stream の解放後。単体の HRESULT mapping は検証できるが、実際の失効に対する propagation は未評価。 |
| `device_loss_audio` の復旧 | 再列挙し、期待する endpoint で reopen と callback 再開を観測 | 新 devnode の INF bind は成功。新 start は旧 adapter の guard 占有中に到達。 | **Unsupported（case）**。回復 10 poll で audio pair 0。busy の帰属は **Pass**。同一新 FDO/IRP で `PreviousInstances=1`、`NewAdapterCommonExit` と `StartDeviceExit` がともに `0x80000011`。再作成時の失敗箇所はここまで確定。旧 adapter の残り参照の保持者と非同期 IRP の最終完了は Unsupported。 |

最新 run では元 FDO の `DeviceIdentity` が `0xC0000034` を返した。元 devnode は Kernel-PnP 1010 の ID とスレッド、直後の driver event、その後の同じ FDO の解放で相関した。元の surprise removal と remove の PortCls dispatch return は `0x0`。これは dispatch 境界の観測であり、元の live endpoint がなぜ stream 解放まで active だったかは未確定。[xrun 観測](xrun-device-loss-observation/README.md)・[HRESULT 観測](device-loss-hresult-attribution/README.md)・[interface 相関](device-interface-portcls-correlation/README.md)・[guard 帰属](driver-remove-busy-attribution/README.md)

### 3OS OS-L1 と Consumer

| Gate | 既存の実測 | 基準 SHA の判定 |
| --- | --- | --- |
| 3OS OS-L1 / RT / 必要 feature | `f9985c4c28e57a499ebee5151b73ed1705ba24fc` の [Full CI 47067357308](https://github.com/scarecrow173/ruviform/actions/runs/47067357308) と [ci-summary 15701740296](https://github.com/scarecrow173/ruviform/actions/runs/47067357308/artifacts/15701740296)。summary は Pass、Windows/macOS/Linux の checkout、実 plugin OS-L1、RT、MSRV を確認。PR #1174 の 3OS witness は [候補 SHA の実行](https://github.com/scarecrow173/ruviform/actions/runs/47225659957) で取得した PCM oracle の証跡。 | **NotRun**。基準 SHA で Actions の run 一覧は 0 件。旧 SHA 以降に audio-device、audio-test、driver と計測経路の差分あり。 |
| AudioLens 互換性・精度・干渉 | [consumer-verify 47084911327](https://github.com/scarecrow173/ruviform/actions/runs/47084911327) の [AudioLens artifact 15709995277](https://github.com/scarecrow173/ruviform/actions/runs/47084911327/artifacts/15709995277)。RF `f9985c4c`、Consumer `80e762724322f3d41969290650ba6df9de57830f`。build/test、CLI、rf628 精度、OBS non-interference が Pass。18 Pass、1 NotRun、2 Unsupported、1 skipped。 | **NotRun**。基準 RF rev で影響評価を再取得する。製品の f64、長尺、CLI は AudioLens の独立 oracle の担当範囲。 |
| Synvelis 互換性・録音精度・RT | 同じ run の [attempt 2 artifact 15718610521](https://github.com/scarecrow173/ruviform/actions/runs/47084911327/artifacts/15718610521)。RF `f9985c4c`、Consumer `c626f757a7715e8f06eb6fdf078e838ede97d4f6`。build/test、`test-rt`、rf628 録音と RT alloc が Pass。19 Pass、2 NotRun、3 Unsupported、1 skipped。attempt 1 は別 Consumer SHA の `test-full` Fail。[attempt 1](https://github.com/scarecrow173/ruviform/actions/runs/47084911327/artifacts/15709261763) | **NotRun**。基準 RF rev で影響評価を再取得する。Windows 録音の EXT-L3 は Synvelis の製品固有 gate。[録音 Issue](https://github.com/scarecrow173/synvelis/issues/115) |

Consumer artifact の GUI 実 Window、Native Plugin Dock、実 OS、および未実行の Consumer headless 項目は各 tuple の NotRun/Unsupported のまま扱う。macOS/Linux の GUI-L2 と EXT-L3 は利用要件成立まで Deferred。物理機材は通常の必須 gate に含まれない。[POLICIES.md](../../POLICIES.md)

## Close を止める行と責任主体

すべて Required。責任主体は所有する境界に基づく。Issue 上で担当者の割当は確認できなかったため、以下は作業の責任主体であり個人の割当を表さない。

| 行 | 判定 | 実行環境と責任主体 | 完了に必要な証跡 |
| --- | --- | --- | --- |
| B-02a（条件 7）rf1009 drop 注入 | Unsupported / 製品 oracle NotRun | Windows EXT-L3、Ruviform の仮想 driver・fault fixture 担当。注入と分類のロジックは headless で検証可能。 | 実際の allocation mode で drop が成立したことを driver で確認し、同一 stream の typed xrun、clock discontinuity、forward gap と callback 再開を観測する。元 controller Fail と negative case も追跡する。[rf1009 の契約](https://github.com/scarecrow173/ruviform/issues/1009) |
| B-02b（条件 7）稼働中の audio 失効 | Unsupported | Windows EXT-L3、Ruviform の audio-device／仮想 endpoint 担当。HRESULT→typed mapping は headless で検証可能。 | 元の active stream に到達する操作を確認し、同じ endpoint/stream の MMDevice 状態、capture/render backend の挙動と typed error を照合する。 |
| B-02c（条件 7）audio endpoint の復旧 | Unsupported | Windows EXT-L3、Ruviform の driver/PnP fixture と audio-device 担当。 | 新 devnode の start を通過し、期待する audio pair の再列挙、reopen、callback 再開を記録する。旧 adapter の解放と再作成の順序も同じ run に残す。 |
| B-03（条件 8）3OS OS-L1 | NotRun | 既存 Full CI、Ruviform Coordinator。仮想 endpoint の実機 gate と別に CI で判定できる。 | 選定した close 対象 SHA の Windows/macOS/Linux の必要ケース、RT と feature の CI summary および checkout SHA を照合する。 |
| B-04a（条件 8）AudioLens | NotRun | Consumer CI、AudioLens 担当と Ruviform Coordinator。 | 対象 RF rev と AudioLens resolved SHA を固定し、互換性・精度・干渉の独立 oracle と未実行 lane を記録する。 |
| B-04b（条件 8）Synvelis | NotRun | Consumer CI、Synvelis 担当と Ruviform Coordinator。 | 対象 RF rev と Synvelis resolved SHA を固定し、録音・PCM・RT の独立 oracle と未実行 lane を記録する。 |

B-02a〜c の最終証跡には本番 Windows API を通る仮想 endpoint が必要。B-03 と B-04a/b は既存 CI の対象 SHA と oracle で判定する。input の provenance 設計、R05/R06 の追加 trigger 探索、upstream endpoint topology の差は既存の Deferred・観測限界として残す。

## 照合手順

- `gh issue view 1118` で本文を確認し、`git log origin/main` と `gh pr list --state merged` で merge SHA を確認する。Actions の一覧は `gh api "repos/scarecrow173/ruviform/actions/runs?head_sha=<SHA>"` で対象 SHA を指定する。
- `gh run download <run> --dir <一時ディレクトリ>` で既存 artifact を取得する。比較は `upstream-sysvad-evidence/audio-comparison.json` の `rows` と `cause_attribution` を読む。保存済み JSON は展開した JSON と構造一致した。
- fault は `fault-cases-results-windows-2025.json` と `xrun-cases-windows-2025/` の case JSON を読む。positive の `case.result` と `injection.trigger_status` を照合する。PnP と guard は `fault-device-loss-timeline-windows-2025.txt` と同 run の ETW XML で照合する。
- 3OS は `ci-summary-report.json` の `expectedSha` と `checkoutShas`、Consumer は各 `consumer-evidence-*.json` の `tuple` と `lanes` を照合する。

今回の作業は既存証跡の読み取りと文書検証。追加 EXT-L3、upstream build、Consumer 実行、製品テスト、形式的検証は NotRun。[文書検証記録](../../docs/impl/exp/rf1118-closeout-reassessment-2.md)
