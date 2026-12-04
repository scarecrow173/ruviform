# rf#1118 removal quiescence gate primitives.
#
# This module parses the lifecycle-only tracerpt CSV shape into normalized
# facts and evaluates the recreate gate. ETW session/process control stays in
# the fault-case shell; malformed input is rejected at this parser boundary.

$script:RvfRemovalLifecycleProviderGuid = '{9E87B254-645E-4368-A17C-2BB2DFDBF19A}'

if (-not ('RvfRemovalEtwSessionQueryNative' -as [type])) {
  $rvfEtwQuerySource = @'
using System;
using System.Runtime.InteropServices;

public static class RvfRemovalEtwSessionQueryNative
{
    [StructLayout(LayoutKind.Sequential)]
    public struct WNODE_HEADER
    {
        public UInt32 BufferSize;
        public UInt32 ProviderId;
        public UInt64 HistoricalContext;
        public UInt64 TimeStamp;
        public Guid Guid;
        public UInt32 ClientContext;
        public UInt32 Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct EVENT_TRACE_PROPERTIES
    {
        public WNODE_HEADER Wnode;
        public UInt32 BufferSize;
        public UInt32 MinimumBuffers;
        public UInt32 MaximumBuffers;
        public UInt32 MaximumFileSize;
        public UInt32 LogFileMode;
        public UInt32 FlushTimer;
        public UInt32 EnableFlags;
        public Int32 AgeLimit;
        public UInt32 NumberOfBuffers;
        public UInt32 FreeBuffers;
        public UInt32 EventsLost;
        public UInt32 BuffersWritten;
        public UInt32 LogBuffersLost;
        public UInt32 RealTimeBuffersLost;
        public IntPtr LoggerThreadId;
        public UInt32 LogFileNameOffset;
        public UInt32 LoggerNameOffset;
    }

    public sealed class QueryResult
    {
        public uint ResultCode;
        public uint EventsLost;
        public uint LogBuffersLost;
        public uint RealTimeBuffersLost;
        public uint NumberOfBuffers;
        public uint FreeBuffers;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint ControlTraceW(ulong TraceHandle, string InstanceName, IntPtr Properties, uint ControlCode);

    public static QueryResult Query(string sessionName)
    {
        const uint EventTraceControlQuery = 0;
        int size = 4096;
        IntPtr buffer = Marshal.AllocHGlobal(size);
        try
        {
            for (int i = 0; i < size; i++) { Marshal.WriteByte(buffer, i, 0); }
            Marshal.WriteInt32(buffer, 0, size);
            QueryResult result = new QueryResult();
            result.ResultCode = ControlTraceW(0, sessionName, buffer, EventTraceControlQuery);
            if (result.ResultCode == 0)
            {
                EVENT_TRACE_PROPERTIES properties = Marshal.PtrToStructure<EVENT_TRACE_PROPERTIES>(buffer);
                result.EventsLost = properties.EventsLost;
                result.LogBuffersLost = properties.LogBuffersLost;
                result.RealTimeBuffersLost = properties.RealTimeBuffersLost;
                result.NumberOfBuffers = properties.NumberOfBuffers;
                result.FreeBuffers = properties.FreeBuffers;
            }
            return result;
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }
}
'@
  Add-Type -TypeDefinition $rvfEtwQuerySource -ErrorAction Stop
}

function Get-RvfRemovalLifecycleProviderGuid {
  return $script:RvfRemovalLifecycleProviderGuid
}

function Get-RvfRemovalEtwSessionLoss {
  [CmdletBinding()]
  param([Parameter(Mandatory)][string]$SessionName)

  try {
    $query = [RvfRemovalEtwSessionQueryNative]::Query($SessionName)
  } catch {
    return [ordered]@{
      queried = $false
      status = 'unknown'
      events_lost = $null
      log_buffers_lost = $null
      real_time_buffers_lost = $null
      number_of_buffers = $null
      free_buffers = $null
      error = $_.Exception.Message
    }
  }
  if ($query.ResultCode -ne 0) {
    return [ordered]@{
      queried = $false
      status = 'unknown'
      events_lost = $null
      log_buffers_lost = $null
      real_time_buffers_lost = $null
      number_of_buffers = $null
      free_buffers = $null
      error = "controltrace-query-rc-$($query.ResultCode)"
    }
  }
  $lost = ($query.EventsLost -gt 0) -or ($query.LogBuffersLost -gt 0) -or ($query.RealTimeBuffersLost -gt 0)
  return [ordered]@{
    queried = $true
    status = if ($lost) { 'lost' } else { 'none' }
    events_lost = [int]$query.EventsLost
    log_buffers_lost = [int]$query.LogBuffersLost
    real_time_buffers_lost = [int]$query.RealTimeBuffersLost
    number_of_buffers = [int]$query.NumberOfBuffers
    free_buffers = [int]$query.FreeBuffers
    error = ''
  }
}

function ConvertFrom-RvfCsvLine {
  param([Parameter(Mandatory)][string]$Line)

  $fields = [Collections.Generic.List[string]]::new()
  $current = [Text.StringBuilder]::new()
  $inQuotes = $false
  for ($i = 0; $i -lt $Line.Length; $i += 1) {
    $ch = $Line[$i]
    if ($inQuotes) {
      if ($ch -eq '"') {
        if (($i + 1) -lt $Line.Length -and $Line[$i + 1] -eq '"') {
          $null = $current.Append('"')
          $i += 1
        } else {
          $inQuotes = $false
        }
      } else {
        $null = $current.Append($ch)
      }
    } elseif ($ch -eq ',') {
      $fields.Add($current.ToString())
      $null = $current.Clear()
    } elseif ($ch -eq '"') {
      $inQuotes = $true
    } else {
      $null = $current.Append($ch)
    }
  }
  if ($inQuotes) {
    return [ordered]@{ malformed = $true; error = 'unterminated-quote'; fields = @() }
  }
  $fields.Add($current.ToString())
  return [ordered]@{ malformed = $false; error = ''; fields = @($fields.ToArray()) }
}

function ConvertTo-RvfCsvValue {
  param([AllowNull()][string]$Value)
  if ($null -eq $Value) { return '' }
  return $Value.Trim().Trim('"').Trim()
}

function ConvertTo-RvfInt64 {
  param([AllowNull()][string]$Value)
  $parsed = [long]0
  if ([long]::TryParse((ConvertTo-RvfCsvValue $Value), [ref]$parsed)) {
    return [ordered]@{ valid = $true; value = $parsed }
  }
  return [ordered]@{ valid = $false; value = 0 }
}

function Test-RvfSuccessStatus {
  param([AllowNull()][string]$Status)
  $normalized = (ConvertTo-RvfCsvValue $Status).ToUpperInvariant()
  return $normalized -in @('STATUS_SUCCESS', '0', '0X0', '0X00000000')
}

function ConvertFrom-RvfLifecycleCsvLine {
  [CmdletBinding()]
  param(
    [Parameter(Mandatory)][string]$Line,
    [Parameter(Mandatory)][long]$LineNumber
  )

  if ([string]::IsNullOrWhiteSpace($Line)) {
    return [ordered]@{ kind = 'ignored'; reason = 'blank'; line_number = $LineNumber }
  }
  $csv = ConvertFrom-RvfCsvLine $Line
  if ($csv.malformed) {
    return [ordered]@{
      kind = 'malformed'
      line_number = $LineNumber
      error = $csv.error
      line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line }
    }
  }
  $fields = @($csv.fields)
  $renderedEvent = ''
  if ($fields.Count -gt 0) { $renderedEvent = ConvertTo-RvfCsvValue $fields[0] }
  $payloadEvent = ''
  if ($fields.Count -gt 21) { $payloadEvent = ConvertTo-RvfCsvValue $fields[21] }
  $targetNames = @('AdapterGuardReleaseEnd', 'PcDispatchIrpReturn')
  $trimmedLine = $Line.TrimStart()
  $startsTarget = [bool](@($targetNames | Where-Object { $trimmedLine.StartsWith($_) }).Count)
  $isTarget = ($renderedEvent -in $targetNames) -or ($payloadEvent -in $targetNames)
  if (-not $isTarget -and $startsTarget) {
    return [ordered]@{
      kind = 'malformed'
      line_number = $LineNumber
      error = 'target-line-truncated-before-payload'
      line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line }
    }
  }
  if (-not $isTarget) {
    return [ordered]@{ kind = 'ignored'; reason = 'non-target'; line_number = $LineNumber }
  }
  if ($payloadEvent -notin $targetNames) {
    return [ordered]@{
      kind = 'malformed'
      line_number = $LineNumber
      error = "target-payload-event-missing rendered=$renderedEvent payload=$payloadEvent"
      line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line }
    }
  }

  $clock = ConvertTo-RvfInt64 $(if ($fields.Count -gt 16) { $fields[16] } else { '' })
  $qpc = ConvertTo-RvfInt64 $(if ($fields.Count -gt 19) { $fields[19] } else { '' })
  $qpcFrequency = ConvertTo-RvfInt64 $(if ($fields.Count -gt 20) { $fields[20] } else { '' })
  $fdo = if ($fields.Count -gt 22) { (ConvertTo-RvfCsvValue $fields[22]).ToUpperInvariant() } else { '' }
  if (-not $clock.valid -or -not $qpc.valid -or -not $qpcFrequency.valid -or -not $fdo) {
    return [ordered]@{
      kind = 'malformed'
      line_number = $LineNumber
      error = 'required-clock-qpc-or-fdo-field-missing'
      line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line }
    }
  }

  $fact = [ordered]@{
    event_name = $payloadEvent
    rendered_event_name = $renderedEvent
    utc_filetime = $clock.value
    utc = [DateTime]::FromFileTimeUtc($clock.value).ToString('yyyy-MM-ddTHH:mm:ss.fffffffZ')
    qpc = $qpc.value
    qpc_frequency = $qpcFrequency.value
    fdo = $fdo
    adapter = ''
    irp = ''
    minor = $null
    status = ''
    status_success = $false
    remaining_instances = $null
    line_number = $LineNumber
  }

  if ($payloadEvent -eq 'AdapterGuardReleaseEnd') {
    if ($fields.Count -lt 25) {
      return [ordered]@{ kind = 'malformed'; line_number = $LineNumber; error = 'guard-release-fields-truncated'; line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line } }
    }
    $remaining = ConvertTo-RvfInt64 $fields[24]
    if (-not $remaining.valid) {
      return [ordered]@{ kind = 'malformed'; line_number = $LineNumber; error = 'guard-release-remaining-instances-invalid'; line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line } }
    }
    $fact.adapter = ConvertTo-RvfCsvValue $fields[23]
    $fact.remaining_instances = [int]$remaining.value
  } else {
    if ($fields.Count -lt 26) {
      return [ordered]@{ kind = 'malformed'; line_number = $LineNumber; error = 'remove-dispatch-fields-truncated'; line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line } }
    }
    $minor = ConvertTo-RvfInt64 $fields[24]
    if (-not $minor.valid) {
      return [ordered]@{ kind = 'malformed'; line_number = $LineNumber; error = 'remove-dispatch-minor-invalid'; line_excerpt = if ($Line.Length -gt 180) { $Line.Substring(0, 180) } else { $Line } }
    }
    $fact.irp = (ConvertTo-RvfCsvValue $fields[23]).ToUpperInvariant()
    $fact.minor = [int]$minor.value
    $fact.status = ConvertTo-RvfCsvValue $fields[25]
    $fact.status_success = Test-RvfSuccessStatus $fields[25]
  }

  return [ordered]@{ kind = 'fact'; fact = $fact; line_number = $LineNumber }
}

function Read-RvfLifecycleCsv {
  [CmdletBinding()]
  param(
    [Parameter(Mandatory)][string]$Path,
    [long]$SinceFileTime = 0
  )

  $result = [ordered]@{
    path = $Path
    exists = $false
    header_present = $false
    line_count = 0
    target_fact_count = 0
    excluded_before_since_count = 0
    ignored_line_count = 0
    malformed_count = 0
    malformed_samples = @()
    facts = @()
  }
  if (-not (Test-Path -LiteralPath $Path)) { return $result }
  $result.exists = $true
  $facts = [Collections.Generic.List[object]]::new()
  $malformed = [Collections.Generic.List[object]]::new()
  $lineNumber = 0
  foreach ($line in [IO.File]::ReadLines($Path)) {
    $lineNumber += 1
    $result.line_count += 1
    if ($lineNumber -eq 1 -and "$line" -match '^\s*Event Name\s*,') {
      $result.header_present = $true
      continue
    }
    $parsed = ConvertFrom-RvfLifecycleCsvLine "$line" $lineNumber
    if ($parsed.kind -eq 'fact') {
      $result.target_fact_count += 1
      if ($SinceFileTime -and $parsed.fact.utc_filetime -lt $SinceFileTime) {
        $result.excluded_before_since_count += 1
      } else {
        $facts.Add($parsed.fact)
      }
    } elseif ($parsed.kind -eq 'malformed') {
      $result.malformed_count += 1
      if ($malformed.Count -lt 8) {
        $malformed.Add([ordered]@{
          line_number = $parsed.line_number
          error = $parsed.error
          line_excerpt = $parsed.line_excerpt
        })
      }
    } else {
      $result.ignored_line_count += 1
    }
  }
  $result.facts = @($facts.ToArray())
  $result.malformed_samples = @($malformed.ToArray())
  return $result
}

function Get-RvfRemovalQuiescenceEvaluation {
  [CmdletBinding()]
  param([object[]]$Facts)

  $factArray = @($Facts)
  $e1Candidates = @($factArray | Where-Object { $_.event_name -eq 'AdapterGuardReleaseEnd' -and $_.remaining_instances -eq 0 -and $_.fdo })
  $e2MinorCandidates = @($factArray | Where-Object { $_.event_name -eq 'PcDispatchIrpReturn' -and $_.minor -eq 2 -and $_.fdo })
  $e2SuccessCandidates = @($e2MinorCandidates | Where-Object { $_.status_success })

  $sameFdoPairs = [Collections.Generic.List[object]]::new()
  foreach ($e1 in $e1Candidates) {
    foreach ($e2 in $e2SuccessCandidates) {
      if ($e1.fdo -eq $e2.fdo) {
        $utcAfter = $e2.utc_filetime -gt $e1.utc_filetime
        $qpcAfter = $e2.qpc -gt $e1.qpc
        $sameFdoPairs.Add([ordered]@{ e1 = $e1; e2 = $e2; utc_after = $utcAfter; qpc_after = $qpcAfter })
      }
    }
  }
  $orderedPairs = @($sameFdoPairs.ToArray() | Where-Object { $_.utc_after -and $_.qpc_after })
  $selected = $null
  if ($orderedPairs.Count) {
    $selected = @($orderedPairs | Sort-Object { $_.e1.utc_filetime }, { $_.e2.utc_filetime } | Select-Object -First 1)[0]
  }

  $satisfied = [bool]$selected
  if ($satisfied) {
    $failureReason = ''
  } elseif (-not $factArray.Count) {
    $failureReason = 'missing-lifecycle-evidence'
  } elseif (-not $e1Candidates.Count) {
    $failureReason = 'missing-guard-release'
  } elseif (-not $e2MinorCandidates.Count) {
    $failureReason = 'missing-remove-dispatch'
  } elseif (-not $e2SuccessCandidates.Count) {
    $failureReason = 'non-success-status'
  } elseif (-not $sameFdoPairs.Count) {
    $failureReason = 'different-fdo'
  } else {
    $failureReason = 'wrong-order'
  }

  $order = [ordered]@{
    satisfied = $satisfied
    utc_comparison = 'not-evaluated'
    qpc_comparison = 'not-evaluated'
    utc_delta_ms = $null
    qpc_delta = $null
    qpc_delta_ms = $null
  }
  $e1Fact = $null
  $e2Fact = $null
  $fdo = ''
  if ($selected) {
    $e1Fact = $selected.e1
    $e2Fact = $selected.e2
    $fdo = $selected.e1.fdo
    $order.utc_comparison = 'e2-after-e1'
    $order.qpc_comparison = 'e2-after-e1'
    $order.utc_delta_ms = [Math]::Round(($e2Fact.utc_filetime - $e1Fact.utc_filetime) / 10000.0, 3)
    $order.qpc_delta = $e2Fact.qpc - $e1Fact.qpc
    if ($e1Fact.qpc_frequency -gt 0) {
      $order.qpc_delta_ms = [Math]::Round(($order.qpc_delta * 1000.0) / $e1Fact.qpc_frequency, 3)
    }
  }

  return [ordered]@{
    satisfied = $satisfied
    failure_reason = $failureReason
    e1 = $e1Fact
    e2 = $e2Fact
    fdo = $fdo
    order = $order
    counts = [ordered]@{
      input_facts = $factArray.Count
      guard_release_zero = $e1Candidates.Count
      remove_dispatch_minor = $e2MinorCandidates.Count
      remove_dispatch_success = $e2SuccessCandidates.Count
      same_fdo_pairs = $sameFdoPairs.Count
      ordered_pairs = $orderedPairs.Count
    }
    candidate_facts = @($factArray | Select-Object -First 16)
  }
}

function Get-RvfRemovalSourceUsability {
  param([Parameter(Mandatory)][object]$Source)

  if (-not $Source.attempted) { return [ordered]@{ usable = $false; reason = 'not-attempted' } }
  if (-not $Source.started) { return [ordered]@{ usable = $false; reason = if ($Source.error) { "start-failed:$($Source.error)" } else { 'start-failed' } } }
  if (-not $Source.decode_completed) { return [ordered]@{ usable = $false; reason = if ($Source.error) { "decode-incomplete:$($Source.error)" } else { 'decode-incomplete' } } }
  if ($Source.event_loss -and $Source.event_loss.status -ne 'none') {
    return [ordered]@{ usable = $false; reason = "event-loss-$($Source.event_loss.status)" }
  }
  if (-not $Source.csv -or -not $Source.csv.exists) { return [ordered]@{ usable = $false; reason = 'csv-missing' } }
  if (-not $Source.csv.header_present) { return [ordered]@{ usable = $false; reason = 'csv-header-missing' } }
  if ($Source.csv.malformed_count -gt 0) { return [ordered]@{ usable = $false; reason = "csv-malformed-$($Source.csv.malformed_count)" } }
  return [ordered]@{ usable = $true; reason = 'usable' }
}

function Resolve-RvfRemovalGateDecision {
  [CmdletBinding()]
  param(
    [Parameter(Mandatory)][object]$WeakEvidence,
    [Parameter(Mandatory)][object[]]$Sources
  )

  $diagnostics = [Collections.Generic.List[object]]::new()
  $usableSources = [Collections.Generic.List[object]]::new()
  foreach ($source in $Sources) {
    $usability = Get-RvfRemovalSourceUsability $source
    $evaluation = $source.evaluation
    $diagnostics.Add([ordered]@{
      source_mode = $source.source_mode
      usable = $usability.usable
      reason = $usability.reason
      lifecycle_satisfied = if ($evaluation) { [bool]$evaluation.satisfied } else { $false }
      lifecycle_failure_reason = if ($evaluation) { $evaluation.failure_reason } else { 'not-evaluated' }
      csv_path = if ($source.csv) { $source.csv.path } else { '' }
    })
    if ($usability.usable) { $usableSources.Add($source) }
  }

  $usableArray = @($usableSources.ToArray())
  $chosen = $null
  foreach ($source in $usableArray) {
    if ($source.evaluation -and $source.evaluation.satisfied) {
      $chosen = $source
      break
    }
  }
  if (-not $chosen -and $usableArray.Count) { $chosen = $usableArray[0] }

  $weakTerminal = $false
  $weakErrorCount = 0
  if ($WeakEvidence) {
    $weakTerminal = [bool]$WeakEvidence.terminal
    $weakErrorCount = @($WeakEvidence.errors).Count
  }

  if (-not $chosen) {
    $verdict = 'observability_unsupported'
    $caseVerdict = 'Unsupported'
    $reason = 'no-usable-lifecycle-observability-path'
  } elseif ($weakErrorCount -gt 0) {
    $verdict = 'observability_unsupported'
    $caseVerdict = 'Unsupported'
    $reason = 'weak-pnp-polling-unavailable'
  } else {
    $evaluation = $chosen.evaluation
    $lifecycleSatisfied = $evaluation -and $evaluation.satisfied
    if ($lifecycleSatisfied -and $weakTerminal) {
      $verdict = 'gate_satisfied'
      $caseVerdict = $null
      $reason = 'weak-terminal-and-lifecycle-e1-e2-order-observed'
    } else {
      $verdict = 'quiescence_timeout'
      $caseVerdict = 'NotRun'
      $parts = @()
      if (-not $lifecycleSatisfied) { $parts += "lifecycle-$($evaluation.failure_reason)" }
      if (-not $weakTerminal) { $parts += 'weak-terminal-not-observed' }
      $reason = ($parts -join '+')
    }
  }

  $allowed = ($verdict -eq 'gate_satisfied')
  return [ordered]@{
    verdict = $verdict
    verdict_reason = $reason
    case_verdict = $caseVerdict
    recovery_allowed = $allowed
    source_mode = if ($chosen) { $chosen.source_mode } else { 'none' }
    chosen_lifecycle = if ($chosen) { $chosen.evaluation } else { $null }
    source_diagnostics = @($diagnostics.ToArray())
    recreate_decision = [ordered]@{
      allowed = $allowed
      decision = if ($allowed) { 'recreate-allowed' } else { "blocked-$verdict" }
      reason = $reason
    }
  }
}


function Get-RvfRemovalObjectValue {
  param([AllowNull()][object]$Object, [Parameter(Mandatory)][string]$Name)

  if ($null -eq $Object) { return $null }
  if ($Object -is [System.Collections.IDictionary]) {
    if ($Object.Contains($Name)) { return $Object[$Name] }
    return $null
  }
  $property = $Object.PSObject.Properties[$Name]
  if ($property) { return $property.Value }
  return $null
}

function Test-RvfRemovalUtcText {
  param([AllowNull()][object]$Value)
  if ($null -eq $Value -or [string]::IsNullOrWhiteSpace("$Value")) { return $false }
  $parsed = [DateTime]::MinValue
  return [DateTime]::TryParse("$Value", [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AdjustToUniversal, [ref]$parsed)
}

function Test-RvfRemovalNonNegativeNumber {
  param([AllowNull()][object]$Value)
  if ($null -eq $Value) { return $false }
  $parsed = 0.0
  return [double]::TryParse("$Value", [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$parsed) -and $parsed -ge 0
}

function Get-RvfRemovalHandleReleaseValidation {
  [CmdletBinding()]
  param([AllowNull()][object]$Phase)

  $missing = [Collections.Generic.List[string]]::new()
  if ($null -eq $Phase) {
    $missing.Add('phase-missing')
  } else {
    if ((Get-RvfRemovalObjectValue $Phase 'schema_version') -ne 'rf1118-post-measurement-handle-release/v1') { $missing.Add('schema_version') }
    if ((Get-RvfRemovalObjectValue $Phase 'role') -ne 'post-measurement-handle-release') { $missing.Add('role') }
    $attempted = Get-RvfRemovalObjectValue $Phase 'attempted'
    if ($null -eq $attempted -or $attempted -isnot [bool]) { $missing.Add('attempted') }
    $interpretation = Get-RvfRemovalObjectValue $Phase 'interpretation'
    if ($null -eq $interpretation) {
      $missing.Add('interpretation')
    } else {
      if ((Get-RvfRemovalObjectValue $interpretation 'causal_evidence_for_quiescence') -ne $false) { $missing.Add('interpretation.causal_evidence_for_quiescence') }
      if ((Get-RvfRemovalObjectValue $interpretation 'product_recovery_contract') -ne $false) { $missing.Add('interpretation.product_recovery_contract') }
      if ((Get-RvfRemovalObjectValue $interpretation 'gate_predicate_changed') -ne $false) { $missing.Add('interpretation.gate_predicate_changed') }
    }

    if ($attempted -eq $false) {
      if ([string]::IsNullOrWhiteSpace("$(Get-RvfRemovalObjectValue $Phase 'reason')")) { $missing.Add('reason') }
    } elseif ($attempted -eq $true) {
      if ([string]::IsNullOrWhiteSpace("$(Get-RvfRemovalObjectValue $Phase 'sequence')")) { $missing.Add('sequence') }
      $timing = Get-RvfRemovalObjectValue $Phase 'timing'
      if ($null -eq $timing) {
        $missing.Add('timing')
      } else {
        if (-not (Test-RvfRemovalUtcText (Get-RvfRemovalObjectValue $timing 'begin_utc'))) { $missing.Add('timing.begin_utc') }
        if (-not (Test-RvfRemovalUtcText (Get-RvfRemovalObjectValue $timing 'end_utc'))) { $missing.Add('timing.end_utc') }
        if (-not (Test-RvfRemovalNonNegativeNumber (Get-RvfRemovalObjectValue $timing 'duration_ms'))) { $missing.Add('timing.duration_ms') }
      }
      $overallExit = Get-RvfRemovalObjectValue $Phase 'overall_exit'
      if ($overallExit -notin @(0, 1)) { $missing.Add('overall_exit') }
      $services = @(Get-RvfRemovalObjectValue $Phase 'services')
      if ($services.Count -ne 2) {
        $missing.Add('services.count')
      } else {
        foreach ($serviceName in @('AudioEndpointBuilder', 'Audiosrv')) {
          $service = @($services | Where-Object { (Get-RvfRemovalObjectValue $_ 'name') -eq $serviceName }) | Select-Object -First 1
          if (-not $service) {
            $missing.Add("services.$serviceName")
            continue
          }
          if ([string]::IsNullOrWhiteSpace("$(Get-RvfRemovalObjectValue $service 'before_status')")) { $missing.Add("services.$serviceName.before_status") }
          if ([string]::IsNullOrWhiteSpace("$(Get-RvfRemovalObjectValue $service 'after_status')")) { $missing.Add("services.$serviceName.after_status") }
          if (-not (Test-RvfRemovalUtcText (Get-RvfRemovalObjectValue $service 'restart_begin_utc'))) { $missing.Add("services.$serviceName.restart_begin_utc") }
          if (-not (Test-RvfRemovalUtcText (Get-RvfRemovalObjectValue $service 'restart_end_utc'))) { $missing.Add("services.$serviceName.restart_end_utc") }
          if (-not (Test-RvfRemovalNonNegativeNumber (Get-RvfRemovalObjectValue $service 'duration_ms'))) { $missing.Add("services.$serviceName.duration_ms") }
          if ((Get-RvfRemovalObjectValue $service 'exit_code') -notin @(0, 1)) { $missing.Add("services.$serviceName.exit_code") }
        }
      }
    }
  }

  return [ordered]@{
    valid = ($missing.Count -eq 0)
    missing_facts = @($missing.ToArray())
    checked_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
  }
}

function New-RvfRemovalHandleReleaseNotRun {
  [CmdletBinding()]
  param([Parameter(Mandatory)][string]$Reason)

  $phase = [ordered]@{
    schema_version = 'rf1118-post-measurement-handle-release/v1'
    role = 'post-measurement-handle-release'
    attempted = $false
    reason = $Reason
    sequence = ''
    timing = $null
    overall_exit = $null
    services = @()
    problems = @()
    interpretation = [ordered]@{
      causal_evidence_for_quiescence = $false
      product_recovery_contract = $false
      gate_predicate_changed = $false
      note = 'harness-only service handle-release phase; it neither proves quiescence nor permits recreate'
    }
  }
  $phase.validation = Get-RvfRemovalHandleReleaseValidation $phase
  return $phase
}

Export-ModuleMember -Function @(
  'Get-RvfRemovalLifecycleProviderGuid',
  'Get-RvfRemovalEtwSessionLoss',
  'ConvertFrom-RvfLifecycleCsvLine',
  'Read-RvfLifecycleCsv',
  'Get-RvfRemovalQuiescenceEvaluation',
  'Resolve-RvfRemovalGateDecision',
  'Get-RvfRemovalHandleReleaseValidation',
  'New-RvfRemovalHandleReleaseNotRun',
  'Test-RvfSuccessStatus'
)
