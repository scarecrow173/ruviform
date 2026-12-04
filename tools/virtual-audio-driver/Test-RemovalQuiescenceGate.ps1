# Harness-only synthetic selftest for the rf#1118 removal quiescence gate.
# This script does not touch devnodes, drivers, services, or ETW sessions.

[CmdletBinding()]
param([string]$OutFile)

$ErrorActionPreference = 'Stop'
Import-Module "$PSScriptRoot/RvfRemovalQuiescence.psm1" -DisableNameChecking

$script:results = [Collections.Generic.List[object]]::new()

function Add-SelftestResult([string]$Name, [bool]$Pass, [string]$Expected, [string]$Actual, [object]$Evidence) {
  $script:results.Add([ordered]@{
    name = $Name
    result = if ($Pass) { 'Pass' } else { 'Fail' }
    expected = $Expected
    actual = $Actual
    evidence = $Evidence
  })
}

function New-LifecycleCsvRow {
  param(
    [Parameter(Mandatory)][ValidateSet('AdapterGuardReleaseEnd', 'PcDispatchIrpReturn')][string]$EventName,
    [Parameter(Mandatory)][string]$Fdo,
    [Parameter(Mandatory)][long]$Qpc,
    [Parameter(Mandatory)][long]$FileTime,
    [int]$RemainingInstances = 0,
    [int]$Minor = 2,
    [string]$Status = 'STATUS_SUCCESS',
    [string]$Adapter = '0xFFFF000000000002',
    [string]$Irp = '0xFFFF000000000003'
  )
  $activity = '{00000000-0000-0000-0000-000000000000}'
  $head = @(
    $EventName, '0', '0', '0', '11', '5', '0', '0', '0x0000000000000000',
    '0x00000004', '0x00001018', '0', '', '', $activity, '', "$FileTime", '0', '0'
  )
  if ($EventName -eq 'AdapterGuardReleaseEnd') {
    $tail = @("$Qpc", '10000000', "`"$EventName`"", $Fdo, $Adapter, "$RemainingInstances")
  } else {
    $tail = @("$Qpc", '10000000', "`"$EventName`"", $Fdo, $Irp, "$Minor", $Status)
  }
  return (($head + $tail) -join ',')
}

function Write-SyntheticCsv([string]$Path, [string[]]$Rows, [string]$Suffix = '') {
  $header = '  Event Name,       Type,     Event ID,    Version,    Channel,      Level,     Opcode,       Task,            Keyword,        PID,        TID,     Processor Number,  Instance ID,   Parent Instance ID,                              Activity ID,                      Related Activity ID,           Clock-Time, Kernel(ms),   User(ms), User Data'
  @($header) + $Rows + $(if ($Suffix) { @($Suffix) } else { @() }) | Set-Content -LiteralPath $Path -Encoding ascii
}

function Read-AndEvaluate([string]$Path) {
  $read = Read-RvfLifecycleCsv -Path $Path -SinceFileTime 134408403540000000
  $evaluation = Get-RvfRemovalQuiescenceEvaluation -Facts $read.facts
  return [ordered]@{ read = $read; evaluation = $evaluation }
}

function New-GateSource([string]$Mode, [object]$Parsed, [bool]$Started = $true, [string]$Error = '') {
  if ($Parsed) {
    $csv = $Parsed.read
    $evaluation = $Parsed.evaluation
  } else {
    $csv = [ordered]@{ path = ''; exists = $false; header_present = $false; malformed_count = 0 }
    $evaluation = $null
  }
  return [ordered]@{
    source_mode = $Mode
    attempted = $true
    started = $Started
    decode_completed = $Started
    error = $Error
    event_loss = [ordered]@{ status = 'none'; events_lost = 0; log_buffers_lost = 0; real_time_buffers_lost = 0; error = '' }
    csv = $csv
    evaluation = $evaluation
  }
}

function Resolve-PositiveGate([object]$Source) {
  $weak = [ordered]@{ terminal = $true; errors = @() }
  return Resolve-RvfRemovalGateDecision -WeakEvidence $weak -Sources @($Source)
}

$tempRoot = Join-Path ([IO.Path]::GetTempPath()) "rf1118-removal-gate-selftest-$PID"
New-Item -ItemType Directory -Force $tempRoot | Out-Null
try {
  $fdo = '0xFFFFA285B0342810'
  $t0 = 134408403544000000
  $q0 = 7105230000
  $e1 = New-LifecycleCsvRow -EventName AdapterGuardReleaseEnd -Fdo $fdo -Qpc ($q0 + 1000) -FileTime ($t0 + 10000) -RemainingInstances 0
  $e2 = New-LifecycleCsvRow -EventName PcDispatchIrpReturn -Fdo $fdo -Qpc ($q0 + 2000) -FileTime ($t0 + 20000) -Minor 2 -Status STATUS_SUCCESS

  $caseFile = Join-Path $tempRoot 'positive.csv'
  Write-SyntheticCsv $caseFile @($e1, $e2)
  $parsed = Read-AndEvaluate $caseFile
  $source = New-GateSource 'realtime-csv' $parsed
  $decision = Resolve-PositiveGate $source
  Add-SelftestResult 'positive ordered sequence' (
    $parsed.evaluation.satisfied -and $decision.verdict -eq 'gate_satisfied' -and $decision.recovery_allowed -and $decision.source_mode -eq 'realtime-csv'
  ) 'gate_satisfied/recreate allowed from ordered same-FDO E1,E2' "$($decision.verdict)/$($decision.recovery_allowed)/$($decision.source_mode)" ([ordered]@{ evaluation = $parsed.evaluation; decision = $decision })

  $negativeCases = @(
    [ordered]@{ name = 'missing guard release'; rows = @($e2); reason = 'missing-guard-release' },
    [ordered]@{ name = 'missing remove dispatch'; rows = @($e1); reason = 'missing-remove-dispatch' },
    [ordered]@{ name = 'wrong order'; rows = @((New-LifecycleCsvRow -EventName PcDispatchIrpReturn -Fdo $fdo -Qpc ($q0 + 500) -FileTime ($t0 + 5000) -Minor 2 -Status STATUS_SUCCESS), $e1); reason = 'wrong-order' },
    [ordered]@{ name = 'different FDO'; rows = @($e1, (New-LifecycleCsvRow -EventName PcDispatchIrpReturn -Fdo '0xFFFFA285B9999999' -Qpc ($q0 + 2000) -FileTime ($t0 + 20000) -Minor 2 -Status STATUS_SUCCESS)); reason = 'different-fdo' },
    [ordered]@{ name = 'non-success status'; rows = @($e1, (New-LifecycleCsvRow -EventName PcDispatchIrpReturn -Fdo $fdo -Qpc ($q0 + 2000) -FileTime ($t0 + 20000) -Minor 2 -Status STATUS_DEVICE_BUSY)); reason = 'non-success-status' }
  )
  foreach ($negative in $negativeCases) {
    $caseFile = Join-Path $tempRoot (($negative.name -replace ' ', '-') + '.csv')
    Write-SyntheticCsv $caseFile $negative.rows
    $parsed = Read-AndEvaluate $caseFile
    Add-SelftestResult $negative.name (
      -not $parsed.evaluation.satisfied -and $parsed.evaluation.failure_reason -eq $negative.reason
    ) "not satisfied/$($negative.reason)" "satisfied=$($parsed.evaluation.satisfied)/$($parsed.evaluation.failure_reason)" $parsed.evaluation
  }

  $caseFile = Join-Path $tempRoot 'malformed-partial.csv'
  $partial = $e1.Substring(0, [Math]::Max(20, $e1.Length - 12))
  Write-SyntheticCsv $caseFile @($e1, $e2) $partial
  $parsed = Read-AndEvaluate $caseFile
  $source = New-GateSource 'realtime-csv' $parsed
  $decision = Resolve-PositiveGate $source
  Add-SelftestResult 'malformed/partial CSV' (
    $parsed.read.malformed_count -gt 0 -and $decision.verdict -eq 'observability_unsupported' -and -not $decision.recovery_allowed
  ) 'malformed artifact never becomes quiescence' "malformed=$($parsed.read.malformed_count)/$($decision.verdict)/$($decision.recovery_allowed)" ([ordered]@{ read = $parsed.read; decision = $decision })

  $rtUnavailable = New-GateSource 'realtime-csv' $null $false 'realtime-start-failed'
  $deferredParsed = Read-AndEvaluate (Join-Path $tempRoot 'positive.csv')
  $deferredSource = New-GateSource 'deferred-file-csv' $deferredParsed
  $weak = [ordered]@{ terminal = $true; errors = @() }
  $decision = Resolve-RvfRemovalGateDecision -WeakEvidence $weak -Sources @($rtUnavailable, $deferredSource)
  Add-SelftestResult 'real-time unsupported to deferred decode' (
    $decision.verdict -eq 'gate_satisfied' -and $decision.recovery_allowed -and $decision.source_mode -eq 'deferred-file-csv'
  ) 'deferred-file-csv fallback can satisfy the same causal predicate' "$($decision.verdict)/$($decision.source_mode)" $decision

  $rtUnavailable = New-GateSource 'realtime-csv' $null $false 'realtime-start-failed'
  $fileUnavailable = New-GateSource 'deferred-file-csv' $null $false 'file-start-failed'
  $decision = Resolve-RvfRemovalGateDecision -WeakEvidence $weak -Sources @($rtUnavailable, $fileUnavailable)
  Add-SelftestResult 'neither path available' (
    $decision.verdict -eq 'observability_unsupported' -and $decision.case_verdict -eq 'Unsupported' -and -not $decision.recovery_allowed
  ) 'observability_unsupported/Unsupported/no recreate' "$($decision.verdict)/$($decision.case_verdict)/$($decision.recovery_allowed)" $decision

  $validService = {
    param([string]$Name)
    [ordered]@{
      name = $Name
      before_status = 'Running'
      after_status = 'Running'
      restart_begin_utc = '2026-12-05T00:00:00.0000000Z'
      restart_end_utc = '2026-12-05T00:00:00.1000000Z'
      duration_ms = 100.0
      exit_code = 0
      success = $true
      error = ''
    }
  }
  $positivePhase = [ordered]@{
    schema_version = 'rf1118-post-measurement-handle-release/v1'
    role = 'post-measurement-handle-release'
    attempted = $true
    reason = 'post-measurement-handle-release'
    sequence = 'after-observed-file+after-during-disable-invalidation-observation+before-lifecycle-gate-wait'
    timing = [ordered]@{
      begin_utc = '2026-12-05T00:00:00.0000000Z'
      end_utc = '2026-12-05T00:00:00.2000000Z'
      duration_ms = 200.0
    }
    overall_exit = 0
    services = @((& $validService 'AudioEndpointBuilder'), (& $validService 'Audiosrv'))
    problems = @()
    interpretation = [ordered]@{
      causal_evidence_for_quiescence = $false
      product_recovery_contract = $false
      gate_predicate_changed = $false
    }
  }
  $positiveValidation = Get-RvfRemovalHandleReleaseValidation $positivePhase
  Add-SelftestResult 'handle-release schema positive' (
    $positiveValidation.valid -and $positiveValidation.missing_facts.Count -eq 0
  ) 'valid attempted service restart phase' "valid=$($positiveValidation.valid) missing=$($positiveValidation.missing_facts -join '|')" $positiveValidation

  $negativePhase = [ordered]@{}
  foreach ($key in $positivePhase.Keys) { $negativePhase[$key] = $positivePhase[$key] }
  $negativePhase.Remove('timing')
  $negativeValidation = Get-RvfRemovalHandleReleaseValidation $negativePhase
  Add-SelftestResult 'handle-release schema negative' (
    -not $negativeValidation.valid -and @($negativeValidation.missing_facts | Where-Object { $_ -eq 'timing' }).Count -eq 1
  ) 'missing timing is invalid schema evidence' "valid=$($negativeValidation.valid) missing=$($negativeValidation.missing_facts -join '|')" $negativeValidation

  $notRunPhase = New-RvfRemovalHandleReleaseNotRun 'synthetic-not-run'
  Add-SelftestResult 'handle-release schema not-run' (
    $notRunPhase.validation.valid -and $notRunPhase.attempted -eq $false -and $notRunPhase.interpretation.causal_evidence_for_quiescence -eq $false
  ) 'not-run phase is explicit and non-causal' "valid=$($notRunPhase.validation.valid) attempted=$($notRunPhase.attempted)" $notRunPhase.validation

} finally {
  Remove-Item $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

$failed = @($script:results | Where-Object { $_.result -eq 'Fail' })
$summary = [ordered]@{
  schema_version = 'rf1118-removal-gate-selftest/v1'
  result = if ($failed.Count) { 'Fail' } else { 'Pass' }
  total = $script:results.Count
  failed = $failed.Count
  cases = @($script:results.ToArray())
  recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
}
$json = ConvertTo-Json -InputObject $summary -Depth 12
if ($OutFile) {
  $outDir = Split-Path -Parent $OutFile
  if ($outDir) { New-Item -ItemType Directory -Force $outDir | Out-Null }
  $json | Set-Content -LiteralPath $OutFile -Encoding utf8
}
$json
if ($failed.Count) { exit 1 }
