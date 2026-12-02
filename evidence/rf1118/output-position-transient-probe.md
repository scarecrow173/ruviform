# rf1118 output position transient probe（diagnostic-only）

## 目的と範囲

本 evidence は Issue `scarecrow173/ruviform#1118` の diagnostic-only slice に対応する。前提となる PR `#1130` の schema2/kind4 position source probe を拡張し、32 call 間隔の baseline sampling では取りこぼし得る短期の backward-then-catch-up transient を、negative-step trigger 後の bounded 高密度 emit で捕捉できるようにする。また、WASAPI/audiodg 側の `CorrectPosition` と `AETimestamp` を ETW identity で対応付け、driver raw reversal と upstream re-anchor を分離しやすくする。

本 slice は production 修正ではない。timestamp synthesis、clamping、fresh-QPC 置換、consumer oracle 緩和、position/state/buffer/clock/notification/loopback 挙動の変更は行っていない。無制限 ETW を追加しない。原因層の確定、修正後 regressions:0、修正が隠蔽でないことの証明は本 slice の完了条件ではない。

## driver probe の transient capture

schema version、kind、payload layout は変更していない。

- signature: `RVF1034W`
- schema version: `2`
- kind: `4`（position sample）
- payload size: 208 bytes

従来どおり baseline は stream/surface key ごとに最初の 4 call、その後 32 call ごとに emit する。今回追加した anomaly 経路は、raw QPC、linear position、presentation position のいずれかで enabled call 間の negative step を観測した場合にだけ動く。play/write offset は modulo-buffer cursor なので trigger には使わない。

negative step で burst が inactive なときは trigger event を必ず anomaly class として選択する。burst は 32 call または 250 ms のいずれかを超えると終了する。burst 中は follow-up event を最大 12 件、最短 2 ms 間隔で emit する。burst trigger は key ごと最大 4 回、anomaly emit は最大 64 件、baseline emit は最大 192 件、合計 emit は従来どおり最大 256 件である。trigger 上限超過は `BURST_TRIGGER_CAP_REACHED` flag、emit 上限超過は従来の overflow counter で観測できる。

追加 flags は既存 payload の flags field を使う additive な意味付けである。

- `0x00000080` negative-step trigger
- `0x00000100` burst follow-up
- `0x00000200` burst active
- `0x00000400` burst trigger cap reached

trigger event が overflow/cap により emit できなかった場合は burst を開始しない。trigger cap 到達後の negative step は trigger flag を立てるが emit/overflow 規則は同じであり、無制限にはならない。follow-up emit 間隔は anomaly event の連続密度を抑えるための bounded 制御であり、baseline event と完全に同じ時刻分解能を保証するものではない。

## static RT safety review

- position state の読み取り、previous-value 更新、burst state 更新は既存の `m_PositionSpinLock` 内で行う。
- WMI event emission は spinlock 解放後に行い、既存 lock 順序を変えない。
- 新規 memory allocation、blocking、floating point、registry/file I/O、新規 lock は追加していない。
- production の position 更新、state transition、buffer、clock、notification、loopback 挙動は変更していない。
- negative-step の観測値は補正・単調化・合成せず、そのまま記録する。
- 追加した時刻取得は `KeQueryInterruptTimePrecise` であり、WDK では任意 IRQL で呼び出せる interrupt time API である。戻り値は 100 ns 単位、out 引数の QPC 値は未使用で、emit 間隔判定だけに使う。
- emission には既存 rf1034/rf1118 probe と同じ `IoWMIWriteEvent` 経路を使う。driver compile はローカル toolset 不在のため本 evidence では Unsupported とし、workflow driver-build で確認する。

## CorrectPosition と AETimestamp の pair 規則

`os_endpoint` analyzer は `StartCorrection != 0` の `CorrectPosition` について、±5 ms 以内の最近傍 `AETimestamp` を選ぶ。時間近接だけでは pair にしない。identity は次の規則である。

1. 両方の ETW event に ActivityID がある場合は、ActivityID が完全一致するものだけを pair 候補にする。両方存在して不一致なら process/thread fallback には降りない。
2. 少なくとも一方に ActivityID がない場合だけ、process ID と thread ID が一致するものを `process_thread` pair とする。
3. いずれも一致しない場合は unpaired のまま残す。

pair は orig/new processing start と AE `QPCPos` のどちらか近い方で ±5 ms を判定し、signed delta を両 anchor について記録する。sidecar の `correct_position_ae_timestamp_pairs` には paired/unpaired count、stored count、overflow、identity rule を記録する。output は最大 256 pair に制限する。regression row の `nearby_reanchor_pairs` は、この pair の `CorrectPosition` anchor と callback/reference timestamp の近接だけを示す相関であり、stream identity や因果関係そのものではない。

## os_endpoint decode/correlation

追加した deterministic coverage は次のとおりである。

- 新しい negative-step/burst flags の strict decode と count
- ActivityID/process-thread identity rule、±5 ms pair window、unpaired residual
- regression row への `nearby_reanchor_pairs` 付与
- pair 保存件数上限と overflow

sidecar schema は additive な後方互換拡張であるため `rf1118-output-position-source-correlation/v1` を維持した。consumer 側の既存必須 field は変更せず、event object と pair section を追加しただけである。

## ローカル検証

OS: Windows 11（`MINGW64_NT-10.0-26300`, x86_64）

| command | exit code | result | 備考 |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | canonical fmt lane |
| `mise run check ruviform-audio-test` | 0 | Pass | `cargo check --locked --all-targets -p ruviform-audio-test` |
| `mise run lint ruviform-audio-test` | 0 | Pass | clippy lane |
| `mise run test ruviform-audio-test` | 0 | Pass | package test。件数は PR 本文に記録 |
| `mise run build-vaudio-driver` | 1 | Unsupported | MSBuild は存在するが `WindowsKernelModeDriver10.0` toolset 不在（MSB8020）。driver compile はローカル未検証 |
| `mise run test-os-endpoint-wiring` | 0 | Pass（local harness） | local host 実行。provisioned workflow の runtime Pass とは区別する |

補助的な直接 cargo コマンドは canonical result として扱っていない。実際の exit code と失敗時の修正履歴は PR 本文へ正確に転記する。

## workflow_dispatch handoff

Worker は `virtual-audio-driver-probe.yml` の workflow_dispatch を実行していない。provisioned 実走、run watch、artifact download、artifact 解釈は Coordinator handoff であり、本 evidence では `NotRun` とする。

対象 branch/ref: `bug/1118-output-position-transient-probe`

artifact 解釈では少なくとも次を確認する。

- driver-build stage が変更後の schema2/kind4 実装を compile できたか
- os-endpoint-wiring stage、raw ETL/XML、artifact 欠損、cleanup leftovers/errors
- driver position source event の decode count、surface 別 count、suppressed/overflow/fire-error count
- negative-step trigger、burst follow-up、burst active、burst trigger cap の件数と key ごとの上限遵守
- baseline と anomaly event が合計 256/key を超えていないこと
- effective regression の有無
- driver raw QPC/linear/presentation negative step の有無と stream lifecycle との関係
- identity-matched `CorrectPosition`/`AETimestamp` pair、unpaired residual、regression との時間距離
- absence / bounded non-reproduction を原因層確定や修正証拠と混同していないか

非再現だけを理由に反復しない。前回 artifact を確認するまで次を dispatch しない。並行 dispatch はしない。

## 解釈限界と残存仮説

- burst follow-up が transient を高密度に観測しても、2 ms 未満の変化や trigger 前の最初の backward edge は完全には捕捉できない。
- trigger cap/anomaly cap/emit cap に達した後は negative step が残っていても event が出ない。counter と flags を absence と区別して読む。
- linear/presentation/raw QPC negative step は stream lifecycle reset と分離して解釈する必要があり、flag だけで defect と断定しない。
- identity-matched pair は upstream re-anchor witness の強い整理だが、WASAPI/audiodg 内部の因果証明ではない。
- regression row との時間近接は stream identity を保証しない。endpoint facts、stream token、process/thread/ActivityID の不足がある限り attribution は partial である。
- driver compile と provisioned runtime artifact は未検証であり、最強仮説は引き続き backend timestamp 層の position↔QPC correlation re-anchor だが、本 slice は attribution を完了しない。
