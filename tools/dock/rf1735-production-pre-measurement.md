# RF#1735 production Native Dock 測定前固定: 比較条件・閾値・独立 oracle

作成日: 2026-12-19
状態: **測定前に固定**。この文書の条件と閾値は観測結果を見て緩和しない。不成立は Fail または NotRun として記録する。

## 1. 目的と既存閾値の適用

この測定は、PR #1790 で導入された production generic artifact runner の direct cross-process Native Dock 経路（arm 名 `prod-l1-direct`）が、同一 plugin instance の音声 RT・入力から表示までの遅延・資源使用を closed/floating baseline に対して悪化させないかを記録する。性能の最終合格を宣言するのではなく、事前固定した oracle が観測した範囲と未観測の範囲を分ける。

RF#1733 で固定された direct Dock candidate の閾値を production candidate に適用する。対象機構は同じ direct cross-process attach であり、runner だけが test-only copy から production generic artifact runner へ変わる。runner 差を測ることが目的ではなく production 経路の振る舞いを測ることが目的なので、closed・floating・prod-l1-direct の 3 arm すべてに同じ production generic artifact runner と同じ fixture artifact を使う。この選択は floating baseline を従来の production fixed fixture runner と比べて有利または不利に扱わないための条件であり、測定前に固定する。

## 2. 比較条件

| 項目 | 固定条件 |
| --- | --- |
| OS/架构 | Windows x64 interactive desktop、release build |
| ABI | VST3 と CLAP を別 series で独立に測定する。VST3 の結果を CLAP に転用しない |
| fixture | `test_editor` real ABI fixture。1 series 内では同一 fixture artifact・同一 production generic artifact runner・同一 orchestrator executable・同一 plugin instance を使う |
| runner | VST3 は `ruviform-plugin-vst3-artifact-runner`、CLAP は `ruviform-plugin-clap-artifact-runner`。両方とも explicit artifact launch で、runner directory lookup・環境 fallback・fixture override を使わない |
| baseline | `closed`: editor を開かない no-GUI。`floating`: 同じ production artifact runner の L1 Floating editor。GPUI host chrome は両条件で同一に存在させる |
| candidate | `prod-l1-direct`: 同じ production artifact runner の direct cross-process docked attach |
| arm 順 | forward は `closed → floating → prod-l1-direct`。reverse は厳密な逆順 `prod-l1-direct → floating → closed`。VST3/CLAP それぞれ両方向を独立に実行し、欠損を別 series から補わない |
| 音声 | WASAPI shared mode render endpoint、48 kHz stereo f32、256〜512 frames/callback、60 秒。endpoint callback と device starvation event を区別する。endpoint 選択規則は RF#1733 と同じく default compatible endpoint、なければ active render endpoint を endpoint id 順に並べた最初の compatible endpoint。選択 hash・default かどうか・active endpoint inventory を evidence に残す |
| GUI 負荷 | canonical workload `keys` を byte-exact に使う。SHA-256 は `9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455`。key 種別・間隔・60 秒長・closed 非入力は変更しない |
| 入力 | host-wire `SendGuiKey` down+up pair を 60 tick ごと、1 tick = 16,666,667 ns。物理入力・SendInput は使わない。closed には editor input を送らない |
| UI 観測 | fixture optical token を DXGI desktop duplication で読む。token の QPC と desktop `LastPresentTime` は photon/scanout 時刻ではなく desktop update の QPC として扱う。Floating/prod-l1-direct とも open 後・測定開始前に host-wire `SetGuiVisibility(true)` を1回送る |
| 資源観測 | 独立 observer process が host+child process group の CPU・handle・private bytes・working set・HWND 数と、利用できる場合は PDH GPU host-scope を読む |
| 実行時間 | 各 arm 60 秒。長時間 soak と大規模 ETW/WPR はこの段階の対象外 |

同一 instance 条件は、audio endpoint identity (`pid`、`handle`、`generation`、`host_run`、`slot`) が arm 間で変わらず、endpoint `attach_sequence` だけが単調増加することで照合する。fixture、runner、orchestrator の SHA-256 が一致しない run は比較しない。

## 3. 独立 oracle

1. **WASAPI callback oracle**: orchestrator とは別スレッドの独立 WASAPI client が endpoint を駆動し、軽量な deterministic stereo token を送る。sample rows の SHA-256、callback QPC、deadline、Observed/Missing/SubmitDropped を Node.js auditor が raw sample file から再構成する。runner の集計値は入力に使わない。
2. **visual oracle**: 独立 observer process が desktop duplication から monochrome fixture token を decode する。plugin/host のタイトル・ログを証拠にしない。input receipt は fixture token の event ordinal と orchestrator の固定 key schedule を突き合わせる。
3. **resource oracle**: 独立 observer process が Win32 process counters と PDH を読む。orchestrator 内診断や production counter を証拠にしない。GPU host-scope は measured host process の attribution に限定し、child/DWM/compositor の GPU work を推定しない。GPU texture/lease を observer が数えられない場合は 0 や Pass にせず NotRun とする。
4. **comparison oracle**: Node.js auditor が事前固定の閾値で raw rows を比較する。artifact 中の `pass`、`verdict`、`native_dock_pass` は受理しない。
5. **device xrun oracle**: Microsoft.Windows.Audio.Service、Microsoft.Windows.Audio.Client、Microsoft.Windows.Audio.CrossProcess、Microsoft-Windows-Audio GlitchKeyword の ETW chain から、WASAPI session GUID → correlation activity → stream ID → `CpGlitchEvent::SERVER_INPUT_STARVATION` の attribution を再構成する。測定後の bounded private-stream control が exact session attribution を証明できなければ、arm で event がなくても device xrun 0 と推論しない。
6. **negative control**: auditor が実測 rows を複製し、candidate の callback p99・deadline miss・Missing/SubmitDropped を閾値外へ悪化させた control input で必ず Fail を出す。raw evidence は変更しない。

## 4. 閾値

### 4.1 RT / audio callback

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| callback duration p99 | `prod-l1-direct p99 <= closed p99 * 1.10` | RF#1733 で固定した旧 C4 §10.2 を production candidate に適用する |
| deadline miss | `prod-l1-direct <= min(closed, floating)` | 同一 hardware/instance の baseline を超える追加 miss を許さない RF#1733 規則を適用する |
| Missing / SubmitDropped | route ごとに `prod-l1-direct <= min(closed, floating)` | endpoint substitution/drop の増加を GUI 負荷による RT 非干渉違反として検出する |
| buffer profile | period/min/max frames が 256〜512 に収まり、requested frames = period frames | profile 外は Pass/Fail ではなく NotRun |
| attributed device starvation | exact session attribution が成立する場合、`prod-l1-direct <= min(closed, floating)`。oracle または attribution が不成立なら NotRun | PR #1789 の starvation attribution oracle を production candidate に適用する。shared endpoint event を物理出力の全 xrun と同一視しない |
| RT no-alloc / bounded | `mise run test-rt` の現行 rt_* contract が Pass | この GUI 比較の中で新規絶対閾値を作らない |

### 4.2 input→visual latency

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| host-wire key down → desktop visible token | p95 <= 100 ms（floating/prod-l1-direct それぞれ） | RF#1733 で固定した旧 C4 §10.2 keyboard echo p95 <= 100 ms |
| correlation completeness | 60 秒間の全 key receipt が desktop row と 1:1 で対応 | receipt を欠損したまま p95 だけで Pass にしない |
| desktop observation span | 最初の行が start+250 ms 以内、最後の行が measurement end（start+60秒）-250 ms 以降。これを満たさなければ NotRun | 定常条件の観測窓を短縮しない |

### 4.3 CPU / GPU / memory / handle

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| CPU delta | steady phase（start+31秒以降の 1 Hz 差分）で `(prod-l1-direct - floating) mean <= 10% of one core`、`p95 delta <= 15%` | RF#1733 の旧 C4 §10.2 CPU delta |
| GPU utilization delta | `(prod-l1-direct - floating) p95 <= +10 percentage points`（PDH host-scope attribution が両条件で成立する場合） | RF#1733 の旧 C4 §10.2 GPU delta。host process のみを対象とし、child/DWM を推定しない |
| memory delta | steady phase の平均で `prod-l1-direct mean private bytes - floating mean private bytes <= +256 MiB` | RF#1733 の旧 C4 §10.2 memory delta |
| close/reopen retirement | 各 arm の editor open 前 before sample と post-close+1秒 sample の差分: private bytes/host-scope GPU bytes <= ±32 MiB、handles <= ±5%、HWND は増分 0 | RF#1733 の旧 C4 §10.2 resource cleanup。lease/texture を observer が直接数えられない項目は NotRun |
| steady growth | 60 秒 run では leak/soak 判定しない。steady phase の first sample から last sample への private bytes または handles の増加が 5% 以上なら長時間 soak 候補として Fail 証拠を記録するが、これを leak 成立とは呼ばない | 旧 C4.4 は 30 分 soak を要求するため |

## 5. NotRun / Unsupported の扱い

- device starvation attribution、GPU detail、GPU texture lifetime、lease lifetime を環境または observer が観測できない場合は NotRun とし、0・Pass・退役成功に読み替えない。
- DPI が 96 でない、primary display が rotated/clipped、desktop duplication が token attribution を成立させられない場合は visual oracle を NotRun とする。
- observer gap、sample 欠損、input receipt 欠損、process group attribution 不成立は推定で埋めず NotRun とする。
- 閾値を超えた観測は Fail とするが、profile 不成立・観測不成立を Fail に潰さず NotRun とする。
- macOS/Linux の native dock はこの measurement series の対象外であり、Windows production lane の結果を他 OS に転用しない。

## 6. positive / negative control

- positive control: `closed` と `floating` で deterministic audio token の Observed が 0 より多く、sample SHA-256 と callback chronology が auditor の再構成と一致すること。一致しなければ比較を行わない。
- visual positive control: `floating` で host-wire key event が desktop token に現れること。現れなければ prod-l1-direct の latency も判定せず NotRun とする。
- device xrun positive control: 測定後に実行する `DeviceArm::control` が、自分専用の throwaway stream だけを bounded CPU busy で starvation させ、その `session_guid` と load window に対応する starvation event が exact session attribution chain で少なくとも 1 件観測されること。存在しない GUID に対する negative lookup は 0 件でなければならない。
- negative control: auditor が candidate rows を悪化させた複製で `callback p99 > closed + 10%` などの Fail を必ず出す。control input は `synthetic_control: true` を持つ派生物として audit JSON に記録し、raw evidence や比較 rows に混ぜない。
- resource negative control: 独立 observer に意図的 leak/負荷を持つ制御 process はこの段階では未実装である。したがって GPU/leak oracle の negative control は未成立として記録し、長時間 soak の性能合格は主張しない。

## 7. Windows lane 制約と証拠

- 物理入力・SendInput を使わない。GUI 入力は host-wire `SendGuiKey`、window 操作は既存 harness の PostMessageW/window-message 配線だけ。
- 可視窓は測定 process tree 内に限定し、run ごとに tree-scoped cleanup と residual process check を行う。
- 1 arm 60 秒、長時間 soak は対象外。ETW session は run 内 bounded で、system-wide persistent data collector を残さない。
- evidence は新規の `evidence/rf1735-perf/<series>/<run>/` にだけ書く。既存 evidence を上書きしない。
