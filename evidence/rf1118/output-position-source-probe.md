# rf1118 output position source probe（diagnostic-only）

## 目的と範囲

本 evidence は Issue `scarecrow173/ruviform#1118` の diagnostic-only slice に対応する。目的は、consumer-visible output timestamp の backward-then-catch-up について、driver raw position/QPC 自体の逆行と、WASAPI/audiodg/cpal 側の position↔QPC correlation re-anchor を分離する観測面を追加することである。

本 slice は production 修正ではない。timestamp synthesis、clamping、fresh-QPC 置換、consumer oracle 緩和、position/state/buffer/clock/notification/loopback 挙動の変更は行っていない。原因層の確定、修正後 regressions:0、修正が隠蔽でないことの証明は本 slice の完了条件ではない。

基底 SHA は `cb7d28023af87168d08b7489d68f2010fd49f8f2`（`fix(plugin-test)... #1127`）である。対象実装 SHA は本ファイルを含む branch head であり、evidence 内に自己参照 SHA を埋めるとコミットハッシュが変わるため、正確な head SHA は PR 本文に記録する。

## 実装した driver probe

対象は主に `CMiniportWaveRTStream::GetPosition` であり、境界区別のため `GetPresentationPosition` が使う `GetPositions` 経路も additive に観測する。`SetState` 内部の位置更新用 `GetPositions(NULL, NULL, NULL)` は probe surface `NONE` であり、通常の読み取り surface と混同しない。

新しい WMI/ETW payload は既存 rf1034 probe に additive な schema/version である。

- signature: `RVF1034W`
- schema version: `2`
- kind: `4`（position sample）
- payload size: 208 bytes
- call surface: `1=GetPosition`、`2=GetPresentationPosition`
- stream state、capture/pin/device type、stream token
- raw QPC、QPC frequency
- linear/presentation position、play/write offset
- call index、emit index、previous call index、previous raw QPC/positions/offsets
- global な position probe call/suppressed/overflow/emit/fire-error counter
- negative-step flags: raw QPC、linear、presentation、play、write
- runtime flags: probe enabled/registered/logger handle、emit cap reached

既存 schema `0x2001` の意味は変更していない。schema1 の 120-byte control/callsite payload も変更していない。schema2/kind4 を使うことで、旧 run と新 run を混同しない。

## bounded/sampled 規則

probe は stream/surface ごとの状態を持ち、最初の 4 回、その後 32 回ごとに emit する。1 key あたり最大 256 event に制限する。非選択 call は suppressed counter、上限到達後の選択 call は overflow counter に記録する。probe 無効時は従来どおり観測不能であり、event 0 件を「発火なし」や「driver 無関係」の証拠として扱わない。

stream token は process/driver lifetime 内で単調に採番し、stream object ごとの系列を区別する材料に使う。endpoint facts だけでは stream 同一性を証明しない。

## static RT safety review

- position state の読み取りと previous-value 更新は既存の `m_PositionSpinLock` 内で行う。
- WMI event emission は spinlock 解放後に行い、既存 lock 順序を変えない。
- 新規 memory allocation、blocking、floating point、registry/file I/O、新規 lock は追加していない。
- production の position 更新、state transition、buffer、clock、notification、loopback 挙動は変更していない。
- probe 無効時は raw QPC/position を補正・単調化・合成しない。probe 有効時も観測値をそのまま記録し、補正しない。
- `GetPosition` で stream state が `RUN` でない場合だけ、probe 有効時に観測用の raw QPC を追加取得する。これは返す position/offset や `UpdatePosition` の挙動を変更しない。
- emission には既存 rf1034 probe と同じ `IoWMIWriteEvent` 経路を使う。call path の IRQL は既存 probe と同じ前提であり、本 slice では新しい OS service 呼び出し種別を追加していない。

## os_endpoint decode/correlation

`crates/ruviform-audio-test/tests/os_endpoint.rs` に次を追加した。

- schema version 2 / kind 4 / exact 208-byte payload の strict decode
- short/long payload、wrong schema、wrong kind を malformed として拒否する deterministic unit test
- stored event 数の bounded overflow test
- sampling counter、negative-step flags、emit-cap flag の decode test
- `*-output-position-source-correlation.json` sidecar

correlation sidecar の schema は `rf1118-output-position-source-correlation/v1` である。regression callback ごとに、近傍の driver source-side sample、既存 schema `0x2001` render/capture event、nonzero CorrectPosition、AETimestamp を別々に記録する。driver raw negative step count と CorrectPosition/AETimestamp re-anchor witness count は別レーンであり、同一視しない。

play/write offset は modulo buffer cursor なので、negative-step flag は単なる wraparound と lifecycle reset を含みうる。linear/presentation/raw QPC の negative stepも stream lifecycle と分離して解釈する必要があり、flag だけで defect と断定しない。QPC ns conversion は `floor(raw_qpc * 1e9 / qpc_frequency)`、callback ns は cpal/WASAPI 側の QPC-derived timestamp と仮定した相関であり、ETW perf clock と host `Instant` の calibration は未解決である。

## ローカル検証

OS: Windows 11（`MINGW64_NT-10.0-26300`, x86_64）

| command | exit code | result | 備考 |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | `cargo fmt --all` で整形後に canonical check 通過 |
| `mise run check ruviform-audio-test` | 0 | Pass | `cargo check --locked --all-targets -p ruviform-audio-test` |
| `mise run lint ruviform-audio-test` | 0 | Pass | clippy lane 通過 |
| `mise run test ruviform-audio-test` | 0 | Pass | os_endpoint 37 passed / 3 ignored を含む package test 通過 |
| `mise run build-vaudio-driver` | 1 | Unsupported | MSBuild は存在するが `WindowsKernelModeDriver10.0` toolset 不在（MSB8020）。driver compile はローカル未検証。workflow driver-build で検証必要 |
| `mise run test-os-endpoint-wiring` | 0 | Pass（local harness） | 3 ignored tests が local host で実行され pass。ただし provisioned workflow の os-endpoint runtime Pass とは区別する |

補助的な直接 cargo コマンドは canonical result として扱っていない。`git diff --check` は exit 0 だった。

## workflow_dispatch handoff

Worker は `virtual-audio-driver-probe.yml` の workflow_dispatch を実行していない。provisioned 実走、run watch、artifact download、artifact 解釈は Coordinator handoff であり、本 evidence では `NotRun` とする。

対象 branch/ref: `bug/1118-output-position-source-probe`

serialization 確認:

```sh
gh run list --repo scarecrow173/ruviform --workflow virtual-audio-driver-probe.yml --status in_progress --json databaseId,headBranch,headSha,createdAt
gh run list --repo scarecrow173/ruviform --workflow virtual-audio-driver-probe.yml --status queued --json databaseId,headBranch,headSha,createdAt
```

1 回だけの dispatch:

```sh
gh workflow run virtual-audio-driver-probe.yml --repo scarecrow173/ruviform --ref bug/1118-output-position-source-probe
```

watch:

```sh
gh run watch RUN_ID --repo scarecrow173/ruviform --exit-status
```

artifact 解釈では少なくとも次を確認する。

- driver-build stage が schema2/kind4 実装を compile できたか
- os-endpoint-wiring stage、raw ETL/XML、artifact 欠損、cleanup leftovers/errors
- driver position source event の decode count、surface 別 count、suppressed/overflow/fire-error count
- effective regression の有無
- driver raw QPC/linear/presentation negative step の有無と stream lifecycle との関係
- schema `0x2001`、CorrectPosition、AETimestamp との時間相関
- absence / bounded non-reproduction を原因層確定や修正証拠と混同していないか

非再現だけを理由に反復しない。前回 artifact を確認するまで次を dispatch しない。並行 dispatch はしない。

## 解釈限界と残存仮説

- driver event が 0 件でも、probe 無効、capture/emit path 欠損、sampling、artifact 欠損を区別できない限り driver 無関係とは言えない。
- effective regression が出なくても bounded non-reproduction であり、修正証拠ではない。
- driver raw position/QPC が単調でも、WASAPI/audiodg/cpal の correlation re-anchor は排除できない。
- driver raw negative step が観測されても、stream lifecycle reset、modulo cursor wraparound、surface 系列の違いを分離するまでは root cause と断定しない。
- cpal conversion、adapter pass-through、consumer harness は直接証拠がない限り unresolved のままである。
- 最強仮説は引き続き backend timestamp 層の position↔QPC correlation re-anchor だが、本 slice は attribution を完了しない。
