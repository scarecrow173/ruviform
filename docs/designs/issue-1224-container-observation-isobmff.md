---
id: "DESIGN-rf1224containerobs001"
type: "design"
status: "approved"
title: "Issue #1224 ISOBMFF container observation contract"
created: "2026-12-09"
updated: "2026-12-09"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1224"
  changes:
    added:
      - type: "doc"
        path: "docs/designs/issue-1224-container-observation-isobmff.md"
      - type: "code"
        path: "crates/ruviform-media-io/src/container_observation.rs"
      - type: "code"
        path: "crates/ruviform-io-symphonia/src/isobmff.rs"
    modified:
      - type: "code"
        path: "crates/ruviform-media-io/src/demux.rs"
      - type: "code"
        path: "crates/ruviform-io-symphonia/src/demuxer.rs"
      - type: "test"
        path: "crates/ruviform-io-symphonia/tests/mp4.rs"
      - type: "doc"
        path: "docs/designs/README.md"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1224"
  references:
    - "crates/ruviform-media-io/src/container_observation.rs"
    - "crates/ruviform-io-symphonia/src/isobmff.rs"
    - "crates/ruviform-io-symphonia/tests/mp4.rs"
---

# Issue #1224 ISOBMFF container observation contract

## Context

`Demuxer` の packet stream は decoder 入力に必要な sample 列だけを返し、container に宣言された構造を失う。AudioLens は MP4 解析で `ftyp`、`mvhd`、track 宣言、edit list、sync sample、sample table、skipped box path を `metadata.json` へ保存しているが、Ruviform の public API からは取得できなかった。Symphonia の `FormatReader` はこれらの内部 table を公開しないため、backend API だけでは lossless な container fact を構成できない。

本設計は decoder payload や edit-list trimming の意味を変えず、container observation を additive に追加する。observation は informational な probe-time fact であり、packet 順序、timestamp、decode 出力、corruption strictness の既存契約を変更しない。

## Decision

### Owner and API placement

公開型の owner は `ruviform-media-io` とする。container structure は codec でも decoder でもなく media I/O boundary の事実であり、backend 固有型を public API に漏らさないためである。`ruviform-media-core` の `Fact<T>` だけを分類語彙として再利用し、新しい core 型や外部依存は追加しない。

`Demuxer` に default method `container_observation(&self) -> Fact<&ContainerObservation>` を追加する。戻り値は demuxer が probe 時に保持する observation への借用であり、consumer は必要なら clone する。default は `Fact::Unsupported` であり、既存 backend implementor の source compatibility を壊さない。`ContainerObservation` は container family enum とし、初期 variant は `Isobmff` のみである。

### Fact model and versioning

`CONTAINER_OBSERVATION_SEMANTICS_VERSION = 1` を初期版とする。fact 追加、後方互換な variant 追加、より正確な `Unsupported`/`Malformed` 分類は compatible update とする。既存 fact の単位・base index・absence 意味を変える場合は major semantics version を上げ、consumer migration note をこの文書または後継設計へ記録する。public enum は `#[non_exhaustive]` で追加する。

分類は次の通り固定する。

- `Known(value)`: 宣言値を lossless に保持する。derived value は `ContainerFactProvenance::Derived` を明示し、raw declaration と混同しない。
- `NotDeclared`: box または optional table が入力に存在しない。`elst` 不在は `NotDeclared`、空 `elst` は `Known(entries=vec![])` と区別する。
- `Unsupported`: backend・source・観測 budget がその構造を観測できない。unseekable source、fragmented MP4、上限超過、未解釈 box version を含む。
- `Malformed`: 必須構造の欠落、truncated/overlong table、count mismatch、範囲外 index、offset overflow など宣言どうしの矛盾。

どの分類も zero、空文字列、空 list へ黙って畳み込まない。`stss` は不在なら全 sample sync という container semantics を持つため、`Known(IsobmffSyncSamples::All)` で表す。`stss` が存在して空なら `Known(Indices(vec![]))` とする。

### Lossless table representation

sample table は compressed declaration を authoritative として保持する。

- `stts`: `(sample_count, sample_delta)` run
- `ctts`: version を保持し、`(sample_count, composition_offset)` run。v0 unsigned は zero-extend、v1 signed は sign-preserving
- `stsz`: uniform 形式と per-sample entries を enum で区別
- `stsc`: `(first_chunk, samples_per_chunk, sample_description_index)` run
- `stco`/`co64`: 32-bit/64-bit offset を enum で区別

加えて `IsobmffChunkMap` を derived fact として保持する。これは `stsc` run 展開、sample の ordered concatenation、`stsz` exact consumption、`stco`/`co64` offset、integer overflow、file 範囲を検査した per-chunk view であり、raw table の代替ではない。`sd_index` の `stsd` 範囲、`stts`/`ctts`/`stsz` count 一致、`stss` index 範囲も検査する。

### Scanning and memory bounds

`ruviform-io-symphonia` は backend-independent な ISOBMFF scanner を持つ。scanner は `open_demuxer` の probe 前に source の現在位置から読み、終了前に位置を復元する。`mdat` payload は metadata として読まず、box header だけを走査する。non-seekable source と I/O error は `Unsupported`、先頭が `ftyp` でない input は `NotDeclared` とする。scanner は demux/decode 用の Symphonia reader に影響しない。

初期上限は次の通りとする。

- `ftyp`/`moov` body buffer: 64 MiB
- table entry count: 1,000,000 entries/table
- skipped boxes: 4,096/file
- edit-list entries: 4,096/track
- tracks: 1,024/file

上限超過は該当 fact または observation を `Unsupported` にし、部分 list を complete と偽らない。`moov` 自体が metadata budget を超える場合は observation 全体を `Unsupported` にする。metadata box を buffer するため通常の small file では allocation は入力 metadata 量に比例し、chunk map expansion は chunk 数に比例する。

### Skipped boxes

解釈しない box は `IsobmffSkippedBox` に raw fourcc path、header offset、総 size を記録する。path は ancestor-to-leaf で、`moov/trak/...` の文字列変換を consumer へ強いない。`mdat`、sample entry 内の codec-specific box、unknown metadata box、構造上辿った known container 内の unknown child が対象である。sound/video sample entry では base field 後の child box を走査し、`stsd/<sample-entry>/<child>` を記録する。codec-private layout を推測せず、container と分かる QuickTime `wave` だけを深さ 8 まで再帰走査する。解釈した `elst` などは skipped に含めない。上限超過時のみ `skipped_boxes` fact を `Unsupported` にする。

### WAV/AVI residual status

WAV と AVI の structural observation は本 slice では追加しない。既存 backend は default または scanner の `NotDeclared`/`Unsupported` を返し、従来の `ContainerInfo`・packet・decode 契約だけを保持する。WAV/AVI でも同じ `ContainerObservation` family enum と Fact 分類を使えるが、chunk dependency、index、edit semantics が ISOBMFF と異なるため、表現を別 Issue で設計する。今回の変更はそれらの container 破損判定を緩和しない。

## AudioLens handoff mapping

| AudioLens `Mp4Facts` / `Mp4Track` | Ruviform observation | 状態 |
| --- | --- | --- |
| `brands.major_brand`, `minor_version`, `compatible_brands` | `IsobmffObservation.brands` | 移行可能 |
| `movie_timescale`, `movie_duration_ticks` | `movie.timescale`, `movie.duration` | 移行可能 |
| `tracks` の `trak` order | `tracks[*].index` | 移行可能 |
| `track_id` | `tracks[*].track_id` | 移行可能。`Option` ではなく `Fact` |
| `handler` | `tracks[*].handler` | 移行可能。raw fourcc |
| `codec` | `tracks[*].codec` | 移行可能 |
| `timescale`, `duration_ticks`, `language` | `media.timescale`, `media.duration`, `media.language` | 移行可能 |
| `movie_duration_ticks` | `movie_duration` | 移行可能。`Fact` 分類 |
| `sample_count` | `sample_count` | 移行可能 |
| `sync_samples: None` | `SyncSamples::All` | 意味を明示化して移行可能 |
| `sync_samples: Some(indices)` | `SyncSamples::Indices(indices)` | 移行可能。空 list も保持 |
| `has_edit_list` | `!edit_list.is_unavailable()` ではなく `matches!(edit_list, Known(_))` | 移行可能 |
| `edit_media_time_ticks` | `edit_list.first_non_empty_media_time()` | 移行可能。i64 を保持し u64 へ詰め替えない |
| `audio.channels/bits_per_sample/sample_rate` | `IsobmffSampleEntry::Sound` | 移行可能 |
| `video.width/height` | `IsobmffSampleEntry::Video` | 移行可能 |
| `skipped_boxes: Vec<String>` | `skipped_boxes[*].path` | 移行可能。raw path から `/` join は consumer 側 |
| `stts`/`ctts`/`stsz`/`stsc`/`stco`/`co64` | `sample_table` raw fields | 新規取得可能 |
| per-chunk sample 配置 | `sample_table.chunk_map` | 新規取得可能 |
| codec-specific sample-entry child の内容 | `Other { format }` + skipped path | 依然不足 |
| 任意 metadata box の意味解釈 | 対象外 | 依然不足 |
| AudioLens `metadata.json` schema | consumer 側 serde/migration | Ruviform 対象外 |

AudioLens は parser をすぐ削除せず、まず observation equivalence oracle で既存 `Mp4Facts` と上表の値を突合できる。raw compressed table と chunk map は Ruviform 側へ移せるが、`metadata.json` schema、文字列化、JSON migration、codec-specific box の意味解釈は AudioLens の責務として残る。

## Verification contract

synthetic MP4 oracle は binary asset を使わず、fixture writer で generated bytesを検証する。少なくとも skipped box、empty/non-empty edit list、`stss` present/absent、複数 chunk、複数 `stsc` run、`co64` wide offset、truncated table、overlong coverage、count mismatch を fixture 改変で検査する。既存 PCM demux/decode oracle は edit-list trimming 適用有無と decoder payload semantics の非回帰証拠として残す。
