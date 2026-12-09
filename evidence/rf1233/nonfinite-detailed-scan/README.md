# rf1233 non-finite PCM detailed scan evidence

## 範囲と判定

この evidence は、Issue #1233 の Ruviform 側 slice として実装した offline 向け non-finite PCM detailed scan API の検証を記録する。基点は `origin/main` `50a7ee9ba2c13e1f3a2da92a9cb29f4b4dd9eaca` で、環境は Windows x86_64 / MSYS2 bash / `x86_64-pc-windows-msvc` である。

総合判定は **Runtime Verification: Pass（Example Tested、固定 fixture と independent oracle）**、**Formal Verification: NotApplicable** とする。Windows OS-L1 の対象 package 検証と workspace `rt_` filter は Pass。macOS/Linux OS-L1 は Required / NotRun、AudioLens/Synvelis の製品意味接続は Required / NotRun である。

## 実装対象

| 層 | 実装 | 保証する性質 |
| --- | --- | --- |
| `ruviform-dsp` | `NonFiniteScanDetails`、`NonFiniteSampleKindCounts`、`scan_planar_f32_detailed`、`scan_planar_f64_detailed` | channel-major planar storage を logical frame-major order (`frame` outer, `channel` inner) で走査し、全 non-finite sample の frame/channel/kind、kind ごとの件数、既存 `NonFiniteScan` と一致する summary を返す。`locations` の順序は走査順に固定される。NaN の符号・quiet bit・payload は意味論に含めない |
| `ruviform-dsp` 既存 API | `scan_planar_f32/f64`、`NonFiniteScan`、policy apply/boundary | 既存 API signature と allocation-free RT 契約を維持する。詳細 API だけが `Vec` を返す offline 専用 API であり、RT contract を引き継がない |
| `ruviform-audio-test` | detailed scan independent oracle と downstream integration test | production scan を呼ばない oracle で f32/f64 の位置・kind count・frame-major ordering を照合し、consumer が upstream locations から製品 artifact 用 position list を作れることを示す |

## 固定した契約

- shape 検証は既存 scan と同じで、空入力、channel 0、sample count が channel count で割り切れない入力を `Error::InvalidValue("pcm_shape")` で拒否する。
- planar memory layout の index は `channel * frames + frame`、結果順は frame-major (`frame` outer, `channel` inner) とする。
- ±0、subnormal、有限値は報告しない。
- NaN は bit pattern に関係なく `NonFiniteSampleKind::Nan` とだけ分類し、payload・quiet bit・符号を結果へ含めない。
- offline consumer は IEEE 分類や planar index 計算を再実装せず、`locations` の frame/channel/kind と `kind_counts` を製品意味へ写像できる。

## 正規検証結果

いずれも `mise run` タスクで実行した。直接 cargo 出力は証拠に使っていない。抜粋した実行ログは [verification-log.txt](verification-log.txt) に記録し、対象コードはこの evidence と同じ branch の実装である。

| コマンド | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-dsp` | 0 | Pass |
| `mise run lint ruviform-dsp` | 0 | Pass |
| `mise run test ruviform-dsp` | 0 | Pass。unit 22 件、doc-test 1 件。f32/f64 detailed scan、kind counts、frame-major ordering、finite input、invalid shape、既存 RT no-alloc boundary を含む |
| `mise run check ruviform-audio-analysis` | 0 | Pass |
| `mise run lint ruviform-audio-analysis` | 0 | Pass |
| `mise run test ruviform-audio-analysis` | 0 | Pass。unit 15 件、doc-test 3 件 |
| `mise run check ruviform-audio` | 0 | Pass |
| `mise run lint ruviform-audio` | 0 | Pass |
| `mise run test ruviform-audio` | 0 | Pass。unit/integration/doc 各 suite 成功 |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass。scope 外の vendored CPAL から既存 dead-code warning 2 件が出たが failure ではない |
| `mise run test ruviform-audio-test` | 0 | Pass。`tests/nonfinite_policy.rs` 5 件を含む全 suite 成功。detailed scan independent oracle test を含む |
| `mise run test-rt` | 0 | Pass。workspace 全体で `rt_` 名称 filter の RT contract test 成功。`rt_boundary_inspect_does_not_allocate` と terminal non-finite output no-alloc を含む |

## 検証分類

| 分類 | 状態 | 理由 |
| --- | --- | --- |
| Runtime Verification | Pass | 固定入力、独立 oracle、downstream integration、RT no-alloc contract test を正規 mise task で実行した。保証種別は Example Tested で、全入力空間の証明ではない |
| Formal Verification | NotApplicable | 本 slice は新しい proof/model checking を要求されず、offline scan の代表 oracle と境界入力の実走検証を対象とする |
| Windows OS-L1 | Pass | 上表の正規 package test と workspace `mise run test-rt` が Pass |
| macOS/Linux OS-L1 | Required / NotRun | この worker は Windows/MSYS2 環境のみで、3OS CI はローカルで再現できない |
| GUI-L2 / EXT-L3 | NotApplicable | GUI、OS device、plugin ABI、外部接続の変更ではない |
| AudioLens/Synvelis consumer adoption | Required / NotRun | 製品意味写像の接続と consumer oracle は `audio-lens#388` / `synvelis#928` の責務。ruviform 側では downstream `ruviform-audio-test` compile/test と API 使用例で upstream mechanism を示したが、consumer Pass へ転用しない |

## 残る Required / NotRun

- macOS/Linux OS-L1 と merge 後 main SHA の統合検証。
- AudioLens/Synvelis での validity/provenance または製品状態写像の接続検証。
- 同 kind 連続範囲の upstream 表現。現行 API は全位置と順序を返し、範囲化は consumer artifact 側の写像に残る。
