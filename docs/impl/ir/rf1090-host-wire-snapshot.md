---
id: "IMPL-rf1090hostwiresnapshot"
type: "impl"
status: "completed"
title: "rf#1090 host/wire parameter snapshot implementation record"
created: "2026-11-30"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implements:
    - "docs/specs/rf1090-postattach-param-contract.md"
    - "docs/designs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
  depends-on:
    - "docs/impl/ir/rf1090-param-core-vocabulary.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1090 — host/wire parameter snapshot implementation record

## Summary

implementation boundary 2 として、post-attach parameter snapshot の host/wire contract を実装した。`Plugin::enumerate_parameters` の additive non-RT hook、L0/L1 の snapshot query/refresh verb、instance 単位 registry、wire v13 strict codec、capability negotiation、production L1 audio runner の registry/dispatch/Hello advertisement を追加した。bridge token/binding validation、VST3/CLAP adapter scan、dynamic fixture、negative matrix、RT runtime proof、`evidence/rf1090/` には触れていない。

## 変更点

### `ruviform-plugin-core`

- `Plugin::enumerate_parameters(&mut self)` を追加した。default は `Err(HostError::Unsupported)` であり、static-only plugin を意味する。`ErasedPlugin` mirror と `erase` 経路は hook を lossless に forward する。legacy `Plugin::params()` は static discovery/pre-attach UI の view として維持し、意味・戻り値を変えていない。hook は RT surface に置いていない。
- `CapabilityGeneration::from_wire_raw` を crate-internal に追加した。raw zero を拒否する wire reconstruction専用で、consumer/plugin が任意 generation を mintする public API は増やしていない。`ParameterSnapshot::new` も crate-internal化し、wire decodeだけが validated rows から snapshotを再構成できる。
- `WIRE_VERSION` を 12 から 13 へ additive bumpした。最新 main `f4d1334e` では command tag 34、reply tag 13、capability bit 2 まで使用済みだったため、command tag 35/36、reply tag 14、capability bit 3 (`0x8`) を割り当てた。
- `Command::GetParameterSnapshot` (tag 35)、`Command::ReenumerateParameters` (tag 36)、`Reply::ParameterSnapshot` (tag 14)、`WIRE_CAPABILITY_PARAMETER_SNAPSHOT` (bit 3) を追加した。`WIRE_CAPABILITIES_ASSIGNED`、version comment、tag table、encode/decode、reply round-trip、unknown-bit reject を同じ割当てに更新した。
- snapshot status/rows の wire codecを追加した。`Current` は generation、enumeration revision、owned rows、`Invalidated` は last generationと reason、`Unsupported`/`Unknown` は discriminantだけを losslessに表現する。owned rowsを `&'static` へ偽造していない。

### `ruviform-plugin-host`

- `HostCommand::GetParameterSnapshot { handle }`、`HostCommand::ReenumerateParameters { handle }`、`HostReply::ParameterSnapshot { status }` を additive に追加した。既存 command/reply constructor signature は変えていない。
- L0 `InProcessHost` の instance へ `ParameterGenerationTracker` を持たせた。query は trackerの immutable statusを cloneするだけで plugin hookを呼ばない。refreshだけが non-RT command threadで hookを呼び、complete scanを core trackerへ渡す。
- successful `Initialize` commit後に initial scanを1回行う。scan-capable pluginでは hook結果を使い、`Unsupported` では legacy `params()` から generation 1を構成する。その他の hook failureや invalid publicationは `Initialize` を失败へ潰さず、trackerを `Unknown` のまま残す。explicit refreshが retry surfaceである。
- explicit refreshで `Unsupported` は `HostError::Unsupported` として伝播する。invalid tableや tracker exhaustionは `HostError::PluginFailed` で fail-closedとし、直前 publicationを変更しない。
- `drain_param_notices` で新しく drainした `RescanRequested` を instance-local trackerへ反映する。`VALUES`/`INFO`/`TEXT`/`LATENCY`/`MIDI_CC`/`KEYSWITCH` だけの noticeは非 structural、`ALL`/`RELOAD`/`IO`/`OTHER` または未知 bitを含む noticeは conservativeに structural invalidationとする。drain自体は scanしない。
- composite hostで L0/L1共通の handle routing、wire mapping、reply-kind checkingを実装した。`GetParameterSnapshot`/`ReenumerateParameters` は `Reply::ParameterSnapshot` だけを受理し、kind mismatchは `HostError::Ipc` とする。
- L1 proxyでは capability bit未広告 childへ snapshot familyを送らず `HostError::Unsupported` を返す。bitは mechanism capabilityであり、個別 pluginの dynamic scan supportの証拠ではない。
- `l1-test-worker` は child-side registryを持ち、initialize後に deterministic static tableを generation 1で publishする。queryは registryを返し、refreshは static-onlyなので wildcardの `Unsupported` に委ねる。Helloで snapshot mechanism bitを advertiseする。

### `ruviform-plugin-export`

- production audio L1 runnerの instance registryへ `ParameterGenerationTracker` を追加した。queryは plugin hookを呼ばず、explicit refreshだけが panic-catching `guarded` 経路で hookを呼ぶ。
- successful `Initialize` commit後に initial scanを行う。scan-capable pluginでは hook結果、`Unsupported` では static fallback、その他 failure/panicは `Unknown` を維持する。hook panicを成功扱いにしない既存方針を維持する。
- audio runnerの Helloに `WIRE_CAPABILITY_PARAMETER_SNAPSHOT` を追加した。video runnerは引き続き `capabilities == 0` であり、audio parameter verbは video runnerへ紛れ込ませていない。
- reference `GainPlugin` に `enumerate_parameters` を実装し、`GAIN_PARAMS` から owned rowsを返す。`tests/l1_runner_e2e.rs` で generation/revision/rows/status が wire往復で失われないことを検証する。
- lease拡張で許可された `tests/l1_video_runner_e2e.rs` では、cross-kind audio Hello期待値に bit 3を追加した。video runner自体の期待値や dispatch方針は変更していない。

## 採用/不採用

- **採用: core trackerへの委譲** — generation進行、display-only分離、structural invalidation後の fingerprint-identical publication、lineage/tombstone、overflow fail-closed、invalid table非公開は `ParameterGenerationTracker` の単一実装へ委譲した。host/runnerに generation policyを複製していない。
- **採用: static-only fallbackは initial scan限定** — `enumerate_parameters` が `Unsupported` の initial scanだけ legacy `params()` から generation 1を構成する。explicit refreshは static fallbackせず `Unsupported` を返す。scan-capable pluginの live scanを load-time cacheで偽装しない。
- **採用: queryは registry read** — query経路は plugin objectに触れず、scan hook・IPC・allocationを新たに行わない。RT callbackから query/refreshを呼ぶ経路も追加していない。
- **不採用: `BindingGeneration` の流用** — target rebind epochと parameter capability epochを合成していない。
- **不採用: public generation mint API** — wire受信値の reconstructionは core内部に閉じた。consumer/pluginが任意 generationを mintする APIは追加していない。
- **不採用: adapter initial scan timingの確定** — 本 sliceは real VST3/CLAP adapter hookを実装しない。hook-capable mockと static-only fallbackの host semanticsだけを deterministicにし、adapter固有の init後 scan timingは後続 sliceに残す。

## strict decode表

| input class | verdict |
| --- | --- |
| unknown command/reply/status/invalidation discriminant | `Malformed` |
| unknown `Hello.capabilities` bit | `Malformed` |
| trailing frame payload / unknown field bytes | 既存 frame decode方針どおり fail-closed |
| row countが `MAX_PARAMETER_SNAPSHOT_ROWS` 超過 | `LimitExceeded` または bounded-field failure |
| over-bound string/vector | `LimitExceeded` または `Truncated`（readerの残量境界に従う） |
| duplicate `ParamId` / reserved id `u32::MAX` | `Malformed` |
| non-finite range/default、reversed range | `Malformed` |
| unknown `ParamFlags` bit | `Malformed` |
| generation raw zero、revision zero、`generation > revision` | `Malformed` |
| decode後の invalid table | publishせず `Malformed` |

成功扱いや partial publicationへ潰す経路はない。decodeされた rowsは `validate_parameter_table` で再検証し、valid complete tableだけが trackerへ publishされる。

## Verification

最終検証は canonical mise laneで記録する。OSは Windows（git bash環境）。cargo 単独実行は補助証拠（canonical = mise）であり、ここでは verdictを主張しない。

| command | OS | exit code | verdict |
| --- | --- | ---: | --- |
| `mise run fmt-check` | Windows | 0 | Pass |
| `mise run check ruviform-plugin-core` | Windows | 0 | Pass |
| `mise run lint ruviform-plugin-core` | Windows | 0 | Pass |
| `mise run test ruviform-plugin-core` | Windows | 0 | Pass（165 unit tests、11 `param_snapshot` tests、14 `transport_scheduler` tests、8 `video_contract` tests、37 doctests、2 compile-fail doctests） |
| `mise run check ruviform-plugin-host` | Windows | 0 | Pass |
| `mise run lint ruviform-plugin-host` | Windows | 0 | Pass |
| `mise run test ruviform-plugin-host` | Windows | 0 | Pass（host unit/integration/doc testsすべて Pass、manual probe 6件は既存 ignore） |
| `mise run check ruviform-plugin-export` | Windows | 0 | Pass |
| `mise run lint ruviform-plugin-export` | Windows | 0 | Pass |
| `mise run test ruviform-plugin-export` | Windows | 0 | Pass（11 unit tests、29 audio runner E2E、20 video runner E2E、2 doctests） |
| `mise run check-l1-real-plugin` | Windows | 0 | Pass |
| `mise run lint-l1-real-plugin` | Windows | 0 | Pass |
| `mise run test-l1-real-plugin` | Windows | 0 | Pass（既存 real ABI lane regression proof。dynamic parameter fixture positive evidenceではない） |

最終検証前に `origin/main` を fetchし、base `f4d1334ef22af7b9781b27166c763512e8b1f44c` から upstream更新がないことを確認した。merge差分はなく、`Cargo.lock` の再生成は行っていない。

## 残件

- AC2: VST3/CLAP test fixtureで deterministic な parameter removal/re-enumerationを発生させる実装。
- AC3: production ABI経路の stale write typed reject/no-misdelivery negative matrixと両 ABI検証。
- AC4: bridge write validationと production ABI evidenceを含む runtime generation reject区別。本 sliceは host/wire基盤のみ。
- AC5: RT callback内で blocking re-enumerationしないことの実装検証/runtime proof。
- AC6: 正規 mise laneの両 ABI実行証拠と `evidence/rf1090/` artifact。
- VST3/CLAP adapter initial snapshot/scan/fail-closed handling、`infos.leak()` load-time cacheの置換。
- bridge token/binding validation、control-plane invalidation、plan stamping。
- `test-l1-real-plugin` は本 sliceでは既存 real ABI laneの regression proofであり、dynamic parameter fixtureの positive evidenceではない。
- docs index（`docs/**/README.md`）は生成物であり、Coordinator が統合時に整備する。
