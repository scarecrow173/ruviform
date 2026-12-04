# rf#1118 removal wait strong-evidence validation

Status: recorded  
Date: 2026-12-04  
対象 Issue: rf#1118（tracking、close しない）

この evidence は、`Invoke-FaultCases.ps1` の sequential remove/recreate fallback が Kernel-PnP diagnostic channel の strong evidence と weak terminal evidence の両方を観測したときだけ recreate へ進むことを、EXT-L3 `virtual-audio-driver-probe` で検証した記録です。driver production semantic は変更していません。

## 検証した wait contract

- strong evidence: `Microsoft-Windows-Kernel-PnP/Device Enumeration Diagnostic` channel の event id 832（End removal）で、`Device` が remove した旧 devnode instance id と完全一致し、event time が remove invocation 以降であること。
- weak evidence: 旧 devnode が absent または `Present=false` であり、known `SWD\MMDEVAPI` render/capture endpoint も absent、`Present=false`、または OK な present interface を持たないこと。
- budget: overall timeout 15 秒、poll interval 500 ms。ready 後に stream close を確認する observed file の後から開始する。
- recreate gate: strong evidence と weak terminal state の両方を観測した場合だけ recreate する。
- timeout は製品 Pass/Fail に読み替えない。observability failure は Unsupported、evidence timeout は NotRun、channel unavailable・event query unavailable・weak polling unavailable・recreate blocked・recreate failed を分けて記録する。
- lifecycle ETW の `AdapterDestroyEnter` / `AdapterGuardReleaseEnd` は live gate に使わず、post-hoc corroborating evidence として照合する。

## 実行した EXT-L3 run

| run | SHA | artifact | digest | 用途 |
| --- | --- | --- | --- | --- |
| [47277972764](https://github.com/scarecrow173/ruviform/actions/runs/47277972764) | `d9e1f896ff42caa5a42278299453edc94cef46f4` | `15815026574` / `virtual-audio-driver-probe-windows-2025-attempt-1` | `sha256:323af19fd2878eac6718f1b592985bac08e2627b07695eb0406ca196de6913b7` | main 相当 harness の検証 |
| [47282705800](https://github.com/scarecrow173/ruviform/actions/runs/47282705800) | `d1e09c2a3abdebe8855571f1ec19b781aecbbded` | `15817017033` / `virtual-audio-driver-probe-windows-2025-attempt-1` | `sha256:dc9c2d2ce8b910c4a89d7c72790baeb76fdcc9e1689e039ffd214a8e4a0134fb` | harness 欠陥修正後の 2 本目 |

両方とも `workflow_dispatch`、Windows 2025、同時実行 1 本、workflow conclusion success。`gh run watch --exit-status` の出力は `gh-run-watch-47277972764.txt` と `gh-run-watch-47282705800.txt` に保存した。合計 2 本で打ち止め、追加 rerun はしていない。

## harness 欠陥と修正

run 47277972764 では、ETW には event id 832 `End removal of ROOT\MEDIA\0000` が存在した一方、eventlog query は空で `strong-terminal-timeout` となった。Microsoft の analytic/debug channel contract では、circular backing file を使う channel は disable してから query する必要がある。従来 harness は circular channel を enabled のまま query していたため、strong evidence の観測条件を構成できていなかった。

修正は harness のみ:

- Kernel-PnP diagnostic channel を device-loss scenario の PnP stimulus 前に有効化する。
- circular channel を enabled のまま query せず、bounded capture の後に channel を元の disabled 状態へ戻してから query する。
- channel 復旧後に `restored_enabled=false` を確認し、復旧できなければ Unsupported にする。
- `Get-WinEvent -FilterHashtable StartTime` の秒境界丸めに依存せず、event `TimeCreated` が remove invocation 以降かを exact post-filter する。除外数は `excluded_before_since_count` に記録する。
- wait predicate、budget、recreate gate、driver production semantic は変更しない。

ローカル検証は `local-powershell-selftest.json` のとおり。parser `parse_errors=0`、AST 抽出 self-test、exact device/since filter、capture disable 後 query の satisfied path、pre-existing circular channel の Unsupported、missing channel への `wevtutil /e:true /q:true` が exit 15007 まで進むことを確認した。

## run 47277972764 の分類（1 本目）

対象 SHA `d9e1f896ff42caa5a42278299453edc94cef46f4`。詳細は `classification-47277972764.json` と `run-47277972764/`。

- trigger: disable は veto され、remove/recreate fallback が成立。remove は成功。
- strong evidence: eventlog query は observable だが空。ETW には remove invocation 以降の exact devnode event 832 が 2 件あった（`etw-event832-correlation-47277972764.json`）。これは製品 timeout ではなく harness query 境界の欠陥。
- weak evidence: 旧 devnode/render/capture endpoint とも absent で terminal。
- verdict: `strong-terminal-timeout`、case verdict `NotRun`、recreate blocked。recreate が未実行である gate 理由は artifact で追える。
- endpoint/capture reopen: recreate 未実行のため NotRun。
- MIDI disappearance: 観測。recovery は recreate blocked のため NotRun。
- 非回帰: permission_denial_audio Pass、xrun_probe Pass、endpoint/MIDI/roundtrip/os-endpoint/native/cpal probes は ok。`capture-overflow-drop-input=Fail` は既存の xrun-cases 観測で、この harness 変更による回帰とは判断していない。
- cleanup: `primitive_status=ok; detail=OK; leftovers=0; errors=0`。

この 1 本目は harness 実装欠陥で strong evidence の観測条件を構成できなかったため、タスク条件に従い最小修正・ローカル検証後に 2 本目だけを実行した。製品失敗・timeout・観測不能を理由にした rerun ではない。

## run 47282705800 の分類（2 本目、修正後）

対象 SHA `d1e09c2a3abdebe8855571f1ec19b781aecbbded`。詳細は `classification-47282705800.json`、`etw-correlation-47282705800.json`、`run-47282705800/`。

### strong/weak wait と recreate gate

- trigger: disable は失敗し、remove/recreate fallback が成立。remove invocation は `2026-12-04T06:45:40.0989030Z`、remove は成功。
- strong evidence: **Pass**。event id 832、record id 6、`time_utc=2026-12-04T06:45:40.1265223Z`、`Device=ROOT\MEDIA\0000` exact match。remove invocation から 27.6193 ms 後。`excluded_before_since_count=0`。
- query 経路: channel は `Circular`、wait 後に disable してから query（`query_phase=after-capture-disable`）。`restore_exit=0`、`restored_enabled=false`。
- weak evidence: 旧 devnode/render/capture endpoint とも absent で terminal。2 poll、elapsed 1111 ms。
- removal wait verdict: `satisfied` / `kernel-pnp-removal-end-and-weak-terminal-observed`、`recovery_allowed=true`。
- recreate: gate 成立後に実行されたことが timeline で追える。begin `2026-12-04T06:45:54.231669Z`、end `2026-12-04T06:45:54.501760Z`、new instance id `ROOT\MEDIA\0001`、INF bind success。

したがって、「strong+weak terminal evidence を両方観測したときだけ recreate へ進む」という harness の gate 動作は EXT-L3 で Pass と分類する。

### recreate後の driver start と endpoint/capture reopen

recreate の devnode create/bind は成功したが、driver start は成功しなかった。

- `pnputil` after restore/after recovery: `ROOT\MEDIA\0001` は `Problem Code 10 (CM_PROB_FAILED_START)`、`Problem Status 0x80000011`。
- lifecycle ETW: `StartDeviceExit` は `2026-12-04T06:45:54.4365152Z`、status `0x80000011`。
- 同じ start で `AdapterGuardDecision PreviousInstances=1`。
- 旧 adapter の `AdapterGuardReleaseEnd` は `2026-12-04T06:45:54.4421446Z` で、`StartDeviceExit` より **5.629 ms 後**。
- さらに ETW では `ROOT\MEDIA\0000` の後続 event 832 が `2026-12-04T06:45:54.4381896Z` にあり、これも recreate begin 後だった。

この post-hoc evidence は、eventlog strong evidence の観測経路が成立した一方で、**event 832 + weak terminal evidence は adapter lifecycle quiescence を保証しなかった**ことを示す。したがって次のように分類する:

| 項目 | 分類 | 根拠 |
| --- | --- | --- |
| strong evidence observation / recreate gate | **Pass** | exact event 832 + weak terminal を観測し、その場合だけ recreate へ進んだ |
| recreate execution | **実行済み** | gate 後に begin/end、new instance id `ROOT\MEDIA\0001` が artifact で追える |
| recreated driver start | **recreate-start-failed** | Problem Code 10 / `0x80000011`、guard release が start より 5.629 ms 後 |
| endpoint surface re-enumeration | **not-re-enumerated-after-recreate-start-failed** | 45 秒 bounded recovery で audio pair 0、MIDI loopback absent、AudioEndpoint connected 0。timeout 単独ではなく failed start と結び付けて記録する |
| capture reopen recovery | **Unsupported** | endpoint surface 0 のため reopen を測定できず、Rust case は `no-input-devices-on-this-host` で Unsupported |
| 真に sequential な recovery capability | **NotRun** | 実際の adapter guard release 後の recreate ではなかったため、sequential recovery capability はこの run では測定できていない |

`device_loss_audio` の結果は `Unsupported` で、`typed-invalidation-not-surfaced;-recovery_observation_no-input-devices-on-this-host`。typed stream invalidation は従来どおり surface していない。endpoint surface の欠測を capture reopen の製品 Pass/Fail に読み替えていない。

### MIDI・非回帰・cleanup

- MIDI disappearance: **観測**。`before=True/0; during=False/0; after=False/0`。reappearance は bounded recovery で観測できなかったが、case は reappearance の有無を記録する oracle として Pass。
- permission_denial_audio: Pass。
- xrun_probe: Pass。
- endpoint-probe、midi-endpoint-probe、stream-roundtrip、midi-loopback、os-endpoint-wiring、native/cpal scheduling probes、os-endpoint-midi-e2e: ok。
- xrun-cases: `capture-overflow-drop-input=Fail,capture-content-gap-input-negative=Pass`。positive Fail は既存の driver notification suppression 観測で、この removal-wait harness 変更による回帰とは判断していない。
- fault-cases stage: `harness_problems=0`。
- cleanup: `primitive_status=ok; detail=OK; leftovers=0; errors=0`。

## 欠測・残課題

1. capture reopen recovery は Unsupported。endpoint surface が再列挙されず、reopen 成功/失敗そのものは測定できていない。
2. typed stream invalidation は `invalidated_0/control_error_kind_0` で Unsupported のまま。
3. event 832 + weak terminal evidence は adapter guard release 完了を示さない。次の harness/product 契約では、live gate に使う terminal evidence を再設計する必要がある。ただしこの slice ではタスク契約どおり既存 predicate を検証し、predicate を弱めず、production semantic も変更していない。
4. 真に sequential（actual adapter teardown 完了後）の recreation は NotRun。post-hoc ETW で overlap が確認された以上、今回の recreate を sequential recovery capability の成功/失敗として扱わない。
5. 2 本の dispatch budget を消費したため追加 rerun はしていない。

## 変更範囲

- `tools/virtual-audio-driver/Invoke-FaultCases.ps1`: harness の eventlog capture/query 境界と exact timestamp filter。
- `evidence/rf1118/removal-wait-strong-validation/`: この evidence、run 分類、curated artifact。
- `.github/workflows/virtual-audio-driver-probe.yml` と `drivers/rvf-virtual-audio/` production semantic は未変更。docs index は未編集。
