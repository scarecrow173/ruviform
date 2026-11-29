# tools/virtual-audio-driver/Invoke-XrunCases.ps1
# Issue #1009 — deterministic xrun case controller for the provisioned
# virtual-audio-driver-probe workflow. The controller owns registry validation,
# write/cleanup, process lifetime, raw stdout/stderr capture, and final
# rf1009-xrun-case/v1 aggregation. Rust harness code only observes streams.

[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$Os,
  [string]$OutputDir = "$PWD",
  [int]$StartPacket = 20,
  [int]$PacketCount = 3,
  [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
. ./tools/testsigned-driver/probe-stage.ps1

$script:RegistryServiceRoot = 'SYSTEM\CurrentControlSet\Services\RvfVirtualAudio'
$script:RegistrySubKey = "$script:RegistryServiceRoot\Parameters"
$script:RegistryPath = "HKLM:\$script:RegistrySubKey"
$script:XrunValues = @('RvfXrunScenario', 'RvfXrunStartPacket', 'RvfXrunPacketCount')
$script:CaseDefinitions = @(
  [ordered]@{ name = 'capture-overflow-drop-input'; test = 'virtual_audio_xrun_capture_overflow_drop_input'; scenario = 1; scenario_name = 'capture-overflow-drop' },
  [ordered]@{ name = 'capture-content-gap-input-negative'; test = 'virtual_audio_xrun_capture_content_gap_input_negative'; scenario = 2; scenario_name = 'capture-content-gap' }
)
$script:XrunTraceProviderCandidates = @(
  [ordered]@{
    id = 'portcls-event-control'; class = 'PortClsEvent'; guid = '{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'
    capture = $true; role = 'trace-control-primary'
    adoption_reason = 'root\wmi RegisteredGuids marks this as Trace Control Guid; WMI trace events are enabled through the control GUID rather than child event-class GUIDs'
  },
  [ordered]@{
    id = 'portcls-audioengine'; class = 'PortCls_AudioEngine'; guid = '{97BCD203-6286-4974-801D-A293B921F84B}'
    capture = $true; role = 'event-class-cross-check'
    adoption_reason = 'PortCls miniport engine WMI event class; captured as an event-class cross-check while the parent trace-control GUID enables WMI tracing'
  },
  [ordered]@{
    id = 'portcls-position'; class = 'PortCls_Position'; guid = '{93BB152D-DF9E-4282-B709-1696392F2557}'
    capture = $true; role = 'exploratory-candidate'
    adoption_reason = 'PortCls position WMI event class captured as a bounded cross-check; it is not assumed to carry IHV payloads'
  },
  [ordered]@{
    id = 'microsoft-windows-audio'; class = $null; guid = '{AE4BD3BE-F36F-45B6-8D21-BDD6FB832853}'
    capture = $false; role = 'rejected-control'
    adoption_reason = 'run 45932170760 showed this manifest is the user-mode audioses.dll provider; discovery-only control, not a kernel capture candidate'
  }
)

New-Item -ItemType Directory -Force $OutputDir | Out-Null
$script:OutputRoot = (Resolve-Path -LiteralPath $OutputDir).Path
$script:ControllerLog = Join-Path $script:OutputRoot "xrun-controller-$Os.txt"
New-Item -ItemType File -Force $script:ControllerLog | Out-Null
$script:HarnessProblems = @()
$script:CaseResults = @()

function Write-XrunLog([string]$line) {
  "  $line" | Out-Probe $script:ControllerLog | Out-Null
}

function Test-XrunScenarioParameters([int]$scenario, [int]$start, [int]$count) {
  if ($scenario -notin @(1, 2)) { return [ordered]@{ valid = $false; reason = "unknown-scenario-$scenario" } }
  if ($start -lt 0 -or $start -gt 4096) { return [ordered]@{ valid = $false; reason = "start-packet-out-of-range-$start" } }
  if ($count -lt 1) { return [ordered]@{ valid = $false; reason = "packet-count-below-minimum-$count" } }
  if ($count -gt 16) { return [ordered]@{ valid = $false; reason = "packet-count-above-maximum-$count" } }
  return [ordered]@{ valid = $true; reason = 'valid' }
}

function Get-MapValue($map, [string]$key) {
  if ($null -eq $map) { return $null }
  if ($map -is [System.Collections.IDictionary]) {
    if ($map.Contains($key)) { return $map[$key] }
    return $null
  }
  $property = $map.PSObject.Properties[$key]
  if ($property) { return $property.Value }
  return $null
}

function ConvertTo-XrunArgumentLine([string[]]$arguments) {
  $quote = [string][char]34
  $parts = foreach ($argument in $arguments) {
    if ($argument -match '\s') { $quote + $argument + $quote } else { $argument }
  }
  return ($parts -join ' ')
}

function Invoke-XrunCommand([string]$filePath, [string[]]$arguments, [int]$timeoutSeconds = 15) {
  $result = [ordered]@{
    exit_code = $null; timed_out = $false; stdout = ''; stderr = ''; start_error = ''
    command = $filePath + ' ' + (ConvertTo-XrunArgumentLine $arguments)
  }
  $process = $null
  try {
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $filePath
    $startInfo.Arguments = ConvertTo-XrunArgumentLine $arguments
    $startInfo.UseShellExecute = $false
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.CreateNoWindow = $true
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    [void]$process.Start()
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $exited = $process.WaitForExit($timeoutSeconds * 1000)
    if (-not $exited) {
      $result.timed_out = $true
      try { $process.Kill() } catch {}
      $process.WaitForExit()
    } else {
      $result.exit_code = $process.ExitCode
    }
    try { if ($stdoutTask.Wait(5000)) { $result.stdout = $stdoutTask.Result } } catch {}
    try { if ($stderrTask.Wait(5000)) { $result.stderr = $stderrTask.Result } } catch {}
  } catch {
    $result.start_error = $_.Exception.Message
  } finally {
    if ($process) { $process.Dispose() }
  }
  return $result
}

function Add-XrunCommandEvidence([string]$logPath, [string]$label, [object]$result) {
  Add-Content -LiteralPath $logPath -Encoding utf8 -Value "`n$label"
  Add-Content -LiteralPath $logPath -Encoding utf8 -Value "command: $($result.command)"
  Add-Content -LiteralPath $logPath -Encoding utf8 -Value "exit_code: $($result.exit_code) timed_out: $($result.timed_out) start_error: $($result.start_error)"
  if ($result.stdout) { Add-Content -LiteralPath $logPath -Encoding utf8 -Value "stdout:`n$($result.stdout)" }
  if ($result.stderr) { Add-Content -LiteralPath $logPath -Encoding utf8 -Value "stderr:`n$($result.stderr)" }
}

function Test-XrunGuidBinaryEvidence([string]$filePath, [string]$guidText) {
  try {
    if (-not (Test-Path -LiteralPath $filePath)) { return [ordered]@{ present = $false; error = 'file-missing' } }
    $bytes = [System.IO.File]::ReadAllBytes($filePath)
    $needle = [guid]::Parse($guidText.Trim('{}')).ToByteArray()
    for ($i = 0; $i -le $bytes.Length - $needle.Length; $i++) {
      $matched = $true
      for ($j = 0; $j -lt $needle.Length; $j++) {
        if ($bytes[$i + $j] -ne $needle[$j]) { $matched = $false; break }
      }
      if ($matched) { return [ordered]@{ present = $true; error = '' } }
    }
    return [ordered]@{ present = $false; error = '' }
  } catch {
    return [ordered]@{ present = $false; error = $_.Exception.Message }
  }
}

function Get-XrunWmiProviderDiscovery {
  $errors = @()
  $wmiRows = @()
  $classes = @()
  try {
    $classes = @(Get-CimClass -Namespace root/wmi -ClassName 'PortCls*' -ErrorAction Stop)
    foreach ($class in $classes) {
      $wmiRows += [ordered]@{
        class = $class.CimClassName
        super_class = $class.CimSuperClassName
        guid = "$(($class.CimClassQualifiers['Guid']).Value)"
        display_name = "$(($class.CimClassQualifiers['DisplayName']).Value)"
        property_count = @($class.CimClassProperties).Count
      }
    }
  } catch {
    $errors += "portcls-wmi-class-query:$($_.Exception.Message)"
  }

  $registeredRows = @()
  try {
    $registeredRows = @(Get-CimInstance -Namespace root/wmi -ClassName RegisteredGuids -ErrorAction Stop | ForEach-Object {
      [ordered]@{
        instance_name = "$($_.InstanceName)"; active = [bool]$_.Active; is_enabled = [bool]$_.IsEnabled
        guid_type = [int]$_.GuidType; logger_id = [int]$_.LoggerId; enable_flags = [int]$_.EnableFlags; enable_level = [int]$_.EnableLevel
      }
    })
  } catch {
    $errors += "registered-guids-query:$($_.Exception.Message)"
  }

  $portclsPath = Join-Path $env:SystemRoot 'System32\drivers\portcls.sys'
  $candidates = foreach ($candidate in $script:XrunTraceProviderCandidates) {
    $copy = [ordered]@{}
    foreach ($key in $candidate.Keys) { $copy[$key] = $candidate[$key] }
    $classRow = @($wmiRows | Where-Object { $_.class -eq $candidate.class }) | Select-Object -First 1
    $copy['wmi_discovered'] = ($null -ne $classRow)
    $copy['wmi_display_name'] = if ($classRow) { $classRow.display_name } else { '' }
    $copy['wmi_super_class'] = if ($classRow) { $classRow.super_class } else { '' }
    if ($candidate.capture) {
      $binary = Test-XrunGuidBinaryEvidence $portclsPath $candidate.guid
      $copy['module'] = 'portcls.sys'
      $copy['module_guid_evidence'] = [bool]$binary.present
      $copy['module_guid_evidence_error'] = "$($binary.error)"
    } else {
      $copy['module'] = 'audioses.dll manifest (user-mode)'
      $copy['module_guid_evidence'] = $false
      $copy['module_guid_evidence_error'] = 'not-scanned-discovery-only-control'
    }
    $copy
  }
  return [ordered]@{ candidates = @($candidates); wmi_rows = $wmiRows; registered_guids = $registeredRows; errors = $errors }
}

function Write-XrunProviderDiscoveryLog([string]$logPath, [object]$discovery, [string]$caseName) {
  $lines = @()
  $lines += "case: $caseName"
  $lines += "recorded_utc: $([DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'))"
  $lines += 'selection: PortCls/WMI kernel-provider candidate capture; Microsoft-Windows-Audio remains discovery-only rejected control after run 45932170760'
  $lines += ''
  $lines += 'candidates:'
  foreach ($candidate in $discovery.candidates) {
    $lines += "- id=$($candidate.id) guid=$($candidate.guid) capture=$($candidate.capture) role=$($candidate.role) wmi_discovered=$($candidate.wmi_discovered) display=$($candidate.wmi_display_name) module=$($candidate.module) module_guid_evidence=$($candidate.module_guid_evidence) reason=$($candidate.adoption_reason)"
  }
  $lines += ''
  $lines += 'root\wmi PortCls classes:'
  foreach ($row in $discovery.wmi_rows) {
    $lines += "- class=$($row.class) super=$($row.super_class) guid=$($row.guid) display=$($row.display_name) property_count=$($row.property_count)"
  }
  $lines += ''
  $lines += 'RegisteredGuids rows:'
  if (@($discovery.registered_guids).Count) {
    foreach ($row in $discovery.registered_guids) {
      $lines += "- instance=$($row.instance_name) active=$($row.active) enabled=$($row.is_enabled) type=$($row.guid_type) logger=$($row.logger_id) flags=$($row.enable_flags) level=$($row.enable_level)"
    }
  } else {
    $lines += '- none returned'
  }
  $lines += ''
  $lines += "discovery errors: $($discovery.errors -join ';')"
  Set-Content -LiteralPath $logPath -Encoding utf8 -Value $lines

  foreach ($provider in @('Microsoft-Windows-Audio', 'Microsoft-Windows-KernelStreaming')) {
    $result = Invoke-XrunCommand 'wevtutil.exe' @('gp', $provider) 10
    Add-XrunCommandEvidence $logPath "wevtutil gp $provider" $result
    $result = Invoke-XrunCommand 'logman.exe' @('query', 'providers', $provider) 15
    Add-XrunCommandEvidence $logPath "logman query providers $provider" $result
  }
}

function ConvertTo-XrunU64LEHex([uint64]$value) {
  $bytes = [BitConverter]::GetBytes([uint64]$value)
  return (($bytes | ForEach-Object { $_.ToString('x2') }) -join '')
}

function ConvertFrom-XrunU64LEHex([string]$hex) {
  $bytes = New-Object byte[] 8
  for ($i = 0; $i -lt 8; $i++) {
    $bytes[$i] = [Convert]::ToByte($hex.Substring($i * 2, 2), 16)
  }
  return [BitConverter]::ToUInt64($bytes, 0)
}

function Format-XrunU64Hex([uint64]$value) {
  return ('0x' + $value.ToString('x16'))
}

function Get-XrunTracePayloadHitsFromHex([string]$hex) {
  $normalized = ($hex -replace '[^0-9A-Fa-f]', '').ToLowerInvariant()
  $hits = @()
  foreach ($eventId in @(0x1001, 0x1002, 0x1003, 0x1004, 0x1005)) {
    $needle = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex ([uint64]$eventId))
    $index = $normalized.IndexOf($needle)
    while ($index -ge 0) {
      $qwords = @()
      for ($offset = $index; (($offset + 16) -le $normalized.Length) -and ($qwords.Count -lt 6); $offset += 16) {
        $qwords += Format-XrunU64Hex (ConvertFrom-XrunU64LEHex $normalized.Substring($offset, 16))
      }
      $hits += [ordered]@{
        event_id = ('0x' + ([uint64]$eventId).ToString('x4'))
        byte_offset = [int]($index / 2)
        qwords = $qwords
      }
      $index = $normalized.IndexOf($needle, $index + 2)
    }
  }
  return $hits
}

function Get-XrunTraceDecodeDiagnostics([string]$xmlPath, [object[]]$providers) {
  $result = [ordered]@{
    status = 'xml-missing'; summary = 'xml-missing'; events_total = 0; events_lost = $null; buffers_lost = $null
    provider_event_counts = @(); payload_container_count = 0; ihv_hits = @(); hit_ids = @(); xml_bytes = 0
  }
  if (-not (Test-Path -LiteralPath $xmlPath)) { return $result }
  $xml = Get-Content -LiteralPath $xmlPath -Raw -Encoding UTF8
  $result.xml_bytes = [Text.Encoding]::UTF8.GetByteCount($xml)
  $result.events_total = [regex]::Matches($xml, '<Event[\s>]').Count
  $eventsLostMatch = [regex]::Match($xml, '<Data Name="EventsLost">\s*(\d+)')
  if ($eventsLostMatch.Success) { $result.events_lost = [int]$eventsLostMatch.Groups[1].Value }
  $buffersLostMatch = [regex]::Match($xml, '<Data Name="BuffersLost">\s*(\d+)')
  if ($buffersLostMatch.Success) { $result.buffers_lost = [int]$buffersLostMatch.Groups[1].Value }

  $providerCounts = @()
  foreach ($provider in $providers) {
    if (-not $provider.capture) { continue }
    $guidPattern = [regex]::Escape("$($provider.guid)")
    $providerOccurrences = [regex]::Matches($xml, '(?i)<Provider\s+Guid="' + $guidPattern + '"').Count
    $eventGuidOccurrences = [regex]::Matches($xml, '(?i)<EventGuid>' + $guidPattern + '</EventGuid>').Count
    $providerCounts += [ordered]@{
      id = $provider.id; guid = $provider.guid; provider_occurrences = $providerOccurrences; event_guid_occurrences = $eventGuidOccurrences
    }
  }
  $result.provider_event_counts = $providerCounts

  $payloadMatches = [regex]::Matches($xml, '(?s)<(?:BinaryEventData|EventPayload)>([0-9A-Fa-f]+)</(?:BinaryEventData|EventPayload)>')
  $result.payload_container_count = $payloadMatches.Count
  $hits = @()
  foreach ($payloadMatch in $payloadMatches) {
    $hits += @(Get-XrunTracePayloadHitsFromHex $payloadMatch.Groups[1].Value)
  }
  $result.ihv_hits = $hits
  $result.hit_ids = @($hits | ForEach-Object { $_.event_id } | Sort-Object -Unique)

  if ($hits.Count -gt 0) {
    $result.status = 'decoded'
    $result.summary = 'ihv-events-decoded'
  } elseif ($result.payload_container_count -eq 0) {
    $result.status = 'decoded-no-payload-containers'
    $result.summary = 'xml-decoded-but-no-binary-payload-containers'
  } elseif (@($providerCounts | Where-Object { $_.provider_occurrences -gt 0 }).Count -gt 0) {
    $result.status = 'decoded-no-ihv-hits'
    $result.summary = 'candidate-provider-events-present-no-ihv-events'
  } else {
    $result.status = 'decoded-no-candidate-events'
    $result.summary = 'candidate-provider-events-absent-no-ihv-events'
  }
  if ($null -ne $result.events_lost -and $result.events_lost -gt 0) { $result.summary += ';events-lost' }
  if ($null -ne $result.buffers_lost -and $result.buffers_lost -gt 0) { $result.summary += ';buffers-lost' }
  return $result
}

function Write-XrunTraceDecodeArtifacts([object]$decode, [string]$txtPath, [string]$jsonPath) {
  $lines = @()
  $lines += "status: $($decode.status)"
  $lines += "summary: $($decode.summary)"
  $lines += "events_total: $($decode.events_total)"
  $lines += "events_lost: $($decode.events_lost)"
  $lines += "buffers_lost: $($decode.buffers_lost)"
  $lines += "payload_container_count: $($decode.payload_container_count)"
  $lines += 'provider_event_counts:'
  foreach ($count in $decode.provider_event_counts) {
    $lines += "- id=$($count.id) guid=$($count.guid) provider_occurrences=$($count.provider_occurrences) event_guid_occurrences=$($count.event_guid_occurrences)"
  }
  $lines += 'ihv_hits:'
  foreach ($hit in $decode.ihv_hits) {
    $lines += "- event_id=$($hit.event_id) byte_offset=$($hit.byte_offset) qwords=$($hit.qwords -join ',')"
  }
  Set-Content -LiteralPath $txtPath -Encoding utf8 -Value $lines
  ConvertTo-Json -InputObject $decode -Depth 8 | Set-Content -LiteralPath $jsonPath -Encoding utf8
}

function Get-XrunRegistryValueState([string]$name) {
  $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($script:RegistrySubKey, $false)
  if ($null -eq $key) {
    return [ordered]@{ Present = $false; Value = $null; Kind = $null; KeyMissing = $true }
  }
  try {
    $value = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($null -eq $value) {
      return [ordered]@{ Present = $false; Value = $null; Kind = $null; KeyMissing = $false }
    }
    return [ordered]@{ Present = $true; Value = $value; Kind = $key.GetValueKind($name); KeyMissing = $false }
  } finally {
    $key.Close()
  }
}

function Format-XrunRegistryState([object]$state) {
  if (-not $state.Present) { return 'absent' }
  return "present kind=$($state.Kind) value=$($state.Value)"
}

function Write-XrunScenarioRegistry([int]$scenario, [int]$start, [int]$count) {
  $before = [ordered]@{}
  foreach ($name in $script:XrunValues) {
    $before[$name] = Get-XrunRegistryValueState $name
    Write-XrunLog "registry before $name=$(Format-XrunRegistryState $before[$name])"
  }
  $result = [ordered]@{ attempted = $true; applied = $false; before = $before; error = '' }
  try {
    $key = [Microsoft.Win32.Registry]::LocalMachine.CreateSubKey($script:RegistrySubKey, $true)
    try {
      $key.SetValue('RvfXrunScenario', $scenario, [Microsoft.Win32.RegistryValueKind]::DWord)
      $key.SetValue('RvfXrunStartPacket', $start, [Microsoft.Win32.RegistryValueKind]::DWord)
      $key.SetValue('RvfXrunPacketCount', $count, [Microsoft.Win32.RegistryValueKind]::DWord)
    } finally {
      $key.Close()
    }
    $after = [ordered]@{}
    $ok = $true
    foreach ($name in $script:XrunValues) {
      $after[$name] = Get-XrunRegistryValueState $name
      Write-XrunLog "registry after-write $name=$(Format-XrunRegistryState $after[$name])"
      if (-not $after[$name].Present -or $after[$name].Kind -ne [Microsoft.Win32.RegistryValueKind]::DWord) { $ok = $false }
    }
    if ([int]$after['RvfXrunScenario'].Value -ne $scenario -or [int]$after['RvfXrunStartPacket'].Value -ne $start -or [int]$after['RvfXrunPacketCount'].Value -ne $count) { $ok = $false }
    $result.applied = $ok
    if (-not $ok) { $result.error = 'registry-write-verification-failed' }
  } catch {
    $result.error = $_.Exception.Message
  }
  Write-XrunLog "registry write scenario=$scenario start=$start count=$count applied=$($result.applied) error=$($result.error)"
  return $result
}

function Restore-XrunScenarioRegistry([object]$before) {
  $errors = @()
  try {
    $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($script:RegistrySubKey, $true)
    if ($null -eq $key) {
      $errors += 'parameters-key-missing-during-cleanup'
    } else {
      try {
        foreach ($name in $script:XrunValues) {
          $state = $before[$name]
          if ($state.Present) {
            $key.SetValue($name, $state.Value, $state.Kind)
          } else {
            $key.DeleteValue($name, $false)
          }
        }
      } finally {
        $key.Close()
      }
    }
  } catch {
    $errors += $_.Exception.Message
  }
  foreach ($name in $script:XrunValues) {
    $state = $before[$name]
    $after = Get-XrunRegistryValueState $name
    Write-XrunLog "registry after-cleanup $name=$(Format-XrunRegistryState $after)"
    if ($state.Present) {
      if (-not $after.Present -or $after.Kind -ne $state.Kind -or "$($after.Value)" -ne "$($state.Value)") {
        $errors += "$name-restore-mismatch"
      }
    } elseif ($after.Present) {
      $errors += "$name-delete-mismatch"
    }
  }
  if ($errors.Count) {
    Write-XrunLog "registry cleanup clear_failed: $($errors -join ';')"
    return [ordered]@{ state = 'clear_failed'; errors = $errors }
  }
  Write-XrunLog 'registry cleanup cleared'
  return [ordered]@{ state = 'cleared'; errors = @() }
}

function Test-XrunPreflight {
  $problems = @()
  $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
  if (-not $isAdmin) { $problems += 'administrator-required' }
  if (-not (Test-Path "HKLM:\$script:RegistryServiceRoot")) { $problems += 'driver-service-key-missing' }
  if (-not (Get-Command mise -ErrorAction SilentlyContinue)) { $problems += 'mise-not-found' } else {
    $cargoVersion = @(& mise exec -- cargo --version 2>&1)
    if ($LASTEXITCODE -ne 0) { $problems += 'cargo-through-mise-unavailable' }
    Write-XrunLog "preflight cargo: $($cargoVersion -join ' ') exit=$LASTEXITCODE"
  }

  $probeFile = Join-Path $script:OutputRoot "endpoint-probe-xrun-$Os.txt"
  $probeOut = @(& ./tools/virtual-audio-driver/Invoke-EndpointProbe.ps1 -OutFile $probeFile 2>&1)
  $probeExit = $LASTEXITCODE
  $probeText = (($probeOut | ForEach-Object { "$_" }) -join "`n")
  if (Test-Path -LiteralPath $probeFile) { $probeText += "`n" + (Get-Content -LiteralPath $probeFile -Raw -Encoding UTF8) }
  Write-XrunLog "preflight endpoint probe exit=$probeExit file=$probeFile"
  $exactPair = $probeText -match 'render "Ruviform Cable Input \(Ruviform Virtual Audio Device\)"[^\r\n]*capture "Ruviform Cable Output \(Ruviform Virtual Audio Device\)"[^\r\n]*stem="ruviform cable ruviform virtual audio device"'
  if ($probeExit -ne 0) { $problems += 'endpoint-probe-failed' }
  if (-not $exactPair) { $problems += 'ruviform-cable-endpoint-pair-missing' }
  return [ordered]@{ ok = ($problems.Count -eq 0); problems = $problems; admin = $isAdmin; probe_file = $probeFile }
}

function Read-XrunHarnessObservation([string]$resultFile) {
  if (-not (Test-Path -LiteralPath $resultFile)) {
    return [ordered]@{ ok = $false; problem = 'result-file-missing'; observation = $null }
  }
  try {
    $observation = Get-Content -LiteralPath $resultFile -Raw -Encoding UTF8 | ConvertFrom-Json
  } catch {
    return [ordered]@{ ok = $false; problem = "json-parse-failed:$($_.Exception.Message)"; observation = $null }
  }
  $problems = @()
  if ((Get-MapValue $observation 'schema') -ne 'rf1009-xrun-observation/v1') { $problems += 'schema-mismatch' }
  foreach ($key in 'case', 'endpoint', 'injection', 'oracle') {
    if ($null -eq (Get-MapValue $observation $key)) { $problems += "missing-$key" }
  }
  $oracle = Get-MapValue $observation 'oracle'
  foreach ($key in 'typed_xruns', 'clock_discontinuities', 'stream_invalidated', 'backend_errors', 'input_callbacks', 'output_callbacks', 'forward_frame_position_gaps', 'max_forward_gap_frames', 'sample_gap_detected', 'max_callback_stall_ms') {
    if ($null -eq (Get-MapValue $oracle $key)) { $problems += "missing-oracle-$key" }
  }
  if ($problems.Count) {
    return [ordered]@{ ok = $false; problem = ($problems -join ';'); observation = $observation }
  }
  return [ordered]@{ ok = $true; problem = ''; observation = $observation }
}

function Get-ObservationValue($observation, [string]$path, $default) {
  $current = $observation
  foreach ($part in ($path -split '\.')) {
    $current = Get-MapValue $current $part
    if ($null -eq $current) { return $default }
  }
  return $current
}

function Test-XrunFinalSchema($caseObject) {
  $problems = @()
  if ((Get-MapValue $caseObject 'schema') -ne 'rf1009-xrun-case/v1') { $problems += 'schema' }
  foreach ($path in @(
    'run.id', 'run.attempt', 'run.repo', 'run.sha', 'run.os', 'run.recorded_utc',
    'case.name', 'case.direction', 'case.result', 'case.detail',
    'endpoint.render_name', 'endpoint.capture_name', 'endpoint.capture_instance_id', 'endpoint.target_pin',
    'injection.control_surface', 'injection.scenario', 'injection.start_packet', 'injection.packet_count', 'injection.applied', 'injection.cleanup', 'injection.reload_boundary',
    'oracle.typed_xruns', 'oracle.clock_discontinuities', 'oracle.stream_invalidated', 'oracle.backend_errors', 'oracle.input_callbacks', 'oracle.output_callbacks', 'oracle.forward_frame_position_gaps', 'oracle.max_forward_gap_frames', 'oracle.sample_gap_detected', 'oracle.max_callback_stall_ms',
    'artifacts.raw_stdout', 'artifacts.raw_stderr', 'artifacts.controller_log'
  )) {
    if ($null -eq (Get-ObservationValue $caseObject $path $null)) { $problems += "missing-$path" }
  }
  if ((Get-ObservationValue $caseObject 'case.result' '') -notin @('Pass', 'Fail', 'NotRun', 'Unsupported')) { $problems += 'bad-case-result' }
  if ((Get-ObservationValue $caseObject 'injection.cleanup' '') -notin @('cleared', 'clear_failed', 'not_applicable')) { $problems += 'bad-cleanup-vocabulary' }
  if ((Get-ObservationValue $caseObject 'case.detail' '') -eq '') { $problems += 'empty-detail' }
  return ,$problems
}

function New-XrunFinalCase([string]$caseName, [string]$scenarioName, [string]$result, [string]$detail, [bool]$applied, [string]$cleanup, $observation, [string]$stdoutName, [string]$stderrName, [string]$controllerName, [object]$trace = $null) {
  $runId = if ($env:GITHUB_RUN_ID) { $env:GITHUB_RUN_ID } else { 'not-applicable-local' }
  $attempt = if ($env:GITHUB_RUN_ATTEMPT) { $env:GITHUB_RUN_ATTEMPT } else { 'not-applicable-local' }
  $repo = if ($env:RUVIFORM_RUN_REPO) { $env:RUVIFORM_RUN_REPO } elseif ($env:GITHUB_REPOSITORY) { $env:GITHUB_REPOSITORY } else { 'unknown-local' }
  $sha = if ($env:RUVIFORM_RUN_SHA) { $env:RUVIFORM_RUN_SHA } elseif ($env:GITHUB_SHA) { $env:GITHUB_SHA } else { 'unknown-local' }
  return [ordered]@{
    schema = 'rf1009-xrun-case/v1'
    run = [ordered]@{
      id = "$runId"; attempt = "$attempt"; repo = "$repo"; sha = "$sha"; os = $Os
      recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    }
    case = [ordered]@{ name = $caseName; direction = 'input'; result = $result; detail = $detail }
    endpoint = [ordered]@{
      render_name = "$(Get-ObservationValue $observation 'endpoint.render_name' '')"
      capture_name = "$(Get-ObservationValue $observation 'endpoint.capture_name' '')"
      capture_instance_id = "$(Get-ObservationValue $observation 'endpoint.capture_instance_id' '')"
      target_pin = 'loopback-capture'
    }
    injection = [ordered]@{
      control_surface = 'static-registry-stream-snapshot'; scenario = $scenarioName
      start_packet = $StartPacket; packet_count = $PacketCount; applied = $applied
      cleanup = $cleanup; reload_boundary = 'stream-open'
    }
    oracle = [ordered]@{
      typed_xruns = [int](Get-ObservationValue $observation 'oracle.typed_xruns' 0)
      clock_discontinuities = [int](Get-ObservationValue $observation 'oracle.clock_discontinuities' 0)
      stream_invalidated = [int](Get-ObservationValue $observation 'oracle.stream_invalidated' 0)
      backend_errors = [int](Get-ObservationValue $observation 'oracle.backend_errors' 0)
      input_callbacks = [int](Get-ObservationValue $observation 'oracle.input_callbacks' 0)
      output_callbacks = [int](Get-ObservationValue $observation 'oracle.output_callbacks' 0)
      forward_frame_position_gaps = [int](Get-ObservationValue $observation 'oracle.forward_frame_position_gaps' 0)
      max_forward_gap_frames = [int](Get-ObservationValue $observation 'oracle.max_forward_gap_frames' 0)
      sample_gap_detected = [bool](Get-ObservationValue $observation 'oracle.sample_gap_detected' $false)
      max_callback_stall_ms = [int](Get-ObservationValue $observation 'oracle.max_callback_stall_ms' 0)
    }
    artifacts = [ordered]@{
      raw_stdout = $stdoutName; raw_stderr = $stderrName; controller_log = $controllerName
      driver_trace = if ($trace) { $trace.etl_name } else { $null }; pcm_capture = $null
    }
    diagnostics = [ordered]@{
      driver_trace = if ($trace) {
        [ordered]@{
          status = $trace.status; detail = $trace.detail; etl = $trace.etl_name; xml = $trace.xml_name; provider_log = $trace.provider_log_name
          provider_file = $trace.provider_file_name; decode_log = $trace.decode_log_name; decode_json = $trace.decode_json_name
          provider = "$(Get-MapValue $trace 'provider')"; providers = (Get-MapValue $trace 'providers')
          decode_status = "$(Get-MapValue $trace 'decode_status')"; decode_summary = "$(Get-MapValue $trace 'decode_summary')"
          ihv_event_hits = [int](Get-ObservationValue $trace 'ihv_event_hits' 0); hit_ids = (Get-MapValue $trace 'hit_ids')
        }
      } else {
        [ordered]@{
          status = 'not_started'; detail = 'case-ended-before-trace-start'; etl = $null; xml = $null; provider_log = $null
          provider_file = $null; decode_log = $null; decode_json = $null; provider = 'PortClsEvent/{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'
          providers = $null; decode_status = 'not_started'; decode_summary = 'case-ended-before-trace-start'; ihv_event_hits = 0; hit_ids = @()
        }
      }
    }
  }
}


function Start-XrunDriverTrace([string]$caseName) {
  $session = "RvfXrun-$caseName-$PID"
  $base = Join-Path $script:OutputRoot "xrun-$caseName-$Os-driver-trace"
  $etl = "$base.etl"
  $xml = "$base.xml"
  $providerLog = "$base-providers.txt"
  $providerFile = "$base-provider-file.txt"
  $decodeLog = "$base-decode.txt"
  $decodeJson = "$base-decode.json"
  Remove-Item $etl, $xml, $providerLog, $providerFile, $decodeLog, $decodeJson -Force -ErrorAction SilentlyContinue
  $state = [ordered]@{
    status = 'unsupported'; session = $session; etl = $null; xml = $null; detail = 'not-started'
    etl_name = $null; xml_name = $null; provider_log_name = $null; provider_file_name = $null
    decode_log_name = $null; decode_json_name = $null; decode_status = 'not_started'; decode_summary = 'not-started'
    provider = 'PortClsEvent/{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'; providers = @(); ihv_event_hits = 0; hit_ids = @()
  }
  try {
    $discovery = Get-XrunWmiProviderDiscovery
    $state.providers = $discovery.candidates
    Write-XrunProviderDiscoveryLog $providerLog $discovery $caseName
    if (Test-Path -LiteralPath $providerLog) { $state.provider_log_name = [IO.Path]::GetFileName($providerLog) }
    $quote = [string][char]34
    $providerLines = foreach ($candidate in $discovery.candidates) {
      if ($candidate.capture) { $quote + $candidate.guid + $quote + ' 0xffffffffffffffff 0xff' }
    }
    if (-not @($providerLines).Count) {
      $state.detail = 'no-capture-candidates-discovered'
      Write-XrunLog "case $caseName driver trace unsupported: $($state.detail)"
      return $state
    }
    Set-Content -LiteralPath $providerFile -Encoding ascii -Value $providerLines
    $state.provider_file_name = [IO.Path]::GetFileName($providerFile)
    Add-Content -LiteralPath $providerLog -Encoding utf8 -Value "`nprovider file:"
    Add-Content -LiteralPath $providerLog -Encoding utf8 -Value ($providerLines -join "`n")
  } catch {
    $state.detail = "provider-discovery-exception:$($_.Exception.Message)"
    Write-XrunLog "case $caseName driver trace unsupported: $($state.detail)"
    return $state
  }

  if (-not (Get-Command logman.exe -ErrorAction SilentlyContinue)) {
    $state.detail = 'logman-unavailable'
    Write-XrunLog "case $caseName driver trace unsupported: logman unavailable"
    return $state
  }
  try {
    $delete = Invoke-XrunCommand 'logman.exe' @('delete', $session, '-ets') 10
    Add-XrunCommandEvidence $providerLog 'logman delete preexisting session (best effort)' $delete
    $createArgs = @('create', 'trace', $session, '-o', $etl, '-pf', $providerFile, '-max', '64', '-ets')
    $create = Invoke-XrunCommand 'logman.exe' $createArgs 15
    Add-XrunCommandEvidence $providerLog 'logman create PortCls/WMI candidate trace' $create
    if ($create.exit_code -ne 0 -or $create.timed_out -or $create.start_error) {
      $stop = Invoke-XrunCommand 'logman.exe' @('stop', $session, '-ets') 10
      $delete = Invoke-XrunCommand 'logman.exe' @('delete', $session, '-ets') 10
      Add-XrunCommandEvidence $providerLog 'logman stop after create failure (best effort)' $stop
      Add-XrunCommandEvidence $providerLog 'logman delete after create failure (best effort)' $delete
      $state.detail = "logman-create-exit-$($create.exit_code)-timeout-$($create.timed_out)-error-$($create.start_error)"
      Write-XrunLog "case $caseName driver trace unsupported: $($state.detail)"
      return $state
    }
    $query = Invoke-XrunCommand 'logman.exe' @('query', $session, '-ets') 10
    Add-XrunCommandEvidence $providerLog 'logman query session after start' $query
    try {
      $enabledRows = @(Get-CimInstance -Namespace root/wmi -ClassName RegisteredGuids -ErrorAction Stop | Where-Object { $_.InstanceName -in @('{9502cbc6-aa74-4eff-ba91-d9329bcce758}', '{97bcd203-6286-4974-801d-a293b921f84b}', '{93bb152d-df9e-4282-b709-1696392f2557}') })
      Add-Content -LiteralPath $providerLog -Encoding utf8 -Value "`nRegisteredGuids after session start:"
      foreach ($row in $enabledRows) {
        Add-Content -LiteralPath $providerLog -Encoding utf8 -Value "- instance=$($row.InstanceName) active=$($row.Active) enabled=$($row.IsEnabled) type=$($row.GuidType) logger=$($row.LoggerId) flags=$($row.EnableFlags) level=$($row.EnableLevel)"
      }
    } catch {
      Add-Content -LiteralPath $providerLog -Encoding utf8 -Value "RegisteredGuids after session start error: $($_.Exception.Message)"
    }
    $state.status = 'started'
    $state.detail = 'capture-started'
    Write-XrunLog "case $caseName driver trace started session=$session etl=$etl providers=PortClsEvent-control,PortCls_AudioEngine,PortCls_Position"
  } catch {
    $state.detail = "logman-create-exception:$($_.Exception.Message)"
    Write-XrunLog "case $caseName driver trace unsupported: $($state.detail)"
  }
  return $state
}

function Stop-XrunDriverTrace([object]$trace, [string]$caseName) {
  if ($null -eq $trace -or $trace.status -ne 'started') { return $trace }
  $base = Join-Path $script:OutputRoot "xrun-$caseName-$Os-driver-trace"
  $etl = "$base.etl"
  $xml = "$base.xml"
  $providerLog = "$base-providers.txt"
  $decodeLog = "$base-decode.txt"
  $decodeJson = "$base-decode.json"
  try {
    $stop = Invoke-XrunCommand 'logman.exe' @('stop', $trace.session, '-ets') 15
    Add-XrunCommandEvidence $providerLog 'logman stop session' $stop
    $delete = Invoke-XrunCommand 'logman.exe' @('delete', $trace.session, '-ets') 10
    Add-XrunCommandEvidence $providerLog 'logman delete session (best effort)' $delete
    if (Test-Path -LiteralPath $etl) {
      $trace.etl = $etl
      $trace.etl_name = [IO.Path]::GetFileName($etl)
      if (Get-Command tracerpt.exe -ErrorAction SilentlyContinue) {
        $convert = Invoke-XrunCommand 'tracerpt.exe' @($etl, '-o', $xml, '-of', 'XML', '-lr') 60
        Add-XrunCommandEvidence $providerLog 'tracerpt decode to XML' $convert
      } else {
        $convert = [ordered]@{ exit_code = $null; timed_out = $false; start_error = 'tracerpt-unavailable'; stdout = ''; stderr = ''; command = 'tracerpt.exe' }
        Add-XrunCommandEvidence $providerLog 'tracerpt decode to XML' $convert
      }
      if ($convert.exit_code -eq 0 -and (Test-Path -LiteralPath $xml)) {
        $trace.xml = $xml
        $trace.xml_name = [IO.Path]::GetFileName($xml)
        $decode = Get-XrunTraceDecodeDiagnostics $xml @($trace.providers)
        Write-XrunTraceDecodeArtifacts $decode $decodeLog $decodeJson
        $trace.decode_log_name = [IO.Path]::GetFileName($decodeLog)
        $trace.decode_json_name = [IO.Path]::GetFileName($decodeJson)
        $trace.decode_status = $decode.status
        $trace.decode_summary = $decode.summary
        $trace.ihv_event_hits = @($decode.ihv_hits).Count
        $trace.hit_ids = $decode.hit_ids
        $trace.status = 'captured'
        $trace.detail = "etl-and-xml-captured;decode=$($decode.summary)"
      } else {
        $trace.status = 'captured'
        $trace.detail = "etl-captured-xml-conversion-unavailable-exit-$($convert.exit_code)-timeout-$($convert.timed_out)-error-$($convert.start_error)"
        $trace.decode_status = 'xml-conversion-unavailable'
        $trace.decode_summary = $trace.detail
      }
    } else {
      $trace.status = 'unsupported'
      $trace.detail = 'trace-started-but-etl-missing'
      $trace.decode_status = 'etl-missing'
      $trace.decode_summary = $trace.detail
    }
  } catch {
    $trace.status = 'unsupported'
    $trace.detail = "trace-stop-exception:$($_.Exception.Message)"
    $trace.decode_status = 'stop-exception'
    $trace.decode_summary = $trace.detail
  }
  Write-XrunLog "case $caseName driver trace status=$($trace.status) detail=$($trace.detail) etl=$($trace.etl_name) xml=$($trace.xml_name) hits=$($trace.ihv_event_hits)"
  return $trace
}

function Stop-XrunProcessTree([int]$processId) {
  $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$processId" -ErrorAction SilentlyContinue)
  foreach ($child in $children) {
    Stop-XrunProcessTree ([int]$child.ProcessId)
  }
  Stop-Process -Id $processId -Force -ErrorAction SilentlyContinue
}

function Invoke-XrunHarnessCase([object]$definition) {
  $caseName = $definition.name
  $stdoutFile = Join-Path $script:OutputRoot "xrun-$caseName-$Os.stdout.txt"
  $stderrFile = Join-Path $script:OutputRoot "xrun-$caseName-$Os.stderr.txt"
  $resultFile = Join-Path $script:OutputRoot "xrun-$caseName-$Os.result.json"
  Remove-Item $stdoutFile, $stderrFile, $resultFile -Force -ErrorAction SilentlyContinue
  New-Item -ItemType File -Force $stdoutFile | Out-Null
  New-Item -ItemType File -Force $stderrFile | Out-Null
  $stdoutName = [IO.Path]::GetFileName($stdoutFile)
  $stderrName = [IO.Path]::GetFileName($stderrFile)
  $controllerName = [IO.Path]::GetFileName($script:ControllerLog)

  $validation = Test-XrunScenarioParameters ([int]$definition.scenario) $StartPacket $PacketCount
  if (-not $validation.valid) {
    Write-XrunLog "case $caseName validation failed: $($validation.reason); registry not written"
    return New-XrunFinalCase $caseName $definition.scenario_name 'NotRun' "scenario-validation-failed:$($validation.reason)" $false 'not_applicable' $null $stdoutName $stderrName $controllerName
  }

  Write-XrunLog "--- case $caseName scenario=$($definition.scenario) start=$StartPacket count=$PacketCount ---"
  $write = [ordered]@{ attempted = $false; applied = $false; before = $null; error = 'not-attempted' }
  $cleanup = [ordered]@{ state = 'not_applicable'; errors = @() }
  $process = $null
  $measurementStarted = $false
  $trace = [ordered]@{ status = 'not_started'; detail = 'trace-not-attempted'; etl_name = $null; xml_name = $null }
  try {
    $write = Write-XrunScenarioRegistry ([int]$definition.scenario) $StartPacket $PacketCount
    if (-not $write.applied) {
      Write-XrunLog "case $caseName registry write not applied: $($write.error)"
    } else {
      foreach ($pair in @{
        RUVIFORM_RF1009_XRUN_CASE = $caseName
        RUVIFORM_RF1009_XRUN_RESULT_FILE = $resultFile
        RUVIFORM_RF1009_INJECTION_SCENARIO = "$($definition.scenario)"
        RUVIFORM_RF1009_INJECTION_START_PACKET = "$StartPacket"
        RUVIFORM_RF1009_INJECTION_PACKET_COUNT = "$PacketCount"
      }.GetEnumerator()) { Set-Item -Path "Env:$($pair.Key)" -Value $pair.Value }
      try {
        $mise = (Get-Command mise -ErrorAction Stop).Source
        $args = @('exec', '--', 'cargo', 'test', '-p', 'ruviform-audio-device', '--features', 'real-device', '--test', 'virtual_endpoint', $definition.test, '--', '--ignored', '--test-threads=1', '--nocapture')
        $trace = Start-XrunDriverTrace $caseName
        $process = Start-Process -FilePath $mise -ArgumentList $args -WorkingDirectory "$PWD" -RedirectStandardOutput $stdoutFile -RedirectStandardError $stderrFile -NoNewWindow -PassThru
        $measurementStarted = $true
        Write-XrunLog "case $caseName harness process id=$($process.Id) started after registry write"
      } finally {
        Remove-Item Env:RUVIFORM_RF1009_XRUN_CASE, Env:RUVIFORM_RF1009_XRUN_RESULT_FILE, Env:RUVIFORM_RF1009_INJECTION_SCENARIO, Env:RUVIFORM_RF1009_INJECTION_START_PACKET, Env:RUVIFORM_RF1009_INJECTION_PACKET_COUNT -ErrorAction SilentlyContinue
      }
      if ($process) {
        Wait-Process -Id $process.Id -Timeout 150 -ErrorAction SilentlyContinue
        $process.Refresh()
        if (-not $process.HasExited) {
          Write-XrunLog "case $caseName harness timeout; stopping process"
          Stop-XrunProcessTree ([int]$process.Id)
          $script:HarnessProblems += "$caseName-harness-timeout"
          $process.Refresh()
        }
        $exitCode = $null
        if ($process.HasExited) {
          try { $exitCode = $process.ExitCode } catch { $exitCode = 'unavailable' }
        }
        Write-XrunLog "case $caseName process exited=$($process.HasExited) exit_code=$exitCode"
      }
    }
  } finally {
    if ($process -and -not $process.HasExited) {
      Stop-XrunProcessTree ([int]$process.Id)
    }
    $trace = Stop-XrunDriverTrace $trace $caseName
    if ($measurementStarted) {
      Write-XrunLog "stream close/open boundary: harness process ended before registry cleanup; reload boundary=stream-open"
    }
    if ($write.attempted) {
      $cleanup = Restore-XrunScenarioRegistry $write.before
      if ($cleanup.state -eq 'clear_failed') { $script:HarnessProblems += "$caseName-registry-clear-failed" }
    }
  }

  if (-not $write.applied) {
    return New-XrunFinalCase $caseName $definition.scenario_name 'NotRun' "registry-write-not-applied:$($write.error)" $false $cleanup.state $null $stdoutName $stderrName $controllerName
  }
  if (-not $measurementStarted) {
    return New-XrunFinalCase $caseName $definition.scenario_name 'NotRun' 'harness-process-did-not-start' $true $cleanup.state $null $stdoutName $stderrName $controllerName $trace
  }

  $read = Read-XrunHarnessObservation $resultFile
  $observation = $read.observation
  if (-not $read.ok) {
    $script:HarnessProblems += "$caseName-$($read.problem)"
    return New-XrunFinalCase $caseName $definition.scenario_name 'Fail' "controller-harness-problem:$($read.problem)" $true $cleanup.state $observation $stdoutName $stderrName $controllerName $trace
  }
  $result = "$(Get-ObservationValue $observation 'case.result' '')"
  if ($result -notin @('Pass', 'Fail', 'NotRun', 'Unsupported')) {
    $script:HarnessProblems += "$caseName-unrecognized-result"
    $result = 'Fail'
  }
  $detail = "$(Get-ObservationValue $observation 'case.detail' 'missing-detail')"
  if ($detail -eq '') { $detail = 'empty-detail' }
  if ($process -and $process.HasExited -and $process.ExitCode -ne 0) {
    $script:HarnessProblems += "$caseName-harness-exit-$($process.ExitCode)"
    if ($result -eq 'Pass') {
      $result = 'Fail'
      $detail = "harness-nonzero-exit-$($process.ExitCode); original=$detail"
    }
  }
  if ($cleanup.state -eq 'clear_failed' -and $result -eq 'Pass') {
    $result = 'Fail'
    $detail = "registry-cleanup-failed; original=$detail"
  }
  return New-XrunFinalCase $caseName $definition.scenario_name $result $detail $true $cleanup.state $observation $stdoutName $stderrName $controllerName $trace
}

function Invoke-XrunValidateOnly {
  $checks = @()
  foreach ($item in @(
    @{ s = 1; st = 20; c = 3; expect = $true; label = 'valid-positive-scenario' },
    @{ s = 2; st = 20; c = 3; expect = $true; label = 'valid-negative-scenario' },
    @{ s = 99; st = 20; c = 3; expect = $false; label = 'unknown-scenario' },
    @{ s = 1; st = 4096; c = 3; expect = $true; label = 'start-upper-limit' },
    @{ s = 1; st = 4097; c = 3; expect = $false; label = 'start-above-limit' },
    @{ s = 1; st = 20; c = 1; expect = $true; label = 'count-lower-limit' },
    @{ s = 1; st = 20; c = 16; expect = $true; label = 'count-upper-limit' },
    @{ s = 1; st = 20; c = 0; expect = $false; label = 'count-below-limit' },
    @{ s = 1; st = 20; c = 17; expect = $false; label = 'count-above-limit' }
  )) {
    $validation = Test-XrunScenarioParameters $item.s $item.st $item.c
    $ok = ($validation.valid -eq $item.expect)
    $checks += [ordered]@{ label = $item.label; valid = $validation.valid; expected = $item.expect; result = $ok; reason = $validation.reason }
  }
  $primary = @($script:XrunTraceProviderCandidates | Where-Object { $_.id -eq 'portcls-audioengine' }) | Select-Object -First 1
  $checks += [ordered]@{ label = 'portcls-audioengine-candidate'; valid = ($null -ne $primary -and $primary.capture -and $primary.guid -eq '{97BCD203-6286-4974-801D-A293B921F84B}'); expected = $true; result = ($null -ne $primary -and $primary.capture -and $primary.guid -eq '{97BCD203-6286-4974-801D-A293B921F84B}'); reason = 'provider-candidate-static-contract' }
  $control = @($script:XrunTraceProviderCandidates | Where-Object { $_.id -eq 'portcls-event-control' }) | Select-Object -First 1
  $checks += [ordered]@{ label = 'portcls-event-control-candidate'; valid = ($null -ne $control -and $control.capture -and $control.guid -eq '{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'); expected = $true; result = ($null -ne $control -and $control.capture -and $control.guid -eq '{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'); reason = 'wmi-trace-control-guid-static-contract' }
  $legacy = @($script:XrunTraceProviderCandidates | Where-Object { $_.id -eq 'microsoft-windows-audio' }) | Select-Object -First 1
  $checks += [ordered]@{ label = 'microsoft-audio-rejected-control'; valid = ($null -ne $legacy -and -not $legacy.capture); expected = $true; result = ($null -ne $legacy -and -not $legacy.capture); reason = 'legacy-user-mode-provider-is-not-captured' }
  $syntheticPayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x1001) + (ConvertTo-XrunU64LEHex 0x201) + (ConvertTo-XrunU64LEHex 0x1403) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0)
  $syntheticHits = @(Get-XrunTracePayloadHitsFromHex $syntheticPayload)
  $syntheticValid = ($syntheticHits.Count -eq 1 -and $syntheticHits[0].event_id -eq '0x1001' -and $syntheticHits[0].qwords[1] -eq '0x0000000000001001')
  $checks += [ordered]@{ label = 'synthetic-ihv-payload-decode'; valid = $syntheticValid; expected = $true; result = $syntheticValid; reason = 'portcls-wmi-payload-layout-scan' }
  $sample = New-XrunFinalCase 'capture-overflow-drop-input' 'capture-overflow-drop' 'NotRun' 'validate-only-no-runtime-evidence' $false 'not_applicable' $null 'validate-only.stdout.txt' 'validate-only.stderr.txt' 'validate-only-controller.txt'
  $schemaProblems = Test-XrunFinalSchema $sample
  foreach ($state in 'cleared', 'clear_failed', 'not_applicable') {
    $sample.injection.cleanup = $state
    if ((Test-XrunFinalSchema $sample) -contains 'bad-cleanup-vocabulary') {
      $schemaProblems += "cleanup-vocabulary-rejected-$state"
    }
  }
  $sample.injection.cleanup = 'not_applicable'
  $path = Join-Path $script:OutputRoot "validate-only-xrun-case-$Os.json"
  ConvertTo-Json -InputObject $sample -Depth 8 | Set-Content -LiteralPath $path -Encoding utf8
  $failed = @($checks | Where-Object { -not $_.result })
  foreach ($check in $checks) { Write-XrunLog "validate-only $($check.label): valid=$($check.valid) expected=$($check.expected) result=$($check.result) reason=$($check.reason)" }
  Write-XrunLog "validate-only schema problems=$(@($schemaProblems).Count) sample=$path (not runtime evidence)"
  if ($failed.Count -or @($schemaProblems).Count) {
    Write-Output "validate-only: Fail checks_failed=$($failed.Count) schema_problems=$(@($schemaProblems).Count)"
    exit 1
  }
  Write-Output 'validate-only: Pass (static validation only; not runtime evidence)'
  exit 0
}

if ($ValidateOnly) {
  Invoke-XrunValidateOnly
}

Write-XrunLog "xrun controller start os=$Os output=$script:OutputRoot start_packet=$StartPacket packet_count=$PacketCount"
$preflight = Test-XrunPreflight
Write-XrunLog "preflight ok=$($preflight.ok) problems=$($preflight.problems -join ',')"

if (-not $preflight.ok) {
  foreach ($definition in $script:CaseDefinitions) {
    $stdoutName = "xrun-$($definition.name)-$Os.stdout.txt"
    $stderrName = "xrun-$($definition.name)-$Os.stderr.txt"
    New-Item -ItemType File -Force (Join-Path $script:OutputRoot $stdoutName) | Out-Null
    New-Item -ItemType File -Force (Join-Path $script:OutputRoot $stderrName) | Out-Null
    $script:CaseResults += New-XrunFinalCase $definition.name $definition.scenario_name 'NotRun' "preflight-not-satisfied:$($preflight.problems -join ',')" $false 'not_applicable' $null $stdoutName $stderrName ([IO.Path]::GetFileName($script:ControllerLog))
  }
} else {
  foreach ($definition in $script:CaseDefinitions) {
    $script:CaseResults += Invoke-XrunHarnessCase $definition
  }
}

foreach ($caseResult in $script:CaseResults) {
  $schemaProblems = Test-XrunFinalSchema $caseResult
  if (@($schemaProblems).Count) {
    $script:HarnessProblems += "$(Get-MapValue (Get-MapValue $caseResult 'case') 'name')-schema-$($schemaProblems -join ';')"
  }
  $caseName = Get-MapValue (Get-MapValue $caseResult 'case') 'name'
  $casePath = Join-Path $script:OutputRoot "rf1009-xrun-case-$caseName-$Os.json"
  ConvertTo-Json -InputObject $caseResult -Depth 8 | Set-Content -LiteralPath $casePath -Encoding utf8
  Write-XrunLog "case json: $casePath result=$(Get-MapValue (Get-MapValue $caseResult 'case') 'result') schema_problems=$(@($schemaProblems).Count)"
}

$aggregatePath = Join-Path $script:OutputRoot "rf1009-xrun-cases-$Os.json"
ConvertTo-Json -InputObject @($script:CaseResults) -Depth 8 | Set-Content -LiteralPath $aggregatePath -Encoding utf8
Write-XrunLog "aggregate case json: $aggregatePath harness_problems=$($script:HarnessProblems.Count)"

$json = "vaudio-probe-$Os.json"
$failedCases = @($script:CaseResults | Where-Object { (Get-MapValue (Get-MapValue $_ 'case') 'result') -eq 'Fail' })
$notRunCases = @($script:CaseResults | Where-Object { (Get-MapValue (Get-MapValue $_ 'case') 'result') -eq 'NotRun' })
if (-not $preflight.ok) {
  $stageStatus = 'not_run'
} elseif ($script:HarnessProblems.Count -or $failedCases.Count) {
  $stageStatus = 'error'
} else {
  $stageStatus = 'ok'
}
$summary = ($script:CaseResults | ForEach-Object { "$(Get-MapValue (Get-MapValue $_ 'case') 'name')=$(Get-MapValue (Get-MapValue $_ 'case') 'result')" }) -join ','
$detail = "cases=$summary; harness_problems=$($script:HarnessProblems.Count)"
if ($notRunCases.Count -eq $script:CaseResults.Count -and $preflight.ok) { $detail += '; all_cases_not_run' }
Add-StageRecord -JsonPath $json -Stage xrun-cases -Status $stageStatus -Detail $detail
Write-XrunLog "stage xrun-cases status=$stageStatus detail=$detail"
