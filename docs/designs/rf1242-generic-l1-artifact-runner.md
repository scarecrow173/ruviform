# rf#1242 generic L1 artifact runner contract（第一 slice）

## 目的

production が arbitrary explicit plugin artifact を child process で serve できるようにする。現行の `ruviform-plugin-{vst3,clap}-l1-runner` は compile-time fixed fixture runner であり、runner 同居 path または env override から fixture を解決する test/compatibility 経路に留める。この slice では Docked editor attach を実装しない。

## 形状

adapter/format ごとの generic runner を採用する。

- `ruviform-plugin-vst3-artifact-runner`
- `ruviform-plugin-clap-artifact-runner`

単一 runner にしない理由は、artifact の dlopen/scan/instantiate が各 adapter crate の unsafe/ABI 境界に所属するためである。host 層へ adapter 依存を逆方向に持ち込まず、VST3/CLAP それぞれの loader 責務を既存の `host` bridge に閉じる。

## typed contract

`ruviform-plugin-core::L1ArtifactLaunch` が process boundary の artifact 契約を持つ。

| 次元 | typed contract | fail-closed 境界 |
| --- | --- | --- |
| plugin artifact path | `L1ArtifactLaunch::artifact_path()` | 読めない path は host 側 `measure` または child load で失敗。runner 同居 path/env fallback はない |
| artifact identity | `ArtifactSha256` / `PluginArtifactIdentity::BinarySha256` | host が launch 構築時に測定し、child が adapter の load provenance と照合。mismatch は pre-Hello exit |
| adapter identity | `AdapterIdentity` | argv の identity と runner compile-time identity、factory provenance の ABI を照合。mismatch は pre-Hello exit |
| plugin descriptor/id | `PluginDescriptor`（`L1ArtifactLauncher`） | 既存 L1 handshake が child `Scan` descriptor と field-match しない場合 spawn を失敗させる |
| wire protocol version | `L1RunnerProtocolContract::wire_version()` = `wire::WIRE_VERSION` | 既存 `Hello` exact-version gate。negotiation range はない |
| frame-indexed PCM contract | `L1RunnerProtocolContract::frame_indexed_pcm_contract()` = `L1PcmDeliveryContract::FrameIndexedPcmV1` | endpoint attach の explicit opt-in。legacy への暗黙 downgrade/upgrade はない |
| GUI capability | `L1GuiCapabilitySource::ChildHello` | child `Hello.capabilities` のみが権威。launcher は capability を推測せず、floating を Docked pass に昇格しない |

argv は固定順序・固定 arity のみである。

```text
--ruviform-plugin-artifact <path>
--ruviform-plugin-artifact-sha256 <64 lowercase hex chars>
--ruviform-plugin-adapter-identity <adapter-token>
```

`ruviform-plugin-export::run` は従来どおり compile-time embedded plugin binary 向けで argv を拒否する。arbitrary artifact 経路だけが `run_artifact` を使う。

## host 側 launcher

`ruviform-plugin-host::L1ArtifactLauncher` は descriptor、runner program、measured artifact launch、固定 protocol contract を束ね、既存の `OutOfProcessSpec` へ lowering する。これは新しい spawn 機構ではなく、`OutOfProcessSpec::args` に canonical launch argv を入れる typed constructor である。isolation、timeout、lookahead は既存 spec field のまま調整できる。

## unsupported / mismatch

次は全て fail-closed であり、serve しない。

- path missing/unreadable
- adapter が load/scan できない artifact
- adapter scan結果が空
- adapter load provenance 不在
- adapter identity mismatch
- artifact SHA-256 mismatch
- descriptor/id mismatch（host handshake）
- wire version mismatch（host Hello gate）

## 残件

- `OpenGuiMode::Docked` の typed 実装、native container attach、resize/close/focus
- plugin 個別の GUI capability を動的に報告する仕組み
- 大規模 artifact の streaming digest（現状は既存 adapter provenance と同じく bounded ではない全ファイル read）
- VST3/CLAP 以外の adapter
