# rf1241 terminal non-finite graph geometry evidence

## 範囲と判定

この evidence は、Issue #1241 の実装として、merged PR #1240 で抽出された reusable terminal non-finite boundary の typed graph geometry を fail-closed にした変更の検証を記録する。環境は Windows x86_64 / MSYS2 bash / `x86_64-pc-windows-msvc` / rustc 1.99.1 である。

総合判定は **Runtime Verification: Pass（Example Tested、固定 fixture と independent oracle）**、**Formal Verification: NotApplicable** とする。Windows OS-L1 の対象 package 検証と workspace `rt_` filter は Pass。macOS/Linux OS-L1 は Required / NotRun であり、対象 SHA の Full CI evidence は未採取である。

## 固定した契約

- `TerminalNonFiniteProcessor` は exact planar-f32 single-input/single-output geometry を `ProcessorIoGeometry` として公開する。input/output channel count は prepare 時 `channels`、frame capacity は prepare 時 `max_frames` であり、pass-through のため input/output sample rate が一致し、双方が `SampleFormat::F32` であることを要求する。
- typed compiler は new install と registry reuse の双方で typed audio input/output port shape/format と `CompilerConfig::max_frames` を照合する。input mismatch、output mismatch、frames-bound mismatch、port shape/format mismatch は activation 前の defined `CompileError` で拒否する。
- `GraphProcessor::io_geometry` の既定は `Unspecified` であり、既存の dynamic processor / downstream implementor の contract は変えない。
- `output_frames()` は device-timeline cursor であり、finite block、policy reject block、geometry fault fallback block を含む全予約 frame を数える。valid processed frame count ではない。
- `geometry_stats().valid_output_frames` は prepared geometry に一致して terminal mechanics を通過した frame だけを数える。RT fallback は positive-zero silence を書き、cursor は進めるが valid frame count を増やさず、bounded fault counter に記録する。
- branch republish では stream-scoped counter と cursor を共有し、ring は generation-local のまま `first_frame` で merge する。

## 独立 oracle

| oracle | test | 結果 |
| --- | --- | --- |
| positive geometry | `terminal_processor_positive_geometry_compiles`、`terminal_nonfinite_processor_embeds_in_consumer_graph` | Pass。compile/publish でき、4 valid output frames、fault 0 |
| input channel mismatch | `terminal_processor_input_channel_mismatch_is_rejected_at_compile` | Pass。mono input / stereo processor が `CompileError::InputChannelMismatch { required: 2, actual: 1 }` で reject |
| output channel mismatch | `terminal_processor_output_channel_mismatch_is_rejected_at_compile` | Pass。mono output / stereo processor が `CompileError::OutputChannelMismatch { required: 2, actual: 1 }` で reject |
| frames-bound mismatch | `terminal_processor_frames_bound_mismatch_is_rejected_at_compile` | Pass。compiler max 8 / processor max 4 が `CompileError::FramesBoundMismatch` で reject |
| sample-rate mismatch | `terminal_processor_sample_rate_mismatch_is_rejected_at_compile` | Pass。pass-through input 48 kHz / output 44.1 kHz が `CompileError::ProcessorGeometryMismatch` で reject |
| non-f32 format | `terminal_processor_non_f32_format_is_rejected_at_compile` | Pass。F64 input/output が `CompileError::ProcessorGeometryMismatch` で reject |
| registry reuse | `terminal_processor_reuse_revalidates_stored_geometry` | Pass。publish 後の stored geometry が reuse compile でも再検証される |
| bounded RT fallback observability | `terminal_processor_runtime_geometry_fault_is_observable_and_not_valid_output` | Pass。hand-mutated plan の output mismatch で positive-zero fallback、cursor 2、valid 0、fault block 1、fault frames 2、output mismatch counter 1 |
| branch republish shared accounting | `terminal_nonfinite_processor_reconfigures_through_non_rt_republish` | Pass。両 generation で cumulative stats/cursor/geometry stats が共有され、valid output frames は 4、fault 0 |
| contiguous/Session composition path | `terminal_output_replace_scans_applies_and_accounts_output_frames`、Session 非回帰 suite | Pass。contiguous output の valid frames 7、fault 0。Session public contract tests は非回帰 |

## 正規検証結果

いずれも `mise run` タスクで実行した。prek だけはリポジトリの CI と同じ `mise exec -- prek run --all-files` で実行した。抜粋は [verification-log.txt](verification-log.txt) に記録する。

| コマンド | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio` | 0 | Pass |
| `mise run lint ruviform-audio` | 0 | Pass |
| `mise run test ruviform-audio` | 0 | Pass。unit 28 件、integration `terminal_nonfinite` 11 件、typed compiler/runtime/probe/render/legacy suites、doc-test 3 件を含む全 suite 成功 |
| `mise run check/lint/test ruviform-audio-plugin-bridge` | 0 | Pass。全 suite 成功 |
| `mise run check/lint/test ruviform-audio-test` | 0 | Pass。全 suite 成功 |
| `mise run check/lint/test ruviform-plugin-host` | 0 | Pass。全 suite 成功。runner artifact は `cargo build --locked -p ruviform-plugin-export --bins` で構築し、最終の canonical package test を再実行した |
| `mise run check/lint/test ruviform-plugin-test-clap` | 0 | Pass。全 suite 成功 |
| `mise run check/lint/test ruviform-plugin-test-vst3` | 0 | Pass。全 suite 成功 |
| `mise run test-rt` | 0 | Pass。workspace 全体で `rt_` filter 成功。`rt_terminal_nonfinite_output_no_alloc`、`rt_terminal_nonfinite_processor_no_alloc`、`rt_session_nonfinite_output_path_no_alloc` を含む。失敗行なし |
| `mise exec -- prek run --all-files` | 0 | Pass |

## 検証分類

| 分類 | 状態 | 理由 |
| --- | --- | --- |
| Runtime Verification | Pass | geometry mismatch 4 oracle、reuse、RT fallback observability、republish accounting、Session 非回帰、RT no-alloc を正規 mise task で実行した。保証種別は Example Tested で、全入力空間の証明ではない |
| Formal Verification | NotApplicable | 本 slice は新しい proof/model checking を要求されず、compile-time defined rejection と境界入力の実走検証を対象とする |
| Windows OS-L1 | Pass | 上表の正規 package test、workspace `mise run test-rt`、prek が Pass |
| macOS/Linux OS-L1 | Required / NotRun | この worker は Windows/MSYS2 環境のみ。Full CI (`ci.yml`) には ubuntu/macOS lanes があるが、PR/push trigger を持たず、この対象 SHA の run evidence は未採取 |
| GUI-L2 / EXT-L3 | NotApplicable | GUI、OS device、plugin ABI、外部接続の変更ではない |
| Synvelis/AudioLens consumer adoption | Scope 外 / NotRun | 製品意味接続は各製品リポジトリの責務。ruviform 側では typed consumer graph embedding tests と ADR で mechanism/ownership を示した |

## 残る Required / NotRun

- macOS/Linux OS-L1 と merge 後 main SHA の統合検証。
- 対象 SHA に対する手動 Full CI / Daily Full CI evidence。
- Synvelis/AudioLens での製品意味写像の接続検証。
