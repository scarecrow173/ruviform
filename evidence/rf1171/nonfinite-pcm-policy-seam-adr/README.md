# rf1171 non-finite PCM policy seam ADR evidence

## 範囲と判定

この evidence は、Issue #1171 の design-only slice として作成した `docs/adr/issue-1171-nonfinite-pcm-policy-seam.md` と、`docs/designs/issue-1171-pcm-transfer-precision-oracle.md` の最小更新を記録する。production/test コード、crate manifest、CI/workflow、docs index、consumer repository は変更していない。

総合判定は **Review quality evidence: Pass**、Runtime Verification は **NotApplicable**、Formal Verification は **NotApplicable** とする。Markdown/front matter/relative-link 検査、prek、`git diff --check`、lease-only diff は文書品質の確認であり、Runtime/Formal Verification Pass ではない。

## 入力資料

| 入力 | 利用目的 |
| --- | --- |
| Issue #1171 `https://github.com/scarecrow173/ruviform/issues/1171` | 受入条件、非有限値処理の接点、consumer 検証要求の確認 |
| PR #1194 `https://github.com/scarecrow173/ruviform/pull/1194` / merge commit `8ed7cd7d` | io-wav round-trip への独立 PCM oracle 接続済みであることの確認 |
| 起稿時点の `origin/main` `46d2d1a6` | 本 slice の基点。`8ed7cd7d` を含むことを確認 |
| `AGENTS.md` / `POLICIES.md` / `mise.toml` / `.pre-commit-config.yaml` | 作業契約、Required/NotRun 規範、文書-only slice の検証入口の確認 |
| `docs/designs/issue-1171-pcm-transfer-precision-oracle.md` | 既存 oracle 契約、io-wav deterministic conversion policy、policy seam 未決定状態の確認と最小更新 |
| `evidence/rf1171/pcm-transfer-precision-oracle/README.md` | 既存 oracle の Pass/NotRun 境界、consumer 証拠へ転用しない規範の確認 |
| `crates/ruviform-audio-core/README.md`、`crates/ruviform-dsp/README.md`、`crates/ruviform-audio/README.md` | 配置選択肢の責務境界と非責務の確認 |
| `docs/designs/ruviform-architecture-design-baseline.md` | 依存方向、planar f32 canonical、RT/オフライン分離の確認 |
| `docs/adr/realtime-contract-and-verification-policy.md` | RT callback での allocation/lock wait/I/O/文字列整形禁止、API 単位保証の確認 |
| `docs/adr/rt-foundation-primitives-implementation.md` | `ruviform-rt`、bounded/non-blocking な RT handoff、`Processor`/`RtProcessor` 分離の確認 |
| `docs/adr/audio-engine-snapshot-swap.md` | 非 RT prepare + snapshot swap、RT 側の前計画継続可能性の確認 |
| `docs/adr/denormal-mitigation-policy.md` | engine-layer node としての opt-in mitigation の類似点と、NaN/Inf policy へ直接適用できない境界の確認 |
| `docs/adr/issue-191-pcm-wav-output-backend-ruviform-io-wav-crate-mediasink-port-staged-pub.md` | io-wav deterministic float→integer policy が固定 encoder policy であることの確認 |
| `docs/adr/media-observation-non-destructive-pcm.md` | 非破壊 PCM 観測と native f64 frame の既存方向の確認 |
| `crates/ruviform-io-wav/src/convert.rs` 周辺（read-only） | NaN→零振幅、±Inf/out-of-range→full scale、F32 wire verbatim の現行固定 policy の確認 |
| `crates/ruviform-observability/README.md` と `rt_bridge` 周辺（read-only） | bounded counter/record、RT 外 drain、drop 観測の既存機構の確認 |
| AudioLens `crates/al-media/tests/pcm_nan_classification.rs`（read-only） | WAV/MP4 float32 分類と f64→f32 narrowing の独立 bit-level テストの確認 |
| AudioLens `evidence/al274-nan-classification-integration/`、`evidence/al274-wav-pcm-conversion-proof/`、`evidence/al274-mp4-pcm-float-conversion-proof/`（read-only） | consumer 側 representation/contract 証拠の確認。製品 policy 接続済みとは読まない |
| Synvelis `evidence/sv101/pc-c4-l1-rt-contract.md`、`evidence/sv101/pc-c4-l1-control-wire.md`、`evidence/sv127/rt-allocation-boundary/`（read-only） | RT measured window、production composition、allocation/non-blocking 契約、外部 gate が残る境界の確認 |

## 作成物

| ファイル | 内容 |
| --- | --- |
| `docs/adr/issue-1171-nonfinite-pcm-policy-seam.md` | 配置選択肢、比較、layered composition の推奨（owner decision pending）、policy 語彙の事後条件、consumer ownership matrix、RT 制約、migration implications、open questions、verification 分類 |
| `docs/designs/issue-1171-pcm-transfer-precision-oracle.md` | ADR へのリンクと、配置分析は ADR へ記録済みだが owner decision・implementation・代表検証・consumer 接続は Required/NotRun であることの最小更新 |
| `evidence/rf1171/nonfinite-pcm-policy-seam-adr/README.md` | 本 evidence |

`docs/specs/issue-1171-pcm-transfer-precision-oracle.md` と `docs/test-specs/issue-1171-pcm-transfer-precision-oracle.md` は作成しなかった。理由は、本 slice が owner decision 用の配置 ADRであり、実装対象の公開 API・受入 test case がまだ確定しないため、spec/test-spec を作ると ADR と同じ内容を複製する filler になるためである。ADR には policy 語彙、配置選択肢、RT 制約、consumer ownership、migration implications、open questions を自己完結して記録し、design doc には既存 oracle の状態と ADR へのリンクを残した。lease を埋めるためだけの文書は作らなかった。

## Review quality checklist

| 項目 | 状態 | 根拠 |
| --- | --- | --- |
| 必須選択肢（audio-core、dsp、consumer/playback owner）の網羅 | Pass | ADR `Considered options` と `Comparison` に Option A/B/C を記載し、Option D layered composition を追加 |
| 同一基準での比較 | Pass | 責務境界、依存方向、API 表面、観測可能性、検証負荷、移行コストの 6 列で比較 |
| RT 制約 | Pass | allocation/lock wait/I/O/文字列整形禁止、frames×channels 有界、事前確保、state 更新前 reject、RT 外 oracle/diagnostics、frame/position 条件を ADR `RT constraints` に記載 |
| consumer ownership matrix | Pass | AudioLens、Synvelis、`ruviform-audio`/`ruviform-dsp` の行を分け、consumer の製品意味と Ruviform の共通語彙/機構/oracle を分離 |
| migration implications | Pass | io-wav fixed policy、`ruviform-audio-test`、additive API、依存方向、段階移行、rollback/不採用を ADR `Migration implications` に記載 |
| recommendation/open questions の分離 | Pass | Option D を推奨しつつ owner decision pending と明示し、owner 判断点を `Open questions` に分離 |
| Issue 受入条件との整合 | Pass | 方針の指定場所、事後条件、RT 制約を設計入力として整理。代表検証と consumer 検証は Required/NotRun のまま |
| Required/NotRun の正直さ | Pass | 実装、consumer 接続、3OS CI、merge 後 main SHA 検証を Pass と書いていない |
| io-wav deterministic policy との区別 | Pass | caller-selectable seam ではなく backend-local fixed policy であることを ADR/design の両方に記載 |
| close keyword 不在 | Pass | PR 本文、commit message、Issue コメント、本文で Issue を自動終了させる keyword を使わないことを確認 |
| lease-only diff | Pass | `git diff --name-only` の出力は lease 内 3 ファイルだけ。未追跡ファイルを diff に含めるため `git add -N` を使い、`git status --short` でも lease 外の変更がないことを確認 |
| front matter / 相対リンク | Pass | 補助 Markdown 検査で `markdown_errors=0 files=3` |
| independent review | NotRun | 本 slice では追加 reviewer を dispatch しなかった。owner review が必要な design-only 入力であり、worker self-review と機械検査に留める |

## 実行コマンド

| コマンド | OS | exit code | 結果 |
| --- | --- | --- | --- |
| `mise exec -- prek run --files docs/adr/issue-1171-nonfinite-pcm-policy-seam.md docs/designs/issue-1171-pcm-transfer-precision-oracle.md evidence/rf1171/nonfinite-pcm-policy-seam-adr/README.md` | Windows 11 / MSYS2 bash | 0 | trailing whitespace、end-of-file、mixed line ending、BOM、private key 等の prek hook が Passed。YAML/TOML/actionlint は対象ファイルなしで Skipped |
| `mise exec -- uv run --no-project --with markdown-it-py --with pyyaml python -`（front matter と相対リンク検査） | Windows 11 / MSYS2 bash | 0 | `markdown_errors=0 files=3` |
| `git diff --check` | Windows 11 / MSYS2 bash | 0 | whitespace error なし。未追跡ファイルを含めるため `git add -N` 後にも再実行し exit 0 |
| `git diff --name-only` | Windows 11 / MSYS2 bash | 0 | `docs/adr/issue-1171-nonfinite-pcm-policy-seam.md`、`docs/designs/issue-1171-pcm-transfer-precision-oracle.md`、`evidence/rf1171/nonfinite-pcm-policy-seam-adr/README.md` のみ。lease 外ファイルなし |
| `rg -n -i '\\b(close\|closes\|closed\|fix\|fixes\|fixed\|resolve\|resolves\|resolved)\\s+#1171\\b' <対象3ファイル>` | Windows 11 / MSYS2 bash | 1 | GitHub の自動終了 keyword に一致する記述なし。ripgrep は一致なしで exit 1 を返す |
| `mise run check/lint/test` | Windows 11 / MSYS2 bash | NotApplicable | Rust crate、crate manifest、production/test コードを変更していないため。文書-only slice の補助コマンドを Runtime Verification Pass に昇格しない |

## 検証分類

| 分類 | 状態 | 理由 |
| --- | --- | --- |
| Runtime Verification | NotApplicable | design-only で runtime change がなく、実行対象となる production/test 実装を変更していない |
| Formal Verification | NotApplicable | proof/model を追加していない |
| Review quality evidence | Pass | checklist は独立レビュー以外 Pass。prek exit 0、Markdown/front matter/relative-link 検査 exit 0、`git diff --check` exit 0、lease-only diff を確認 |
| Independent review | NotRun | reviewer dispatch なし。理由は checklist に記載 |
| 3OS CI / branch CI / Daily CI | NotRun | 文書-only slice で CI を起動していない。ローカル検証は統合検証ではない |
| merge 後 main SHA の統合検証 | Required / NotRun | merge 後対象 SHA の CI 証跡が必要。Coordinator が確認する |

## 残る Required / NotRun

- policy 値型、pure helper、DSP stage integration、RT playback seam、device output seam の実装。
- DSP NaN propagation/rejection、AudioLens NaN-as-missing、Synvelis device-boundary zero substitution の代表ケース実装検証。
- AudioLens/Synvelis consumer 接続、pin 更新、製品側 oracle 接続、実 device/plugin/GUI を含む consumer 側検証。
- owner decision と、policy 型所有クレート、RT playback seam owner、consumer 接続検証 owner、代表ケース実装 slice の確定。
- 3OS CI と merge 後 main SHA に対する統合検証。
- docs index の同期。本 slice では編集せず、Coordinator が統合時に整備する。
