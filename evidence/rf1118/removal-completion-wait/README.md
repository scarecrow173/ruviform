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

- 対象 SHA: 実施後に記録する。
- workflow run id/url: 実施後に記録する。
- artifact id/digest: 実施後に記録する。
- trigger 成立: 実施後に記録する。
- device loss/recreate、xrun_probe、negative、permission、MIDI、round-trip、rf1034 baseline、cleanup: 実施後に記録する。
- 欠測・非回帰: 実施後に記録する。
