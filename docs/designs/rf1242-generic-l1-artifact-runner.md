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
| artifact identity | `ArtifactSha256` / `PluginArtifactIdentity::BinarySha256` | host が launch 構築時に測定し、child は module load/entry hook/factory scan に入る前に path bytes を再測定して照合。load 後は adapter provenance でも再照合する。mismatch は pre-Hello exit |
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

## threat model: artifact path TOCTOU

runner は load 前に artifact bytes を読み、期待 SHA-256 と一致しない場合は module entry hook、`GetPluginFactory`/`clap_entry`、scan のいずれにも到達しない。これは「検証前に不特定 artifact の code が実行される」缺陷を塞ぐ境界である。

ただし、path-based loader の構造上、load 前測定と OS loader による再オープンの間には残存する time-of-check/time-of-use race がある。artifact が測定後・load 前に置き換えられた場合、runner は load 後 provenance で不整合を検出するが、その時点では OS loader や entry hook が既に実行されている可能性がある。same file handle を loader へ直接渡せる portable API は VST3/CLAP loader 境界にない。canonicalized staging copy は plugin 隣接 resource 解決を壊し得るため、この slice では暗黙 fallback として採用しない。

したがって現行 contract の信頼境界は「host が artifact を安定で保護された staging location に置き、spawn 中に第三者が書き換えられないこと」である。runner は破損・誤指定・通常の mismatch を fail-closed に拒否するが、同一 local writer による active race 完全防御はまだ保証しない。強い封じ込めが必要な production slice は、OS が提供する署名/検証済み package、immutable artifact store、または loader が同一 handle/descriptor を受け取る ABI 経路を別途設計する必要がある。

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
