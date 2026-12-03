# RF #1171 PCM 転送・精度変換の検証証跡

対象は test-only oracle、witness、非有限値処理の接点設計である。
製品経路を接続する試験は次の slice に続く。
[契約・接点設計](../../../docs/designs/issue-1171-pcm-transfer-precision-oracle.md)

## 保証対象

| 性質 | テスト | 対象と保証の範囲 |
| --- | --- | --- |
| 全ビットと順序の保存 | `transparent_transfer_preserves_words_and_rejects_mutations` | native の標準 I/O byte コピーを、独立した整数語比較で判定する。f32・f64、LE・BE、8 フレーム × 2 チャネルの固定入力を使用する。quiet bit、符号、payload の1 bit変更とチャネル・フレームの順序変更をそれぞれ検出する |
| フォーマット条件 | `transparent_transfer_checks_frame_shape_and_shared_byte_order` | 元の byte 列、途中で切れたフレーム、長さ違い、別エンディアンへ並べ替えた byte 列を検査する |
| NaN 分類 | `precision_conversion_accepts_nan_representation_changes_and_rejects_non_nan` | f32↔f64 の各方向で、正負 sNaN/qNaN の入力に対する quiet bit、符号、payload の表現差を受理する。ゼロ、有限の非ゼロ値、∞ に置き換えると失敗する |
| 非 NaN の精度・丸め | `precision_conversion_matches_fixed_ieee_boundaries` | 仕様から導いたビット対に対し native 変換と整数 oracle を照合する。偶数丸めの上下、桁上がり、subnormal、underflow、overflow、符号付きゼロ、∞を含む。下位ビットと符号の反転を検出する |
| native の入力と出力 | `native_precision_witnesses` | f32 と f64 の各16語を native 変換する。NaN 表現差は記録し、分類で判定する。往復の1例は中間幅とビットも記録する |

保証種別は固定入力による Example Tested。モデル検証の Bound・Stub は使用しない。
各テストの処理量は fixture サイズで決まる。通常の対象 package テストと OS-L1 の
workspace テストで実行する。局所形式検証は今回の Required に含まれず、実行は NotRun。
CBMC の固定 NaN 表現は native のビット保存の証拠に含めない。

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

## 製品接続の残作業

| 担当 | 要求 / 結果 | 接続して取得する証拠 |
| --- | --- | --- |
| AudioLens | Required / NotRun | f64 を維持する小さな PCM コンテナを独立したリテラルから生成する。製品のデコード・コンテナ接続を通した PCM を、取り出した生の期待語と照合する。f64 解析の結果、欠測位置、Validity、Provenance を製品側の参照と比較し、精度を一度 f32 に落とす改変の検出を示す |
| Synvelis | Required / NotRun | 既存の PCM 経路へ stereo witness を入れ、無変換と宣言する区間の生出力を整数 oracle に渡す。実 RT コールバックの出力フレームと異常処理後の状態を検査し、割り当てと処理量の制約を確認する。コールバックで取得した結果は RT 外で照合する |

各接続で対象 RF/consumer SHA、OS/Arch、フォーマット、実行コマンドと出口コードを記録する。
非有限値処理は採用した候補の出力・状態・RT 条件を同じ実装に対して検証する。
