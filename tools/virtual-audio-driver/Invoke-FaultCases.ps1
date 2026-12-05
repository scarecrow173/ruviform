# tools/virtual-audio-driver/Invoke-FaultCases.ps1
# Issue #1002 Slice G — provisioned fault-case controller for the
# virtual-audio-driver-probe workflow. This script is the only place that
# mutates devnode/microphone-consent/service state and captures the dedicated
# lifecycle ETW used by the removal quiescence gate; Rust tests observe and
# judge through phase/result files. It is invoked only on ephemeral
# GitHub-hosted runners by the workflow.

[CmdletBinding()]
param([Parameter(Mandatory)][string]$Os)

$ErrorActionPreference = 'Stop'
. ./tools/testsigned-driver/probe-stage.ps1
Import-Module "$PSScriptRoot/RvfVirtualAudioProvisioning.psm1" -DisableNameChecking
Import-Module "$PSScriptRoot/RvfRemovalQuiescence.psm1" -DisableNameChecking
Import-Module "$PSScriptRoot/RvfRemovalGateCapture.psm1" -DisableNameChecking
$os = $Os
$json = "vaudio-probe-$os.json"
$state = "vaudio-state-$os.json"
$log = "stage-fault-cases-$os.txt"
$resultsPath = "fault-cases-results-$os.json"
$RemovalWaitTimeoutSeconds = 15
$RemovalWaitPollMilliseconds = 500
New-Item -ItemType File -Force $log | Out-Null
$script:caseResults = @()
$script:harnessProblems = @()
$script:deviceLossTimeline = [Collections.Generic.List[object]]::new()

function Write-FaultLog([string]$line) {
  "  $line" | Out-Probe $log | Out-Null
}

function Add-DeviceLossControllerEvent([string]$fields) {
  $utcUs = [long]([decimal]([DateTime]::UtcNow.Ticks - [DateTime]::UnixEpoch.Ticks) / 10)
  $script:deviceLossTimeline.Add([ordered]@{
    utc_us = $utcUs
    line = "device_loss_trace: utc_us=$utcUs source=controller $fields"
  })
}

function Invoke-DeviceLossObservation(
  [string]$label, [string]$tool, [string[]]$arguments, [int]$timeoutSeconds
) {
  $file = "fault-device-loss-$label-$os.txt"
  Add-DeviceLossControllerEvent "observation=$label phase=begin file=$file"
  $codePage = [Globalization.CultureInfo]::InstalledUICulture.TextInfo.OEMCodePage
  $encoding = [Text.CodePagesEncodingProvider]::Instance.GetEncoding($codePage)
  $result = Invoke-RvfProcess -FilePath $tool -Arguments $arguments -TimeoutSeconds $timeoutSeconds -OutputEncoding $encoding
  $status = if ($result.exit_code -eq 0) { 'collected' } else { 'unavailable' }
  Add-DeviceLossControllerEvent "observation=$label phase=end status=$status exit=$($result.exit_code) timeout=$($result.timed_out) file=$file"
  try {
    @("command=$tool $($arguments -join ' ')", "exit=$($result.exit_code) timeout=$($result.timed_out)") +
      $result.output | Set-Content -LiteralPath $file -Encoding utf8
  } catch {
    Add-DeviceLossControllerEvent "observation=$label phase=artifact_error file=$file"
    Write-FaultLog "observation $label artifact error: $($_.Exception.Message)"
  }
  return $result.exit_code
}

function Save-DeviceLossDevnode([string]$label, [string]$instanceId) {
  $null = Invoke-DeviceLossObservation $label 'pnputil.exe' @(
    '/enum-devices', '/instanceid', $instanceId, '/relations', '/interfaces', '/drivers', '/services'
  ) 4
}

function Wait-FaultFile([string]$path, [int]$seconds) {
  $deadline = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $path) { return $true }
    Start-Sleep -Milliseconds 150
  }
  return (Test-Path -LiteralPath $path)
}

function Start-FaultTestJob([string]$filter, [hashtable]$envMap) {
  foreach ($key in $envMap.Keys) { Set-Item -Path "Env:$key" -Value $envMap[$key] }
  try {
    return Start-Job -ScriptBlock {
      param($wd, $testFilter)
      Set-Location $wd
      & mise exec -- cargo test -p ruviform-audio-device --features real-device --test virtual_endpoint $testFilter -- --ignored --test-threads=1 --nocapture 2>&1
    } -ArgumentList "$PWD", $filter
  } finally {
    foreach ($key in $envMap.Keys) { Remove-Item -Path "Env:$key" -ErrorAction SilentlyContinue }
  }
}

function Read-FaultCaseResult([string]$case, [string]$resultFile, [object[]]$output) {
  $line = $null
  if (Test-Path -LiteralPath $resultFile) {
    $line = Get-Content -LiteralPath $resultFile -TotalCount 1 -ErrorAction SilentlyContinue
  }
  if (-not $line) {
    $line = @($output | Where-Object { "$_" -match '^fault_case_result:' }) | Select-Object -Last 1
  }
  if (-not $line) {
    return [ordered]@{ case = $case; result = 'Fail'; expected = 'fault-case-result-line'; observed = 'missing'; detail = 'rust-test-did-not-emit-machine-readable-result' }
  }
  function Get-FaultToken([string]$text, [string]$key) {
    $m = [regex]::Match($text, "(?:^|\s)$key=([^\s]+)")
    if ($m.Success) { return $m.Groups[1].Value }
    return ''
  }
  $raw = Get-FaultToken "$line" 'result'
  $normalized = switch ($raw) {
    'pass' { 'Pass' }
    'fail' { 'Fail' }
    'notrun' { 'NotRun' }
    'unsupported' { 'Unsupported' }
    'inactive' { 'NotRun' }
    default { 'Fail' }
  }
  $detail = Get-FaultToken "$line" 'detail'
  if ($raw -notin @('pass', 'fail', 'notrun', 'unsupported', 'inactive')) {
    $detail = "unrecognized-result-$raw"
  }
  return [ordered]@{
    case = if (Get-FaultToken "$line" 'case') { Get-FaultToken "$line" 'case' } else { $case }
    result = $normalized
    expected = Get-FaultToken "$line" 'expected'
    observed = Get-FaultToken "$line" 'observed'
    detail = $detail
    raw_line = "$line"
  }
}

function Add-FaultCase([object]$caseResult) {
  $script:caseResults += $caseResult
  Write-FaultLog ("case result: case={0} result={1} expected={2} observed={3} detail={4}" -f $caseResult.case, $caseResult.result, $caseResult.expected, $caseResult.observed, $caseResult.detail)
}

function Invoke-MidiWinmmProbe([string]$label) {
  $file = "fault-midi-$label-$os.txt"
  $out = @(& pwsh -NoProfile -NonInteractive -File tools/testsigned-driver/midi-winmm-probe.ps1 2>&1)
  $probeExit = $LASTEXITCODE
  $out | Out-File -FilePath $file -Encoding utf8
  $out | Select-Object -First 80 | ForEach-Object { "    midi[$label] $_" | Out-Probe $log | Out-Null }
  $present = (($out -join "`n") -match 'Ruviform MIDI Loopback')
  Write-FaultLog "midi probe[$label]: exit=$probeExit loopback_present=$present file=$file"
  return [ordered]@{ exit = $probeExit; present = $present; file = $file }
}

function Set-MicConsentState([string]$mode) {
  $micCap = '{E5323777-F976-4f5b-9B55-B94699C46E44}'
  $allow = $mode -eq 'Allow'
  $stringValue = if ($allow) { 'Allow' } else { 'Deny' }
  $policyValue = if ($allow) { 1 } else { 2 }
  $targets = @(
    @{ hive = 'HKLM:'; key = "SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\$micCap"; name = 'Value'; val = $stringValue; tag = 'hklm-devacc' },
    @{ hive = 'HKCU:'; key = "SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\$micCap"; name = 'Value'; val = $stringValue; tag = 'hkcu-devacc' },
    @{ hive = 'HKLM:'; key = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'; name = 'Value'; val = $stringValue; tag = 'hklm-cam' },
    @{ hive = 'HKCU:'; key = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'; name = 'Value'; val = $stringValue; tag = 'hkcu-cam' },
    @{ hive = 'HKLM:'; key = 'SOFTWARE\Policies\Microsoft\Windows\AppPrivacy'; name = 'LetAppsAccessMicrophone'; val = $policyValue; tag = 'policy' }
  )
  $problems = @()
  foreach ($t in $targets) {
    $key = "$($t.hive)$($t.key)"
    try {
      $before = (Get-ItemProperty -Path $key -Name $t.name -ErrorAction SilentlyContinue).($t.name)
      if (-not (Test-Path $key)) { New-Item -Path $key -Force | Out-Null }
      Set-ItemProperty -Path $key -Name $t.name -Value $t.val -ErrorAction Stop
      $after = (Get-ItemProperty -Path $key -Name $t.name).($t.name)
      Write-FaultLog "mic-consent-$mode [$($t.tag)] $key\$($t.name) : '$before' -> '$after'"
      if ("$after" -ne "$($t.val)") { $problems += "$($t.tag)=$after" }
    } catch {
      Write-FaultLog "mic-consent-$mode [$($t.tag)] error: $($_.Exception.Message)"
      $problems += "$($t.tag)=error"
    }
  }
  return ,$problems
}

function Restart-FaultAudioServicesDetailed([string]$Reason, [string]$Sequence) {
  $beginUtc = [DateTime]::UtcNow
  $stopwatch = [Diagnostics.Stopwatch]::StartNew()
  $services = [Collections.Generic.List[object]]::new()
  $problems = [Collections.Generic.List[string]]::new()
  foreach ($svc in 'AudioEndpointBuilder', 'Audiosrv') {
    $entry = [ordered]@{
      name = $svc
      before_status = 'unobserved'
      after_status = 'unobserved'
      restart_begin_utc = ''
      restart_end_utc = ''
      duration_ms = $null
      exit_code = $null
      success = $false
      error = ''
    }
    try {
      $beforeService = Get-Service $svc -ErrorAction Stop
      $entry.before_status = "$($beforeService.Status)"
    } catch {
      $entry.before_status = 'query-error'
      $entry.error = "before-query: $($_.Exception.Message)"
    }

    $entry.restart_begin_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    $serviceWatch = [Diagnostics.Stopwatch]::StartNew()
    try {
      Restart-Service $svc -Force -ErrorAction Stop
      $entry.exit_code = 0
    } catch {
      $entry.exit_code = 1
      if ($entry.error) { $entry.error += '; ' }
      $entry.error += "restart: $($_.Exception.Message)"
    }
    $serviceWatch.Stop()
    $entry.restart_end_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    $entry.duration_ms = [Math]::Round($serviceWatch.Elapsed.TotalMilliseconds, 3)

    try {
      $afterService = Get-Service $svc -ErrorAction Stop
      $entry.after_status = "$($afterService.Status)"
    } catch {
      $entry.after_status = 'query-error'
      if ($entry.error) { $entry.error += '; ' }
      $entry.error += "after-query: $($_.Exception.Message)"
    }
    $entry.success = ($entry.exit_code -eq 0 -and $entry.after_status -eq 'Running')
    Write-FaultLog "svc $svc : $($entry.before_status) -> $($entry.after_status) exit=$($entry.exit_code) duration_ms=$($entry.duration_ms)"
    if (-not $entry.success) {
      $problems.Add("$svc=exit$($entry.exit_code)/$($entry.after_status)")
      if ($entry.error) { Write-FaultLog "svc $svc restart detail: $($entry.error)" }
    }
    $services.Add($entry)
  }
  $stopwatch.Stop()
  $endUtc = [DateTime]::UtcNow
  $phase = [ordered]@{
    schema_version = 'rf1118-post-measurement-handle-release/v1'
    role = 'post-measurement-handle-release'
    attempted = $true
    reason = $Reason
    sequence = $Sequence
    timing = [ordered]@{
      begin_utc = $beginUtc.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
      end_utc = $endUtc.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
      duration_ms = [Math]::Round($stopwatch.Elapsed.TotalMilliseconds, 3)
    }
    overall_exit = if ($problems.Count) { 1 } else { 0 }
    services = @($services.ToArray())
    problems = @($problems.ToArray())
    interpretation = [ordered]@{
      causal_evidence_for_quiescence = $false
      product_recovery_contract = $false
      gate_predicate_changed = $false
      note = 'harness-only service handle-release phase; it neither proves quiescence nor permits recreate'
    }
  }
  $phase['validation'] = Get-RvfRemovalHandleReleaseValidation $phase
  return $phase
}

function Restart-FaultAudioServices {
  $phase = Restart-FaultAudioServicesDetailed 'legacy-audio-service-restart' 'existing-permission-or-post-recreate-harness-operation'
  Start-Sleep -Seconds 2
  return ,@($phase.problems)
}

function Invoke-TestDeviceState([string]$action, [string]$instanceId) {
  $out = [Collections.Generic.List[object]]::new()
  $errorRecords = [Collections.Generic.List[object]]::new()
  try {
    & ./tools/testsigned-driver/TestDevice.ps1 -Action $action -InstanceId $instanceId 2>&1 | ForEach-Object {
      $out.Add($_)
      if ($_ -is [System.Management.Automation.ErrorRecord]) { $errorRecords.Add($_) }
    }
    if ($errorRecords.Count) {
      return [ordered]@{ success = $false; output = $out.ToArray(); error = "$($errorRecords[0].Exception.Message)" }
    }
    return [ordered]@{ success = $true; output = $out.ToArray(); error = '' }
  } catch {
    return [ordered]@{ success = $false; output = $out.ToArray(); error = $_.Exception.Message }
  }
}

function Test-FaultRecreateStimulus([string]$value) {
  return $value -in @('remove-recreate', 'eject-recreate')
}

function Invoke-TestDeviceCreate {
  $output = [Collections.Generic.List[object]]::new()
  try {
    $inf = "$PWD\vaudio-pkg\RvfVirtualAudio.inf"
    & ./tools/testsigned-driver/TestDevice.ps1 -Action create `
      -HardwareId 'ROOT\RvfVirtualAudio' `
      -ClassName 'MEDIA' `
      -ClassGuid '4d36e96c-e325-11ce-bfc1-08002be10318' `
      -DeviceDescription 'Ruviform Virtual Audio Device' `
      -InfPath $inf 2>&1 | ForEach-Object {
        $output.Add($_)
        if ("$_" -match '^(instance_id|bind_ok|reboot_required)=') {
          Add-DeviceLossControllerEvent "operation=create_devnode phase=output $_"
        }
      }
    $newId = (($output | Where-Object { $_ -match '^instance_id=' } | Select-Object -First 1) -replace '^instance_id=', '')
    return [ordered]@{ success = [bool]$newId; output = $output.ToArray(); error = ''; instance_id = $newId }
  } catch {
    return [ordered]@{ success = $false; output = $output.ToArray(); error = $_.Exception.Message; instance_id = '' }
  }
}


function Invoke-AudioEndpointProbe([string]$label) {
  $file = "fault-audio-$label-$os.txt"
  Add-DeviceLossControllerEvent "observation=audio_endpoint phase=begin label=$label file=$file"
  $out = @(& ./tools/virtual-audio-driver/Invoke-EndpointProbe.ps1 -OutFile $file 2>&1)
  $probeExit = $LASTEXITCODE
  $pairCount = 0
  foreach ($line in $out) {
    if ("$line" -match '^pair_count=(\d+)') {
      $pairCount = [int]$Matches[1]
      break
    }
  }
  Add-DeviceLossControllerEvent "observation=audio_endpoint phase=end label=$label exit=$probeExit pair_count=$pairCount file=$file"
  Write-FaultLog "audio probe[$label]: exit=$probeExit pair_count=$pairCount file=$file"
  return [ordered]@{ exit = $probeExit; pair_count = $pairCount; file = $file }
}

function Wait-EndpointSurfaceRecovery([int]$seconds) {
  $deadline = (Get-Date).AddSeconds($seconds)
  $poll = 0
  $midiLast = $null
  $audioLast = $null
  while ((Get-Date) -lt $deadline) {
    $poll += 1
    $midiLast = Invoke-MidiWinmmProbe "recovery-poll-$poll"
    $audioLast = Invoke-AudioEndpointProbe "recovery-poll-$poll"
    if ($midiLast.present -and $audioLast.pair_count -ge 1) {
      Write-FaultLog "endpoint surfaces recovered on poll=$poll"
      return [ordered]@{ success = $true; midi = $midiLast; audio = $audioLast; polls = $poll }
    }
    Start-Sleep -Seconds 3
  }
  Write-FaultLog "endpoint surface recovery timeout after $seconds seconds (midi_present=$($midiLast.present) audio_pair_count=$($audioLast.pair_count))"
  return [ordered]@{ success = $false; midi = $midiLast; audio = $audioLast; polls = $poll }
}

function Get-RemovalWaitPnpState([string]$instanceId, [bool]$notOkIsTerminal) {
  $state = [ordered]@{
    instance_id = $instanceId
    terminal = $false
    state = 'unobserved'
    count = 0
    present_count = 0
    statuses = ''
    problems = ''
    error = ''
  }
  if (-not $instanceId) {
    $state.error = 'instance-id-missing'
    return $state
  }
  try {
    $devices = @(Get-PnpDevice -InstanceId $instanceId -ErrorAction Stop)
  } catch {
    if ("$($_.FullyQualifiedErrorId)" -like 'CmdletizationQuery_NotFound*') {
      $state.state = 'absent'
      $state.terminal = $true
    } else {
      $state.state = 'query-error'
      $state.error = $_.Exception.Message
    }
    return $state
  }
  $state.count = $devices.Count
  if ($devices.Count -eq 0) {
    $state.state = 'absent'
    $state.terminal = $true
    return $state
  }
  $state.present_count = @($devices | Where-Object { $_.Present }).Count
  $state.statuses = (@($devices | ForEach-Object { "$($_.Status)" } | Sort-Object -Unique) -join '|')
  $state.problems = (@($devices | ForEach-Object { "$($_.ConfigManagerErrorCode)" } | Sort-Object -Unique) -join '|')
  $okCount = @($devices | Where-Object { "$($_.Status)" -eq 'OK' }).Count
  if ($state.present_count -eq 0) {
    $state.state = 'present-false'
    $state.terminal = $true
  } elseif ($notOkIsTerminal -and $okCount -eq 0) {
    $state.state = 'no-ok-interface'
    $state.terminal = $true
  } else {
    $state.state = 'present'
  }
  return $state
}

function Get-RemovalWaitWeakEvidence([string]$instanceId, [string]$renderEndpointId, [string]$captureEndpointId) {
  $interfaces = [Collections.Generic.List[object]]::new()
  foreach ($item in @(
    [ordered]@{ kind = 'render'; id = $renderEndpointId },
    [ordered]@{ kind = 'capture'; id = $captureEndpointId }
  )) {
    $interfaceId = if ($item.id) { "SWD\MMDEVAPI\$($item.id)" } else { '' }
    $interfaceState = Get-RemovalWaitPnpState $interfaceId $true
    $interfaceState.kind = $item.kind
    $interfaces.Add($interfaceState)
  }
  $devnode = Get-RemovalWaitPnpState $instanceId $false
  $interfaceArray = @($interfaces.ToArray())
  $nonTerminalInterfaceCount = @($interfaceArray | Where-Object { -not $_.terminal }).Count
  $interfaceTerminal = ($interfaceArray.Count -gt 0) -and ($nonTerminalInterfaceCount -eq 0)
  $errors = @()
  if ($devnode.error) { $errors += "devnode:$($devnode.error)" }
  foreach ($interface in $interfaceArray) { if ($interface.error) { $errors += "$($interface.kind):$($interface.error)" } }
  return [ordered]@{
    terminal = ($devnode.terminal -and $interfaceTerminal)
    devnode = $devnode
    interfaces = $interfaceArray
    errors = $errors
  }
}

function Wait-RemovalTerminalEvidence(
  [string]$instanceId,
  [string]$renderEndpointId,
  [string]$captureEndpointId,
  [DateTime]$sinceUtc,
  [object]$gateCapture,
  [string]$artifactPath,
  [int]$timeoutSeconds,
  [int]$pollMilliseconds,
  [object]$HandleReleasePhase = $null
) {
  $waitStartedUtc = [DateTime]::UtcNow
  $deadline = (Get-Date).AddSeconds($timeoutSeconds)
  $polls = 0
  $weakSamples = [Collections.Generic.List[object]]::new()
  $weakEvidence = $null
  $terminalObservedUtc = $null
  while ((Get-Date) -lt $deadline) {
    $polls += 1
    $weakEvidence = Get-RemovalWaitWeakEvidence $instanceId $renderEndpointId $captureEndpointId
    if ($weakSamples.Count -ge 5) { $weakSamples.RemoveAt(0) }
    $weakSamples.Add($weakEvidence)
    if ($weakEvidence.terminal -and $null -eq $terminalObservedUtc) { $terminalObservedUtc = [DateTime]::UtcNow }
    Start-Sleep -Milliseconds $pollMilliseconds
  }
  if (-not $weakEvidence) { $weakEvidence = Get-RemovalWaitWeakEvidence $instanceId $renderEndpointId $captureEndpointId }
  $gateCapture = Stop-RvfRemovalGateCapture $gateCapture
  $sinceFileTime = $sinceUtc.ToUniversalTime().ToFileTimeUtc()
  $realtimeSource = Build-RvfRemovalGateSource 'realtime-csv' $gateCapture $sinceFileTime
  $deferredSource = Build-RvfRemovalGateSource 'deferred-file-csv' $gateCapture $sinceFileTime
  $decision = Resolve-RvfRemovalGateDecision -WeakEvidence $weakEvidence -Sources @($realtimeSource, $deferredSource)
  $decision.recreate_decision["decided_utc"] = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
  $weakStatus = 'timeout'
  if ($weakEvidence.terminal) { $weakStatus = 'observed' }
  if (@($weakEvidence.errors).Count) { $weakStatus = 'observation-error' }
  $lifecycleStatus = 'unobservable'
  if ($decision.chosen_lifecycle) {
    $lifecycleStatus = if ($decision.chosen_lifecycle.satisfied) { 'satisfied' } else { "missing-$($decision.chosen_lifecycle.failure_reason)" }
  }
  $artifact = [ordered]@{
    schema_version = 'rf1118-removal-quiescence/v3'
    instance_id = $instanceId
    render_endpoint_id = $renderEndpointId
    capture_endpoint_id = $captureEndpointId
    remove_invocation_utc = $sinceUtc.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    wait_started_utc = $waitStartedUtc.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    decided_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    timeout = [ordered]@{ seconds = $timeoutSeconds; poll_milliseconds = $pollMilliseconds; expired = (-not $weakEvidence.terminal) }
    trigger = [ordered]@{
      required = 'weak-terminal + same-FDO AdapterGuardReleaseEnd(RemainingInstances=0) before PcDispatchIrpReturn(Minor=IRP_MN_REMOVE_DEVICE, Status=success)'
      weak_terminal_observed = [bool]$weakEvidence.terminal
      terminal_observed_utc = if ($terminalObservedUtc) { $terminalObservedUtc.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ') } else { '' }
      lifecycle_satisfied = if ($decision.chosen_lifecycle) { [bool]$decision.chosen_lifecycle.satisfied } else { $false }
      lifecycle_failure_reason = if ($decision.chosen_lifecycle) { $decision.chosen_lifecycle.failure_reason } else { 'not-evaluated' }
    }
    lifecycle = [ordered]@{
      status = $lifecycleStatus
      source_mode = $decision.source_mode
      evaluation = $decision.chosen_lifecycle
    }
    weak = [ordered]@{
      status = $weakStatus
      terminal = [bool]$weakEvidence.terminal
      evidence = $weakEvidence
      final_samples = @($weakSamples.ToArray())
    }
    capture = Get-RvfRemovalGateCaptureSummary $gateCapture
    sources = @($realtimeSource, $deferredSource)
    source_diagnostics = $decision.source_diagnostics
    verdict = $decision.verdict
    verdict_reason = $decision.verdict_reason
    case_verdict = $decision.case_verdict
    recovery_allowed = $decision.recovery_allowed
    recreate_decision = $decision.recreate_decision
    post_measurement_handle_release = if ($HandleReleasePhase) { $HandleReleasePhase } else { New-RvfRemovalHandleReleaseNotRun 'not-run-observed-file-or-invalidation-observation-missing' }
    polls = $polls
  }
  ConvertTo-Json -InputObject $artifact -Depth 14 | Set-Content -LiteralPath $artifactPath -Encoding utf8
  return $artifact
}

function Get-StageDetail([string]$stage) {
  if (-not (Test-Path $json)) { return '' }
  $records = @(Get-Content -Raw $json | ConvertFrom-Json)
  $match = @($records | Where-Object { $_.stage -eq $stage }) | Select-Object -Last 1
  if ($match) { return "$($match.detail)" }
  return ''
}

$prerequisites = [ordered]@{
  'devnode-create' = Get-StageStatus $json 'devnode-create'
  'endpoint-probe' = Get-StageStatus $json 'endpoint-probe'
  'midi-endpoint-probe' = Get-StageStatus $json 'midi-endpoint-probe'
  'stream-roundtrip' = Get-StageStatus $json 'stream-roundtrip'
  'midi-loopback' = Get-StageStatus $json 'midi-loopback'
  'os-endpoint-wiring' = Get-StageStatus $json 'os-endpoint-wiring'
}
foreach ($k in $prerequisites.Keys) { Write-FaultLog "prerequisite ${k}: $($prerequisites[$k])" }
$iid = Get-ProbeState $state 'instance_id'
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Write-FaultLog "controller context: instance_id=$iid admin=$isAdmin"
$endpointDetail = Get-StageDetail 'endpoint-probe'
$midiEndpointDetail = Get-StageDetail 'midi-endpoint-probe'
$audioProvisioned = $endpointDetail -match 'pair_count=[1-9]'
$midiProvisioned = $midiEndpointDetail -match 'loopback_candidates=[1-9]'
Write-FaultLog "provisioning details: audio_pair=$audioProvisioned midi_candidates=$midiProvisioned"
$canRun = [bool]$iid -and $isAdmin -and $audioProvisioned -and $midiProvisioned -and $prerequisites['devnode-create'] -eq 'ok' -and $prerequisites['endpoint-probe'] -eq 'ok' -and $prerequisites['midi-endpoint-probe'] -eq 'ok'

if (-not $canRun) {
  foreach ($case in 'device_loss_audio', 'permission_denial_audio', 'midi_device_loss_observation', 'xrun_probe') {
    Add-FaultCase ([ordered]@{ case = $case; result = 'NotRun'; expected = 'provisioned-devnode-admin-controller'; observed = "instance_id=$iid admin=$isAdmin"; detail = 'fault-controller-prerequisites-not-satisfied' })
  }
} else {
  # ---- microphone permission denial ----
  $case = 'permission_denial_audio'
  $observed = "fault-permission-observed-$os.txt"
  $restore = "fault-permission-restore-$os.txt"
  $resultFile = "fault-permission-result-$os.txt"
  Remove-Item $observed, $restore, $resultFile -Force -ErrorAction SilentlyContinue
  Write-FaultLog "--- case $case ---"
  $job = $null
  $jobOutput = @()
  $permissionControllerProblems = @()
  try {
    $denyProblems = Set-MicConsentState 'Deny'
    $restartProblems = Restart-FaultAudioServices
    $permissionControllerProblems += $denyProblems + $restartProblems
    if ($permissionControllerProblems.Count) {
      Write-FaultLog "permission controller setup problems: $($permissionControllerProblems -join ',')"
    }
    $job = Start-FaultTestJob 'virtual_audio_permission_denial_fault' @{
      RUVIFORM_FAULT_PERMISSION_DENIAL = '1'
      RUVIFORM_FAULT_OBSERVED_FILE = "$PWD\$observed"
      RUVIFORM_FAULT_RESTORE_FILE = "$PWD\$restore"
      RUVIFORM_FAULT_RESULT_FILE = "$PWD\$resultFile"
    }
    Write-FaultLog "permission test job id=$($job.Id)"
    $permissionObserved = Wait-FaultFile "$PWD\$observed" 75
    Write-FaultLog "permission observed signal: $permissionObserved"
    if (-not $permissionObserved) { $script:harnessProblems += 'permission-observed-signal-missing' }
  } finally {
    Write-FaultLog 'restoring mic consent Allow and audio services'
    $allowProblems = Set-MicConsentState 'Allow'
    $restartAllowProblems = Restart-FaultAudioServices
    $restoreProblems = @($allowProblems + $restartAllowProblems)
    if ($restoreProblems.Count) {
      Write-FaultLog "permission restore problems: $($restoreProblems -join ',')"
      $script:harnessProblems += 'permission-restore-incomplete'
    } else {
      "restored $([DateTime]::UtcNow.ToString('o'))" | Set-Content -LiteralPath "$PWD\$restore" -Encoding utf8
    }
  }
  $finished = Wait-Job $job -Timeout 50
  if (-not $finished) {
    Write-FaultLog 'permission test job timeout; stopping job'
    Stop-Job $job -ErrorAction SilentlyContinue
    $script:harnessProblems += 'permission-test-timeout'
  }
  $jobOutput = @(Receive-Job $job -ErrorAction SilentlyContinue)
  $jobOutput | ForEach-Object { "    test: $_" | Out-Probe $log }
  if ($job) { Remove-Job $job -Force -ErrorAction SilentlyContinue }
  $permissionResult = Read-FaultCaseResult $case "$PWD\$resultFile" $jobOutput
  if ($permissionControllerProblems.Count -or $restoreProblems.Count) {
    $permissionResult.result = 'Fail'
    $permissionResult.detail = "permission-controller-failure; original=$($permissionResult.detail)"
  }
  Add-FaultCase $permissionResult

  # ---- bounded xrun observation ----
  $case = 'xrun_probe'
  $resultFile = "fault-xrun-result-$os.txt"
  Remove-Item $resultFile -Force -ErrorAction SilentlyContinue
  Write-FaultLog "--- case $case ---"
  $env:RUVIFORM_FAULT_XRUN_PROBE = '1'
  $env:RUVIFORM_FAULT_RESULT_FILE = "$PWD\$resultFile"
  try {
    $xrunOut = @(& mise exec -- cargo test -p ruviform-audio-device --features real-device --test virtual_endpoint virtual_audio_xrun_probe -- --ignored --test-threads=1 --nocapture 2>&1)
    $xrunExit = $LASTEXITCODE
  } finally {
    Remove-Item Env:RUVIFORM_FAULT_XRUN_PROBE, Env:RUVIFORM_FAULT_RESULT_FILE -ErrorAction SilentlyContinue
  }
  $xrunOut | ForEach-Object { "    test: $_" | Out-Probe $log }
  Write-FaultLog "xrun probe exit=$xrunExit"
  if ($xrunExit -ne 0) { $script:harnessProblems += 'xrun-probe-nonzero-exit' }
  $xrunResult = Read-FaultCaseResult $case "$PWD\$resultFile" $xrunOut
  Add-FaultCase $xrunResult
  # ---- device-loss audio + MIDI disappearance observation ----
  $case = 'device_loss_audio'
  $ready = "fault-device-loss-ready-$os.txt"
  $applied = "fault-device-loss-stimulus-$os.txt"
  $observed = "fault-device-loss-observed-$os.txt"
  $restore = "fault-device-loss-restore-$os.txt"
  $resultFile = "fault-device-loss-result-$os.txt"
  $timeline = "fault-device-loss-timeline-$os.txt"
  $removalWaitFile = "fault-device-loss-removal-wait-$os.json"
  Remove-Item $ready, $applied, $observed, $restore, $resultFile, $timeline, $removalWaitFile -Force -ErrorAction SilentlyContinue
  Write-FaultLog "--- case $case ---"
  $midiBefore = Invoke-MidiWinmmProbe 'before-disable'
  $disableAttempted = $false
  $stimulus = 'none'
  $ejectPrecheck = 'not-run'
  $enableOk = $false
  $observedSignal = $false
  $job = $null
  $jobOutput = @()
  $traceSession = "RvfDeviceLoss-$PID"
  $traceAttempted = $false
  $traceStarted = $false
  $traceBase = Join-Path $PWD "fault-device-loss-etw-$os"
  $removalWait = $null
  $removalGateCapture = $null
  $handleReleasePhase = $null
  $removeInvocationUtc = [DateTime]::UtcNow
  try {
    $jobEnv = @{
      RUVIFORM_FAULT_DEVICE_LOSS = '1'
      RUVIFORM_FAULT_DEVICE_LOSS_TRACE = '1'
      RUVIFORM_FAULT_READY_FILE = "$PWD\$ready"
      RUVIFORM_FAULT_STIMULUS_FILE = "$PWD\$applied"
      RUVIFORM_FAULT_OBSERVED_FILE = "$PWD\$observed"
      RUVIFORM_FAULT_RESTORE_FILE = "$PWD\$restore"
      RUVIFORM_FAULT_RESULT_FILE = "$PWD\$resultFile"
    }
    if (Test-Path -LiteralPath 'vaudio-primitive-state.json') {
      $provisioned = Get-Content -Raw -LiteralPath 'vaudio-primitive-state.json' | ConvertFrom-Json
      $pairs = @($provisioned.endpoint.pairs | Where-Object {
        $_.render -like '*Ruviform Cable Input*' -and $_.render_id -and $_.capture_id
      })
      if ($pairs.Count -eq 1) {
        $jobEnv.RUVIFORM_FAULT_RENDER_ID = $pairs[0].render_id
        $jobEnv.RUVIFORM_FAULT_CAPTURE_ID = $pairs[0].capture_id
        Add-DeviceLossControllerEvent "phase=provisioned_ids render=$($pairs[0].render_id) capture=$($pairs[0].capture_id)"
      } else {
        Add-DeviceLossControllerEvent "phase=provisioned_ids status=unverified candidate_pairs=$($pairs.Count)"
      }
    } else {
      Add-DeviceLossControllerEvent 'phase=provisioned_ids status=state_missing'
    }
    Save-DeviceLossDevnode 'pnp-original' $iid
    foreach ($flow in 'render', 'capture') {
      $endpointId = $jobEnv["RUVIFORM_FAULT_${flow}_ID"]
      if ($endpointId) {
        # AudioEndpoint devnodes are keyed by the exact IMMDevice ID.
        $null = Invoke-DeviceLossObservation "pnp-mmdevice-$flow" 'pnputil.exe' @(
          '/enum-devices', '/instanceid', "SWD\MMDEVAPI\$endpointId", '/relations'
        ) 4
      }
    }
    # The xrun ETL belongs to an earlier stream. Capture these providers for this fault.
    $providers = @(
      '"{9E87B254-645E-4368-A17C-2BB2DFDBF19A}" 0x0 0x5' # Ruviform.VirtualAudio.Lifecycle
      '"{9502CBC6-AA74-4eff-BA91-D9329BCCE758}" 0xffffffffffffffff 0xff' # PortClsEvent
      '"{97BCD203-6286-4974-801D-A293B921F84B}" 0xffffffffffffffff 0xff' # PortCls_AudioEngine
      '"Microsoft-Windows-Kernel-PnP" 0xffffffffffffffff 0x5'
      '"Microsoft-Windows-Audio" 0xffffffffffffffff 0x5'
    )
    try {
      $providers | Set-Content -LiteralPath "$traceBase-providers.txt" -Encoding ascii
      $traceAttempted = $true
      $traceExit = Invoke-DeviceLossObservation 'etw-start' 'logman.exe' @(
        'create', 'trace', $traceSession, '-o', "$traceBase.etl", '-pf', "$traceBase-providers.txt",
        '-f', 'bincirc', '-max', '32', '-ets'
      ) 10
      $traceStarted = $traceExit -eq 0
    } catch {
      Add-DeviceLossControllerEvent 'observation=etw_start phase=error'
      Write-FaultLog "fault ETW start error: $($_.Exception.Message)"
    }
    $job = Start-FaultTestJob 'virtual_audio_device_loss_fault' $jobEnv
    Write-FaultLog "device-loss test job id=$($job.Id)"
    if (Wait-FaultFile "$PWD\$ready" 60) {
      Write-FaultLog "ready signal observed at $([DateTime]::UtcNow.ToString('o')); disabling devnode"
      Add-DeviceLossControllerEvent "operation=disable phase=begin instance_id=$iid"
      $disableInvoke = Invoke-TestDeviceState 'disable' $iid
      Add-DeviceLossControllerEvent "operation=disable phase=end instance_id=$iid success=$($disableInvoke.success)"
      $disableInvoke.output | ForEach-Object { "    disable: $_" | Out-Probe $log | Out-Null }
      if ($disableInvoke.error) { Write-FaultLog "disable error: $($disableInvoke.error)" }
      Write-FaultLog "disable success=$($disableInvoke.success)"
      $disableAttempted = [bool]$disableInvoke.success
      if ($disableAttempted) {
        $stimulus = 'disable-enable'
      } else {
        # Disable-PnpDevice/pnputil can refuse a devnode while audio
        # streams are open. Evaluate the documented
        # CM_Request_Device_Eject path first as a non-destructive stimulus
        # probe: when PnP vetoes it, keep the established remove/recreate
        # fallback instead of degrading the recovery measurement. If the
        # eject request is accepted, it is itself the removal stimulus.
        Write-FaultLog 'disable failed; evaluating eject path before remove/recreate fallback while streams are live'
        $gateBase = Join-Path $PWD "fault-device-loss-removal-gate-$os"
        $removalGateCapture = Start-RvfRemovalGateCapture $gateBase
        Add-DeviceLossControllerEvent "observation=removal_gate_capture phase=start realtime_started=$($removalGateCapture.realtime.session_started) realtime_consumer=$($removalGateCapture.realtime.consumer_started) deferred_started=$($removalGateCapture.deferred.session_started)"
        Write-FaultLog "removal gate capture: realtime_started=$($removalGateCapture.realtime.session_started) consumer=$($removalGateCapture.realtime.consumer_started) deferred_started=$($removalGateCapture.deferred.session_started)"
        $removeInvocationUtc = [DateTime]::UtcNow
        Add-DeviceLossControllerEvent "operation=eject_precheck phase=begin instance_id=$iid"
        $ejectInvoke = Invoke-TestDeviceState 'eject' $iid
        Add-DeviceLossControllerEvent "operation=eject_precheck phase=end instance_id=$iid success=$($ejectInvoke.success)"
        $ejectInvoke.output | ForEach-Object { "    eject-precheck: $_" | Out-Probe $log | Out-Null }
        if ($ejectInvoke.error) { Write-FaultLog "eject precheck error: $($ejectInvoke.error)" }
        Write-FaultLog "eject precheck success=$($ejectInvoke.success)"
        if ($ejectInvoke.success) {
          $disableAttempted = $true
          $stimulus = 'eject-recreate'
          $ejectPrecheck = 'accepted'
        } else {
          $ejectPrecheck = 'failed'
          $ejectText = ((@($ejectInvoke.output) + @($ejectInvoke.error)) -join ' ')
          if ($ejectText -match 'configret=(\d+)') {
            $ejectPrecheck = "cr$($Matches[1])"
            if ($ejectText -match 'veto_type=(\d+)') { $ejectPrecheck += "-veto$($Matches[1])" }
          }
          Write-FaultLog 'eject precheck did not apply a removal; attempting remove/recreate fallback while streams are live'
          $removeInvocationUtc = [DateTime]::UtcNow
          Add-DeviceLossControllerEvent "operation=remove phase=begin instance_id=$iid eject_precheck=failed"
          $removeInvoke = Invoke-TestDeviceState 'remove' $iid
          Add-DeviceLossControllerEvent "operation=remove phase=end instance_id=$iid success=$($removeInvoke.success)"
          $removeInvoke.output | ForEach-Object { "    remove-fallback: $_" | Out-Probe $log | Out-Null }
          if ($removeInvoke.error) { Write-FaultLog "remove fallback error: $($removeInvoke.error)" }
          Write-FaultLog "remove fallback success=$($removeInvoke.success)"
          if ($removeInvoke.success) {
            $disableAttempted = $true
            $stimulus = 'remove-recreate'
          } else {
            $script:harnessProblems += 'device-loss-stimulus-failed'
          }
        }
      }
      if ($disableAttempted) {
        "stimulus=$stimulus instance_id=$iid completed_utc=$([DateTime]::UtcNow.ToString('o'))" |
          Set-Content -LiteralPath "$PWD\$applied" -Encoding utf8
        Save-DeviceLossDevnode 'pnp-after-stimulus' $iid
        $midiDuring = Invoke-MidiWinmmProbe 'during-disable'
      } else {
        $midiDuring = [ordered]@{ exit = 1; present = $true; file = 'not-run' }
      }
      $observedSignal = Wait-FaultFile "$PWD\$observed" 35
      Add-DeviceLossControllerEvent "phase=observation_signal seen=$observedSignal"
      Write-FaultLog "observed signal: $observedSignal at $([DateTime]::UtcNow.ToString('o'))"
      if ($disableAttempted -and $observedSignal) {
        $audioDuring = Invoke-AudioEndpointProbe 'during-disable'
        Add-DeviceLossControllerEvent "phase=before_restore audio_pairs=$($audioDuring.pair_count) audio_exit=$($audioDuring.exit) file=$($audioDuring.file)"
        Save-DeviceLossDevnode 'pnp-before-restore' $iid
        if (Test-FaultRecreateStimulus $stimulus) {
          Add-DeviceLossControllerEvent 'operation=post_measurement_handle_release phase=begin'
          $handleReleasePhase = Restart-FaultAudioServicesDetailed 'post-measurement-handle-release' 'after-observed-file+after-during-disable-invalidation-observation+before-lifecycle-gate-wait'
          $handleReleasePhase['trigger'] = [ordered]@{
            observed_file = $observed
            observed_file_present = [bool](Test-Path -LiteralPath "$PWD\$observed")
            stream_close_signal = 'observed-file-written-after-test-stream-drop'
            invalidation_observation_file = $audioDuring.file
            invalidation_observation_exit = $audioDuring.exit
            invalidation_observation_audio_pair_count = $audioDuring.pair_count
            before_lifecycle_gate_wait = $true
          }
          $handleReleasePhase['validation'] = Get-RvfRemovalHandleReleaseValidation $handleReleasePhase
          Add-DeviceLossControllerEvent "operation=post_measurement_handle_release phase=end overall_exit=$($handleReleasePhase.overall_exit) duration_ms=$($handleReleasePhase.timing.duration_ms)"
          Write-FaultLog "post-measurement handle release: overall_exit=$($handleReleasePhase.overall_exit) duration_ms=$($handleReleasePhase.timing.duration_ms) problems=$($handleReleasePhase.problems.Count)"
          if ($handleReleasePhase.overall_exit -ne 0 -or -not $handleReleasePhase.validation.valid) {
            $script:harnessProblems += 'device-loss-handle-release-service-restart-failed'
          }
        }
      }
      if ($stimulus -eq 'disable-enable') {
        Add-DeviceLossControllerEvent "operation=enable phase=begin instance_id=$iid"
        $enableInvoke = Invoke-TestDeviceState 'enable' $iid
        Add-DeviceLossControllerEvent "operation=enable phase=end instance_id=$iid success=$($enableInvoke.success)"
        $enableInvoke.output | ForEach-Object { "    enable: $_" | Out-Probe $log | Out-Null }
        if ($enableInvoke.error) { Write-FaultLog "enable error: $($enableInvoke.error)" }
        Write-FaultLog "enable success=$($enableInvoke.success)"
        $enableOk = [bool]$enableInvoke.success
        if (-not $enableOk) { $script:harnessProblems += 'device-loss-enable-failed' }
      } elseif (Test-FaultRecreateStimulus $stimulus) {
        $removalWait = Wait-RemovalTerminalEvidence `
          -instanceId $iid `
          -renderEndpointId $jobEnv['RUVIFORM_FAULT_RENDER_ID'] `
          -captureEndpointId $jobEnv['RUVIFORM_FAULT_CAPTURE_ID'] `
          -sinceUtc $removeInvocationUtc `
          -gateCapture $removalGateCapture `
          -artifactPath "$PWD\$removalWaitFile" `
          -timeoutSeconds $RemovalWaitTimeoutSeconds `
          -pollMilliseconds $RemovalWaitPollMilliseconds `
          -HandleReleasePhase $handleReleasePhase
        Add-DeviceLossControllerEvent "phase=removal_wait verdict=$($removalWait.verdict) case_verdict=$($removalWait.case_verdict) recovery_allowed=$($removalWait.recovery_allowed) polls=$($removalWait.polls) lifecycle=$($removalWait.lifecycle.status) weak=$($removalWait.weak.status) file=$removalWaitFile"
        Write-FaultLog "removal wait: verdict=$($removalWait.verdict) case_verdict=$($removalWait.case_verdict) recovery_allowed=$($removalWait.recovery_allowed) polls=$($removalWait.polls) lifecycle=$($removalWait.lifecycle.status) weak=$($removalWait.weak.status) file=$removalWaitFile"
        if (-not $removalWait.recovery_allowed) {
          Write-FaultLog 'recreate blocked: removal terminal evidence did not satisfy the bounded wait contract; overlap recreation is not measured in this sequential case'
          $enableOk = $false
        } else {
          Add-DeviceLossControllerEvent "operation=recreate phase=begin original_instance_id=$iid"
          $recreateBeginUtc = [DateTime]::UtcNow
          $createInvoke = Invoke-TestDeviceCreate
          $recreateEndUtc = [DateTime]::UtcNow
          Add-DeviceLossControllerEvent "operation=recreate phase=end original_instance_id=$iid new_instance_id=$($createInvoke.instance_id) success=$($createInvoke.success)"
          $createInvoke.output | ForEach-Object { "    recreate: $_" | Out-Probe $log | Out-Null }
          if ($createInvoke.error) { Write-FaultLog "recreate error: $($createInvoke.error)" }
          Write-FaultLog "recreate success=$($createInvoke.success) new_instance_id=$($createInvoke.instance_id)"
          $enableOk = [bool]$createInvoke.success
          $recreateStartClassification = 'recreate-invoke-failed'
          $recreateDeviceState = [ordered]@{ queried = $false; status = ''; problem_code = $null; error = '' }
          if ($enableOk) {
            $iid = $createInvoke.instance_id
            Set-ProbeState $state 'instance_id' $iid
            try {
              $createdDevice = Get-PnpDevice -InstanceId $iid -ErrorAction Stop
              $recreateDeviceState.queried = $true
              $recreateDeviceState.status = "$($createdDevice.Status)"
              $recreateDeviceState.problem_code = [int]$createdDevice.ConfigManagerErrorCode
              if ($recreateDeviceState.problem_code -eq 10 -or (($createInvoke.output -join "`n") -match 'STATUS_DEVICE_BUSY|0x80000011')) {
                $recreateStartClassification = 'gate_positive_start_busy'
                $script:harnessProblems += 'device-loss-gate-positive-start-busy'
                Write-FaultLog 'blocking evidence: gate-positive recreate start busy/problem-code-10; no recreate retry'
              } elseif ("$($createdDevice.Status)" -ne 'OK') {
                $recreateStartClassification = 'gate_positive_start_not_ok'
              } else {
                $recreateStartClassification = 'start-not-busy-observed'
              }
            } catch {
              $recreateDeviceState.error = $_.Exception.Message
              $recreateStartClassification = 'start-state-unobservable'
            }
          } else {
            $script:harnessProblems += 'device-loss-recreate-failed'
          }
          try {
            $gateArtifact = Get-Content -Raw -LiteralPath "$PWD\$removalWaitFile" | ConvertFrom-Json
            $recreateEvidence = [ordered]@{
              begin_utc = $recreateBeginUtc.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
              end_utc = $recreateEndUtc.ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
              success = [bool]$createInvoke.success
              instance_id = "$($createInvoke.instance_id)"
              start_classification = $recreateStartClassification
              classification_basis = 'problem-code-10-or-explicit-busy-signature'
              device_state = $recreateDeviceState
              output_excerpt = @($createInvoke.output | Select-Object -First 30 | ForEach-Object { "$_" })
              error = "$($createInvoke.error)"
              retry_performed = $false
            }
            $gateArtifact | Add-Member -NotePropertyName recreate -NotePropertyValue $recreateEvidence -Force
            ConvertTo-Json -InputObject $gateArtifact -Depth 14 | Set-Content -LiteralPath "$PWD\$removalWaitFile" -Encoding utf8
          } catch {
            Write-FaultLog "removal gate artifact recreate update error: $($_.Exception.Message)"
          }
        }
      }
      if ($enableOk) {
        "restored stimulus=$stimulus $([DateTime]::UtcNow.ToString('o'))" | Set-Content -LiteralPath "$PWD\$restore" -Encoding utf8
        Save-DeviceLossDevnode 'pnp-after-restore' $iid
        if (Test-FaultRecreateStimulus $stimulus) {
          # Recreation returns after driver binding, before PortCls/WinMM and
          # the MMDevice endpoint surface necessarily finish re-enumerating.
          # Restart the user-mode audio services once, then poll both surfaces
          # instead of mistaking that asynchronous setup window for a negative
          # recovery measurement.
          Add-DeviceLossControllerEvent 'operation=restart_audio_services phase=begin'
          $recoveryServiceProblems = Restart-FaultAudioServices
          Add-DeviceLossControllerEvent "operation=restart_audio_services phase=end problems=$($recoveryServiceProblems.Count)"
          if ($recoveryServiceProblems.Count) {
            Write-FaultLog "recovery service restart problems: $($recoveryServiceProblems -join ',')"
            $script:harnessProblems += 'device-loss-recovery-service-restart-failed'
          }
        }
        $surfaceRecovery = Wait-EndpointSurfaceRecovery 45
        Add-DeviceLossControllerEvent "phase=surface_recovery success=$($surfaceRecovery.success) polls=$($surfaceRecovery.polls) audio_pairs=$($surfaceRecovery.audio.pair_count) audio_exit=$($surfaceRecovery.audio.exit) audio_file=$($surfaceRecovery.audio.file) midi_present=$($surfaceRecovery.midi.present) midi_exit=$($surfaceRecovery.midi.exit)"
        if (-not $surfaceRecovery.success) {
          Write-FaultLog 'endpoint surfaces did not both re-enumerate within the bounded recovery window'
        }
        $midiAfter = $surfaceRecovery.midi
        Save-DeviceLossDevnode 'pnp-after-recovery' $iid
        $null = Invoke-DeviceLossObservation 'pnp-audioendpoints-after-recovery' 'pnputil.exe' @(
          '/enum-devices', '/class', 'AudioEndpoint', '/connected', '/relations'
        ) 4
      } else {
        $midiAfter = Invoke-MidiWinmmProbe 'after-enable'
      }
    } else {
      Add-DeviceLossControllerEvent 'phase=ready_timeout'
      Write-FaultLog 'ready signal timeout — devnode was not disabled'
      $script:harnessProblems += 'device-loss-ready-timeout'
      $midiDuring = [ordered]@{ exit = 0; present = $true; file = 'not-run' }
      $midiAfter = [ordered]@{ exit = 0; present = $true; file = 'not-run' }
    }
    $finished = Wait-Job $job -Timeout 50
    if (-not $finished) {
      Write-FaultLog 'device-loss test job timeout; stopping job'
      Stop-Job $job -ErrorAction SilentlyContinue
      $script:harnessProblems += 'device-loss-test-timeout'
    }
    $jobOutput = @(Receive-Job $job -ErrorAction SilentlyContinue)
    foreach ($line in $jobOutput) {
      $entry = [regex]::Match("$line", 'device_loss_trace: utc_us=(\d+) .+')
      if ($entry.Success) {
        $script:deviceLossTimeline.Add([ordered]@{ utc_us = [long]$entry.Groups[1].Value; line = $entry.Value })
      } else {
        "    test: $line" | Out-Probe $log
      }
    }
  } finally {
    $removalWaitBlocksRecreate = ((Test-FaultRecreateStimulus $stimulus) -and $removalWait -and -not $removalWait.recovery_allowed)
    if ($disableAttempted -and -not $enableOk -and -not $removalWaitBlocksRecreate) {
      Add-DeviceLossControllerEvent "phase=finally_restore_begin stimulus=$stimulus instance_id=$iid"
      if (Test-FaultRecreateStimulus $stimulus) {
        Write-FaultLog 'finally restore: attempting devnode recreate'
        $finallyInvoke = Invoke-TestDeviceCreate
      } else {
        Write-FaultLog 'finally restore: attempting devnode enable'
        $finallyInvoke = Invoke-TestDeviceState 'enable' $iid
      }
      $finallyInvoke.output | ForEach-Object { "    finally-restore: $_" | Out-Probe $log | Out-Null }
      if ($finallyInvoke.error) { Write-FaultLog "finally-restore error: $($finallyInvoke.error)" }
      if ($finallyInvoke.success) {
        $enableOk = $true
        if ((Test-FaultRecreateStimulus $stimulus) -and $finallyInvoke.instance_id) {
          $iid = $finallyInvoke.instance_id
          Set-ProbeState $state 'instance_id' $iid
        }
        "restored-by-finally stimulus=$stimulus $([DateTime]::UtcNow.ToString('o'))" | Set-Content -LiteralPath "$PWD\$restore" -Encoding utf8
      } else {
        $script:harnessProblems += 'device-loss-finally-restore-failed'
      }
      Add-DeviceLossControllerEvent "phase=finally_restore_end stimulus=$stimulus instance_id=$iid success=$($finallyInvoke.success)"
    }
    if ($removalWaitBlocksRecreate) {
      Write-FaultLog 'finally restore: recreate skipped because removal terminal evidence did not satisfy the bounded wait contract'
      Add-DeviceLossControllerEvent "phase=finally_restore_skipped stimulus=$stimulus instance_id=$iid reason=removal_wait_$($removalWait.verdict)"
    }
    if ($removalGateCapture -and -not $removalGateCapture.stopped_utc) {
      $null = Stop-RvfRemovalGateCapture $removalGateCapture
      Add-DeviceLossControllerEvent 'observation=removal_gate_capture phase=finally_stop'
    }
    if ($job) { Remove-Job $job -Force -ErrorAction SilentlyContinue }
    if ($traceAttempted) {
      $stopExit = Invoke-DeviceLossObservation 'etw-stop' 'logman.exe' @('stop', $traceSession, '-ets') 10
      if ($traceStarted -and $stopExit -ne 0) {
        $script:harnessProblems += 'device-loss-etw-stop-failed'
      }
      if (Test-Path -LiteralPath "$traceBase.etl") {
        $null = Invoke-DeviceLossObservation 'etw-decode' 'tracerpt.exe' @(
          "$traceBase.etl", '-o', "$traceBase.xml", '-of', 'XML', '-lr', '-summary', "$traceBase-summary.txt", '-y'
        ) 45
      } else {
        Add-DeviceLossControllerEvent 'observation=etw_decode phase=unavailable reason=etl_missing'
      }
    }
    $script:deviceLossTimeline | Sort-Object -Stable -Property { $_.utc_us } |
      ForEach-Object { $_.line } | Set-Content -LiteralPath $timeline -Encoding utf8
    Write-FaultLog "device-loss timeline file=$timeline records=$($script:deviceLossTimeline.Count)"
  }
  $recoveryBlockedByRemovalWait = ((Test-FaultRecreateStimulus $stimulus) -and $removalWait -and -not $removalWait.recovery_allowed)
  if (-not $observedSignal) { $script:harnessProblems += 'device-loss-observed-signal-missing' }
  if (-not $enableOk -and -not $recoveryBlockedByRemovalWait) { $script:harnessProblems += 'device-loss-restoration-incomplete' }
  $deviceResult = Read-FaultCaseResult $case "$PWD\$resultFile" $jobOutput
  $deviceResult.detail = "stimulus=$stimulus; eject_precheck=$ejectPrecheck; $($deviceResult.detail)"
  if ($recoveryBlockedByRemovalWait) {
    $deviceResult.result = $removalWait.case_verdict
    $deviceResult.detail = "removal-wait-$($removalWait.verdict); recreate-not-run; file=$removalWaitFile; original=$($deviceResult.detail)"
  } elseif (-not $disableAttempted) {
    $deviceResult.result = 'NotRun'
    $deviceResult.detail = "pnp-operation-unconfirmed; original=$($deviceResult.detail)"
  } elseif (-not $enableOk -or -not $observedSignal) {
    $deviceResult.result = 'Fail'
    $deviceResult.detail = "controller-or-synchronization-failure; stimulus=$stimulus; original=$($deviceResult.detail)"
  }
  if ($removalWait) {
    $deviceResult.removal_wait_file = $removalWaitFile
    $deviceResult.removal_wait_verdict = $removalWait.verdict
    $deviceResult.removal_wait_case_verdict = $removalWait.case_verdict
  }
  Add-FaultCase $deviceResult

  $midiObserved = "before=$($midiBefore.present)/$($midiBefore.exit); during=$($midiDuring.present)/$($midiDuring.exit); after=$($midiAfter.present)/$($midiAfter.exit)"
  if ($recoveryBlockedByRemovalWait) {
    $midiResult = $removalWait.case_verdict
    $midiDetail = "recovery-not-run-removal-wait-$($removalWait.verdict); disappearance-observed-before-gate"
  } elseif (-not $disableAttempted) {
    $midiResult = 'NotRun'
    $midiDetail = 'devnode-loss-stimulus-was-not-applied'
  } elseif ($midiBefore.exit -eq 0 -and $midiDuring.exit -eq 0 -and $midiAfter.exit -eq 0) {
    if ($midiBefore.present -and -not $midiDuring.present) {
      $midiResult = 'Pass'
      $midiDetail = if ($midiAfter.present) {
        "ruviform-midi-loopback-disappeared-during-$stimulus-and-reappeared-after-restore"
      } else {
        "ruviform-midi-loopback-disappeared-during-$stimulus; reappearance-not-observed-in-bounded-recovery"
      }
    } else {
      $midiResult = 'Fail'
      $midiDetail = 'port-disappearance-oracle-not-met'
    }
  } else {
    $midiResult = 'Fail'
    $midiDetail = 'midi-winmm-probe-measurement-failed'
    $script:harnessProblems += 'midi-probe-nonzero-exit'
  }
  Add-FaultCase ([ordered]@{
    case = 'midi_device_loss_observation'
    result = $midiResult
    expected = 'present-before+absent-during; reappearance-recorded'
    observed = $midiObserved
    detail = $midiDetail
  })

}

$enrichedResults = @(foreach ($caseResult in $script:caseResults) {
  [ordered]@{
    schema_version = 'rf1002-fault-case/v1'
    repo = "$env:GITHUB_REPOSITORY"
    sha = "$env:GITHUB_SHA"
    run_id = "$env:GITHUB_RUN_ID"
    run_attempt = "$env:GITHUB_RUN_ATTEMPT"
    os = $os
    case = $caseResult.case
    result = $caseResult.result
    expected = $caseResult.expected
    observed = $caseResult.observed
    detail = $caseResult.detail
    raw_line = $caseResult.raw_line
    removal_wait_file = $caseResult.removal_wait_file
    removal_wait_verdict = $caseResult.removal_wait_verdict
    removal_wait_case_verdict = $caseResult.removal_wait_case_verdict
    recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
  }
})
ConvertTo-Json -InputObject $enrichedResults -Depth 5 | Set-Content -Path $resultsPath -Encoding utf8
Write-FaultLog "machine-readable case results: $resultsPath"
if ($script:harnessProblems.Count) {
  Write-FaultLog "harness problems: $($script:harnessProblems -join '; ')"
}

$failedCases = @($script:caseResults | Where-Object { $_.result -eq 'Fail' })
$notRunCases = @($script:caseResults | Where-Object { $_.result -eq 'NotRun' })
if (-not $canRun) {
  $stageStatus = 'not_run'
} elseif ($script:harnessProblems.Count -or $failedCases.Count) {
  $stageStatus = 'error'
} else {
  $stageStatus = 'ok'
}
$caseSummary = ($script:caseResults | ForEach-Object { "$($_.case)=$($_.result)" }) -join ','
$detail = "cases=$caseSummary; harness_problems=$($script:harnessProblems.Count)"
if ($notRunCases.Count -eq $script:caseResults.Count -and $canRun) { $detail += '; all_cases_not_run' }
Add-StageRecord -JsonPath $json -Stage fault-cases -Status $stageStatus -Detail $detail
