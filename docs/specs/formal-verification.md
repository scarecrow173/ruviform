---
id: "SPEC-rf806frmlvrf0slice1"
type: "spec"
status: "approved"
title: "Ruviform Formal Verification Specification — Wire Codec / Archive / Structured Documents / PCM WAV"
created: "2026-11-20"
updated: "2026-11-29"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1017"
  changes:
    added: []
    modified:
      - type: "doc"
        path: "docs/specs/formal-verification.md"
      - type: "file"
        path: ".agents/skills/verify-ruviform/SKILL.md"
      - type: "dir"
        path: "evidence/rf1017/"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "POLICIES.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - ".agents/skills/verify-ruviform/SKILL.md"
    - "evidence/rf1015/property-ledger.md"
    - "evidence/rf1015/runs.jsonl"
    - "evidence/rf806/verification.md"
    - "evidence/rf1017/property-evidence-map.md"
    - "evidence/rf1017/rf1015-policy-consistency-review.md"
    - "evidence/rf1017/document-migration-rationale.md"
  refines: []
  refined-by: []
  derives-from:
    - "https://github.com/scarecrow173/ruviform/issues/806"
    - "https://github.com/scarecrow173/ruviform/issues/1015"
  derived-by: []
---

# Ruviform Formal Verification Specification — Wire Codec / Archive / Structured Documents / PCM WAV

## 1. Purpose and Scope

本文書は、Ruviform が現在保持する Wire Codec（IPC / UI Transport）、Archive（TAR/ZIP）、Structured Documents（JSON/YAML/TOML/CSV/XML）、PCM WAV Backend の検証仕様である。対象ごとに Property、必要保証、検証境界、取得済みの保証、未証明領域、予算、証跡を追跡できるようにする。

方法論の正本は [POLICIES.md](../../POLICIES.md) §6 である。Property First、Risk Driven、Assurance Driven、Tool Fit、健全性、証跡、同期の共通規則はここへ複製しない。要求状態、verdict、保証種別、対象、同期状態、失敗原因の共通語彙も POLICIES.md §6.5 を正本とし、本書では各 Property に対する適用結果だけを記録する。

本書は製品契約そのものを所有しない。製品契約は各製品仕様、rustdoc、公開 API、実装の振る舞いを正本とする。本書の役割は、それらの契約に対してどの性質を、どの強さで、どの境界で検証するかを示すことである。過去の実行履歴は [evidence/rf806/](../../evidence/rf806/) と [evidence/rf1015/](../../evidence/rf1015/) が正本であり、本書へ実行ログや slice 叙述を蓄積しない。

適用基準は main `d3565506eb0ff3bfbea7afefcc749497bda6e746` と、close 済みの `scarecrow173/ruviform#1015` の最終成果である。本書への rf#1017 の再構成では proof、Property Test、製品実装、mise lane を再実行または変更していない。再検証していない結果の verified Sync Commit は更新しない。

## 2. Verification Targets

| 対象 | 製品契約の参照 | 検証対象の実装 | 選定理由と主なリスク |
| --- | --- | --- | --- |
| Wire Codec（IPC / UI Transport） | [issue-257 Driver-neutral UI contract](./issue-257-driver-neutral-ui-contract.md)、`crates/ruviform-ui/src/ipc.rs` と `crates/ruviform-ui-test/src/transport.rs` の rustdoc | `parse_intent`、`valid_op`、`Event::to_json`、`read_frame`、`write_frame` | 誤受理は未認可 op の実行、誤分類は UI 制御不能、frame 境界の喪失は制御 channel の破壊につながる |
| Archive（TAR/ZIP） | [issue-286 ZIP/TAR Archive](./issue-286-io-04-zip-tar-archive.md)、[issue-302 ZIP](./issue-302-io-archive-zip.md)、[issue-303 TAR](./issue-303-io-archive-tar.md) | `crates/ruviform-io-archive/src/tar/`、`src/zip/`、`src/limits.rs`、entry/receipt | 宣言サイズ・metadata・展開量の誤判定は資源枯渇、path/link 制御の誤りは安全性、CRC/size 不整合はデータ破壊の見逃しにつながる |
| Structured Documents（JSON/YAML/TOML/CSV/XML） | [issue-284 Structured Formats](./issue-284-io-02-structured-formats-serde-boundary.md)、[issue-297 JSON/YAML/TOML](./issue-297-io-structured-json-yaml-toml.md)、[issue-298 CSV](./issue-298-io-structured-csv.md)、[issue-299 XML](./issue-299-io-structured-xml.md) | `crates/ruviform-io-structured/src/input.rs`、各 format reader、CSV/XML streaming reader | 過大入力・深さ・alias・event flood はメモリと時間を消費し、cursor ずれや error kind の不安定さは consumer の回復処理を壊す |
| PCM WAV Backend | [issue-191 PCM WAV output backend](./issue-191-pcm-wav-output-backend.md)、`crates/ruviform-io-wav/src/` の rustdoc | `Wire::new` / `wav_capabilities`、header/fmt serialization、`write_sample`、encoder、muxer finalize / `WavReceipt` | 誤った declaration・sample 変換・backpatchは再生不能ファイルや silently wrong audio を生み、consumer export の互換性を壊す |

## 3. Property Catalog

各 Property の詳細な risk、Subject、入力/状態領域、依存、仮定、Bound、抽象化、除外、補完検証、失敗原因、実測コストは [evidence/rf1015/property-ledger.md](../../evidence/rf1015/property-ledger.md) §3 を正本とする。本節の表は現行仕様としての索引であり、ledger と矛盾する場合は両者を確認して同期する。`pt:` は Property Test、`kp:` は Kani proof、`test:` は deterministic regression または接続回帰を示す。

### 3.1 Wire Codec / IPC / UI Transport

| Property | 必要保証と現在の取得保証 | verdict / requirement / sync | 予算・選択再実行 |
| --- | --- | --- | --- |
| `W-IPC-ENVELOPE` intent envelope parse and size gate | size cap と post-parse envelope field gate を implementation の allocation-free decision core に対して Bounded Exhaustive。serde_json parser、任意 malformed input、payload identity、ErrorBody message、shell-core 接続は Kani 外で proptest/deterministic regression が補う | proptest `Pass`、Kani `Pass`（10/10 harness、Unwinding Assertions 有効）/ `Required` / `synced` | 10 CPU-min / 2 GiB。`mise run test-formal-kani w-ipc-envelope` |
| `W-IPC-OP` op grammar | totalness と受理/拒否 exactness を有限 byte 窓で Bounded Exhaustive。`MAX_OP_LEN` boundary は concrete matrix、大域境界は Property Tested。17..126 byte interior、129 byte 超任意長、arbitrary Unicode、`&str` wrapper 接続は proptest に残る | proptest `Pass`、Kani `Pass`（4/4 harness）/ `Required` / `synced` | 5 CPU-min / 1 GiB。`mise run test-formal-kani w-ipc-op` |
| `W-IPC-SERDE` typed Intent/Event serialization | versioned envelope、kind/field 保存、round-trip を Property Tested。代表 variant の Bounded Exhaustive は将来候補で、現行は `result_ok(Null)` harness が verdict を返せていない | proptest `Pass`、Kani `NotRun/Resource Limit` / `Deferred` / `design_only` | 将来候補の設計予算は 8 CPU-min / 2 GiB。実施時は pure tag/kind decision core に限定し、JSON payload は proptest に残す |
| `W-FRM-CODEC` frame write/read roundtrip and write cap | length-prefix/write-cap decision subboundary で accept/reject、accepted length、u32le prefix、decode、roundtripを Bounded Exhaustive。body byte transport、UTF-8 validation、EOF/truncation、drain、実 transport は Kani 外 | proptest `Pass`、Kani `Pass`（3/3 harness）/ `Required` / `synced` | 5 CPU-min / 1 GiB。`mise run test-formal-kani w-frm-codec` |
| `W-FRM-READCLASS` frame read classification and EOF/UTF-8 errors | `Frame/Eof/TooLarge/UnexpectedEof/InvalidData` の一意分類を production pure decision core で Bounded Exhaustive。partial length prefix 1〜3 byte は `UnexpectedEof`。UTF-8 validation 本体、body transport、drain、実 transport は Kani 外 | proptest `Pass`、Kani `Pass`（2/2 harness）/ `Required` / `synced` | 12 CPU-min / 3 GiB。`mise run test-formal-kani w-frm-readclass` |
| `W-FRM-OVERSIZE` oversized declared frame drain and stream alignment | over-cap 宣言で `TooLarge`、宣言本文 drain、次 frame 整列を保つこと。現行必要保証は Property Tested で足り、独立 proof は Deferred | proptest `Pass`、Kani `NotRun/Resource Limit` / `Deferred` / `design_only` | 将来候補の設計予算は 8 CPU-min / 2 GiB。proof を作る場合は drain 必要量計算へ限定し、実 byte 転送は integration test に残す |

### 3.2 Archive reader

| Property | 必要保証と現在の取得保証 | verdict / requirement / sync | 予算・選択再実行 |
| --- | --- | --- | --- |
| `ARC-ERR-STABLE` arbitrary input panic-free stable error classification | 任意入力で panic せず `ArchiveErrorKind` が安定集合に留まることを Property Tested。任意 stream の exhaustive proof は不要 | proptest `Pass` / `Required` / `synced` | `mise run test-formal` の archive suite。追加 Kani は `NotApplicable` |
| `ARC-TAR-STRUCT` TAR typeflag / extension folding | typeflag byte を production decision core で全 256 値 exactness。PAX/GNU folding、parser-core 接続、任意 malformed stream は regression/proptest が補う | proptest/regression `Pass`、Kani `Pass`（1/1 harness）/ `Required` / `synced` | 5 CPU-min / 1 GiB。`mise run test-formal-kani arc-tar-struct` |
| `ARC-IDX-LIMIT` archive entry count / metadata/index gates | ZIP index count/size、TAR 拡張 payload の確保前判定、TAR 固定 metadata block 計上を production decision core で Bounded Exhaustive。複数 entry、parser、EOCD/CD、PAX/GNU folding、ZIP64、decompression、CRC、overlap audit は除外 | proptest・接続回帰・3 selective Kani が `Pass` / `Required` / `synced` | 各 5 CPU-min / 1 GiB。`arc-idx-limit`、`arc-tar-metadata-budget`、`arc-tar-block-budget` |
| `ARC-PATH-LIMIT` path/name/link limits | `max_path_bytes` などの allocation前 gate を Property Tested。boundary density は mutation で監査する | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 Kani は `Deferred` |
| `ARC-PAYLOAD-LIMIT` declared/entry/total uncompressed budgets | TAR declared size、ZIP declared entry-size、ZIP output cap、ZIP/TAR measured total、TAR entry progress の production decision core を Bounded Exhaustive。streaming composition 全体、shell-core 接続、parser、decompression、CRC は Kani 外 | proptest `Pass`、6 selective Kani `Pass` / `Required` / `synced` | 各 5 CPU-min / 1 GiB。`arc-payload-limit`、`arc-zip-entry-size`、`arc-zip-output-cap`、`arc-zip-measured-total`、`arc-tar-measured-total`、`arc-tar-entry-progress` |
| `ARC-TAR-STATE` TAR pending recovery / completion receipt | pending 中の `InvalidState`、discard 後回復、receipt 不変条件を Property Tested。上位状態機械の model checking は未実施 | proptest `Pass` / state proof は `Deferred` / proptest は `synced` | 現行 `mise run test-formal`。状態機械が複雑化した場合だけ TLA+ 等を個別評価する |
| `ARC-TAR-ROUNDTRIP` TAR writer/reader roundtrip | writer 生成 archive の name/kind/declared size/payload 構造を integration-oriented proptest で検証。TAR payload 完全性は別軸で `NotPresent` と区別する | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 proof は `NotApplicable` |
| `ARC-ZIP-ROUNDTRIP` ZIP writer/reader verification roundtrip | writer 生成 archive の name/payload/CRC/`verify_all` 一致を integration-oriented proptest で検証 | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 proof は `NotApplicable` |

### 3.3 Structured Documents

| Property | 必要保証と現在の取得保証 | verdict / requirement / sync | 予算・選択再実行 |
| --- | --- | --- | --- |
| `SD-BYTE-BUDGET` shared `InputLimits::max_bytes` / `BoundedRead` | inclusive hard budget、真 EOF と budget 超過の区別、sticky を `BoundedRead` の implementation proof で Bounded Exhaustive。任意長・任意 backend は proptest が補う | proptest `Pass`、Kani `Pass`（1/1 harness）/ `Required` / `synced` | 5 CPU-min / 1 GiB。`mise run test-formal-kani sd-byte-budget` |
| `SD-ERR-STABLE` per-format panic-free stable `DocumentErrorKind` | 任意入力で panic せず、形式別の安定 kind 集合に留まることを Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 proof は `NotApplicable` |
| `SD-DOC-ROUNDTRIP` JSON/YAML/TOML roundtrip and strict EOF/trailing semantics | valid document identity と形式別 trailing 規則を Property Tested。serde backend の内部 correctness、YAML 全仕様、float 厳密性は除外 | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。formal proof は `NotApplicable` |
| `SD-YAML-RESOURCE` YAML depth/alias gates | `max_depth` / `max_aliases` の exact gate を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。Kani 化は `Deferred` |
| `SD-CSV-CURSOR` CSV streaming cursor and typed alignment | 入力順、0-based index、失敗後 1 record 消費を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal` |
| `SD-CSV-LIMITS` CSV record/field independent limits | record/field/field bytes/record bytes の independent gates を production pure decision core で Bounded Exhaustive。parser-core 接続、任意 record 内容、複合 limit 交互作用、`csv_core` correctness は Kani 外 | proptest `Pass`、Kani `Pass`（3/3 harness）/ `Required` / `synced` | 8 CPU-min / 2 GiB。`mise run test-formal-kani sd-csv-limits` |
| `SD-CSV-ENCODING` CSV encoding/BOM/dialect/data-model surface | invalid UTF-8、BOM policy、delimiter==quote 拒否、ragged 分類を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 proof は `NotApplicable` |
| `SD-XML-STREAM` XML event stream alignment / EOF / poison | event nesting、EOF 安定、error poison を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。状態機械拡張時だけ model checking を個別評価する |
| `SD-XML-RESOURCE` XML depth/attribute/event limits and secure defaults | named limit exactness、DTD/encoding/entity 拒否を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。Kani 化は `Deferred` |

### 3.4 PCM WAV Backend

| Property | 必要保証と現在の取得保証 | verdict / requirement / sync | 予算・選択再実行 |
| --- | --- | --- | --- |
| `WAV-SAMPLE-CONVERT` canonical f32→wire conversion | NaN、clamp、scaling、round、F32 bit-verbatim、non-wire no-op を implementation に対して Bounded Exhaustive + Property Tested。format domain は canonical `SampleFormat::ALL` | proptest `Pass`、Kani `Pass`（1/1 harness）/ `Required` / `synced` at `2617f2d4122d17789e867492abdd138b2b3f9958` | 5 CPU-min / 1 GiB。`mise run test-formal-kani wav-sample-convert` |
| `WAV-DECL-GATE` stream declaration membership/channel/block-align/byte-rate gate | supported format exactness、byte-rate u32 gate、rejection class exactnessを production scalar/pure decision core で検証。symbolic rate interior、shell-core 接続、diagnostic meaning は Kani 外 | proptest `Pass`、Kani `Pass`（6/6 harness）/ `Required` / `synced` at `2617f2d4122d17789e867492abdd138b2b3f9958` | 20 CPU-min / 4 GiB。`mise run test-formal-kani wav-decl-gate` |
| `WAV-HEADER` RIFF/WAVE fmt/header serialization | 16 byte / 40 byte layout、size placeholder、stream normalizationを concrete matrix proof と proptestで検証。KaniSink は test double であり任意 `Write+Seek` の証明ではない | proptest `Pass`、Kani `Pass`（rf806 matrix）/ `Required` / `synced` | WAV header groupのみの選択再実行方針。専用 selector は未実装で、`wav-decl-gate` selector は直接依存する fmt/header serialization non-regression を含む。詳細は ledger §3.4 と rf806/rf1015 evidence |
| `WAV-ENCODER` encoder packet/frame stream contract | frame→packet 1対1、pts/duration 保存、reject non-sticky を Property Tested | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。追加 proof は `NotApplicable` |
| `WAV-MUXER` muxer finalize/receipt/backpatch/one-shot/rejection | backpatch exactness、receipt 不変条件、one-shot、reject non-sticky を Property Tested。Err-direction composite Kani は退役済み | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。composite proof は復活させず、必要なら finalize state の pure core化を個別評価する |
| `WAV-E2E` Symphonia decode roundtrip | writer 生成 WAV を外部 decoder 相当で復元する integration proptest | proptest `Pass` / `Required` / `synced` | `mise run test-formal`。consumer 回帰は製品変更 slice で独立実施する |

`W-IPC-SERDE` と `W-FRM-OVERSIZE` の independent proof は未実施だが、これは仕様未確定ではなく、現行の必要保証を Property Tested とし、追加 proof を `Deferred` とする rf#1015 の判断である。実施担当 Issue は現在起票されていない。実施する場合は、対象 Property、理由、予算、保証差を ledger に追加する Issue を別途起票する。未確定の将来候補を現行 Pass に読み替えない。本書作成時点で、必要保証の判断自体が未確定な Property はない。未証明領域は未確定事項ではなく、ledger に理由と補完検証を持つ保証差として追跡する。

## 4. Verification Design

### 4.1 境界と抽象化の現行設計

現行設計は、parser、I/O、serde、allocation、診断構築を含む shell 全体を Kani で証明するのではなく、製品実装から抽出した scalar/pure decision core を implementation 対象の proof に置く。shell-core 接続、parser-core 接続、実 byte transport、UTF-8 validation 本体、decompression、CRC、consumer compatibility は、Property Test、deterministic regression、integration test、consumer-verify に残す。これらの成功を Kani の Bounded Exhaustive proof に含めない。

`#[cfg(kani)] mod proofs` は proof placement のための compile-time 条件であり、製品挙動を `cfg(kani)` で置き換えることではない。WAV の旧 diagnostic substitution と structured の旧 `--no-unwinding-checks` は撤廃済みの legacy exception であり、旧結果は通常の Proof Pass に計上しない。現行の判断は ledger §4 D-1/D-2、§5 を正本とする。

`kani::assume` が残るのは、型上の到達不能性、parser invariant に由来する事前条件、入力域分割を示す箇所に限る。各入力域分割は cover witness で必要経路へ到達することを確認し、保証差を ledger に残す。Bound を縮めた領域、 concrete matrix に留めた領域、proptest へ委譲した領域は proof の成功に含めない。

### 4.2 対象別の設計要点

- Wire Codec: op grammar、envelope gate、frame length、read classification を byte/scalar decision core に分離する。serde_json、frame body transport、UTF-8 validation、実 OS transport、shell-core 接続は Kani proof の対象外である。
- Archive: ZIP/TAR の index、metadata、declared size、output cap、measured total、entry progress、typeflag を parser から分離した production decision core で証明する。parser shell、複数 entry composition、streaming composition 全体、decompression、CRC、overlap audit は proof に含めない。
- Structured Documents: `BoundedRead` byte budgetと CSV independent limitsを production coreで証明する。serde backend、`csv_core` correctness、parser-core接続、XML/YAML backend semanticsは proptest/integration testに残す。
- PCM WAV: sample conversionと declaration gateを production coreで証明する。`SampleFormat::ALL` は canonical inventoryであり、audio-core の exhaustive probeが variant追加時の silent gapを compile errorにする。diagnostic text、`io::Error` 表現、Vec/header write、symbolic `SampleRate` interior、任意 sink/layout serializationは除外する。

### 4.3 補完検証と除外

proof は必要保証の一部である。補完検証は次のように対応づける。

| 除外または保証差 | 補完検証 |
| --- | --- |
| shell-core / parser-core 接続条件 | deterministic connection regression、既存 proptest、integration test |
| 任意 malformed stream、大入力、arbitrary Unicode、backend 依存の入力変種 | proptest concrete coverage と regression seed replay |
| UTF-8 validation、serde_json、`csv_core`、deflate、CRC、OS transport | 標準ライブラリまたは依存 backend の責務として抽象化し、Ruviform 側の接続だけを test で検証する |
| consumer compatibility、精度・RT・GUI/OS/Plugin ABI | 形式的検証とは別の consumer-verify、OS-L1/GUI-L2/EXT-L3 の証拠。Kani Pass に転用しない |

将来候補は Property ごとに評価し、現行の Required 状態や固定の導入順序とはしない。状態機械が複雑化した場合は `ARC-TAR-STATE` や XML streaming state の model checking（例: TLA+）、数学的に純粋な算術・scaling helper を独立定理化する必要が生じた場合は Lean を個別検討する。現時点でこれらを Required とする Property はなく、担当 Issue も起票されていない。採用する場合は対象 Property、必要保証、保証差、予算、証跡形式を ledger に追加する Issue を先に作る。

## 5. Assurance Coverage

現行の assurance は、Property ごとに independent axes で追跡する。要求状態（`Required` / `Deferred` / `NotApplicable`）、verdict（`Pass` / `Fail` / `NotRun` / `Unsupported`）、保証種別（Property Tested / Bounded Exhaustive 等）、対象（implementation / model / abstraction / test double）、同期状態、失敗原因を別々に記録する。Timeout、OOM、環境欠如、proof 未発行、process exit 0、CI green を Proof Pass としない。

| 区分 | 現行状態 |
| --- | --- |
| Required Kani proof が `Pass` / `synced` | `W-IPC-ENVELOPE`、`W-IPC-OP`、`W-FRM-CODEC`、`W-FRM-READCLASS`、`ARC-TAR-STRUCT`、`ARC-IDX-LIMIT`、`ARC-PAYLOAD-LIMIT`、`SD-BYTE-BUDGET`、`SD-CSV-LIMITS`、`WAV-SAMPLE-CONVERT`、`WAV-DECL-GATE` |
| Required Property Test / integration-oriented coverage が `Pass` / `synced` | Archive error stability、path/roundtrip/state、Structured Documents の roundtrip/resource/cursor/encoding/XML、WAV header/encoder/muxer/E2E。必要に応じて Kani proof が補うが、proof がなくても現行必要保証を満たす group を含む |
| Deferred / design_only | `W-IPC-SERDE` と `W-FRM-OVERSIZE` の independent proof。現行 pass を proof pass に転用しない |
| Legacy exception result | structured の旧 `--no-unwinding-checks` 結果、WAV の旧 `cfg(kani)` diagnostic substitution 時代の結果。履歴として保持し、通常の Proof Pass に計上しない |
| 未証明領域 | serde/parser shells、shell-core接続、parser-core接続、body byte transport、UTF-8 validation 本体、複数 entry composition、streaming composition 全体、decompression、CRC、symbolic rate interior、任意 sink/layout、consumer compatibility。ledger §3 の各行を正本とする |

旧 proof と現行検証の対応は、[evidence/rf1017/property-evidence-map.md](../../evidence/rf1017/property-evidence-map.md) に移行対応表として記録する。旧 shell harness が verdict を返せなかった理由、退役した harness、mutation 未検出の履歴、後続 selective proofの verdict を分けて追跡する。

## 6. Execution and Budget

正規実行入口は `mise.toml` の task である。本書は task の実装や selector 挙動を変更しない。操作手順、Kani environment provisioning、選択再実行の運用、mutation-fail の実施手順は [.agents/skills/verify-ruviform/SKILL.md](../../.agents/skills/verify-ruviform/SKILL.md) の `## Formal` を正本とする。`mise.toml` が provisioning guidance を本書へ向けているため、本書はその導線として skill の同節を明示する。

| 入口 | 用途 | 実行契機 |
| --- | --- | --- |
| `mise run test-formal` | wire/archive/structured/WAV の proptest と committed regression seed を実行する pure-Rust lane | 対象製品コード、proof oracle、test、依存が変わったとき。MSRV/CI と同じ always-runnable lane |
| `mise run test-formal-kani <selector>` | 影響した Property の selective Kani proofだけを再実行する | 対応する decision core、proof、oracle、依存、selector が変わったとき |
| `mise run test-formal-kani` | selector なし aggregate。manual/opt-in の legacy aggregate であり、必須 CI ゲートではない | 全体確認が必要なときだけ。個別 Property の選択再実行を代替しない |

selective proof の事前予算は Property Catalog の表を現行値とする。実測コスト、Kani/CBMC version、mutation 結果、post-revert run は ledger §6.2、`evidence/rf1015/verification-slice*.md`、`evidence/rf1015/runs.jsonl` を正本とする。予算超過時は POLICIES.md §6.5 の手順で原因を分類し、Pass/Fail/NotRun を変えずに ledger と evidence を更新する。

unknown selector は Kani 実行前に exit 2 の usage error である。環境欠如は `not_run` + `environment_blocked` であり、Pass でも Fail でもない。CI green、branch CI success、consumer-verify success は対象 SHA の統合・互換証拠であって、個別 proof の Proof Pass ではない。

## 7. Maintenance

製品コード、製品契約、proof harness、model、oracle、依存、selector、mise lane を変更した場合は、影響する Property を特定し、最小の lane/test を再検証する。結果、assurance kind、target、sync state、failure cause、実行条件、対象 SHA を evidence に記録する。verified Sync Commit は、再検証と evidence の同期が終わるまで進めない。

mutation-fail 証跡は Able to Fail の証拠として維持する。一時 mutant、観測した failure、完全 revert、post-revert green を一組として記録する。mutation をコミットしない。selective Kani を持つ Property では、少なくとも代表 mutant を selective lane が検出した履歴を ledger §6.1 と slice evidence で追跡する。

`evidence/rf1015/property-ledger.md` は Property group の現行台帳である。Property の追加、保証強度の見直し、proof 退役、bound 変更、未証明領域の解消を行う場合は、先に ledger と本書の対応を更新し、実装後に evidence を同期する。docs index は生成・管理された索引なので、本文書の title/status 変更に伴う index 同期はリポジトリの統合手順に従う。

## 8. Evidence and Traceability

現行仕様と履歴を分けて読む。本書は現行の Property と検証設計を示し、実行履歴の正本は evidence に置く。

| 証跡 | 内容 |
| --- | --- |
| [evidence/rf1015/property-ledger.md](../../evidence/rf1015/property-ledger.md) | Property group、独立軸、risk、必要保証、仮定、保証差、verdict、予算、選択再実行、sync state、legacy exception、mutation matrix、コスト記録の正本 |
| [evidence/rf1015/runs.jsonl](../../evidence/rf1015/runs.jsonl) | rf#1015 の実行記録、対象 SHA、環境、exit code、verdict、consumer/CI 記録 |
| `evidence/rf1015/verification-slice*.md` | slice ごとの実装境界、proof/mutation/post-revert、未証明領域、実行条件の証跡 |
| [evidence/rf806/verification.md](../../evidence/rf806/verification.md) と `evidence/rf806/residual/`、`slice3/`、`slice4/` | rf#806 当時の計測、反例、Timeout/OOM、resource-caused `not_run`、mutation、legacy exception、WAV residual の履歴 |
| [evidence/rf1017/property-evidence-map.md](../../evidence/rf1017/property-evidence-map.md) | rf#1017 で整理した旧 proof・現行検証・製品契約・evidence・本書節の対応表 |
| [evidence/rf1017/rf1015-policy-consistency-review.md](../../evidence/rf1017/rf1015-policy-consistency-review.md) | rf#1015 最終成果と POLICIES.md §6 の整合レビュー |
| [evidence/rf1017/document-migration-rationale.md](../../evidence/rf1017/document-migration-rationale.md) | rf#1017 の文書差分根拠、移行元/移行後構造、未実施 lane、docs index 非編集の記録 |

rf#1015 close 時点では、代表 important Property の Required proof は事前予算内で Pass、consumer-verify run `46175125070` は AudioLens/Synvelis とも success、merge 後 main CI run `46179349081` は `d3565506eb0ff3bfbea7afefcc749497bda6e746` で success だった。これらは統合・互換の証拠であり、個別 proof の保証範囲を広げるものではない。

過去の verified Sync Commit は `evidence/rf1015/property-ledger.md` §7 と各 slice evidence に記録されている。本書への文書再構成では proof を再実行していないため、それらの Sync Commit をここへ再掲して新しい検証対象のように扱わない。製品/proof/mise 差分を伴う変更で再検証した場合だけ、対応する evidence で同期状態を更新する。
