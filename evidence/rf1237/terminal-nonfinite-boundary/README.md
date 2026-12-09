# rf1237 terminal non-finite boundary evidence

## 範囲と判定

この evidence は、Issue #1237 の実装として、`ruviform-audio::Session` 専用だった terminal non-finite output seam を reusable boundary/processor として抽出し、`Session` がそれを compose する構成の検証を記録する。基点は `origin/main` 系 branch `scarecrow173/rf1237-terminal-boundary` で、環境は Windows x86_64 / MSYS2 bash / `x86_64-pc-windows-msvc` である。

総合判定は **Runtime Verification: Pass（Example Tested、固定 fixture と independent oracle）**、**Formal Verification: NotApplicable** とする。Windows OS-L1 の対象 package 検証と workspace `rt_` filter は Pass。macOS/Linux OS-L1 は Required / NotRun、Synvelis/AudioLens の製品意味接続は Scope 外 / NotRun である。

## 実装対象

| 層 | 実装 | 保証する性質 |
| --- | --- | --- |
| `ruviform-audio` | `nonfinite_output` モジュール: `TerminalNonFiniteConfig`、`TerminalNonFiniteError`（`#[non_exhaustive]`）、`TerminalNonFiniteStats`、`TerminalNonFiniteBoundary`、`TerminalNonFiniteOutput`、`TerminalNonFiniteProcessor`、`DEFAULT_NONFINITE_NOTIFICATION_CAPACITY` | scan/apply、prepare-time scratch、positive-zero block reject、finite replacement、atomic counter、fixed-size `NonFiniteBlockReport` bounded handoff、drop counter、output frame accounting を upstream API として公開する。RT process/render 経路は allocation/locking/I/O なし |
| `ruviform-audio` | `TerminalNonFiniteBoundary::prepare_output_branch` / `prepare_processor_branch` | 非 RT reconfiguration（republish）で successive generations が stream-scoped cumulative counter と output frame cursor を共有し、ring は generation-local のまま consumer が `first_frame` で merge できる。独立した terminal stream には fresh prepare を使う |
| `ruviform-audio` | `Session` の compose 化 | `Session::open_with_non_finite_policy` の公開契約（`SessionNonFiniteConfig`、`SessionNonFiniteStats`、`drain_non_finite_events`、`non_finite_stats`、error variant）は不変。内部は `TerminalNonFiniteBoundary` を compose し、error は `InvalidNonFiniteReplacement` / `InvalidNotificationCapacity` へ写像する |
| `ruviform-audio` tests | `tests/terminal_nonfinite.rs` | consumer graph 埋め込み evidence、非 RT republish を通した reconfigure、RT no-alloc の oracle test |

## 固定した契約

- Reject policy で positive-zero（`-0.0` を含む IEEE zero でない NaN/±inf）を検出した block は全体を silence にし、frame count/position は advance しないまま維持される。
- Replace policy は non-finite sample だけを replacement で置き換え、finite sample は bit 不変で通す。
- Propagate policy は sample を変更せず accounting だけ行う。
- ring が full のとき新しい report は drop され、drop counter が増える。consumer 側の drain は RT をブロックしない。
- output frame accounting は実際に処理した output frame を累積し、branch prepare した後続 generation は cursor と cumulative counter を引き継ぐ。
- frames×channels の geometry 上限を超える入力は prepare 時に `InvalidGeometry` で拒否する。

## 正規検証結果

いずれも `mise run` タスクで実行した。抜粋した実行ログは [verification-log.txt](verification-log.txt) に記録し、対象コードはこの evidence と同じ branch の実装である。

| コマンド | Exit | 結果 |
| --- | --- | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio` | 0 | Pass |
| `mise run lint ruviform-audio` | 0 | Pass |
| `mise run test ruviform-audio` | 0 | Pass。unit 28 件（replace/propagate/reject、ring drop、config validation、frame accounting、branch の counter/cursor 共有、RT no-alloc を含む）、integration `terminal_nonfinite` 3 件（consumer graph 埋め込み、republish reconfigure、RT no-alloc）、doc-test 3 件を含む全 suite 成功 |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass。全 suite 成功 |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass。全 suite 成功 |
| `mise run check ruviform-plugin-host` | 0 | Pass |
| `mise run lint ruviform-plugin-host` | 0 | Pass |
| `mise run test ruviform-plugin-host` | 0 | Pass。全 suite 成功 |
| `mise run check ruviform-plugin-test-clap` | 0 | Pass |
| `mise run lint ruviform-plugin-test-clap` | 0 | Pass |
| `mise run test ruviform-plugin-test-clap` | 0 | Pass。全 suite 成功 |
| `mise run check ruviform-plugin-test-vst3` | 0 | Pass |
| `mise run lint ruviform-plugin-test-vst3` | 0 | Pass |
| `mise run test ruviform-plugin-test-vst3` | 0 | Pass。全 suite 成功 |
| `mise run test-rt` | 0 | Pass。workspace 全体で `rt_` 名称 filter の RT contract test 成功。`rt_terminal_nonfinite_output_no_alloc`、`rt_terminal_nonfinite_processor_no_alloc`、`rt_session_nonfinite_output_path_no_alloc` を含む |

## 検証分類

| 分類 | 状態 | 理由 |
| --- | --- | --- |
| Runtime Verification | Pass | replace/propagate/reject の oracle、ring full/drop、reject 時 frame count/position 維持、consumer graph 埋め込み、RT no-alloc contract test を正規 mise task で実行した。保証種別は Example Tested で、全入力空間の証明ではない |
| Formal Verification | NotApplicable | 本 slice は新しい proof/model checking を要求されず、代表 oracle と境界入力の実走検証を対象とする |
| Windows OS-L1 | Pass | 上表の正規 package test と workspace `mise run test-rt` が Pass |
| macOS/Linux OS-L1 | Required / NotRun | この worker は Windows/MSYS2 環境のみで、3OS CI はローカルで再現できない |
| GUI-L2 / EXT-L3 | NotApplicable | GUI、OS device、plugin ABI、外部接続の変更ではない |
| Synvelis/AudioLens consumer adoption | Scope 外 / NotRun | 製品意味接続は各製品リポジトリの責務。ruviform 側では upstream API と consumer graph 埋め込み例（`tests/terminal_nonfinite.rs`）で mechanism を示した |

## 残る Required / NotRun

- macOS/Linux OS-L1 と merge 後 main SHA の統合検証。
- Synvelis/AudioLens での製品意味写像の接続検証。
