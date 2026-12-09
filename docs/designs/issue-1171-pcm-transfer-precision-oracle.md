---
id: "DESIGN-1CMk5r0AMx753ALm923Xbw"
type: "design"
status: "draft"
title: "PCM 無変換転送・精度変換と非有限値処理の境界"
created: "2026-12-04"
updated: "2026-12-05"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1171"
---

# PCM 無変換転送・精度変換と非有限値処理の境界

## PCM の操作ごとの契約

| 操作 | 呼び出し側が指定する条件 | 観測する結果 |
| --- | --- | --- |
| 無変換転送 | 同じ IEEE 754 binary32 または binary64、同じエンディアン、同じフレームとチャネルの並び | 対応する整数サンプル語の全ビットと出現順を保つ。同じエンディアンなので PCM byte 列も一致する |
| エンディアンの並べ替え | 同じ幅、入出力それぞれのエンディアン、同じフレームとチャネルの並び | 各 byte 列を宣言されたエンディアンで整数語として解釈し、語と順序の一致を検査する。幅の宣言が異なる場合は endian repacking ではないので失敗とする |
| 精度変換 | binary32 → binary64 または binary64 → binary32、同じサンプル順 | NaN は出力も NaN。quiet 化・符号・payload の変化を許容する。非 NaN は拡幅で厳密に保存し、縮幅では最近接・偶数丸めを適用する。符号付きゼロ、段階的なアンダーフロー、符号付き無限大へのオーバーフローを含む |
| float → 整数変換 | binary32 または binary64 の入力 bit word、同じ frame/channel 順序、対象整数フォーマット、この slice で固定した変換 policy | 対応する frame/channel 位置の整数コードを照合する。NaN は零振幅コード、±Inf と範囲外は full scale、有限値は対象幅への scaling・rounding・clip を適用する。NaN の payload、符号、quiet bit は出力へ残さない |

無変換の照合には浮動小数点値に変換する前の PCM byte 列を渡す。
`pcm_assert_transparent_transfer` はフレーム順・チャネル順に並ぶインターリーブ PCM を受け取り、
同じエンディアンで読み取った整数語を同じ位置で比較する。PCM 本体を切り出し、
コンテナのヘッダー、パディングやチャネル割り当てのメタデータは接続側で検証する。
この入口に別エンディアンへ並べ替えた結果を渡すと、変わったバイト位置の語が不一致になる。

`pcm_assert_endian_repacking` は、source と observed の幅とエンディアンを別々に受け取り、共有の frame/channel 形状をチャネル数で受け取る。
幅の宣言が一致しない入力は、byte 列を読む前に失敗とする。幅が一致する場合は、各 byte 列をその側に宣言されたエンディアンで整数語へ decode し、frame 内のチャネル順と frame 順を保ったまま語を比較する。
正しい little-endian ↔ big-endian repacking は受理する。quiet bit、符号、payload、語順を変えた入力は、同じ整数語として扱わない。
この oracle は宣言されたエンディアンを正しいメタデータとして decode する。両端の宣言が同じ向きに誤っている場合は、誤って decode した語同士の一致を区別できない。エンディアンの宣言そのものが容器や接続メタデータと一致することは、接続側で検証する。

`pcm_assert_f32_to_f64` と `pcm_assert_f64_to_f32` は変換の前後を整数語で受け取る。
整数参照は指数と仮数で NaN を分類する。有限値の期待語も整数の正規化と丸めで求める。
native witness の観測側は Rust の実変換を実行する。無変換の観測側では native の byte コピーを通す。
実コンテナや製品経路に接続する場合は、その経路の生出力を観測側に渡す。

`pcm_assert_f32_to_integer` と `pcm_assert_f64_to_integer` は、入力の浮動小数点 bit word、frame-major interleave の共有形状、観測側の整数コード、対象フォーマットを受け取る。
`PcmIntegerFormat` は container の byte encoding ではなく整数コードの幅と符号を表す。`S24` も 3 byte の wire encoding ではなく、`-8388608..=8388607` の数値範囲である。
独立参照は入力の指数と仮数を整数として decode し、native の浮動小数点キャストや丸めを参照実装として使わない。
channel 数で割り切れない標本列と入出力の長さ違いは変換前に失敗とし、最初に一致しない整数コードは frame/channel 位置付きで報告する。

この slice で選択する policy は、既存 WAV ADR の deterministic conversion policy である。
witness には `PCM_FLOAT_TO_INTEGER_POLICY` の識別文字列を記録するが、caller-selectable policy API は作らない。
NaN は符号・quiet bit・payload に関係なく零振幅コードへ変換する。零振幅は U8 で 128、S16/S24/S32 で 0 である。
±Inf と `|x| >= 1` の有限値は full scale へ飽和し、正側は U8 255、S16 32767、S24 8388607、S32 2147483647、負側は U8 0、S16 -32768、S24 -8388608、S32 -2147483648 である。
`-1 < x < 1` の有限値は、S16 を `x * 32768`、S24 を `x * 8388608`、S32 を `x * 2147483648`、U8 を `(x + 1) * 128` とし、dither を加えずに丸め、対象整数範囲へ clip する。
S16/S24/S32 では scaled amplitude を half-away-from-zero に丸める。
U8 では ADR が示す最終コード `(x + 1) * 128` を half-away-from-zero に丸める。この最終コードは非負なので、負の入力側でちょうど半量子の場合は零振幅側へ進む。例えば `-1/256` は 127.5 を経て 128、`+1/256` は 128.5 を経て 129 である。
符号付きゼロと十分小さい subnormal は零振幅コードになる。NaN の payload 保存ではなく、policy 適用後の整数コードだけを互換性の対象にする。

`0x7f800001 → 0x7ff8000020000000 → 0x7fc00001` は数値変換を往復したときの観測例である。
始点と終点を同じ binary32 の無変換転送として比較すれば quiet bit の差で失敗する。
同じ quiet bit 差を endian repacking の観測語へ入れた場合も、整数語が一致しないので失敗する。
native witness はこの対照を OS、CPU アーキテクチャ、対象 SHA と一緒に記録する。CBMC の固定 NaN 表現から native のビット保存を判定しない。
float → 整数変換では、同じ `0x7f800001` 系の sNaN 入力を payload 保存の対象にせず、符号・payload を変えた NaN 入力も零振幅コードへ変換されたことだけを照合する。

## io-wav への接続

`crates/ruviform-io-wav` の WAV encode → decode round-trip に、上記の独立 oracle を test-only で接続した。
接続は `ruviform-audio-test` への path dev-dependency で行い、test ビルド専用であり production 依存グラフと downstream の feature 解決へ伝播しない。
oracle は複写せず、container の公開 API、WAV の受理フォーマット、production semantic は変更しない。
接続テストは `crates/ruviform-io-wav/tests/roundtrip.rs` にあり、既存の近似 round-trip テストは残している。
WAV byte 列からは RIFF/WAVE header、`fmt `、`data` chunk の ID と size を検査したうえで PCM 本体だけを切り出し、chunk padding・header・metadata は oracle に渡さない。
`WavReceipt.total_bytes`、data chunk size、frame 数、channel 数、wire format の整合も接続側で確認する。

この接続で照合する 5 つの経路は互いに別の契約であり、混同しない。

| 経路 | 照合するもの | 意味しないもの |
| --- | --- | --- |
| F32 wire の write-side transparent transfer | `PCM_WITNESS_F32` の bit word を frame-major stereo 順に planar へ配置して書いた F32 WAV の `data` chunk が、入力 bit word の little-endian byte 列と語・順序で一致する | decode API が raw byte を保証すること |
| write → read round-trip の transparent transfer | canonical f32 decode 結果を算術なしで `to_bits`/`to_le_bytes` により frame-major interleave byte 列へ戻したものが、元の bit word 列と一致する。NaN の quiet bit・符号・payload も保存される | normalized playback や数値変換を経た経路の無変換性 |
| test-local endian repacking | 抽出した実 PCM payload を test 内で語単位に byte-swap し、LE→BE・BE→LE の両方向で `pcm_assert_endian_repacking` を適用する。独立に big-endian で encode した語列の transparent transfer も oracle レベルの pin とする | container が RIFX/big-endian WAV を読み書きできること |
| native decoder の f32 → f64 widening | F32 WAV を write → read し、native decoder の `NativeAudioFrame` の format・transform・frame/channel 形状を検査したうえで、native-scale f64 sample の bit 列を `pcm_assert_f32_to_f64` に渡す。`Float32WidenedToF64` が記録される lossless な数値変換である | canonical normalized playback の無変換転送 |
| harness 側の f64 → f32 narrowing | 固定 binary64 witness を test-local に native narrowing し、その narrowing 自体を `pcm_assert_f64_to_f32` で照合する。得られた f32 を WAV へ書き、read 後の widening を f32 → f64 oracle で追う | F64 wire や製品 f64 入力経路。io-wav が公開する入力は canonical f32 である |

整数 wire では、U8/S16/S24/S32 の実 WAV `data` chunk を container-independent な整数コードへ test 側で decode し、`pcm_assert_f32_to_integer` で照合する。
U8 は `0..=255` の wire code、S16/S32 は little-endian signed、S24 は little-endian 3 byte を sign-extension した意味値である。
production private な変換実装を期待値へ複写しない。
これとは別に、native decoder が返す native-scale f64 の整数 sample が wire integer code と exact に対応することを、container round-trip の観測証拠として区別して記録する。
この整数 code exactness は float → 整数 oracle の代替ではなく、F64 入力から整数化する製品経路や caller-selectable policy の証拠でもない。

mutation 検出は実接続データで pin する。quiet bit 反転、符号反転、payload 反転、channel 順序改変、frame 順序改変を観測 byte 列へ加えると transparent/endian oracle が拒否し、壊れた byte repacking と endian/width 宣言不整合も拒否される。
precision では NaN 出力をゼロ・有限値・±∞ へ改変した場合と、符号付きゼロ・丸め bit の改変が拒否される。
最初の不一致診断が frame/channel を示すことを確認する。

witness は `RF1171_WITNESS_SHA` または `GITHUB_SHA` があるとき stdout へ出し、native OS/Arch・対象 SHA・format・frame/channel 形状・入出力と中間幅の bit と分類・wire word・代表 mutation の判定を含む。
観測値は `black_box` で最適化から保護し、actual WAV write/read path から得た値だけを記録する。

この slice の成果に含まれないもの: RIFX/big-endian WAV の読み書き、F64 wire、RF64、container 公開 API の追加や semantic 変更、caller-selectable policy seam、AudioLens/Synvelis への consumer 接続。

## 検証済みの範囲と残る slice

| 対象 | 状態 |
| --- | --- |
| endian-repacking oracle | `ruviform-audio-test` に追加済み。正しい LE↔BE repacking、壊れた byte repacking、quiet bit・符号・payload 改変、frame/channel 順序改変、幅宣言の不一致、実 byte 変換と一致しない endian 宣言を固定 witness で検査する。Windows ローカルでは Pass。macOS/Linux を含む 3OS CI は対象 SHA で Required / NotRun |
| 無変換転送 oracle と f32↔f64 precision oracle | 前の slice の 3OS CI で Pass。今回の差分は既存 oracle を弱めない |
| float → 整数 oracle | `ruviform-audio-test` に追加済み。U8/S16/S24/S32、binary32/binary64、frame/channel 順序、NaN payload 非依存、零振幅、subnormal、丸め、clip、full scale、±Inf、mutation 検出を固定 witness と native witness で検査する。Windows ローカルでは Pass。macOS/Linux を含む 3OS CI は対象 SHA で Required / NotRun |
| io-wav / container byte encoding 接続 | `crates/ruviform-io-wav` の round-trip テストへ独立 oracle を接続済み。F32 wire transparent transfer、test-local endian repacking、native f32→f64 widening、harness f64→f32 narrowing、U8/S16/S24/S32 integer wire conversion と mutation 検出を固定 witness で照合する。Windows ローカルでは Pass。macOS/Linux を含む 3OS CI は対象 SHA で Required / NotRun |
| 非有限値処理の policy seam | owner decision は ADR Option D layered composition として確定し、Ruviform 側の policy 語彙、DSP boundary、terminal device-output seam、bounded notification、代表 oracle を実装した。offline analysis の missing/Validity/Provenance と AudioLens/Synvelis の製品状態遷移・consumer 接続は consumer issue の責務で Required / NotRun |
| AudioLens / Synvelis consumer 接続 | Required / NotRun。Ruviform 側 oracle の Pass を consumer 互換の証拠に転用しない |

## 非有限値処理を指定する接点

DSP、解析、再生の境界で、入力の NaN と正負の無限大に対する方針を呼び出し側が選ぶ。
製品は呼び出し経路が選ぶ方針、適用範囲、処理結果を観測できる方法を明示する。
この方針は上の PCM 契約と独立する。float → 整数では変換前に方針を適用し、
有限値になった後の量子化・クリップ・丸めを対象フォーマットの契約で照合する。
この slice が固定した WAV ADR の deterministic policy は、オフライン PCM 整数化の代表ケースである。
それは DSP・解析・RT 再生へ公開する caller-selectable policy seam ではなく、各製品境界の状態遷移を決めるものでもない。
caller-selectable seam の配置選択肢、推奨、RT 制約、consumer ownership matrix は [Issue #1171 非有限 PCM policy seam の配置](../adr/issue-1171-nonfinite-pcm-policy-seam.md) に整理した。
配置分析と owner decision は ADR に記録済みである。Ruviform 側の implementation と代表検証はこの slice で実装した。consumer 接続と製品意味の検証は Required / NotRun のままである。

| 適用境界 | 指定する場所 | 出力と状態の事後条件 |
| --- | --- | --- |
| DSP | ステージの構築時、状態更新の前に適用する方針を指定 | 伝播する場合は演算仕様に従って出力と履歴を更新する。拒否する場合は呼び出し単位で出力を公開せず、フィルタ履歴を保持する。置換する場合は有限の代替値で出力と履歴を更新する |
| オフライン解析 | 解析ジョブの設定でサンプルの有効性と集計の方針を指定 | 欠測にする場合は欠測位置と理由を記録し、有効サンプル数と集計から除外する。拒否する場合は失敗を返し、その単位の部分結果を公開しない。置換する場合は置換値の由来を記録する |
| RT 再生・デバイスへの出力 | ストリームの準備時に方針を確定し、コールバック開始前に渡す | ゼロ置換の場合は対象サンプルを正のゼロに置き換え、フレーム数と再生位置を維持する。異常ブロックを拒否する方針なら、事前に決めた無音ブロックを出力し、当該ブロックで DSP の内部状態を更新しない。どちらも処理結果を有界のカウンタなどで非 RT 側へ伝える |

Ruviform 側の実装では、DSP state を持つ演算の前に `ruviform-dsp` の boundary を置き、terminal device output は `ruviform-audio` の `Session` seam が担う。`Session` の terminal `reject` は実行済み graph node の内部状態を巻き戻せないため、履歴保持が必要な RT playback では両者を layered composition として使う。
RT 側でブロック拒否を選ぶ場合は、状態更新前の有界な走査で拒否を確定する。
結果の通知領域とバッファは開始前に確保する。コールバックでは割り当て、ロック待ち、
I/O、文字列整形を行わない。サンプル数とチャネル数から処理量の上限を定める。
独立 oracle との照合と診断の整形はコールバックの外で行う。

AudioLens は f64 解析、欠測、Validity、Provenance、コンテナ接続の意味を所有する。
Synvelis は再生グラフの状態遷移、RT コールバック、デバイス出力の代替方針を所有する。
Ruviform は境界での PCM 契約と検証支援を提供する。

## 後続の接続試験

| 代表ケース | 採用した場合に照合する結果 | 状態 |
| --- | --- | --- |
| DSP 履歴に続く NaN を伝播 | 選択した演算仕様に従う出力分類と、次の入力に対する履歴の影響 | Implemented。`ruviform-audio-test/tests/nonfinite_policy.rs` で独立 scalar FIR oracle と照合 |
| DSP の複数サンプル中で ±∞ を検出しブロック拒否 | 出力の非公開、元の履歴を使った次ブロックの結果 | Implemented。同上。複数 ±Inf の block を拒否し、fresh history と同じ次ブロック結果を独立 oracle で照合 |
| AudioLens で NaN を欠測扱い | 欠測インデックス、集計値と有効サンプル数、Validity、Provenance | Required / NotRun。`audio-lens#388` の consumer 責務 |
| Ruviform device boundaryで NaN と ±∞ をゼロ置換 | 対象位置の正のゼロ、隣接サンプル、フレーム数と再生位置、異常件数、有界なコールバック | Implemented。deterministic playback pipeline と独立 device-output oracle で照合。Synvelis 製品接続は `synvelis#928` で Required / NotRun |

採用する方針の代表ケースを製品接続で検証する。テスト専用の PCM oracle と native
witness の実行条件は証跡に記録する。 [検証証跡](../../evidence/rf1171/pcm-transfer-precision-oracle/README.md)
