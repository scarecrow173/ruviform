# rf1171 non-finite PCM policy seam implementation evidence

## 範囲と判定

この evidence は、Issue #1171 の Ruviform 側 slice として実装した non-finite PCM policy seam、RT-safe bounded notification、terminal device-output seam、代表独立 oracle、owner decision の検証を記録する。基点は `origin/main` `627b2929406210d21d3c0100b5377cf939f08130` で、環境は Windows x86_64 / MSYS2 bash / `x86_64-pc-windows-msvc` である。

総合判定は **Runtime Verification: Pass（Example Tested、固定 witness と deterministic scripted backend）**、**Formal Verification: NotApplicable** とする。OS-L1 の Windows ローカル package/RT 検証は Pass。macOS/Linux を含む 3OS OS-L1 CI と、実 OS endpoint・consumer 製品を使う EXT-L3 は Required / NotRun である。

## 実装対象

| 層 | 実装 | 保証する性質 |
| --- | --- | --- |
| `ruviform-audio-core` | `NonFinitePolicy::{Propagate,Reject,Replace}`、`NonFiniteOutcome::{Propagated,Rejected,Replaced}`、sample location/report の値型 | policy と観測値の共通語彙。走査・適用処理は持たない。`NonFinitePolicy` は `#[non_exhaustive]` で将来拡張を未知 policy として安全に失敗させる |
| `ruviform-dsp` | `scan_planar_f32/f64`、`apply_policy_planar_f32/f64`、`NonFiniteStageBoundary` | planar channel-major storage を logical frame-major position で有界走査する。Propagate は入力を通し、Reject は状態更新前に失敗し、Replace は finite replacement だけをコピー済み scratch へ代入する。`inspect` は allocation/lock wait/I/O/formatting を行わない |
| `ruviform-audio` | `SessionNonFiniteConfig`、`Session::open_with_non_finite_policy`、terminal output seam、atomic cumulative counters、fixed-size bounded event ring | graph 実行後の planar output を frames×channels 回だけ走査する。Propagate は sample を変更せず、Replace は非有限 sample だけを replacement に置換し、Reject/未知 policy は block 全体を正のゼロへ置く。frame count は保存し、session 内部の出力位置を進める。ring full の event drop は count する |
| `ruviform-audio-test` | scalar FIR oracle、device-output oracle、`tests/nonfinite_policy.rs` | production helper と独立した oracle で DSP propagation/rejection/replacement と deterministic playback device boundary を照合する |
| `ruviform-io-wav` | 既存 deterministic conversion policy の非回帰 | 無変換転送、f32↔f64 precision、integer wire conversion oracle は変更しない |

`Session` の terminal `Reject` は、すでに実行済みの graph node の内部 DSP state を巻き戻せない。履歴保護が必要な場合は、`ruviform-dsp::NonFiniteStageBoundary` を stateful DSP の前に置く layered composition が owner decision である。terminal seam の Reject は device へ非有限値を出さない output sanitation/accounting であり、DSP state protection の代用ではない。

## 代表 oracle の照合

| case | 独立 oracle | 結果 |
| --- | --- | --- |
| DSP NaN propagation | `dsp_nan_propagates_and_history_affects_next_block_matching_oracle` | Pass。NaN が FIR 履歴へ入り、次ブロック出力が scalar oracle と一致する |
| DSP 複数 ±Inf block rejection | `dsp_infinities_reject_block_and_preserve_fir_history_matching_oracle` | Pass。複数 ±Inf の block は拒否され、履歴が更新されず、次ブロックが fresh filter oracle と一致する |
| DSP replacement | `dsp_replace_uses_finite_substitute_for_output_and_history_matching_oracle` | Pass。有限 replacement が出力と後続 FIR 履歴の両方へ効き、scalar oracle と一致する |
| device boundary zero substitution | `device_boundary_zero_replace_matches_oracle_frames_position_and_notifications` | Pass。NaN/±Inf は正のゼロ、隣接 finite sample は保持、frame count/position は保存され、atomic counter と bounded event report が oracle と一致する |

## 正規検証結果

いずれも `mise run` タスクで実行した。直接 cargo 出力は証拠に使っていない。

| コマンド | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt` | 0 | Pass |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-core` | 0 | Pass |
| `mise run lint ruviform-audio-core` | 0 | Pass |
| `mise run test ruviform-audio-core` | 0 | Pass。unit 69 件、doc-test 37 件、compile-fail 2 件 |
| `mise run check ruviform-dsp` | 0 | Pass |
| `mise run lint ruviform-dsp` | 0 | Pass |
| `mise run test ruviform-dsp` | 0 | Pass。unit 18 件。nonfinite boundary の propagate/reject/replace、frame-major scan position、RT no-alloc を含む |
| `mise run check ruviform-audio` | 0 | Pass |
| `mise run lint ruviform-audio` | 0 | Pass |
| `mise run test ruviform-audio` | 0 | Pass。unit 22 件と全 integration test 成功。session policy、bounded ring/drop count、terminal RT no-alloc を含む |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass。scope 外の vendored CPAL から既存 dead-code 警告 2 件が出た |
| `mise run test ruviform-audio-test` | 0 | Pass。`tests/nonfinite_policy.rs` の代表 4 件を含む全件成功。manual EXT-L3 lane の既存 ignore は対象外 |
| `mise run test-rt` | 0 | Pass。workspace 全体で `rt_` 名称 filter の RT contract test 成功。`rt_session_nonfinite_output_path_no_alloc` と `rt_boundary_inspect_does_not_allocate` を含む |
| `mise run check ruviform-io-wav` | 0 | Pass |
| `mise run lint ruviform-io-wav` | 0 | Pass |
| `mise run test ruviform-io-wav` | 0 | Pass。unit 7 件、contract 19 件、formal-wav 11 件、roundtrip 14 件、doc-test 3 件 |

`ruviform-io-wav` は source を変更していないが、`ruviform-audio-test` oracle の direct downstream として非回帰を確認した。`mise run lint ruviform-audio-test` と io-wav の依存 build で vendored CPAL の既存 dead-code warning 2 件が出るが、対象外で failure ではない。

## 検証分類

| 分類 | 状態 | 理由 |
| --- | --- | --- |
| Runtime Verification | Pass | 固定 witness、deterministic scripted backend、scalar independent oracle、RT no-alloc contract test を正規 mise task で実行した。保証種別は Example Tested で、全入力空間の証明ではない |
| Formal Verification | NotApplicable | 本 slice は proof/model checking を対象にせず、issue は代表ケースの独立 oracle を要求する。Kani/proptest/model checking の欠落を Failed や未実施の Required とは記録しない |
| Windows OS-L1 | Pass | 上表の正規 package test と workspace `mise run test-rt` が Pass |
| macOS/Linux OS-L1 | Required / NotRun | この worker は Windows/MSYS2 環境のみで、3OS CI は push-triggered branch workflow ではなくローカルで再現できない。人手確認手順は下記 |
| EXT-L3 | Required / NotRun | 実 OS endpoint、provisioned virtual endpoint、AudioLens/Synvelis 実 consumer 接続はこの worktree の対象外かつ Windows worker に provisioned lane がない。人手確認手順は下記 |
| consumer adoption | Required / NotRun | AudioLens missingness/Validity/Provenance と Synvelis product state transition は `audio-lens#388`・`synvelis#928` の責務。Ruviform Pass を consumer Pass に転用しない |

## OS-L1 / EXT-L3 の人手確認手順

1. macOS/Linux OS-L1: この PR head SHA を checkout し、それぞれの OS で `mise run setup`、`mise run fmt-check`、`mise run check/lint/test ruviform-audio-core`、`mise run check/lint/test ruviform-dsp`、`mise run check/lint/test ruviform-audio`、`mise run check/lint/test ruviform-audio-test`、`mise run test-rt` を実行する。run の checkout SHA が PR head と一致することを記録する。
2. Windows EXT-L3 endpoint: provisioned virtual render endpoint を用意し、既存 manual lane `cpal_wasapi_scheduling_probe` / `native_wasapi_scheduling_probe` を opt-in で実行する。これらは scheduling/timestamp lane であり、non-finite policy の Pass へ直接転用しない。
3. consumer EXT-L3: AudioLens/Synvelis が Ruviform pin を更新し、それぞれの実機/実 DAW 連携 lane と製品 oracle で missingness、Validity/Provenance、product state transition、device output 表示を検証する。本 evidence はその代替にしない。

## 残る Required / NotRun

- AudioLens/Synvelis consumer adoption と製品意味の検証。
- 3OS OS-L1 CI と merge 後 main SHA の統合検証。
- offline analysis の missingness、Validity/Provenance mapping。Ruviform realtime frame-output 語彙には `missing` を追加しなかった。
- NaN と ±Inf を別 policy へ分ける語彙拡張。現行 slice は `NonFinitePolicy` を non-exhaustive にして将来拡張を安全に失敗させるが、別語彙そのものは提供しない。
