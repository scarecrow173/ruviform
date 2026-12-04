# rf#1118 removal completion bounded wait harness

## 目的

`Invoke-FaultCases.ps1` の sequential remove/recreate fallback で、旧 devnode removal の terminal evidence を bounded wait してから recreate する。driver production semantic は変更しない。overlap recreation を製品要求として扱わず、この case で測定しない。

## 固定した wait contract

- 対象: `device_loss_audio` で disable が veto され、remove/recreate fallback に入った場合のみ。
- strong evidence: `Microsoft-Windows-Kernel-PnP/Device Enumeration Diagnostic` channel の event id 832（End removal）で、`Device` が remove した旧 devnode instance id と完全一致すること。channel は remove 直前にのみ必要なら有効化し、wait 後に元の状態へ戻す。lifecycle ETW の `AdapterDestroyEnter` / `AdapterGuardReleaseEnd` は既存 ETL の post-hoc corroborating evidence として残し、live gate には使わない。
- weak evidence: 旧 devnode が absent または `Present=false` であり、known `SWD\MMDEVAPI` render/capture endpoint も absent、`Present=false`、または OK な present interface を持たないこと。
- budget: overall timeout 15 秒、poll interval 500 ms。ready 後に stream close を確認する observed file の後から開始する。
- recreate gate: strong evidence と weak terminal state の両方を観測した場合だけ recreate する。
- timeout: evidence source が動いているのに budget 内に terminal evidence が観測できない場合は `NotRun` とし、製品 Pass/Fail に読み替えない。recreation と reopen recovery は実行しない。
- observability failure: event channel を有効化/query できない、または PnP polling に必要な endpoint id/query が欠測している場合は `Unsupported` とし、recreation と reopen recovery は実行しない。
- overlap recreation: timeout 後に recreate して race を測ることは、この sequential recovery case では行わない。別 case として設計するまで混ぜない。

## 記録

wait ごとに `fault-device-loss-removal-wait-<os>.json` を artifact へ出力する。schema は `rf1118-removal-wait/v1`。対象 instance id、wait start/finish/elapsed、timeout/poll budget、strong/weak predicate、event candidates、matched event、PnP samples、verdict、verdict reason、recreate gate、channel の有効化/復旧結果を記録する。

`fault-cases-results-<os>.json` の `device_loss_audio` entry には、additive field として removal wait file/verdict を記録する。既存 schema `rf1002-fault-case/v1` の case/result/expected/observed/detail/raw_line 契約は変更しない。

## 検証記録

### ローカル検証

- PowerShell parser: `[System.Management.Automation.Language.Parser]::ParseFile` で `parse_errors=0`。
- PowerShell helper self-test: AST から removal wait helper を抽出し、missing devnode が `absent/terminal=True`、missing endpoint id が weak evidence を unobservable にし、event log no-match が observable/未観測、wait artifact が `observability-unsupported`/`Unsupported`/`recovery_allowed=False` になることを確認した。
- `mise run fmt-check`: exit 0。
- `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml`: exit 0。
- `mise exec -- prek run`: staged files に対して exit 0（trim whitespace/end of file/yaml/actionlint など pass）。

### EXT-L3 branch run

#### 1本目（harness 欠陥の検出）

- 対象 SHA: `82bae007ee34278cf44081efc8f8c24ea3ed40ce`。
- run: `47270203856` — https://github.com/scarecrow173/ruviform/actions/runs/47270203856 — workflow success、windows-2025、9分弱。
- artifact: id `15810353861`、digest `sha256:7c00204afa0ecac78575bbddbea4fd77ead1989ef43f74b85bf69b75225ad416`。
- trigger: remove/recreate fallback が成立。weak evidence は terminal（旧 devnode/render/capture endpoint とも absent）。strong evidence は `wevtutil` の analytic log clear 確認 prompt により exit 235 で観測不能。
- verdict: removal wait `observability-unsupported`、`device_loss_audio`/`midi_device_loss_observation` は Unsupported。recreate は gate により未実行。timeout ではなく observability failure であり、製品 Pass/Fail に読み替えていない。
- 非回帰・cleanup: permission Pass、xrun_probe Pass、cleanup ok/leftovers=0/errors=0。xrun-cases の `capture-overflow-drop-input=Fail` は 2本目でも同一の既存観測。

#### 2本目（修正後の許可された再実行）

- 対象 SHA: `6ff96d0ad01bfb14a661044809124de4154ff68d`。
- run: `47271591631` — https://github.com/scarecrow173/ruviform/actions/runs/47271591631 — workflow success、windows-2025、9m55s。
- artifact: id `15811402935`、digest `sha256:de8c55077ec8512aa3cc975c67cf952833dc8a79ee5436ea358095a817903358`。
- wait predicate: strong は Kernel-PnP diagnostic channel event 832 で Device が旧 devnode `ROOT\MEDIA\0000` と一致、weak は旧 devnodeと既知 SWD\MMDEVAPI endpoint の absent/Present=false/OK interface なし。budget は 15秒/500ms poll。
- trigger: remove/recreate fallback が成立。weak terminal evidence は 1 poll で成立（devnode/render/capture endpoint とも absent）。
- strong evidence: 欠測。原因は製品/driver ではなく harness の PowerShell native argument 形式ミスで、`/e:true` が `/e:true,` となり `wevtutil` exit 87（Too many arguments）。したがって verdict は `observability-unsupported`、case verdict は Unsupported、recreate は未実行。coordinator 指示どおり 3本目は実行していない。
- recovery verdict: endpoint reopen recovery は測定せず Unsupported。MIDI disappearance は観測されたが recovery は `recovery-not-run-removal-wait-observability-unsupported` で Unsupported。
- 非回帰: endpoint-probe、midi-endpoint-probe、stream-roundtrip、midi-loopback、os-endpoint-wiring、native/cpal scheduling probes、os-endpoint-midi-e2e は ok。permission_denial_audio Pass、fault xrun_probe Pass、negative `capture-content-gap-input-negative` Pass。rf1034 baseline は os-endpoint-wiring `baseline=pass`（`backend-os-trace-baseline-*` artifact あり）。`capture-overflow-drop-input=Fail` は 1本目と同一の xrun-cases 観測で、この harness 変更による差分とは判断していない。
- cleanup: `primitive_status=ok; detail=OK; leftovers=0; errors=0`、devnode/root/trustedpublisher/my certificate cleanup 成功。

#### run 後の最終修正と残検証 gap

- run 47271591631 の後、PowerShell native argument 形式を `/e:true` `/q:true` の空白区切りへ修正した。最終 implementation commit は `eda03b405cff1621a42c16e52d35288e92757006`。
- この最終修正は 2行の harness 引数修正のみだが、EXT-L3 rerun 禁止指示のため最終 head に対する EXT-L3 成功証拠はない。ローカルでは parser `parse_errors=0`、存在しない channel への引数が `wevtutil` exit 15007（channel 不存在）まで進むこと、`mise run fmt-check` exit 0、`prek run` exit 0 を確認した。strong evidence 成功経路は merge後 CI または次回許可された EXT-L3 で確認する必要がある。
