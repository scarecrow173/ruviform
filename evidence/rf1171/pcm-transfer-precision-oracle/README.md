# RF #1171 PCM 転送・精度変換の検証証跡

対象は test-only oracle、witness、非有限値処理の接点設計である。
製品経路を接続する試験は後続 slice に残る。
[契約・接点設計](../../../docs/designs/issue-1171-pcm-transfer-precision-oracle.md)

## 保証対象

| 性質 | テスト | 対象と保証の範囲 |
| --- | --- | --- |
| 全ビットと順序の保存 | `transparent_transfer_preserves_words_and_rejects_mutations` | native の標準 I/O byte コピーを、独立した整数語比較で判定する。f32・f64、LE・BE、8 フレーム × 2 チャネルの固定入力を使用する。quiet bit、符号、payload の 1 bit 変更とチャネル・フレームの順序変更をそれぞれ検出する |
| 無変換転送のフォーマット条件 | `transparent_transfer_checks_frame_shape_and_shared_byte_order` | 元の byte 列、途中で切れたフレーム、長さ違い、別エンディアンへ並べ替えた byte 列を検査する |
| endian repacking の受理 | `endian_repacking_accepts_correctly_repacked_words` | `PCM_WITNESS_F32/F64` を f32・f64 の両幅で使い、source/observed の LE・BE 全組合せで正しい整数語列を受理する。観測 byte 列は witness の整数語を各 endian で独立に encode した固定データである |
| endian repacking の mutation 検出 | `endian_repacking_rejects_bit_and_order_mutations` | LE→BE と BE→LE の両方向、f32・f64 の両幅で、壊れた byte repacking、quiet bit、符号、payload の変更、チャネル順とフレーム順の変更を検出する |
| endian repacking の宣言と形状 | `endian_repacking_checks_format_declarations_and_frame_shape` | 幅宣言の不一致、実 byte 変換と一致しない endian 宣言、長さ違い、不完全な frame を検出する |
| NaN 分類 | `precision_conversion_accepts_nan_representation_changes_and_rejects_non_nan` | f32↔f64 の各方向で、正負 sNaN/qNaN の入力に対する quiet bit、符号、payload の表現差を受理する。ゼロ、有限の非ゼロ値、∞ に置き換えると失敗する |
| 非 NaN の精度・丸め | `precision_conversion_matches_fixed_ieee_boundaries` | 仕様から導いたビット対に対し native 変換と整数 oracle を照合する。偶数丸めの上下、桁上がり、subnormal、underflow、overflow、符号付きゼロ、∞を含む。下位ビットと符号の反転を検出する |
| native の入力と出力 | `native_precision_witnesses` | f32 と f64 の各 16 語を native 変換する。NaN 表現差は記録し、分類で判定する。往復の 1 例は中間幅とビットも記録する。`0x7f800001` の正しい endian repacking を受理し、quiet bit を立てた `0x7fc00001` を拒否することも同じ witness で確認する |
| float → 整数の固定 policy 境界 | `float_to_integer_matches_fixed_policy_boundaries` | binary32/binary64 の入力 bit word を U8/S16/S24/S32 の整数コードへ照合する。NaN payload、符号付きゼロ、subnormal、各幅の半量子と隣接値、full scale、有限 overflow、±Inf、通常の有限値を含む。U8 は ADR の最終コード `(x+1)*128` を丸めるため、負の半量子 tie は 128 になる |
| float → 整数の mutation・形状検出 | `float_to_integer_rejects_policy_width_and_order_mutations`、`float_to_integer_checks_lengths_and_frame_shape` | payload 依存の NaN 出力、±Inf の符号反転、tie-to-even、U8 tie を振幅対称へ変える改変、clip 欠落、誤った幅宣言、channel/frame 順序改変、長さ違い、不完全 frame を検出する。NaN payload だけを変えた入力が同じ零振幅コードへ写ることも受理で確認する |
| float → 整数の native 入出力 | `native_float_to_integer_witnesses` | f32/f64 各 22 語を 4 つの整数フォーマットへ native 変換し、独立整数 oracle で受理してから frame/channel、target、出力コード、policy 識別子を記録する。oracle を通らない出力は witness にしない |
| io-wav F32 wire の無変換転送 | `rf1171_f32_wire_write_and_read_transparent_transfer`（`crates/ruviform-io-wav`） | `PCM_WITNESS_F32` を frame-major stereo で書いた F32 WAV の `data` chunk が入力 bit word の LE byte 列と一致し、write→read round-trip の canonical decode を算術なしで byte 列へ戻したものも一致する。RIFF/`fmt `/`data` chunk の ID・size、`WavReceipt`、frame/channel 形状を接続側で検査する。test-local endian repacking を LE→BE・BE→LE の両方向で受理し、big-endian encode の語列も oracle レベルで照合する。big-endian WAV の読み書き能力は主張しない |
| io-wav の mutation 検出 | `rf1171_f32_wire_mutations_are_rejected` | 実接続データへの quiet bit・符号・payload 反転、channel/frame 順序改変を transparent/endian oracle が拒否する。壊れた byte repacking、width/endian 宣言不整合も拒否し、最初の不一致診断が frame/channel を示す |
| io-wav native f32→f64 widening | `rf1171_f32_to_f64_native_widening_matches_precision_oracle` | F32 WAV を write→read し、native decoder の `NativeAudioFrame` の format・`Float32WidenedToF64` transform・形状を検査したうえで f64 bit 列を precision oracle で照合する。NaN→zero/finite/±∞、符号付きゼロ、有限 bit の改変を拒否する |
| harness f64→f32 narrowing と WAV widening | `rf1171_f64_to_f32_harness_narrowing_then_wav_widening` | `PCM_WITNESS_F64` と丸め境界を test-local に native narrowing して `pcm_assert_f64_to_f32` で照合し、得られた f32 の WAV write→read widening を f32→f64 oracle で追う。F64 wire や製品 f64 入力経路の証拠ではない |
| io-wav integer wire conversion | `rf1171_integer_wire_payloads_match_float_to_integer_oracle` | U8/S16/S24/S32 の実 WAV `data` chunk を container-independent 整数コードへ decode し `pcm_assert_f32_to_integer` で照合する。native decoder の整数 sample が wire code と exact に対応することも container round-trip の観測として区別して記録する。NaN payload 依存・丸め・full scale・channel 順序の mutation を拒否する |

保証種別は固定入力による Example Tested。モデル検証の Bound・Stub は使用しない。
各テストの処理量は fixture サイズで決まる。通常の対象 package テストと OS-L1 の
workspace テストで実行する。局所形式検証は今回の Required に含まれず、実行は NotRun。
CBMC の固定 NaN 表現は native のビット保存の証拠に含めない。

endian-repacking oracle は宣言された endian を正しいメタデータとして decode する。
両端の宣言が同じ向きに誤っている場合は、誤って decode した語同士の一致を区別できない。
宣言そのものと容器または接続メタデータの一致は接続側で検証する。

## 再実行

```powershell
$env:RF1171_WITNESS_SHA = git rev-parse HEAD
mise run test ruviform-audio-test --test oracle
Remove-Item Env:RF1171_WITNESS_SHA
```

GitHub Actions では既存の [Full CI](../../../.github/workflows/ci.yml) にある
`verify (windows-latest)`、`verify (ubuntu-latest)`、`verify-macos` が
`mise run test-full` でこのテストを実行する。各 job の checkout SHA と
witness ログの `sha` を対象 SHA に照合し、case と Run の判定を記録する。

## Windows ローカル結果

対象 SHA は `e28335c7`。
この SHA は float → 整数 oracle の実装コミットである。後続の証跡コミットはこのディレクトリと設計文書だけを更新する。
環境は Windows x86_64、`x86_64-pc-windows-msvc`、rustc 1.99.1、mise 2026.11.2。

| コマンド・確認方法 | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt` | 0 | Pass |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass。scope 外の vendored CPAL から既存の dead-code 警告 2 件が出た |
| `mise run test ruviform-audio-test` | 0 | Pass。193 件成功、5 件は既定どおり ignore。oracle は 12 件成功 |
| `RF1171_WITNESS_SHA=e28335c7 mise run test ruviform-audio-test --test oracle` | 0 | Pass。witness 出力を抽出して [windows-x86_64-witness.txt](windows-x86_64-witness.txt) に記録した |
| Markdown の解析、設計 front matter と相対リンクの検査 | 0 | Pass。`mise exec -- uv run --no-project --with markdown-it-py --with pyyaml python -` で markdown-it-py と PyYAML を利用し、`markdown_front_matter_link_errors=0 files=2` |
| `mise exec -- prek run --files <changed files>` と `git diff --check` | 0 | Pass |

check、lint、test では scope 外の vendored CPAL から 2 件の既存 dead-code 警告が出た。
既存 RT 契約テストは package テストに含まれる。workspace `mise run test-rt` は NotRun。
今回の追加はテスト実行側の非 RT API と接点設計である。

[native witness と endian / float→integer 対照の出力](windows-x86_64-witness.txt)

## io-wav 接続の Windows ローカル結果

対象 SHA は `d91706102e343fcdec5502e75df1596c2332945b`。
この SHA は io-wav oracle 接続の実装コミットである。後続の証跡コミットはこのディレクトリと設計文書だけを更新する。
環境は Windows x86_64、`x86_64-pc-windows-msvc`、rustc 1.99.1、mise 2026.11.2。

| コマンド・確認方法 | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt` / `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-io-wav` | 0 | Pass |
| `mise run lint ruviform-io-wav` | 0 | Pass |
| `mise run test ruviform-io-wav` | 0 | Pass。roundtrip は既存 9 件 + oracle 接続 5 件の 14 件成功 |
| `RF1171_WITNESS_SHA=d91706102e343fcdec5502e75df1596c2332945b mise run test ruviform-io-wav --test roundtrip` | 0 | Pass。witness 出力 164 sample 行を抽出して [windows-x86_64-io-wav-witness.txt](windows-x86_64-io-wav-witness.txt) に記録した |
| `mise run check ruviform-audio-test` / `mise run lint ruviform-audio-test` / `mise run test ruviform-audio-test` | 0 | Pass。`pcm_describe_f32_bits/f64_bits` の additive helper 移動に対する非回帰。oracle は 12 件成功。lint では scope 外の vendored CPAL から既存の dead-code 警告 2 件が出た |
| `RF1171_WITNESS_SHA=d91706102e343fcdec5502e75df1596c2332945b mise run test ruviform-audio-test --test oracle` | 0 | Pass。audio-test 側 oracle 系ファイル差分に対する非回帰 |

pstack Verification 分類: Runtime Verification は Pass（Example Tested — 固定 witness。上表の mise 正規タスクで実行）。
Formal Verification は NotRun（タスク spec 実装要件 18 がこの slice の Required から明示的に除外。既存 Kani/proptest lane は未変更）。
セッション内サブエージェント review は NotRun（worker 契約が sub-dispatch と session subagent を禁止。review は Coordinator 側の統合プロセスに委ねる）。

[io-wav 接続の native witness 出力](windows-x86_64-io-wav-witness.txt) には、F32 wire transparent transfer、native f32→f64 widening、harness f64→f32 narrowing、U8/S16/S24/S32 integer wire の各 case で、入力 bit word と分類、container 内 wire word、中間幅・出力の bit と分類、代表 mutation の accepted/rejected を記録した。

io-wav 接続の 3 OS 状態:

| OS / Arch | 状態 | 理由と後続 |
| --- | --- | --- |
| Windows / x86_64 | ローカル Pass、CI Required / NotRun | 上表の対象 SHA で Pass。push 後に確認したが、ci.yml は workflow_dispatch/schedule 専用で push を契機とする branch CI は存在しない。対象 SHA の 3OS 証拠は Daily CI/Coordinator 側で取得する |
| macOS / aarch64 | Required / NotRun | 正規 CI/workflow で未実行 |
| Linux / x86_64 | Required / NotRun | 正規 CI/workflow で未実行 |

merge 後の main SHA に対する OS-L1 統合判定は Required / NotRun のまま残し、Daily CI/Coordinator 側の証拠とする。
io-wav roundtrip の Pass は AudioLens/Synvelis の consumer 互換、f64 container 対応、big-endian WAV 対応、caller-selectable policy seam の証拠に転用しない。

## float → 整数 oracle を含む 3 OS 状態

| OS / Arch | 状態 | 理由と後続 |
| --- | --- | --- |
| Windows / x86_64 | ローカル Pass、CI Required / NotRun | 上表の対象 SHA で `mise run test ruviform-audio-test` が Pass。正規 CI/workflow の対象 SHA 証拠は未取得 |
| macOS / aarch64 | Required / NotRun | 正規 CI/workflow で未実行 |
| Linux / x86_64 | Required / NotRun | 正規 CI/workflow で未実行 |

merge 後の main に対する OS-L1 統合判定は Required / NotRun。
main の対象 SHA に対して Full CI の checkout SHA、witness の case 結果と `ci-summary` を照合する。

## 前 slice の 3 OS の CI

以下は endian-repacking oracle 追加前の transparent-transfer / precision-conversion oracle に対する証拠である。
当時の oracle は 5 件であり、今回追加した 3 件の endian-repacking テストを含まない。

手動 Full CI は `expected_sha=7d9402aefaef779074417c640534ae01effc8fda` を指定した。
[実装コミットに対する Full CI](https://github.com/scarecrow173/ruviform/actions/runs/47225659957)

| OS / Arch | Job | `mise run test-full` | Native witness と mutation |
| --- | --- | --- | --- |
| Windows / x86_64 | [verify (windows-latest)](https://github.com/scarecrow173/ruviform/actions/runs/47225659957/job/144679154931) | exit 0 / Pass | 5 件 Pass。[出力](ci-windows-x86_64-witness.txt) |
| macOS / aarch64 | [verify-macos](https://github.com/scarecrow173/ruviform/actions/runs/47225659957/job/144679154999) | exit 0 / Pass | 5 件 Pass。[出力](ci-macos-aarch64-witness.txt) |
| Linux / x86_64 | [verify (ubuntu-latest)](https://github.com/scarecrow173/ruviform/actions/runs/47225659957/job/144679154850) | exit 0 / Pass | 5 件 Pass。[出力](ci-linux-x86_64-witness.txt) |

各 job の attempt 1 の checkout SHA artifact と、実行ログの witness SHA が対象 SHA に
一致した。表の Pass は実装コミットの 3 つの job と対象 case の結果である。

## 残作業

| 担当・対象 | 要求 / 結果 | 接続して取得する証拠 |
| --- | --- | --- |
| io-wav / container byte encoding の 3OS CI・merge 後 main 検証 | Required / NotRun | ローカル接続は上記のとおり Pass。branch/3OS CI と merge 後 main SHA の Daily CI 証拠は未取得 |
| 非有限値処理の policy seam | Required / NotRun | 採用した候補の出力値、状態遷移、RT 条件を同じ実装に対して検証する。拒否・置換・欠測の単位と観測方法を製品接続で固定する |
| AudioLens | Required / NotRun | f64 を維持する小さな PCM コンテナを独立したリテラルから生成する。製品のデコード・コンテナ接続を通した PCM を、取り出した生の期待語と照合する。f64 解析の結果、欠測位置、Validity、Provenance を製品側の参照と比較し、精度を一度 f32 に落とす改変の検出を示す。[AudioLens 側の追跡 Issue](https://github.com/scarecrow173/audio-lens/issues/274) |
| Synvelis | Required / NotRun | 既存の PCM 経路へ stereo witness を入れ、無変換と宣言する区間の生出力を整数 oracle に渡す。実 RT コールバックの出力フレームと異常処理後の状態を検査し、割り当てと処理量の制約を確認する。コールバックで取得した結果は RT 外で照合する |

各接続で対象 RF/consumer SHA、OS/Arch、フォーマット、実行コマンドと exit code を記録する。
Ruviform 側 oracle の Pass を consumer 互換の証拠に転用しない。
