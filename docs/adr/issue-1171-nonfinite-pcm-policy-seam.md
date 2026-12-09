---
id: "ADR-0346tWqXR2F0HquURucLu3R"
type: "adr"
status: "accepted"
title: "Issue #1171 非有限 PCM policy seam の配置"
created: "2026-12-05"
updated: "2026-12-09"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1171"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "realtime-contract-and-verification-policy.md"
    - "rt-foundation-primitives-implementation.md"
    - "issue-191-pcm-wav-output-backend-ruviform-io-wav-crate-mediasink-port-staged-pub.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../designs/issue-1171-pcm-transfer-precision-oracle.md"
    - "../designs/ruviform-architecture-design-baseline.md"
    - "media-observation-non-destructive-pcm.md"
    - "audio-engine-snapshot-swap.md"
    - "denormal-mitigation-policy.md"
    - "../../evidence/rf1171/pcm-transfer-precision-oracle/README.md"
  refines: []
  refined-by: []
  derives-from:
    - "https://github.com/scarecrow173/ruviform/issues/1171"
    - "../designs/issue-1171-pcm-transfer-precision-oracle.md"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/scarecrow173/ruviform/pull/1194"
  defers: []
  deferred-by: []
metadata:
  adr:
    decision-makers: ["scarecrow173"]
    consulted: []
    informed: []
---

# Issue #1171 非有限 PCM policy seam の配置

## Context

Issue #1171 は、PCM サンプル語の無変換転送と f32↔f64 精度変換を独立 oracle で照合する共通検証支援と、NaN・正負の無限大を処理する境界ごとの方針を呼び出し側が選べる接点を要求する。前者の oracle は `ruviform-audio-test` に実装済みであり、PR #1194（merge commit `8ed7cd7d`）で `ruviform-io-wav` の WAV round-trip に test-only で接続済みである。後者の caller-selectable な policy seam は未実装であり、配置も決まっていない。

io-wav slice が固定した float→integer policy は、WAV encoder が所有する deterministic conversion policy の代表検証である。NaN を零振幅コード、±Inf と範囲外を full scale、有限値を scaling・rounding・clip する。この policy は caller-selectable seam の実装ではなく、DSP、オフライン解析、RT playback の状態遷移を決めるものでもない。

配置判断は既存の責務境界に依存する。`ruviform-audio-core` は音声データ型とデバイス境界ポートを持ち、処理・I/O・デバイス実装を持たない。`ruviform-dsp` は prepare/process 分離の DSP カーネルを持ち、I/O・デバイス・グラフ実行を持たない。`ruviform-audio` は処理グラフ、ミックス、デバイスセッション調停、RT コールバック配線を持つ。`ruviform-audio-device` は device adapter であり、`ruviform-audio-core` のデバイス境界ポートを実装する。consumer の AudioLens と Synvelis は、同じ非有限値に対して異なる製品意味を持つ。

## Problem / decision needed

決めるべきことは、policy を「誰が選び、どの境界で確定し、結果をどこで観測するか」である。単に `propagate` / `reject` / `replace` / `missing` の語を共有しても、出力値、DSP 履歴、解析 artifacts、再生位置、device へ渡す frame 数が境界ごとに異なる。共通基盤が提供できるのは語彙、有界な適用機構、観測の受け口、独立 oracle であり、製品意味まで一体化できない。

本 ADR で owner が決定できるように整理する配置判断は次の 4 点である。

1. policy の語彙と値型をどのクレートが所有するか。
2. 非有限値の検査・置換・拒否判定を行う reusable な機構をどのクレートが所有するか。
3. RT playback と device output で、policy 適用と状態遷移の責務を `ruviform-audio` / session / output 境界と consumer のどこへ置くか。
4. DSP、オフライン解析、RT playback の代表ケースをどの slice で実装検証するか。

「caller-selectable」は、samples を生成した側が callback ごとに挙動を変えることを意味しない。DSP stage なら構築時、オフライン解析なら job 設定、RT playback なら stream 準備時に、呼び出し側が policy を選び、RT callback 開始前に確定する。RT 動作中の変更は callback 内分岐ではなく、非 RT の構成変更として再 prepare または graph/session 差替を通る。結果は出力値と状態遷移に加え、事前確保された counter や record で観測できる必要がある。

## Decision drivers

- `ruviform-audio-core` の「処理を持たない」責務と、依存方向 `audio-core → primitives`、`dsp → audio-core`、`audio → domain foundations` を崩さない。
- RT contract の API 単位の保証に合わせ、RT callback では allocation、lock wait、I/O、文字列整形をしない。
- DSP state を更新する前に reject を確定できること。reject 後に履歴を進めたり、部分結果を公開したりしない。
- 製品意味は consumer が所有すること。AudioLens の欠測・Validity・Provenance と Synvelis の再生グラフ・device output・transport 状態を、Ruviform の共通語彙へ強制的に畳み込まない。
- 共通機構がないことで、consumer ごとに走査、境界判定、witness、mutation 検証を重複実装しない。
- observability は固定長・有界・non-blocking で、RT callback の外へ drain できること。
- 既存の io-wav deterministic conversion policy と `ruviform-audio-test` oracle を弱めず、additive に移行できること。

## Policy vocabulary and postconditions

語彙は行動分類であって、製品意味の完全な定義ではない。同じ語でも、適用単位と substitute output は境界が明示する。

| policy | 共通の意味 | 出力値の事後条件 | 状態の事後条件 | 観測 |
| --- | --- | --- | --- | --- |
| `propagate` | 非有限値を置換も拒否もしない | policy 適用点では入力 sample を変えない。下流の演算で quiet bit や payload が変わりうるため、bit 保存は別契約とする | DSP 演算仕様に従って履歴を更新する。解析では各 algorithm の既存意味に従う | 非有限入力の件数・位置を数えても、値を書き換えたとは記録しない |
| `reject` | 適用単位の通常出力を公開しない | DSP stage では当該呼び出しの通常出力を公開しない。offline analysis では失敗として部分結果を公開しない。RT playback で採用する場合は、device timing を満たす substitute output（典型は事前確保した無音 block）を境界が明示する | reject 判定は DSP state 更新前に確定し、当該単位の履歴を進めない。製品側が transport を進めるかどうかは別の状態遷移として記録する | reject 件数、単位、最初の非有限位置を bounded record で伝える |
| `replace` | 非有限値を有限の代替値へ置き換える | 出力と後続状態には代替値だけを使う。ゼロ置換を選ぶ場合は正のゼロを使う。NaN の符号・payload・quiet bit は出力へ残さない | DSP 履歴と再生位置は代替値を入力として進む | 置換件数、対象位置、代替値の種別を bounded counter/record で伝える |
| `missing` | 非有限値を有効な観測として数えない | offline analysis の artifact では、欠測位置と理由を製品側表現へ写す。Realtime frame output の語彙としては使わない | 集計の support から外す。外した結果が algorithm ごとの Validity にどう効くかは consumer が決める | 欠測位置、欠測数、support count、Provenance への写像を consumer 側で検証する |

`replace` の代替値は policy 選択時に確定する必要があるが、数値を policy 型へ含めるか、boundary ごとの設定へ置くかは未決定である。`missing` は AudioLens の欠測意味に近いが、Ruviform が Validity や Provenance の意味を決めることはできない。

## Decision outcome

owner は **Option D layered composition** を採用する。2026-12-09 時点の決定と実装分担は次のとおりである。

1. `ruviform-audio-core` は policy と観測結果の値型だけを所有する。`NonFinitePolicy::{Propagate, Reject, Replace}`、`NonFiniteOutcome`、`NonFiniteSampleKind`、`NonFiniteSampleLocation`、`NonFiniteBlockReport` を置き、走査・置換などの処理は置かない。`missing` は realtime frame output の共通語彙に含めず、offline analysis の欠測意味と Validity/Provenance 写像は consumer に残す。
2. `ruviform-dsp` は reusable な bounded scan/apply helper と `NonFiniteStageBoundary` を所有する。DSP stage は構築時に policy と有限 replacement を確定し、`inspect` を stateful DSP 呼び出しの前に実行する。`Reject` は非有限 block を stateful processing へ渡さないため、当該呼び出しの通常出力を公開せず履歴を進めない。`Replace` は置換後の有限値で履歴を進める。
3. `ruviform-audio` の `Session` は terminal device-output seam を所有する。stream 準備時に `SessionNonFiniteConfig` で policy、replacement、notification capacity を確定し、callback 内で frames × channels に有界な scan を行う。`Propagate` は出力を変えず、`Replace` は非有限 sample だけを置き換え、`Reject` は affected block 全体を事前に定めた正のゼロ無音へ置き換える。いずれも device callback の frame 数を維持し、session 内の出力 frame position を進める。
4. DSP state protection と terminal output sanitation は別層の責務である。`Session` はすでに実行された graph node の内部状態を巻き戻せない。RT playback で `Reject` の履歴保持まで必要な経路は、stateful DSP の前に `ruviform-dsp` の boundary を組み、terminal seamを device-output 契約として重ねる。transport、xrun、underrun の製品解釈は consumer が決める。
5. replacement 値は policy enum に埋め込まず、boundary ごとの preparation-time config に置く。現行 slice では NaN・正無限大・負無限大に同じ policy を適用し、kind ごとの個別 policy は採用しない。RT zero substitution の replacement は正のゼロとする。
6. observability は atomic cumulative counter と fixed-size event record の両方とする。event record は `NonFiniteBlockReport`（block position、frames/channels、affected count、outcome、最初の frame/channel/kind）を bounded SPSC ring で RT から非 RT へ渡す。ring full では新しい record を drop し、drop 件数を counter で観測する。counter-only では最初の位置と単位を失うため、counter-only は採用しない。
7. 代表ケースは `ruviform-audio-test` の independent oracle で検証する。DSP NaN propagation、複数 ±Inf の block rejection、replacement 後の FIR history、device-boundary zero substitution を対象とする。AudioLens/Synvelis への consumer adoption と製品 oracle 接続は `audio-lens#388` / `synvelis#928` の責務であり、この ADR の implementation evidence に含めない。

## Considered options

### Option A: shared policy type / pure helper を `ruviform-audio-core` に置く

`NonFinitePolicy` のような値型と、sample を走査して `propagate` / `reject` / `replace` を適用する pure helper を `ruviform-audio-core` に置く案である。

この案は依存方向では最も扱いやすい。`dsp`、`audio`、consumer がすでに `audio-core` の型を使えるため、policy 値を各 API へ additive に載せられる。一方で、走査や置換はデータ型ではなく処理である。`ruviform-audio-core` の責務表は「処理・I/O・デバイス実装は持たない」と明示しており、pure でも helper を置くと責務境界を広げる。値型だけを置く partial variant なら責務違反は避けられるが、それだけでは seam を構成できない。

### Option B: DSP stage integration を `ruviform-dsp` に置く

`ruviform-dsp` に non-finite 検査・置換のカーネルまたは stage を置き、DSP stage 構築時に policy を選ぶ案である。

この案は prepare/process 分離と相性がよい。係数と状態を prepare し、process が事前確保済みバッファだけを触る既存構造に、有界な検査 pass を追加できる。ただし `ruviform-dsp` は I/O・デバイス・グラフ実行を持たない。RT playback の device output は DSP stage だけで完結せず、offline analysis の missing / Validity / Provenance は DSP の責務でもない。DSP stage を通らない経路に同じ語彙を強制する根拠にもならない。

### Option C: RT playback / device output policy を consumers または playback owner に置く

RT playback の policy を consumer 側だけに置く案と、`ruviform-audio` / session / output 境界に置く案を含む。

consumer-only は製品意味を consumer が所有する点に忠実である。一方、sample 走査、block reject のタイミング、有界 notification、独立 oracle との照合を各 consumer が重複して実装しやすい。`ruviform-audio` / session / output 境界に置く案は、RT callback を所有する層で substitute output、frame 数、DSP state 更新の有無を一貫させやすい。ただし、この層が製品意味の transport 状態や xrun 解釈まで決めると、Synvelis の責務を侵す。device adapter 自体に置く案は、adapter が製品 output semantics を持ちすぎるため除外する。

### Option D: layered composition

語彙、reusable な適用機構、RT playback seam、consumer 意味を層別に分ける案である。候補としては、`ruviform-audio-core` が policy の値型だけを持ち、`ruviform-dsp` が pure helper と DSP stage 統合を持ち、`ruviform-audio` / session / output 境界が RT playback seam を持つ。consumer はどの policy を選ぶかと、その結果の製品意味を所有する。

この案は単一クレートへ全責務を置かない。語彙の共有と機構の再利用を両立できる一方、API 面が複数クレートへ増え、どの型をどこへ置くかを owner が先に確定する必要がある。

## Comparison

| 基準 | A: audio-core | B: dsp | C: consumer / playback owner | D: layered composition |
| --- | --- | --- | --- | --- |
| 責務境界 | 値型は適合。走査・置換 helper は「処理を持たない」責務と衝突する | 検査・置換は適合。device output、offline missing、製品状態遷移は適合しない | consumer 意味は適合。consumer-only では共通機構の重複が残る。playback owner は RT 状態に適合する | 語彙、機構、RT seam、製品意味をそれぞれの責務層へ置ける |
| 依存方向 | 下位へ置けるが、helper が増えると audio-core を過剰な処理基盤化する | `dsp → audio-core` の既存方向と整合。audio/analysis が dsp を使わない経路には届かない | playback owner は engine 層として dsp/audio-core を利用できる。consumer-only は依存を増やさないが共有できない | `audio-core` は値型、`dsp` は機構、`audio` は seam の方向で循環を避けられる |
| API 表面 | policy enum を各層で使いやすい。helper まで入れると core API が拡大する | DSP stage 固有の API としては狭い。他境界へ別 API が必要になる | playback/session API は additive にできる。consumer-only は Ruviform API を増やさない | 複数クレートに小さな additive API ができる。総量は増えるが、各 API の意味は限定できる |
| 観測可能性 | core には notification の自然な所有者がない | stage-local counter は作りやすいが、output/session の観測と分かれる | playback owner は session/stream 単位で counter/record を用意できる。consumer-only は製品 observability に直接載るが重複する | RT seam が bounded record/counter を所有し、consumer が製品意味へ写す分担にできる |
| 検証負荷 | helper の単体検証は容易。ただし配置自体が責務違反なら検証しても設計問題は残る | DSP propagation/reject/replace を低い層で検証できる。RT/output は別検証が必要 | RT state と device output を実際の seam で検証できる。consumer-only は同種検証が散る | 層ごとの単体検証と、縦断の代表ケースを分けられる。統合検証の設計は増える |
| 移行コスト | 値型追加は低い。helper を core へ入れた後で移す場合は公開 API 移行が大きい | DSP 利用者への導入は容易。非 DSP 経路で別設計が必要になり、二度移行することがある | consumer-only は初期コストが低いが、共通化へ移すとき重複実装を抱える | 初期の設計合意コストは高いが、additive に段階導入でき、rollback 範囲を層ごとに限定できる |

## Recommendation rationale

検討時点の推奨は **Option D の layered composition** であり、owner は上記 `Decision outcome` の refinement を加えてこれを採用した。以下は採用時の分担根拠である。

推奨する分担は次のとおりである。

1. `ruviform-audio-core` は、policy 選択を表す値型と境界横断の outcome 語彙だけを持つ。sample を走査する処理は置かない。
2. `ruviform-dsp` は、planar sample 列に対する bounded な検査・置換 helper と、DSP stage 構築時に policy を受ける統合点を持つ。`propagate` / `reject` / `replace` の DSP 代表ケースはここで検証する。
3. `ruviform-audio` / session / output 境界は、RT playback で policy を stream 準備時に確定し、callback 内で terminal substitute output、frame 数維持、事前確保 notification を担う。DSP state 更新可否は stateful DSP の前にある `ruviform-dsp` boundary が担い、両者を layered composition として使う。
4. AudioLens と Synvelis は、選択する policy と結果の製品意味を所有する。Ruviform は Validity、Provenance、transport 状態、xrun の製品解釈を決めない。

採用条件は次のとおりである。

- owner が、`ruviform-audio-core` に「値型だけ」を置くことを処理責務の拡大と区別して承認すること。
- helper が `ruviform-dsp` に置かれ、`audio-core` から `dsp` への逆依存を作らないこと。
- RT playback seam が policy を callback 開始前に固定し、動作中の変更を非 RT 再構成として扱うこと。
- notification が fixed-size counter/record で、RT 外へ drain できること。
- 代表ケースの実装検証 slice と consumer 接続 owner が別途決まること。

単独案を推奨しない理由は次のとおりである。Option A は helper まで含めると audio-core の非責務へ踏み込み、値型だけでは seam にならない。Option B は DSP 内では自然でも、device output と offline missing をカバーできない。Option C の consumer-only は製品意味の所有には忠実だが、同じ走査と検証を consumer ごとに複製し、Ruviform が提供できる独立 oracle の価値を下げる。

## Consumer policy ownership matrix

| consumer / boundary | consumer が所有する製品意味 | Ruviform が提供できる共通語彙・機構・oracle | 現状と検証 owner |
| --- | --- | --- | --- |
| AudioLens の f64 解析と container 接続 | NaN を missing とみなすか、algorithm ごとの NaN 伝播として残すか、どの欠測が support count と Validity を下げるか、Provenance にどう記録するか。f64 精度と container 接続の製品意味 | `NativeAudioFrame` による非破壊 f64 観測、f32↔f64 precision oracle、policy 語彙、offline analysis に再利用できる bounded な検査機構。Validity / Provenance の意味は提供しない | consumer 接続は未実装で Required / NotRun。AudioLens が製品 oracle と artifact 意味を所有する。Ruviform 側 oracle の Pass を転用しない |
| Synvelis の RT playback graph と device output | 再生グラフの状態遷移、transport 位置、underrun/xrun 解釈、NaN/±Inf を device boundary でゼロ置換するか block reject するか、substituted block を成功した音声と区別する方法 | device boundary port、RT playback seam 候補、事前確保 substitute block、bounded counter/record、`ruviform-audio-test` の deterministic playback pipeline と PCM oracle | consumer 接続は未実装で Required / NotRun。Synvelis が製品状態遷移と実機/仮想 endpoint 検証を所有する。Ruviform 側 seam の contract test とは分ける |
| `ruviform-audio` / session / output boundary | 製品意味ではなく、RT callback で必要な frame を供給し、policy に従って terminal substitute output と frame/position accounting を保証する共通機構 | stream/session 準備時の policy 受け口、prepared silence/substitution、RT-safe notification、非 RT での診断整形 | Ruviform が terminal output seam owner。実装済み。consumer の transport/xrun 解釈は対象外 |
| `ruviform-dsp` stage | 演算前の非有限値をどう扱うかの共通機械的契約。製品の警告表示や解析意味は持たない | pure helper、stage integration、propagation/rejection/replacement の低層検証 | Ruviform が owner。実装済み。代表検証は `ruviform-audio-test` |

AudioLens の公開 evidence では、gap を NaN として展開し、window 単位の NaN 伝播、support count、Validity、record の Provenance stamp を照合する consumer 側 oracle が存在する。これは Ruviform が同じ意味を規定したことを示さない。Synvelis の公開 evidence では、production playback の RT measured window、clip input feeding、RoutingEngine process pump、allocation-free/non-blocking contract、underrun/silence accounting が個別に記録されている。実 OS device backend と実機 audio device は NotRun と記録されており、device output の非有限値 policy が接続済みとは読めない。

## RT constraints

RT playback seam を採用する場合、少なくとも次の制約を API と検証条件へ書く必要がある。

- RT callback では allocation、deallocation、lock wait、file/network I/O、文字列整形をしない。診断文字列、frame/channel を含む詳細メッセージ、oracle 照合結果の整形は RT の外で行う。
- policy 適用の走査と分岐量は frames × channels に比例し、上限を callback の frame/channel 数で決める。入力の内容に依存する再試行、探索、動的拡張をしない。
- substitute output、prepared silence、policy 適用 scratch、notification record/counter、必要なら観測用 bit capture buffer を stream 開始前に確保する。RT callback 内で容量を増やさない。
- block reject を選ぶ場合は、DSP state を更新する前に入力 block の検査を完了し、reject を確定する。reject 時は通常出力を使わず、あらかじめ用意した substitute output を使う。reject 確定後に stateful DSP を駆動しない。
- `replace` を選ぶ場合は、stateful DSP へ入る前の値を置き換える。元の非有限 bit を後続解析へ残す必要があるときは、置換前観測を RT 外照合用に明示し、置換後データと混同しない。
- device output では callback が要求した frame 数を常に満たす。zero substitution と block reject のいずれも、連続再生を謳う場合は出力 frame 数と再生位置を進め、substituted frame/frame count を counter で区別する。reject を underrun として扱う製品意味を選ぶ場合は、連続再生を謳わず、transport/xrun 状態を consumer が明示する。
- RT → 非 RT notification は bounded かつ non-blocking にする。満杯時の drop/統合方針を API で示し、欠落自体を counter で観測する。
- 独立 oracle との bit 照合、WAV/container への書き出し、markdown/json diagnostics の生成は RT 外で行う。RT 内では事前確保された出力または fixed-size record のみを更新する。
- policy 変更は callback 内の状態分岐で行わず、非 RT の prepare、graph 再構成、session 再設定として行う。RT 側は既存の snapshot/swap または command 適用のブロック境界で新構成を参照する。

これらは [リアルタイム契約と検証方針](realtime-contract-and-verification-policy.md) の allocation 禁止、blocking/I/O 制限、API 単位保証、[RT 基盤プリミティブの実装方式](rt-foundation-primitives-implementation.md) の bounded/non-blocking handoff、[音声エンジンのグラフ再構成方式](audio-engine-snapshot-swap.md) の非 RT prepare + snapshot 交換と一致させる必要がある。

## Migration implications

io-wav slice の deterministic float→integer policy は変えない。それは WAV encoder が canonical f32 input を整数 wire format へ写す backend-local な変換契約であり、caller-selectable seam ではない。将来 seam が採用されても、io-wav は少なくとも既存の deterministic policy を default として維持できる。policy 識別文字列を witness へ対応づける場合も、WAV の出力値を変えない additive な記録にとどめる必要がある。

既存 `ruviform-audio-test` oracle は test-only であり、production crate から依存しない。policy seam の production 実装をこの crate に置くことはできない。一方、transparent transfer、precision conversion、float→integer conversion、mutation rejection の oracle は、採用された policy の代表ケース検証へ再利用できる。新しい oracle は製品意味ではなく、出力値、状態更新可否、frame/channel 位置、counter/record の観測を照合するものにする。

公開 API は additive にする必要がある。policy 値型が public enum になる場合は `#[non_exhaustive]` 方針に従う。既存 API の default 挙動を変えず、新しい stage/session 設定へ opt-in で渡す形なら、未採用 consumer は移行を迫られない。依存方向は `audio-core` が `dsp` や `audio` に依存しない、`dsp` が engine/session を知らない、`audio` が consumer 概念を知らないことを守る。

段階移行の判断点は、実装計画ではなく owner が選ぶべき分岐として残る。第1段階は語彙と低層 helper の採否、第2段階は DSP 代表ケース、第3段階は RT playback seam、第4段階は AudioLens/Synvelis の consumer 接続である。途中で不採用になった場合、既存 io-wav oracle と transparent/precision oracle はそのまま残る。consumer は現状どおり製品側で非有限値を扱うが、共通機構と共通検証語彙は得られない。採用後に rollback する場合、consumer 未接続のうちは additive API の撤去または未使用化で済む。consumer 接続後は pin 更新と製品側 policy の後退を伴うため、Ruviform 側だけの rollback では完結しない。

## Open questions resolved by owner decision

検討時点の open questions は次のとおり確定した。

1. policy 値型は `ruviform-audio-core` に置く。`ruviform-media-core` や新規 contract crate は採用しない。
2. pure helper と DSP stage integration は `ruviform-dsp` に置く。helper 専用クレートは採用しない。
3. terminal device-output seam の owner は `ruviform-audio` の `Session` とする。device adapter owner 化は採用しない。DSP state protection は `ruviform-dsp` boundary の責務とし、consumer playback owner は製品状態遷移だけを持つ。
4. substitute value は policy enum に含めず、boundary ごとの preparation-time config に置く。NaN と ±Inf の個別 policy 化は現行 slice では採用しない。
5. 連続再生を謳う terminal seam は frame 数と session 内出力位置を進める。transport 位置や xrun/underrun の製品意味は consumer state machine に委ねる。
6. Ruviform 側代表検証はこの slice の `ruviform-audio-test` independent oracle に置く。AudioLens/Synvelis consumer 接続と製品 oracle 接続は `audio-lens#388` / `synvelis#928` が owner。
7. DSP NaN propagation/rejection/replacement と device-boundary zero substitution は Ruviform 側で検証する。AudioLens NaN-as-missing と Synvelis 製品状態遷移は consumer slice に残る。
8. observability は atomic counter と fixed-size event record の両方で始める。ring full の新規 record drop は counter で観測し、欠落をどう製品表示するかは consumer が決める。

## Consequences of recommendation

推奨を採用すると、policy 語彙を consumer 間で共有しつつ、製品意味を Ruviform へ移さずに済む。DSP の代表ケースは低い層で検証でき、terminal output seam は frame 数、substitute output、位置と通知を実際の callback 境界で検証できる。state 更新可否は DSP boundary の代表検証が保証し、consumer は共通機構を使いながら AudioLens の欠測/Validity/Provenance と Synvelis の transport/RT/device output の意味を独立に決められる。

代償として、複数クレートへ小さな API が増え、owner が語彙・helper・seam の配置を個別に承認する必要がある。API を additive に分割しても、consumer が接続するまでは重複した製品側処理が残る。層をまたぐ代表ケースの検証設計は単独案より複雑になる。owner が `ruviform-audio-core` に値型だけ置くことを認めない場合は、推奨構成の第1段階から再検討が必要である。

不採用または rollback の影響は限定的である。現行の io-wav deterministic conversion policy、transparent/precision oracle、WAV round-trip 接続はこの推奨に依存しない。consumer 未接続の間は、追加した語彙や helper を撤去しても製品互換へ直接影響しない。consumer 接続後の rollback は、AudioLens/Synvelis の pin と製品側 policy 実装を同時に扱う必要がある。

## Verification / evidence

本 ADR は owner decision と implementation slice を記録する。Runtime Verification は `ruviform-audio-core`、`ruviform-dsp`、`ruviform-audio`、`ruviform-audio-test` の正規 `mise run check/lint/test`、RT 契約へ触れる `mise run test-rt`、および代表ケース test を対象とする。Formal Verification は proof/model を追加しないため NotApplicable とする。Windows で実行できない OS-L1 / EXT-L3 と consumer 製品検証は Pass とみなさず NotRun とする。

検証証跡は [evidence/rf1171/nonfinite-pcm-policy-seam/README.md](../../evidence/rf1171/nonfinite-pcm-policy-seam/README.md) に記録する。design-only slice の証跡は [evidence/rf1171/nonfinite-pcm-policy-seam-adr/README.md](../../evidence/rf1171/nonfinite-pcm-policy-seam-adr/README.md)、既存 oracle の検証済み範囲は [evidence/rf1171/pcm-transfer-precision-oracle/README.md](../../evidence/rf1171/pcm-transfer-precision-oracle/README.md) を参照し、本 slice はそれらの結果を弱めない。

本 slice が直接満たすのは、Issue #1171 受入条件のうち Ruviform 側の owner decision、policy 語彙、DSP boundary、terminal device-output seam、bounded notification、代表ケースの independent oracle 検証である。AudioLens/Synvelis consumer 検証、3OS CI、merge 後 main SHA の統合検証は Required / NotRun のまま残る。

## More Information

- Issue: https://github.com/scarecrow173/ruviform/issues/1171
- PR #1194: https://github.com/scarecrow173/ruviform/pull/1194
- 既存設計: [PCM 無変換転送・精度変換と非有限値処理の境界](../designs/issue-1171-pcm-transfer-precision-oracle.md)
- 依存境界: [Ruviform architecture design baseline](../designs/ruviform-architecture-design-baseline.md)
- 非破壊 PCM / native f64 観測: [media observation non-destructive PCM](media-observation-non-destructive-pcm.md)
- WAV deterministic conversion policy: [Issue #191 PCM WAV output backend](issue-191-pcm-wav-output-backend-ruviform-io-wav-crate-mediasink-port-staged-pub.md)
