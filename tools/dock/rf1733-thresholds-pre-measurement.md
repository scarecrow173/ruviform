# RF#1733 測定前固定: 比較条件・閾値・独立 oracle

作成日: 2026-04-28
状態: **測定前に固定**。この文書の閾値は観測結果を見て緩和しない。不成立は Fail または NotRun として記録する。

## 1. 参照する旧 C4 計画

旧 Phase0 §8/§10 の C4 property と暫定基準は、現行 main に文書がないため固定リンクを正本として参照する。

- `evidence/rf1242/poc-phase0-plan.md`
- commit `f0fccbd0324372bfe84c023781497d24074bb0a4`
- 固定リンク範囲: L838-L1040
- https://github.com/scarecrow173/ruviform/blob/f0fccbd0324372bfe84c023781497d24074bb0a4/evidence/rf1242/poc-phase0-plan.md#L838-L1040

旧計画のうち B に適用するのは、同一条件比較、audio callback duration/deadline miss、input-to-display latency、CPU/GPU/memory/handle、close 後の資源退役、negative control、未観測範囲の分離である。C2 固有の capture frame rate、frame latency、frame drop、copy latency、WGC composition 負荷は B0 direct native child の性能要件ではないため、この測定では適用しない。それらは C2 を候補に入れる別測定で扱う。

## 2. 比較条件

| 項目 | 固定条件 |
| --- | --- |
| OS/架构 | Windows x64 interactive desktop、release build |
| ABI | VST3 と CLAP を別 run で独立に測定する。VST3 の結果を CLAP に転用しない |
| fixture | `test_editor` real ABI fixture。1 run 内では同一 fixture artifact・同一 child runner executable・同一 orchestrator executable・同一 plugin instance を使う |
| runner | B0 direct attach を持つ test-only `plugin-dock-b0-l1-runner` を closed/Floating/B0 の3条件で共通に使う。production floating runner との差は比較条件の制限として evidence に記録し、production 相当性を主張しない |
| baseline | `closed`: editor を開かない no-GUI。`floating`: L1 Floating editor。GPUI host chrome は両条件でも同一に存在させる |
| candidate | `b0-keys`: B0 direct cross-process docked attach |
| 音声 | WASAPI shared mode render endpoint、48 kHz stereo f32、256〜512 frames/callback、60 秒。endpoint callback と実デバイス xrun を区別する。endpoint はまず default endpoint が条件を満たせばそれを使い、満たさない場合は active render endpoint を endpoint id 順に並べた最初の compatible endpoint を使う。この選択規則は全 arm で同一とし、選択 hash・default かどうか・active endpoint inventory を evidence に残す。compatible endpoint がなければ device audio は NotRun とする |
| GUI 負荷 | canonical workload `keys`。`evidence/rf1733/workload-keys.json` の SHA-256 は `9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455` |
| 入力 | host-wire `SendGuiKey` down+up pair を 60 tick ごと、1 tick = 16,666,667 ns。ns 区間から QPC への変換は区間ごとに nearest tick（tie-away-from-zero 相当）とし、1 tick の丸めを 60 倍して蓄積しない。物理入力・SendInput は使わない。closed には editor が存在しないため editor input は送らない |
| UI 観測 | fixture optical token を DXGI desktop duplication で読む。token の QPC と desktop `LastPresentTime` は photon/scanout 時刻ではなく desktop update の QPC として扱う。Floating/B0 とも open 後・測定開始前に host-wire `SetGuiVisibility(true)` を1回送り、editor を明示的に表示状態へそろえる |
| 資源観測 | 独立 observer process が host+child process group の CPU・handle・private bytes・working set・HWND 数と、利用できる場合は PDH GPU を読む |
| 実行時間 | 各 arm 60 秒。長時間 soak と大規模 ETW/WPR はこの段階の対象外 |

同一 instance 条件は、audio endpoint identity (`pid`、`handle`、`generation`、`host_run`、`slot`) が arm 間で変わらず、endpoint `attach_sequence` だけが単調増加することで照合する。fixture、runner、orchestrator の SHA-256 が一致しない run は比較しない。

## 3. 独立 oracle

1. **WASAPI callback oracle**: orchestrator とは別スレッドの独立 WASAPI client が endpoint を駆動し、軽量な deterministic stereo token を送る。sample rows の SHA-256、callback QPC、deadline、Observed/Missing/SubmitDropped を Node.js auditor が raw sample file から再構成する。runner の集計値は入力に使わない。
2. **visual oracle**: 独立 observer process が desktop duplication から monochrome fixture token を decode する。plugin/host のタイトル・ログ・WGC generation を証拠にしない。input receipt は fixture token の event ordinal と orchestrator の固定 key schedule を突き合わせる。
3. **resource oracle**: 独立 observer process が Win32 process counters と PDH を読む。orchestrator 内診断や production counter を証拠にしない。GPU texture/lease を observer が数えられない場合は 0 や Pass にせず NotRun とする。
4. **comparison oracle**: `tools/dock/native-arm-budget.mjs` が事前固定の閾値で raw rows を比較する。artifact 中の `pass`、`verdict`、`native_dock_pass` は受理しない。
5. **negative control**: auditor が実測 rows を複製し、candidate の callback p99・deadline miss・Missing/SubmitDropped を閾値外へ悪化させた control input で必ず Fail を出す。raw evidence は変更しない。

## 4. 閾値

### 4.1 RT / audio callback

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| callback duration p99 | `B0 p99 <= closed p99 * 1.10` | 旧 C4 §10.2。絶対値ではなく同一 hardware/instance の baseline 比で退行を判定する |
| deadline miss | `B0 <= min(closed, Floating)` | 旧 C4 の追加 miss 0 を、環境揺らぎで baseline 自身が miss を出す場合に不正確な Pass/Fail へ変えない形で適用する |
| Missing / SubmitDropped | route ごとに `B0 <= min(closed, Floating)` | endpoint substitution/drop の増加を GUI 負荷による RT 非干渉違反として検出する |
| buffer profile | period/min/max frames が 256〜512 に収まり、requested frames = period frames | 旧 C4 の暫定 audio 条件。profile 外は Pass/Fail ではなく NotRun |
| device xrun / underrun | 観測できなければ `NotRun` | WASAPI shared endpoint が device xrun counter を公開しない限り 0 へ読み替えない |
| RT no-alloc / bounded | `mise run test-rt` の現行 rt_* contract が Pass | 旧 C4.2 が既存 RT contract 優先と定めるため。GUI 比較の中で新規絶対閾値は作らない |

### 4.2 input→visual latency

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| host-wire key down → desktop visible token | p95 <= 100 ms（Floating/B0 それぞれ） | 旧 C4 §10.2 keyboard echo p95 <= 100 ms。click はこの workload に含めない |
| correlation completeness | 60 秒間の全 key receipt が desktop row と 1:1 で対応 | receipt を欠損したまま p95 だけで Pass にしない |
| desktop observation span | 最初の行が start+250 ms 以内、最後の行が measurement end（start+60秒）-250 ms 以降。これを満たさなければ NotRun | 定常条件の観測窓を短縮しない。frame 間欠そのものは observer gap として扱う |

### 4.3 CPU / GPU / memory / handle

| 指標 | 閾値 | 根拠 |
| --- | --- | --- |
| CPU delta | steady phase（start+31秒以降の 1 Hz 差分）で `(B0 - Floating) mean <= 10% of one core`、`p95 delta <= 15%` | 旧 C4 §10.2 CPU delta。warmup を定常性能に混ぜない |
| GPU utilization delta | `(B0 - Floating) p95 <= +10 percentage points`（PDH attribution が両条件で成立する場合） | 旧 C4 §10.2 GPU delta。未観測なら NotRun |
| memory delta | steady phase の平均で `B0 mean private bytes - Floating mean private bytes <= +256 MiB` | 旧 C4 §10.2 memory delta。GPU bytes は attribution が独立検証できる場合だけ同じ閾値で扱う |
| close/reopen retirement | 各 arm の editor open 前 before sample と post-close+1秒 sample の差分: private bytes/GPU bytes <= ±32 MiB、handles <= ±5%、HWND/lease/texture は増分 0 | 旧 C4 §10.2 resource cleanup。lease/texture を observer が直接数えられない項目は NotRun |
| steady growth | 60 秒 run では leak/soak 判定しない。steady phase の first sample から last sample への private bytes または handles の増加が 5% 以上なら長時間 soak 候補として Fail 証拠を記録するが、これを leak 成立とは呼ばない | 旧 C4.4 は 30 分 soak を要求するため。長時間 soak は後続段階 |

### 4.4 fault 時の他 instance 音声

この worker の第1段では新規 fault oracle を閾値化しない。既存 B0/B2/B3 fault lane の real ABI evidence を参照し、他 instance audio が観測できない構成は NotRun とする。B0 direct attach における steady-state fault 中の sibling audio は、後続で canonical workload と同一 endpoint oracle へ統合する。性能合格の根拠にはしない。

## 5. NotRun / Unsupported の扱い

- device xrun/underrun、GPU detail、GPU texture lifetime、lease lifetimeを環境または observer が観測できない場合は NotRun とし、0・Pass・WithinBudget に読み替えない。
- DPI が 96 でない、primary display が rotated/clipped、desktop duplication が token attribution を成立させられない場合は visual oracle を NotRun とする。
- observer gap、sample 欠損、input receipt 欠損、process group attribution 不成立は推定で埋めず NotRun とする。
- 閾値を超えた観測は Fail とするが、profile 不成立・観測不成立を Fail に潰さず NotRun とする。

## 6. positive / negative control

- positive control: `closed` と `floating` で deterministic audio token の Observed が 0 より多く、sample SHA-256 と callback chronology が auditor の再構成と一致すること。一致しなければ比較を行わない。
- visual positive control: `floating` で host-wire key event が desktop token に現れること。現れなければ B0 の latency も判定せず NotRun とする。
- negative control: auditor が candidate rows を悪化させた複製で `callback p99 > closed + 10%` などの Fail を必ず出す。control input は `synthetic_control: true` を持つ派生物として audit JSON に記録し、raw evidence や比較 rows に混ぜない。
- resource negative control: 独立 observer に意図的 leak/負荷を持つ制御 process はこの段階では未実装である。したがって GPU/leak oracle の negative control は未成立として記録し、長時間 soak の性能合格は主張しない。
