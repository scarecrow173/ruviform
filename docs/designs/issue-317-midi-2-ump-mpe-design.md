---
id: "DESIGN-rf317-midi2-ump-mpe-01"
type: "design"
status: "draft"
lifecycle: "draft"
title: "Issue #317 MIDI 2.0 UMP / MPE Generic Event・Device/Plugin Capability Adapter — product-neutral 契約設計"
created: "2026-12-11"
updated: "2026-12-12"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/317"
    - "https://github.com/scarecrow173/synvelis/issues/130"
  depends-on:
    - "https://github.com/scarecrow173/ruviform/issues/188"
    - "https://github.com/scarecrow173/ruviform/issues/253"
  related:
    - "docs/designs/issue-188-timed-midi.md"
    - "docs/designs/issue-188-timed-midi-detailed.md"
    - "docs/designs/issue-253-midi-event-contract.md"
    - "docs/designs/issue-315-multi-device-clock-drift-resampling-design.md"
    - "docs/adr/select-midi-input-backend.md"
    - "docs/adr/issue-188-timed-midi-input-placement.md"
    - "docs/adr/synvelis-driven-generic-execution-boundaries.md"
  changes: {added: [], modified: [], deleted: [], renamed: [], moved: [], generated: []}
  realizes: []
  supersedes: []
metadata:
  issue: 317
---

# Issue #317 MIDI 2.0 UMP / MPE Generic Event・Device/Plugin Capability Adapter — product-neutral 契約設計

## Context

Issue #317（RF-MIDI-F01、種別: 実装）は、MIDI 2.0 UMP transport / event model、MPE（per-note expression）event 表現、Device/Plugin Capability Adapter の型付き契約、既存 MIDI 1.0 経路との互換・変換境界、RT noalloc を product-neutral に設計・実装することを求める。

**2026-12-11 改訂（現行本文）**: 旧 POLICIES の「Consumer 需要待ち Deferred」、旧 Activation Gate、Future/Deferred 着手制限は廃止された。本 Issue は設計 Slice に留まらず、PoC・予算策定・ADR・実装・検証まで独立して進める。旧本文・コメント・設計文書に残る Activation 待ち記述は履歴であり、現行の着手条件ではない。設計 PR の作成のみでは本 Issue の実装完了としない。

本書はその契約基盤（design baseline）である。後続 Slice は PoC・予算策定・ADR・実装・Fixture 検証を本契約に従って進め、改訂本文の検証方法（`mise run check` / `mise run test` / 決定的 Fixture・独立 Oracle / Windows は仮想 Endpoint・正規 ABI Test Plugin 優先 / 未保証範囲の明示）に従う。

既存の MIDI 1.0 契約（`MidiEvent` / `MidiKind` / `NoteLedger` / merge 規則 / wire codec / `MidiPortCapabilities` / `AdapterCapability`）は破壊・意味変更しない。新語彙はすべて additive である。

### 既存語彙の棚卸し（再利用対象）

本設計が新規に定義するのは差分のみであり、以下はそのまま再利用する。

| 既存資産 | 場所 | 役割 |
|---|---|---|
| `MidiChannel` / `MidiGroup` / `NoteKey` / `MidiController` / `MidiProgram` | `ruviform-media-core::midi` | 検証済み newtype（group は UMP group を既に保持） |
| `MidiKind`（NoteOn/NoteOff/ControlChange/PitchBend/PolyPressure/ChannelPressure/ProgramChange） | 同上 | `#[non_exhaustive]`、canonical 幅の channel-voice 語彙 |
| `MidiEvent { group, channel, kind }` | 同上 | 意味イベント。`#[non_exhaustive]` ではないため形状は凍結 |
| `MidiValue`（MSB 正規化 u32 / i32） | 同上 | 7bit/14bit 値の canonical 表現。16bit への拡張は additive |
| `NoteLedger`（cap 128、bounded、退避時 synthetic NoteOff） | 同上 | note-state 追跡。identity 拡張の対象 |
| `ClockDomainId` / `InputStamp` / `TimedInputEvent` / `ClockAnchor` / `map_stamp_to_frame` | `media-core::timed_input` | timestamp provenance と frame 写像の唯一の権威 |
| `MidiPortCapabilities { supports_ump, provides_timestamps, clock_domain }` | `ruviform-audio-core::midi_input` | device 側 capability（`#[non_exhaustive]`） |
| `MidiSupport { Unknown, Unsupported, Supported }` | 同上 | device 側 3 値 honesty |
| `AdapterCapability`（`midi_channel_voice` / `midi_ump` / `note_expression` / `midi_sysex` 等）+ `CapabilityLevel` | `ruviform-audio-plugin-bridge::cap` | plugin 側 capability（5 値 honesty、Verified のみ supported 扱い） |
| `EventKind::Midi(MidiEvent)` / `Event` / `EventList` / `merge_call_events` | `ruviform-plugin-core` | plugin 境界の中立イベントと bounded merge |
| `decode_clap_midi`（`Midi`/`Midi2` → canonical `MidiKind`、入力 `translate_events` と report `collect_midi_reports` の両方向）/ `translate_output_event`（`ParamValue`・構造 note 等の残り report kind のみ — `Midi`/`Midi2` は単一 `Event` 形に収まらず batch 経路へ分離） | `ruviform-plugin-clap::adapt` / `ruviform-plugin-clap::host` | CLAP 境界。`CoreEventSpace::Midi`（MIDI1 bytes）は stateless な `clap_midi1_event`/`midi1_channel_voice` で、`CoreEventSpace::Midi2`（UMP packet 全 word）は CLAP `port_index` 別の `UmpDecoderPool`（decoder 契約「1 decoder = 1 port/stream」に従う per-port `UmpDecoder`）で canonical `MidiKind` へ写像 |
| WinMM raw FFI backend（`MIM_MOREDATA` / `dwParam2` timestamp） | `docs/adr/select-midi-input-backend.md` | 現行 MIDI input backend。UMP 非対応（後述・要実測） |

### 現行コードの UMP 対応状況

CLAP adapter の `decode_clap_midi` は共有 `UmpDecoder`（`ruviform-media-core::midi2`）へ移行済みであり、plugin 入力（`translate_events`）と plugin→host report（`collect_output_reports`）の両方向が同一の decode 権威を使う。`CoreEventSpace::Midi` の MIDI1 bytes は stateless な `clap_midi1_event`/`midi1_channel_voice` で処理し `UmpDecoder` には到達しない。`CoreEventSpace::Midi2` のみが `UmpDecoder` に届き、dialect state は decoder 契約（1 decoder = 1 port/stream）に従い CLAP `port_index` 別の `UmpDecoderPool` で分離される（pool 範囲外の port_index は packet 毎の fresh decode — valid stream の decode は同一で、cross-packet dialect 追跡のみ緩和）。MT `0x2` は verbatim 変換、MT `0x4` は共有 opcode と per-note / attribute / banked program change / registered controller を canonical `MidiKind` へ写像し、それ以外の MT / opcode は defined skip（report 経路では per-message カウンタ付き）である。VST3 は IEventList 経路がなく counted defined-drop である。

かつての silent loss 2 点はいずれも解消済み: MT `0x4` opcode `0xC` の Bank MSB/LSB は `MidiKind::BankedProgramChange` へ保全され、Note On/Off の attribute field は note 直前の `MidiKind::NoteAttribute` event として causal order で届く。canonical→CLAP の *encode* 方向（`push_events`）も encode slice で着地した: 共有 `UmpEncoder`（`ruviform-media-core::midi2`）が canonical `MidiKind` を UMP MT `0x4` packet へ写像し、group-0 の共有 channel voice は値が MIDI 1.0 byte 幅に正確に収まる場合のみ従来通り MIDI 1.0 形（構造 note event / raw MIDI bytes）を保持し、幅に収まらない canonical 値は UMP packet として無損失配送される。MIDI2-only variant・`group != 0`・同一 frame offset の attribute を伴う note は `CLAP_EVENT_MIDI2` として配送される。`NoteExpression` は UMP form を持たず counted defined skip、`MIDI_FEATURES_CLAP` は per-note / attribute / registered controller を正直に claim する（D8 の declared-vs-skip 規則 — skip 経路は `InputMidiStats` で計数される）。

## Scope

### In Scope

- MIDI 2.0 UMP transport / event model の product-neutral 語彙（message type、group、channel voice 系）。
- Per-Note ID / per-note expression / note attribute の中立イベント語彙。
- MPE Zone / Channel Allocation の型付き契約（zone 記述子・割当・枯渇時の決定的規則）。
- Timestamp / Clock Domain の UMP 文脈への拡張（provenance 規則を含む）。
- Device / Plugin Capability Adapter の型付き契約（feature 分類・honesty level の対応）。
- MIDI1 ↔ MIDI2 変換境界の Loss / Unsupported / Explicit Conversion 契約。
- Queue / RT bounded / Note Off priority / Voice identity の契約拡張。
- 型 skeleton と不変条件の設計文書化。

### Out of Scope

以下は本書（契約設計文書）が扱わない事項であり、本 Issue の後続 Slice が担う。旧版で「Activation Gate」として先送りされていた項目は、2026-12-11 改訂によりゲートではなくなった。

- 実装コード全般（型の追加・adapter 改修・wire codec 変更を含む）。本書は契約のみを定め、実装は後続 Slice が本契約に従って行う。
- OS backend の選定・実装（WinMM に UMP 経路がない問題を含む）。改訂本文の検証方法に従い、PoC・計測・選定を本 Issue 内で行う。物理機器依存で保証できない範囲は未保証範囲として明示するか後続 Issue へ分離する。
- Device / Plugin での UMP・per-note・note expression 対応の検証。改訂本文は Test Backend / 正規 ABI Test Plugin での検証を規定する。実機依存分は同上。
- 変換精度・latency・Queue/RT/Memory/Polyphony 予算の数値確定。改訂本文の詳細が「予算を策定する」を要求しており、本 Issue の予算策定 Slice で実測に基づき決定する。
- SysEx payload の中立語彙（capability 宣言のみ既存。輸送語彙は別 Slice）。
- MIDI system / common / real-time message（clock・start/stop・MTC・song position）の語彙。transport 意味論は consumer 領域であり、RF の generic scope にも含まれないため Deferred とする（D7 参照）。
- Acceptance が要求する検証 fixture の実装（本 Issue の後続 Slice で実施。Deferred 表の「Acceptance fixture 義務」参照）。

## Crate Placement

| 語彙 / 契約 | 配置 | 理由 |
|---|---|---|
| UMP / MIDI2 / per-note / MPE / 変換語彙 | `ruviform-media-core::midi`（additive） | 最下層の leaf crate。全境界から参照可能で依存方向を逆流させない |
| feature 分類 `MidiFeature` | `ruviform-media-core::midi` | device 側・plugin 側で同一の feature 識別子を共有するため最下層に置く |
| `MidiPortCapabilities` の typed protocol 拡張 | `ruviform-audio-core::midi_input` | device 境界の capability。`#[non_exhaustive]` なので additive field 追加が可能 |
| `AdapterCapability` の MIDI feature 詳細化 | `ruviform-audio-plugin-bridge::cap` | plugin 側 capability。構造体は `#[non_exhaustive]` ではないため field 追加は impl Slice で構築箇所を同時更新する |
| `EventKind` / `EventList` / merge | `ruviform-plugin-core` | 変更なし。`EventKind::Midi(MidiEvent)` が拡張 `MidiKind` をそのまま運ぶ。wire codec の新 sub-tag は additive（impl Slice） |
| adapter 変換 | `ruviform-plugin-clap` / `ruviform-plugin-vst3` | 境界翻訳。canonical → ABI の方向と defined skip の契約は本設計で固定 |
| 明示変換（transcode） | `ruviform-media-core::midi` の純粋関数 | consumer が opt-in で呼ぶ。配信経路では自動変換しない |

新規 crate は作らない。依存方向 `media-core ← audio-core / plugin-core ← plugin-bridge ← clap / vst3` を維持する。

## Design Decisions

### D1: 語彙の配置と依存方向

MIDI 2.0 / UMP / per-note / MPE の中立語彙は `ruviform-media-core::midi` に additive に追加する。`MidiEvent`・`MidiKind` 既存 variant・`NoteLedger`・`effective_note_state` の既存意味は変更しない。

`MidiKind` は `#[non_exhaustive]` のため variant 追加が許容される。`MidiEvent { group, channel, kind }` は `#[non_exhaustive]` ではなく pub field のため形状を凍結し、note / note_id / controller 等の addressing は新 variant の内部 field に持たせる。これにより MIDI1 の構築・照合コードを壊さない。

### D2: プロトコル識別と「型混同禁止」

Issue の「MIDI1 Source/Plugin Port と型混同禁止」は、次の 3 層で担保する。

1. **Wire 上の排他性**: UMP 仕様（M2-104-UM §7.4）では、同一 group 内で MT `0x2`（MIDI 1.0 CV）と MT `0x4`（MIDI 2.0 CV）を混在させてはならない。decoder は message ごとに MT を判別し、group 単位の dialect を確定する。
2. **Capability 宣言**: device port と plugin adapter は受理可能な protocol / feature を型付きで宣言する（D8）。`supports_ump: bool` は「UMP transport を運べるか」の粗い宣言であり、MT `0x4` 対応・per-note 対応・timestamp 対応を区別できない。bool を残しつつ authoritative な typed feature 宣言を additive に追加する。
3. **イベント語彙の protocol 制約**: MIDI2-only の variant（per-note controller、per-note pitch bend、per-note management、note attribute、RPN/NRPN first-class message、banked program change）は MIDI1 wire からは生成不可能である。adapter は自身の ABI が表現できない variant を defined skip（カウント付き）し、silent drop・retarget しない。共有 variant（NoteOn 等）は canonical 幅で lossless に写像されるため dialect を event に持たせない（D3・D7 参照）。bank 情報を持つ MIDI2 Program Change は共有 `ProgramChange` ではなく `BankedProgramChange` へ写像する（D3）。

per-event の dialect tag は本設計では導入しない。理由: (a) `MidiEvent` 形状凍結の制約、(b) wire 上の group 排他性により dialect は port×group で一意、(c) 既知の dialect 依存 semantics は velocity-0 note-on のみで、D3 の規則で canonical 解釈を固定できる。実測で per-event dialect が必要な consumer が現れた場合は Deferred Concern として再検討する。

### D3: UMP event model

M2-104-UM v1.1.2（AMEI/MMA 公開仕様書）の message type・opcode・field 構造を一次情報として確認済みである。照合根拠は Verification Notes に記す。

| MT | 名称 | word 幅 | 本設計の扱い |
|---|---|---|---|
| `0x0` | Utility（timestamp / jitter reduction / no-op） | 32bit | timestamp message のみ契約化（D7）。jitter/no-op は transport 内部処理で event 化しない |
| `0x1` | System Real-Time / Common（clock, start/stop/continue, MTC, song pos/select） | 32bit | Deferred（transport 意味論は consumer 領域） |
| `0x2` | MIDI 1.0 Channel Voice | 32bit | 既存 `MidiKind` へ写像（現行 adapter と同じ） |
| `0x3` | Data64（MIDI1 SysEx / escape） | 64bit | SysEx 輸送語彙がないため defined skip |
| `0x4` | MIDI 2.0 Channel Voice | 64bit | 中核。下記 opcode を canonical 化 |
| `0x5` | Data128（SysEx8 / mixed) | 128bit | 同上・defined skip |

MT `0x4` の word0 は `MT(4) | Group(4) | Status(8: opcode4+channel4) | Index(16)`、word1 は `Data(32)`。opcode 割当は M2-104-UM v1.1.2 §7.4（Figures 45–68）と Appendix F Table 30 に基づく。独立した 2 系統の実装情報（zmidi-ump は上記 figure/table 番号を逐条引用、Microsoft MIDI Services SDK `Midi2ChannelVoiceMessageStatus`）と値が一致することを確認済みである。opcode `0x7` は未定義である。

| opcode | message（§7.4 figure） | 本設計の扱い |
|---|---|---|
| `0x0` | Registered Per-Note Controller（Fig.49） | `PerNoteControlChange`（registered 側） |
| `0x1` | Assignable Per-Note Controller（Fig.50） | `PerNoteControlChange`（assignable 側） |
| `0x2` | Registered Controller / RPN（Fig.55） | `RegisteredController` |
| `0x3` | Assignable Controller / NRPN（Fig.56） | `RegisteredController` |
| `0x4` | Relative Registered Controller（Fig.62） | defined skip（canonical variant を定義しない。Deferred 表参照） |
| `0x5` | Relative Assignable Controller（Fig.63） | 同上 |
| `0x6` | Per-Note Pitch Bend（Fig.67） | `PerNotePitchBend` |
| `0x7` | （未定義） | defined skip |
| `0x8` | Note-Off（Fig.46） | 既存 `MidiKind::NoteOff` + `NoteAttribute` |
| `0x9` | Note-On（Fig.47） | 既存 `MidiKind::NoteOn` + `NoteAttribute` |
| `0xA` | Polyphonic Key Pressure（Fig.48） | 既存 `MidiKind::PolyPressure` |
| `0xB` | Control Change（Fig.52） | 既存 `MidiKind::ControlChange` |
| `0xC` | Program Change（Fig.64） | Bank Valid=0 → `ProgramChange`、=1 → `BankedProgramChange`（D3 規則・D4） |
| `0xD` | Channel Pressure（Fig.65） | 既存 `MidiKind::ChannelPressure` |
| `0xE` | Pitch Bend（Fig.66） | 既存 `MidiKind::PitchBend` |
| `0xF` | Per-Note Management（Fig.51） | `PerNoteManagement` |

MT `0x2`（MIDI 1.0 Channel Voice in UMP）の Status は MIDI1 status byte そのものであり、message 種別はその上位 nibble（`0x8`–`0xE`）が担う。MT `0x2` の message は既存 `MidiKind` variant へ lossless に写像する（現行 adapter と同じ）。

canonical 写像の規則:

- MT `0x2` の全 message と MT `0x4` の共有 opcode（NoteOff `0x8` / NoteOn `0x9` / PolyPressure `0xA` / ControlChange `0xB` / ChannelPressure `0xD` / PitchBend `0xE`）は既存 `MidiKind` variant へ写像する。MT `0x4` の payload は message ごとに 16bit / 32bit field を持ち、field 単位で canonical 幅へ widening する。unsigned 値は `MidiValue` の scale-to-max 則（u7→u32 は既存実装 `v * u32::MAX / 0x7F` を踏襲、16bit→u32 も同則で一貫）、PitchBend 系の 32bit unsigned bipolar（中心 `0x80000000`）は中心を 0 とする `i32` へ写像し、いずれも情報を落とさない。
- MT `0x4` の Program Change（opcode `0xC`、§7.4.9）は program number に加えて Bank Select（Bank MSB / Bank LSB、各7bit で MIDI1 CC0 / CC32 に直接対応）と Bank Valid flag（Index field の B bit）を運ぶ。Bank Valid=0 は仕様上 bank field が 0 に固定され「現在の bank を保持した program change」と等価なため、既存 `ProgramChange { program }` へ lossless に写像する。Bank Valid=1 は bank 選択を伴うため、既存 `MidiProgram`（program number のみの u7 newtype）では bank と flag が silent loss となる。この場合は additive variant `BankedProgramChange`（概念名、D4）へ写像し、`ProgramChange` への bank なし縮退写像は禁止する。MIDI1 wire からは `BankedProgramChange` を生成しない（MIDI1 の bank select は従来通り CC0/CC32 + ProgramChange の event 列）。
- MIDI2 NoteOn/NoteOff の Attribute Type / Attribute Data は message 内の inline field（opcode ではない）であり、既存 variant を変更せず、**同一 timestamp・同一 frame offset の直前に `MidiKind::NoteAttribute` event として emit する**（D4）。attribute は対象 note の metadata であり consumer が note event を処理する時点で既知であるべきため、note→attribute ではなく attribute→note の因果順とする。note への結合は target（group, channel, key, note_id）が担い、merge の安定順序がこの因果順を保存する。
- MIDI2 NoteOn velocity = `0x0000` は **NoteOn のまま**保持する。MIDI1 の「velocity 0 = NoteOff」慣習を MIDI2 event に適用しない。`effective_note_state` の `velocity != 0` 規則は note-state 追跡の heuristic であり、v0 note-on は発音を持続しないため両 dialect で off 相当として扱う。plugin には wire-truth の `NoteOn{velocity:0}` がそのまま届き、adapter が NoteOff へ書き換える silent conversion は行わない。
- 未知 opcode・定義済み skip 対象は adapter で defined skip + counter。wire 受信段（backend）での破棄は provenance report に記録する。

### D4: Per-Note ID / Expression / Attribute 語彙

MIDI2 per-note 機構と CLAP/VST3 note expression を product-neutral に統一する。

```rust
/// per-note association id。CLAP note_id (u32) / VST3 noteId (i32, -1=none) の canonical 形。
/// wire・ABI での sentinel は adapter 境界で `Option<NoteId>` に正規化する。
pub struct NoteId(pub u32);

/// note 宛先。channel-scoped message と MIDI2 wire 由来 message は note_id = None、
/// 供給元が instance id を持つ message（plugin ABI の note expression 等）は Some。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NoteTarget {
    pub group: MidiGroup,
    pub channel: MidiChannel,
    pub key: NoteKey,
    pub note_id: Option<NoteId>,
}
```

`NoteId` / `NoteTarget` の契約規則:

- **採番・provenance**: `NoteId` は供給元が採番する note instance 識別子であり、RF は採番・再利用・値の再解釈を行わない。`note_id = Some` は plugin 境界 event（CLAP `note_id`、VST3 `noteId`）に限る。id 空間は採番元（plugin instance・ABI）ごとに独立であり、異なる source 間で `NoteId` の値を同値・大小比較しない。
- **MIDI2 wire に instance id はない**: UMP の per-note message は note number（`NoteTarget.key`）で宛先を指定し、note instance 識別子を持たない。MIDI2 由来 event の `note_id` は常に `None` とし、wire に存在しない id を RF が捏造して `Some` を立てない。
- **同 pitch 同時発音**: `note_id = None` の `NoteIdentity { group, channel, key }` は MIDI1/MIDI2 wire の区別能力と一致し、同一 key の同時発音 note instance を区別しない。MIDI2 が同一 note number の複数 note instance を区別する手段は Per-Note Management（Detach/Reset）による手続的な結合制御であり、canonical event 列の順序として保存される（結合規則の解釈は consumer/plugin 側）。`note_id = Some` の identity は plugin ABI が instance を区別できる場合にのみ分離される。

`MidiKind` への additive variant（名称は impl Slice で確定、契約は以下）:

| variant（概念名） | 内容 | 生成元 |
|---|---|---|
| `PerNoteControlChange` | per-note controller（note number 宛先 + 8bit controller index + 32bit data。registered / assignable の index 空間を区別する）。MIDI1 CC とは別 index 空間 | MT `0x4` opcode `0x0`/`0x1` |
| `PerNotePitchBend` | per-note pitch bend（32bit unsigned bipolar、中心 `0x80000000`。channel pitch bend と同形式） | MT `0x4` opcode `0x6` |
| `PerNoteManagement` | note number 宛先 + Detach(D) / Reset(S) flag。同一 note number の複数 note instance に対する per-note controller 結合の detach / reset を管理（§7.4.5） | MT `0x4` opcode `0xF` |
| `NoteAttribute` | note-on/off に付随する attribute（type 8bit + data 16bit。wire では message の inline field であり opcode ではない。Table 8: type `0x00`–`0x03` 定義、`0x04`–`0xFF` reserved）。対象 note event の直前に同一 timestamp で emit | MT `0x4` の Note On/Off attribute field |
| `RegisteredController` | RPN/NRPN first-class message（registered / assignable の区別 + 14bit controller number + 32bit value）。MIDI1 では CC pair のまま変更なし | MT `0x4` opcode `0x2`/`0x3` |
| `BankedProgramChange` | bank 付き program change（program 7bit + bank MSB/LSB 各7bit = CC0/CC32 相当）。Bank Valid=1 の message のみ生成し、bank と flag を保持する。MIDI1 への lowering は明示変換（CC0/CC32 + ProgramChange の event 列）で report 付き | MT `0x4` opcode `0xC`（Bank Valid=1） |
| `NoteExpression` | CLAP/VST3 note expression の中立形（kind + target + value） | CLAP `NoteExpressionEvent` / VST3 `kNoteExpressionValueEvent` の adapter 翻訳、または MIDI2 per-note controller の明示変換 |

`NoteExpression` の value は kind ごとに単位が異なる（volume gain・pan・tuning semitone・vibrato 等）ため、f64 canonical + kind 別の定義域を文書化し、非有限値を拒否する（`ParamValue` と同じ規則）。VST3 f32 への narrowing は documented precision loss として扱い、silent roundtrip を主張しない。

per-note controller の index 空間は MIDI1 `MidiController`（u7, 0..=127）と衝突しないよう独立 newtype とする。registered subset の番号定義は MMA/AMEI 付録に依存し、**未定義番号は reserved として defined skip** とする（spec 文言に準拠）。

### D5: MPE Zone / Channel Allocation

MPE は wire protocol ではなく channel-voice の慣用句である。したがって MPE 専用の wire event は作らず、zone / allocation を **metadata 契約** として定義する。

```rust
/// MPE zone。member channel 上の channel-voice が per-note expression として解釈される範囲。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MpeZone {
    pub zone_id: MpeZoneId,
    pub master_channel: MidiChannel,   // zone 全体 message（pitch bend range 等）の宛先
    pub member_channels: ChannelSet,   // bounded set（最大 15）
}

/// note → member channel の割当記録。解放は note-off / transport discontinuity で行う。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MpeAllocation {
    pub zone_id: MpeZoneId,
    pub member_channel: MidiChannel,
    pub note: NoteKey,
}
```

契約規則:

- zone 宣言・割当・解放は consumer（Synvelis 側の note editor / performance logic）が駆動し、RF は bounded allocator の機構のみを提供する。allocator は `member_channels` 数以下の状態を持ち、Copy・noalloc・決定的である。
- 枯渇時の policy は consumer が宣言する enum（例: `RejectNew` / `StealOldest`）とし、暗黙の steal・暗黙の expression 喪失をしない。`RejectNew` 時はその note は per-note expression なしで発音し、欠落は report に記録する。
- MPE member channel 上の event はすべて既存 `MidiKind` の channel-voice であり、group / channel がそのまま routing を担う。MPE 固有の wire 語彙は存在しない。
- MIDI2 per-note expression → MPE member channel への lowering は **明示変換**（D6）のみで行う。allocation 未確立の note に対する per-note→channel remap は Unsupported であり、silent retarget しない。
- Voice steal / channel allocation の fixture（改訂本文の Acceptance 要求）は、allocator が bounded・決定的・枯渇時に宣言 policy 通りに振る舞うことを検証する。fixture 実装は本 Issue の後続 Slice。

### D5 補足: ChannelSet の表現

`member_channels` は 16 channel の bitset（u16）で Copy・bounded に表現する案を第一候補とする。`MidiChannel` newtype の集合を array で持つ案もあるが、bitset の方が zone 同値比較・衝突検査が簡潔である。最終形は impl Slice で確定する（**module / 型名は未決**）。

### D6: MIDI1 ↔ MIDI2 変換境界

変換には 2 種類を区別する。

1. **境界写像（implicit、lossless 契約）**: wire/ABI → canonical、canonical → wire/ABI。UMP MT `0x2`/`0x4` → `MidiKind`、CLAP/VST3 event → `MidiKind` は canonical 幅により lossless を維持する。表現不能な variant は defined skip + counter であり、silent drop・retarget・幅の暗黙 narrowing をしない。
2. **明示変換（explicit、report 付き）**: MIDI2 per-note → MIDI1 channel-voice、MIDI2 → MPE lowering、16bit → 7bit 等の fidelity 低下を伴う transcoding。consumer が opt-in で呼ぶ純粋関数であり、配信経路（InputStage → merge → EventList → adapter）では自動実行しない。

```rust
/// 変換 fidelity。Lossy を Exact と表示しないことが契約の核心。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MidiFidelity {
    Exact,
    Narrowed,    // 定義済み丸め（round-to-nearest 等）を伴うが意味は保存
    Lossy,       // 情報損失あり（note_id 喪失、attribute 喪失等）
    Unsupported, // target 側に表現がない
}

/// event 単位の損失記録。変換 report は bounded（上限到達時は集約 counter）。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MidiConversionLoss {
    PrecisionNarrowed { field: MidiField },
    NoteIdentityDropped,
    AttributeDropped,
    PerNoteToChannel { allocation: Option<MpeZoneId> },
    UnsupportedMessage { opcode: u8 },
}
```

規則:

- 明示変換関数は `(出力 event 列, MidiConversionReport)` を返し、report は入力 event 数・fidelity 分布・loss 内訳を持つ。変換は RT 文脈でも呼べるよう bounded buffer / noalloc を契約とする（容量超過時の扱いは impl Slice で確定。**要実測**: 実用上の変換量と latency 予算）。
- adapter は canonical event を ABI へ翻訳する際、ABI が表現できない variant を defined skip する。skip は `AdapterCapability` の宣言と矛盾してはならない（宣言 Supported なのに skip する経路は bug であり、検証で検出する）。
- MIDI1 → MIDI2 方向の「変換」は存在しない。MIDI1 event は UMP transport 上でも MT `0x2` のまま運べるため、transport 昇格は semantic 変換を伴わない。MIDI2 固有機能を使いたい consumer が MIDI1 source に対して要求した場合は Unsupported を返す。
- `BankedProgramChange` の MIDI1 lowering（CC0/CC32 + ProgramChange への展開）は bank・program をすべて保持する lossless な explicit 変換であり、`MidiFidelity::Exact` を付けてよい。event 数が増える構造変換であるため境界写像ではなく明示変換経路に置く。

### D7: Timestamp / Clock Domain

- UMP MT `0x0` の timestamp message は、backend が UMP timestamp の時間基準を宣言済み `ClockDomainId` に写像できる場合に限り、後続 event の `InputStamp` として適用する。写像できない場合は backend-native stamp（WinMM `dwParam2` 相当）または unstamped を維持し、`provides_timestamps=false` を正直に宣言する。
- UMP timestamp は `ClockAnchor` / `map_stamp_to_frame` の権威を置き換えない。frame 写像は引き続き `ClockAnchor` 校正済み domain のみで行い、UMP timestamp を独自に frame へ直結しない。
- provenance は既存 `TimestampProvenance`（`Carried` / `Estimated` / `Unknown` 相当）を再利用し、UMP-timestamp 由来の stamp を安易に `Carried` へ昇格しない。domain 未宣言なら `Estimated` 以下とする。
- MIDI system / common / real-time message（MT `0x1`、MIDI1 の 0xF8 clock 等）は本設計の語彙に含めない。musical transport（tempo・position）の意味論は consumer（Synvelis）の領域であり、RF の generic scope にも含まれない。需要が確認された時点で別 Slice とする（**未決・要実測**）。

### D8: Capability 契約

feature 識別子を media-core に置き、device / plugin 両境界で共有する。

```rust
/// MIDI capability の feature 分類。device port・plugin adapter の双方が参照する。
#[non_exhaustive]
pub enum MidiFeature {
    Midi1ChannelVoice,        // MIDI1 byte-stream channel voice
    UmpMidi1ChannelVoice,     // UMP MT 0x2
    UmpMidi2ChannelVoice,     // UMP MT 0x4 共有 opcode
    UmpPerNoteControllers,    // registered / assignable per-note CC
    UmpPerNotePitchBend,
    UmpPerNoteManagement,
    UmpNoteAttributes,
    UmpRegisteredControllers, // RPN/NRPN first-class
    UmpTimestamps,            // MT 0x0 timestamp
    Midi1SysEx,
    Midi2SysEx8,
    MpeZoneAllocation,        // 慣用句 capability（wire ではない）
    NoteExpression,           // plugin ABI note expression
}
```

境界ごとの honesty 写像:

| 境界 | 型 | 写像 |
|---|---|---|
| device port（`MidiPortCapabilities`） | `MidiSupport` 3 値 | `Unknown` / `Unsupported` / `Supported`。新 field `protocols: MidiProtocolCaps`（feature ごとの 3 値 map、bounded）を additive に追加し、`supports_ump` は互換のため残す。整合規則: `supports_ump=true` は `protocols` がいずれかの UMP family を `Supported` とする場合に限る |
| plugin adapter（`AdapterCapability`） | `CapabilityLevel` 5 値 | `Verified` のみ supported 扱いの既存規則を維持。`midi_channel_voice` / `midi_ump` / `note_expression` / `midi_sysex` の既存 field は残し、feature 粒度の内訳を additive field で追加する |

MIDI system message（MT `0x1`）は語彙が Deferred のため `MidiFeature` に対応 variant を置かない（capability を先に宣言すると「宣言はあるが語彙がない」状態を生む）。MIDI system message 対応が必要になった Slice で capability variant と語彙を同時に追加する。Relative Registered/Assignable Controller（MT `0x4` opcode `0x4`/`0x5`）も同様に canonical variant を持たず capability を宣言しないため、受信時は defined skip + counter で扱う。

### D9: RT / Queue / Ordering / Voice identity

- 全新規型は `Copy`・bounded・noalloc。`#[non_exhaustive]` enum、新規 variant のみの `MidiKind` 拡張。RT 文脈で呼べる純粋関数・変換に `**RT contract:**` を明記する。
- `merge_call_events` の same-frame causal order（stable k-way merge）と NoteOff-before-NoteOn 優先規則を拡張する。優先対象は「note-off 相当」全般: `NoteOff`、velocity-0 `NoteOn`（MIDI1 慣習）、および `NoteExpression`/choke/NoteEnd 系の note 終了相当 event。優先は同一 note identity 内でのみ適用し、異 identity 間の相対順序は stable merge に委ねる。
- `NoteLedger` の key を `LedgerKey { group, channel, key }` から `NoteIdentity { group, channel, key, note_id: Option<NoteId> }` へ一般化する。`note_id=None` は現行 `LedgerKey` と完全一致し、既存 MIDI1 経路の挙動を変えない。`note_id=Some` を持つ event（plugin ABI 由来の note expression 等、D4 の規則に従う）は独立 identity を持ち、同 pitch の別 note instance と ledger 上で衝突しない。MIDI2 wire 由来の per-note event は `note_id=None` であり、同一 key の同時発音は wire の区別能力どおり共有 identity に留まる（Per-Note Management の結合規則は event 順序で保存され、解釈は consumer/plugin 側）。
- `release_all`・transport discontinuity（Loop / Seek / Stop / device restart）時の全 identity 解放規則を per-note / MPE にも拡張し、hanging note を防ぐ。MPE member channel の解放も allocation lifecycle に従う。
- `MAX_EVENTS_PER_BLOCK`・`INPUT_RING_CAPACITY`・`MAX_PENDING_INPUTS`・`INPUT_DRAIN_MAX` の bounded 契約は変更しない。新 variant も `EventList` の同一上限に従う。
- wire codec（plugin-core）は新 `MidiKind` variant に対応する additive sub-tag を割り当て、未知 sub-tag は従来通り `WireError::Malformed`。L1 wire の version negotiation は impl Slice の関心事とし、旧 decoder が新 sub-tag を受けた場合の振る舞い（Malformed で拒否 = 安全側）を契約として明記する。

### D10: 不変条件

1. MIDI1 契約の凍結: 既存 `MidiEvent` 形状・`MidiKind` 既存 variant の意味・`effective_note_state` / `is_note_off` / `ledger_key` の既存 event に対する結果・merge 順序規則・wire 既存 sub-tag の意味を変更しない。
2. 型混同禁止: MIDI2-only variant を MIDI1-only port/plugin へ silent に届けない。capability 未宣言の feature を使う event は defined skip + counter。
3. 捏造禁止: 未実測の OS/Device/Plugin 対応を Supported と宣言しない。`CapabilityLevel::Verified` / `MidiSupport::Supported` は実測済みのみ。
4. silent conversion 禁止: 幅狭小化・per-note→channel remap・note_id・bank select・attribute 捨ては明示変換 + report 経由のみ。adapter の defined skip は report される。
5. fidelity 表示: 変換結果に `MidiFidelity::Exact` を付けるのは lossless が証明できる場合のみ。`Narrowed`/`Lossy`/`Unsupported` を区別する。
6. bounded/noalloc: RT 経路の全処理は固定容量・割当なし。queue 上限・merge 上限・ledger cap を超える入力は既存規則（drop + counter / synthetic NoteOff）に従う。
7. provenance 保全: native timestamp は `InputStamp` + `ClockDomainId` + `TimestampProvenance` で運び、UMP timestamp も同じ枠組みに載せる。frame 権威は `ClockAnchor` のみ。
8. additive のみ: 新規 crate・破壊的変更・既存 field の意味変更を行わない。

## Data Flow

```text
Device wire (MIDI1 bytes / UMP words)
  → backend decode（MT 判別・group dialect 確定・defined skip + provenance report）
  → TimedInputEvent<MidiEvent>（InputStamp + ClockDomainId + TimestampProvenance）
  → InputStage（map_stamp_to_frame、ClockAnchor 権威）
  → merge_call_events（plan + live、stable・note-off 優先）
  → EventList（MAX_EVENTS_PER_BLOCK bounded）
  → NoteLedger（NoteIdentity key、release_all on discontinuity）
  → adapter 境界（CLAP: Midi/Midi2/NoteExpression/Pckn / VST3: note event + defined skip）
  → Plugin

明示変換（consumer opt-in、配信経路の外）:
  media-core::midi 変換関数 → (events, MidiConversionReport{fidelity, losses})
```

## Non-Functional Constraints

- 依存方向 `media-core ← audio-core / plugin-core ← plugin-bridge ← clap / vst3` を維持。media-core は leaf。
- `unsafe` 不使用。新規型は `Copy`・`Eq`/`Hash` 可能な範囲で derive。
- `#[non_exhaustive]` を enum / 追加予定 struct に付与し、additive 拡張を型で保証する。
- 全公開項目に `**RT contract:**` または通常契約の doc を付ける（既存規約踏襲）。
- 本設計文書の変更は文書のみ。検証は `mise run fmt-check` と prek file hygiene（trailing whitespace / EOF / mixed line endings / YAML / TOML）で足り、Rust test は対象外。

## Implementation Budgets（Slice 1 初回値）

本 Slice で実装した契約骨格の具体的予算。Deferred 表の「変換精度・latency・Queue/RT/Memory/Polyphony 予算」に対する初回確定値であり、実測 Slice で改訂する。全て固定容量・noalloc・`Copy` で、RT 経路に allocation / block を持ち込まない。

| 領域 | 予算 | 実装 |
|---|---|---|
| UMP decode 出力 | 1 packet あたり最大 8 event | `UMP_DECODE_EVENT_CAPACITY = 8`。超過分は emit せず `skipped`/打ち切りで観測可能（silent drop なし）。decode は group あたり 1–2 word の純粋整数処理 |
| UMP decoder 状態 | 16 byte（`[GroupDialect; 16]`） | group 別 dialect を 16 group 分だけ保持。`Copy` 相当の小状態で port/stream ごとに 1 個 |
| UMP encode pending attribute | 128 entry / encoder | `UMP_PENDING_ATTRIBUTE_CAPACITY = 128`。`(group, channel, key)` 宛先ごとに 1 件の `NoteAttribute` を pending 保持し、**同一 frame offset** の次の Note On/Off packet の attribute field へ merge する（attribute→note は same-timestamp の因果契約 — 異なる offset の note とは merge しない）。同一宛先の置換・frame 不一致による失効・table 満杯・block 終了時の孤立 attribute は counted defined skip。CLAP host は block 毎に fresh encoder を使い（`push_events`）、pending attribute は block 内でのみ生存する |
| MPE allocation | zone あたり最大 16 voice | `MpeAllocator.slots: [Option<MpeSlot>; 16]`。member channel は `ChannelSet`（u16 bitset）で最大 15 channel/zone。枯渇は consumer 宣言 policy（`RejectNew`/`StealOldest`）で決定的に処理 |
| 変換 report | loss sample 最大 16 件 | `MIDI_CONVERSION_LOSS_CAPACITY = 16`。超過は `losses_total` counter のみで観測（sample は先頭 16 件を保持） |
| Queue / EventList | 既存上限を継承 | `MAX_EVENTS_PER_BLOCK`・`INPUT_RING_CAPACITY`・`MAX_PENDING_INPUTS`・`INPUT_DRAIN_MAX` は不変。新 `MidiKind` variant も `EventList` の同一上限に従う |
| L1 wire payload | MIDI body 12 byte | `EVENT_WIRE_SIZE = 33` の内訳: frame u32 + kind u8 + routing u8 + sub-tag u8 + payload + reserved u64×2。sub-tag 7–13 を新 variant に割当（`WIRE_VERSION` 15→16 で additive revision として確定）。`NoteExpression` は `note_id` を載せられないため `note_id = None` のみ wire 化（`Some` は reject tag → peer は `Malformed` で安全側拒否） |
| Polyphony | MPE zone ≤15 member channel × 16 allocation | wire protocol 上の polyphony 上限ではなく RF allocator の固定予算。超過は exhaustion policy に従う |
| Timestamp / Clock | 追加コストなし | UMP JR Timestamp は `InputStamp`/`ClockDomainId`/`TimestampProvenance` の既存枠組みに乗せ、decode は stamp を生成しない（device timestamp のみ） |

Latency 影響: decode・transcode・allocation は全て O(1)–O(小定数) の bounded 処理で、block 内の追加 latency は event 数 × 定数時間のみ。変換は consumer opt-in の明示境界であり、通常の配信経路（decode → merge → EventList）には report 生成すら入らない。

## Risks and Trade-offs

| Risk | Trade-off / Mitigation |
|---|---|
| `MidiEvent` 形状凍結により note_id を event 直下に置けない | addressing を新 variant 内に閉じ込め、`NoteTarget` で統一。ledger は `NoteIdentity` で一般化。既存構築コードを壊さないことを優先 |
| per-event dialect を持たないため MIDI2 NoteOn v0 の解釈が heuristic に依存 | `effective_note_state` の v0 規則を「発音持続の heuristic」と明文化し、wire-truth は plugin に保全。実測で区別需要が出たら dialect tag を再検討（Deferred） |
| `AdapterCapability` が `#[non_exhaustive]` でない | field 追加は impl Slice で構築箇所（`capability_for`）を同時更新。読み取り側は影響なし。contract としては additive field を規定 |
| MPE allocator の policy を RF が持ちすぎると consumer の note editor 意味論と衝突 | RF は bounded・決定的な機構のみ。いつ割当・いつ解放するかは consumer。枯渇 policy は consumer 宣言 enum |
| 変換 report の粒度が粗いと loss の追跡が困難 | event 単位 `MidiConversionLoss` + bounded 集約 counter の二段構成。容量は impl Slice で実測に基づき決定 |
| UMP timestamp の時間基準が backend/OS で不明 | `ClockDomainId` 宣言不能なら stamp を昇格させない。WinMM は dwParam2 経路を維持し UMP timestamp を使わない選択肢を残す |

## Deferred Design Concerns

| 項目 | 状態 | 理由 / 次のアクション |
|---|---|---|
| OS backend の UMP 対応 | **未決・要実測** | WinMM（現行選択）は UMP を運ばない。Windows MIDI Services / CoreMIDI / ALSA seq API 等の候補を本 Issue の後続 Slice で PoC・計測して選定。`docs/adr/select-midi-input-backend.md` の再検討が必要。改訂本文の検証方法に従い Windows は仮想 Endpoint / 正規 ABI Test Plugin を優先し、物理機器依存分は未保証範囲を明示するか後続 Issue へ分離 |
| Plugin ABI ごとの UMP / per-note / note expression 実対応 | **未決・要実測** | CLAP は clack に `Midi2Event`・`NoteExpressionEvent` が存在し、canonical→CLAP encode は `UmpEncoder` 経由で `CLAP_EVENT_MIDI2` に実装済み（in-process 検証済み）だが、実 plugin での挙動は未検証。VST3 は UMP 概念自体がなく note expression event（`kNoteExpressionValueEvent`）と noteId の実対応は未検証。検証マトリクスを本 Issue の後続 Slice で Test Backend / 正規 ABI Test Plugin を用いて作成 |
| VST3 への MIDI2 semantic の写像 policy | **未決・要実測** | VST3 に UMP がないため、per-note expression を note expression event へ写すか legacy CC へ落とすかは plugin 実対応次第。silent narrowing を避ける写像規則を実測後に確定 |
| 変換精度・latency・Queue/RT/Memory/Polyphony 予算 | **初回値確定・実測待ち** | Slice 1 で固定容量の初回値を「Implementation Budgets」節に確定（decode 8 event/packet、loss sample 16、MPE 16 allocation/zone、wire body 12 byte）。改訂本文の詳細が要求する実測に基づく精緻化は後続 Slice |
| MIDI system / common / real-time message 語彙 | Deferred | transport 意味論は consumer 領域であり RF の generic scope 外。需要確認後に別 Slice |
| Relative Registered/Assignable Controller（MT `0x4` opcode `0x4`/`0x5`）の canonical variant | Deferred | MIDI2 固有の相対 controller message。需要確認後に variant 追加を検討。現契約では defined skip + counter で、capability も宣言しない |
| SysEx / SysEx8 輸送語彙 | Deferred | `midi_sysex` capability 宣言のみ既存。payload 中立語彙は別 Slice |
| per-event dialect tag | Deferred | D2 の通り現時点では不要。実測で区別需要が出た場合に再検討 |
| wire codec の version negotiation 詳細 | **確定** | 実装済み: `WIRE_VERSION` 15→16 bump。Issue #119 単一最新版方針により交渉機構は追加せず、host/runner は同一 revision を同梱する。sub-tag 7–13 は additive で、codec 層では未割当 sub-tag を従来通り `WireError::Malformed` で拒否（安全側） |
| 型名・module 名の最終確定 | impl Slice | 本書の概念名（`NoteId`/`NoteTarget`/`MpeZone`/`MidiFeature` 等）は契約名。最終命名は実装時に既存規約へ整合させる |
| Acceptance fixture 義務 | (a)–(g) fixture 実装済み・実測項目は後続 Slice | 改訂本文の受入条件に基づく検証 fixture: (a) group 別 dialect 共存、(b) same-frame causal order、(c) Loop/Seek/Stop/hanging note の identity 解放（`NoteLedger`/`chase_span_events`/merge を `NoteIdentity` で一般化 — D9 実装済み）、(d) MPE voice steal/channel allocation の枯渇 policy、(e) note-off 優先が identity 内でのみ効くこと、(f) capability 未宣言 feature の defined skip + counter、(g) 不支持 port/plugin への無断 drop/retarget 防止と Loss/Error・Clock Error・RT NoAlloc/NoBlock・bounded queue の検証は `midi2.rs`/`event.rs`/`transport_bridge.rs`/bridge wiring tests で固定済み。残る実測項目（OS backend UMP PoC、Plugin ABI 実対応、変換予算の実測精緻化）は下記の未決行を参照 |
| 旧 Activation Gate 記述 | 履歴（失効） | 2026-12-11 改訂で廃止。旧本文・コメント・設計文書の Activation 待ち記述は履歴であり、現行の着手条件ではない |

## Verification Notes

本設計文書の変更は文書のみであり、以下を確認した。

- [x] Issue #317 の Generic scope 全項目（UMP/Group、Per-Note ID/Expression、MPE Zone/Channel Allocation、Timestamp/Clock Domain、Backend/Plugin Capability、型混同禁止、provenance、変換 Loss/Unsupported/Explicit、Queue/RT bounded/NoteOff priority/Voice identity）を設計上カバーした。
- [x] 既存 MIDI 1.0 契約（`MidiEvent` 形状・`MidiKind` 既存 variant・ledger・merge・wire sub-tag）を変更しない additive 設計である。
- [x] Issue #317 の 2026-12-11 改訂（旧 Activation Gate・Consumer 実需待ち・Deferred 着手制限の廃止、PoC・予算策定・ADR・実装・検証までの独立進行）を反映し、旧 Activation 待ち記述を履歴として整理した。
- [x] 実測依存項目（OS backend、Plugin ABI 実対応、変換予算）を「未決・要実測」として Deferred 表に明示し、本 Issue の後続 Slice の作業項目として位置付けた。
- [x] UMP MT 値・MT `0x4` word 構造・opcode 割当・per-note mechanism・attribute field・Program Change の bank/flag 構造を一次情報で照合した。根拠: M2-104-UM v1.1.2（AMEI/MMA 公開 PDF、`amei-music.github.io/midi2.0-docs` および `amei.or.jp` ミラー）§7.4 Figures 45–68・Table 8（attribute type）・Appendix A（registered per-note controller index）・Appendix F Table 30（opcode 割当）・§7.4.9 / D.3.4（Program Change の Bank Valid / Bank MSB / Bank LSB）。独立実装として zmidi-ump（上記 figure/table 番号を逐条引用した Rust 実装）と Microsoft MIDI Services SDK `Midi2ChannelVoiceMessageStatus` の opcode 値が一致することを確認した。既存 CLAP adapter（`ruviform-plugin-clap/src/adapt.rs`）の opcode 分岐とも照合し、共有 opcode `0x8`–`0xE` のみを受理し Program Change の bank field を読み捨てる既知 gap を特定した。
- [x] product-neutral である: Synvelis 固有の note editor / take / comp 意味論を RF 語彙に持ち込まず、consumer 領域との境界を `docs/adr/synvelis-driven-generic-execution-boundaries.md` に整合させた。
- [x] 検証: `mise run fmt-check`（`cargo fmt --all -- --check`）と prek file hygiene（trailing whitespace / end-of-file / mixed line endings / YAML / TOML）を Pass させた。Rust test は文書のみの変更のため対象外。
