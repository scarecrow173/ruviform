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
  [uint64]$StartFrame = 9600,
  [uint64]$FrameCount = 1440,
  [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
. ./tools/testsigned-driver/probe-stage.ps1

$script:RegistryServiceRoot = 'SYSTEM\CurrentControlSet\Services\RvfVirtualAudio'
$script:RegistrySubKey = "$script:RegistryServiceRoot\Parameters"
$script:RegistryPath = "HKLM:\$script:RegistrySubKey"
$script:XrunValues = @('RvfXrunScenario', 'RvfXrunStartPacket', 'RvfXrunPacketCount', 'RvfXrunStartFrame', 'RvfXrunFrameCount')
$script:XrunStartFrameMax = [uint64]1099511627775  # 2^40 - 1
$script:XrunFrameCountMax = [uint64]1048576       # 2^20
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

$script:XrunIhvEventIds = @(0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1006, 0x1007, 0x1008, 0x1009, 0x100A, 0x100B)

New-Item -ItemType Directory -Force $OutputDir | Out-Null
$script:OutputRoot = (Resolve-Path -LiteralPath $OutputDir).Path
$script:ControllerLog = Join-Path $script:OutputRoot "xrun-controller-$Os.txt"
New-Item -ItemType File -Force $script:ControllerLog | Out-Null
$script:HarnessProblems = @()
$script:CaseResults = @()

function Write-XrunLog([string]$line) {
  "  $line" | Out-Probe $script:ControllerLog | Out-Null
}

function Test-XrunScenarioParameters([int]$scenario, [int]$startPacket, [int]$packetCount, [uint64]$startFrame, [uint64]$frameCount) {
  if ($scenario -eq 1) {
    if ($startPacket -lt 0 -or $startPacket -gt 4096) { return [ordered]@{ valid = $false; reason = "start-packet-out-of-range-$startPacket" } }
    if ($packetCount -lt 1) { return [ordered]@{ valid = $false; reason = "packet-count-below-minimum-$packetCount" } }
    if ($packetCount -gt 16) { return [ordered]@{ valid = $false; reason = "packet-count-above-maximum-$packetCount" } }
    return [ordered]@{ valid = $true; reason = 'valid-notification-completion-quantum' }
  }
  if ($scenario -eq 2) {
    if ($startFrame -gt $script:XrunStartFrameMax) { return [ordered]@{ valid = $false; reason = "start-frame-out-of-range-$startFrame" } }
    if ($frameCount -lt 1) { return [ordered]@{ valid = $false; reason = "frame-count-below-minimum-$frameCount" } }
    if ($frameCount -gt $script:XrunFrameCountMax) { return [ordered]@{ valid = $false; reason = "frame-count-above-maximum-$frameCount" } }
    if ($startFrame -gt ([uint64]::MaxValue - $frameCount)) { return [ordered]@{ valid = $false; reason = 'frame-range-overflow' } }
    return [ordered]@{ valid = $true; reason = 'valid-capture-frame-quantum' }
  }
  return [ordered]@{ valid = $false; reason = "unknown-scenario-$scenario" }
}

function Test-XrunFrameByteRange([uint64]$startFrame, [uint64]$frameCount, [uint64]$blockAlign) {
  if ($blockAlign -eq 0) { return [ordered]@{ valid = $false; reason = 'block-align-zero' } }
  if ($startFrame -gt ([uint64]::MaxValue - $frameCount)) { return [ordered]@{ valid = $false; reason = 'frame-end-overflow' } }
  $endFrame = $startFrame + $frameCount
  if ($startFrame -gt [uint64]([uint64]::MaxValue / $blockAlign) -or $endFrame -gt [uint64]([uint64]::MaxValue / $blockAlign)) {
    return [ordered]@{ valid = $false; reason = 'frame-byte-overflow' }
  }
  return [ordered]@{ valid = $true; reason = 'valid'; start_byte = $startFrame * $blockAlign; end_byte = $endFrame * $blockAlign }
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

function Get-XrunU64Bits([uint64]$value, [int]$shift, [int]$bits) {
  $mask = [uint64](([uint64]1 -shl $bits) - 1)
  return [uint64](($value -shr $shift) -band $mask)
}

function ConvertFrom-XrunU64HexText([string]$text) {
  $trimmed = $text.Trim()
  if ($trimmed.StartsWith('0x')) { $trimmed = $trimmed.Substring(2) }
  return [Convert]::ToUInt64($trimmed, 16)
}

function Format-XrunU32Hex([uint64]$value) { return ('0x' + $value.ToString('x8')) }

function Get-XrunName([int]$value, [object]$names) {
  $text = $names[$value]
  if ($null -ne $text) { return $text }
  return "unknown-$value"
}

$script:XrunAllocationPathNames = @{ 1 = 'allocate-buffer-with-notification'; 2 = 'allocate-audio-buffer-non-notification' }
$script:XrunZeroDerivationReasonNames = @{ 0 = 'derived'; 1 = 'legacy-non-notification-allocation'; 2 = 'scenario-not-content-gap-or-disabled'; 3 = 'non-target-pin'; 4 = 'invalid-notification-count-or-size'; 5 = 'allocation-failed'; 6 = 'invalid-frame-input-or-byte-overflow'; 7 = 'invalid-allocation-input' }
$script:XrunQuantumUnitNames = @{ 0 = 'none'; 1 = 'notification-completion'; 2 = 'capture-frame' }
$script:XrunTimerActionNames = @{ 0 = 'none'; 1 = 'arm'; 2 = 'cancel'; 3 = 'skipped-zero-interval' }
$script:XrunProgressReasonNames = @{ 1 = 'run-transition'; 2 = 'first-completion'; 3 = 'suppression-entry'; 4 = 'suppression-exit'; 5 = 'periodic-completion'; 6 = 'stop-transition'; 7 = 'polling-position' }

function Decode-XrunIhvHit([object]$hit) {
  if (@($hit.qwords).Count -lt 5) {
    return [ordered]@{ decode_status = 'insufficient-qwords'; event_name = 'unknown' }
  }
  $data2 = ConvertFrom-XrunU64HexText $hit.qwords[2]
  $data3 = ConvertFrom-XrunU64HexText $hit.qwords[3]
  $data4 = ConvertFrom-XrunU64HexText $hit.qwords[4]

  switch ($hit.event_id) {
    '0x1001' {
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'scenario-snapshot'
        target = [bool](Get-XrunU64Bits $data2 0 1)
        pin = [int](Get-XrunU64Bits $data2 8 8)
        device_type = [int](Get-XrunU64Bits $data2 16 16)
        scenario = [int](Get-XrunU64Bits $data3 32 8)
        authoritative_unit = [int](Get-XrunU64Bits $data3 40 8)
        authoritative_unit_name = Get-XrunName ([int](Get-XrunU64Bits $data3 40 8)) $script:XrunQuantumUnitNames
        start_packet = [int](Get-XrunU64Bits $data3 8 24)
        packet_count = [int](Get-XrunU64Bits $data3 0 8)
        status = Format-XrunU32Hex (Get-XrunU64Bits $data4 0 32)
      }
    }
    '0x1002' {
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'zero-range'
        notification_count = [int](Get-XrunU64Bits $data2 0 8)
        bytes_per_quantum = [uint64](Get-XrunU64Bits $data2 8 32)
        quantum_unit = [int](Get-XrunU64Bits $data2 40 8)
        quantum_unit_name = Get-XrunName ([int](Get-XrunU64Bits $data2 40 8)) $script:XrunQuantumUnitNames
        zero_start_byte = $data3
        zero_end_byte = $data4
      }
    }
    '0x1006' {
      $path = [int](Get-XrunU64Bits $data2 0 8)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'allocation-mode'
        allocation_path = $path
        allocation_path_name = Get-XrunName $path $script:XrunAllocationPathNames
        capture = [bool](Get-XrunU64Bits $data2 8 1)
        injection_target = [bool](Get-XrunU64Bits $data2 9 1)
        notification_count = [int](Get-XrunU64Bits $data2 16 16)
        requested_size = [int](Get-XrunU64Bits $data3 32 32)
        actual_size = [int](Get-XrunU64Bits $data3 0 32)
        status = Format-XrunU32Hex (Get-XrunU64Bits $data4 32 32)
        notification_interval_ms = [int](Get-XrunU64Bits $data4 0 32)
      }
    }
    '0x1007' {
      $operation = [int](Get-XrunU64Bits $data2 0 8)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'notification-registration'
        operation = $operation
        operation_name = if ($operation -eq 1) { 'register' } elseif ($operation -eq 2) { 'unregister' } else { "unknown-$operation" }
        status = Format-XrunU32Hex (Get-XrunU64Bits $data2 32 32)
        count_before = [int](Get-XrunU64Bits $data3 32 32)
        count_after = [int](Get-XrunU64Bits $data3 0 32)
        notifications_per_buffer = [int](Get-XrunU64Bits $data4 32 32)
        notification_interval_ms = [int](Get-XrunU64Bits $data4 0 32)
      }
    }
    '0x1008' {
      $action = [int](Get-XrunU64Bits $data2 16 8)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'timer-state'
        new_state = [int](Get-XrunU64Bits $data2 0 8)
        old_state = [int](Get-XrunU64Bits $data2 8 8)
        action = $action
        action_name = Get-XrunName $action $script:XrunTimerActionNames
        timer_api_result = [bool](Get-XrunU64Bits $data2 24 1)
        capture = [bool](Get-XrunU64Bits $data2 25 1)
        injection_target = [bool](Get-XrunU64Bits $data2 26 1)
        notifications_per_buffer = [int](Get-XrunU64Bits $data3 32 32)
        notification_interval_ms = [int](Get-XrunU64Bits $data3 0 32)
        status = Format-XrunU32Hex (Get-XrunU64Bits $data4 32 32)
      }
    }
    '0x1009' {
      $reason = [int](Get-XrunU64Bits $data2 0 8)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'progression-snapshot'
        reason = $reason
        reason_name = Get-XrunName $reason $script:XrunProgressReasonNames
        sequence = [int](Get-XrunU64Bits $data2 8 8)
        completion_index = [int](Get-XrunU64Bits $data2 16 24)
        packet_counter_low16 = [int](Get-XrunU64Bits $data2 40 16)
        capture = [bool](Get-XrunU64Bits $data2 62 1)
        injection_target = [bool](Get-XrunU64Bits $data2 63 1)
        linear_position_low32 = [uint64](Get-XrunU64Bits $data3 32 32)
        presentation_position_low32 = [uint64](Get-XrunU64Bits $data3 0 32)
        write_position_low32 = [uint64](Get-XrunU64Bits $data4 32 32)
        last_os_read_packet_low32 = [uint64](Get-XrunU64Bits $data4 0 32)
      }
    }
    '0x100A' {
      $reason = [int](Get-XrunU64Bits $data2 0 16)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'zero-range-derivation'
        reason = $reason
        reason_name = Get-XrunName $reason $script:XrunZeroDerivationReasonNames
        notification_count = [int](Get-XrunU64Bits $data2 16 16)
        scenario = [int](Get-XrunU64Bits $data2 32 8)
        quantum_unit = [int](Get-XrunU64Bits $data2 40 8)
        quantum_unit_name = Get-XrunName ([int](Get-XrunU64Bits $data2 40 8)) $script:XrunQuantumUnitNames
        zero_start_byte = $data3
        zero_end_byte = $data4
      }
    }
    '0x100B' {
      $reason = [int](Get-XrunU64Bits $data2 16 16)
      return [ordered]@{
        decode_status = 'decoded'; event_name = 'frame-quantum-provenance'
        scenario = [int](Get-XrunU64Bits $data2 0 8)
        quantum_unit = [int](Get-XrunU64Bits $data2 8 8)
        quantum_unit_name = Get-XrunName ([int](Get-XrunU64Bits $data2 8 8)) $script:XrunQuantumUnitNames
        reason = $reason
        reason_name = Get-XrunName $reason $script:XrunZeroDerivationReasonNames
        block_align = [int](Get-XrunU64Bits $data2 32 16)
        capture = [bool](Get-XrunU64Bits $data2 62 1)
        injection_target = [bool](Get-XrunU64Bits $data2 63 1)
        start_frame = $data3
        frame_count = $data4
      }
    }
    default {
      return [ordered]@{ decode_status = 'no-decoder'; event_name = 'existing-diagnostic' }
    }
  }
}

function Get-XrunDiagnosticSummary([object[]]$hits) {
  foreach ($hit in $hits) { $hit['decoded'] = Decode-XrunIhvHit $hit }
  $allocationEvents = @($hits | Where-Object { $_.event_id -eq '0x1006' } | ForEach-Object { $_.decoded })
  $targetAllocationEvents = @($allocationEvents | Where-Object { $_.capture -and $_.injection_target })
  $targetAllocation = if ($targetAllocationEvents.Count) { $targetAllocationEvents[-1] } else { $null }
  $notificationEvents = @($hits | Where-Object { $_.event_id -eq '0x1007' } | ForEach-Object { $_.decoded })
  $timerEvents = @($hits | Where-Object { $_.event_id -eq '0x1008' } | ForEach-Object { $_.decoded })
  $targetTimerEvents = @($timerEvents | Where-Object { $_.capture -and $_.injection_target })
  $progressionEvents = @($hits | Where-Object { $_.event_id -eq '0x1009' } | ForEach-Object { $_.decoded })
  $targetProgressionEvents = @($progressionEvents | Where-Object { $_.capture -and $_.injection_target })
  $zeroRangeEvents = @($hits | Where-Object { $_.event_id -eq '0x1002' } | ForEach-Object { $_.decoded })
  $zeroDerivationEvents = @($hits | Where-Object { $_.event_id -eq '0x100A' } | ForEach-Object { $_.decoded })
  $frameQuantumEvents = @($hits | Where-Object { $_.event_id -eq '0x100B' } | ForEach-Object { $_.decoded })
  $targetFrameQuantumEvents = @($frameQuantumEvents | Where-Object { $_.capture -and $_.injection_target })
  $effectiveZeroDerivationEvents = @($zeroDerivationEvents | Where-Object { $_.reason -ne 3 })
  $notes = @()
  if (-not $targetAllocation) { $notes += 'target-allocation-event-absent' }
  if (-not $targetTimerEvents.Count) { $notes += 'target-timer-event-absent' }
  if (-not $targetProgressionEvents.Count) { $notes += 'target-progression-event-absent' }
  if (-not $effectiveZeroDerivationEvents.Count) { $notes += 'zero-range-derivation-event-absent' }
  return [ordered]@{
    allocation_events = $allocationEvents
    target_allocation = $targetAllocation
    notification_registration_events = $notificationEvents
    timer_state_events = $timerEvents
    target_timer_state_events = $targetTimerEvents
    progression_events = $progressionEvents
    target_progression_events = $targetProgressionEvents
    zero_range_events = $zeroRangeEvents
    zero_range_derivation_events = $zeroDerivationEvents
    frame_quantum_provenance_events = $frameQuantumEvents
    target_frame_quantum_provenance_events = $targetFrameQuantumEvents
    effective_zero_range_derivation_events = $effectiveZeroDerivationEvents
    notes = $notes
  }
}

function Get-XrunTracePayloadHitsFromHex([string]$hex) {
  $normalized = ($hex -replace '[^0-9A-Fa-f]', '').ToLowerInvariant()
  $hits = @()
  foreach ($eventId in $script:XrunIhvEventIds) {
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
    diagnostic_summary = $null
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
  $result.diagnostic_summary = Get-XrunDiagnosticSummary $hits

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
  $lines += 'diagnostic_summary:'
  $summary = $decode.diagnostic_summary
  if ($null -eq $summary) {
    $lines += '- unavailable: no diagnostic summary decoded'
  } else {
    $allocation = $summary.target_allocation
    if ($allocation) {
      $lines += "- target_allocation: path=$($allocation.allocation_path_name) requested_size=$($allocation.requested_size) actual_size=$($allocation.actual_size) notification_count=$($allocation.notification_count) interval_ms=$($allocation.notification_interval_ms) status=$($allocation.status)"
    } else {
      $lines += '- target_allocation: absent-in-decoded-payload'
    }
    $registrations = @($summary.notification_registration_events)
    if ($registrations.Count) {
      $lines += "- notification_registrations: count=$($registrations.Count) " + (($registrations | ForEach-Object { "$($_.operation_name):$($_.status):$($_.count_before)->$($_.count_after)" }) -join ';')
    } else {
      $lines += '- notification_registrations: absent-in-decoded-payload'
    }
    $timers = @($summary.target_timer_state_events)
    if ($timers.Count) {
      $lines += "- target_timer_states: count=$($timers.Count) " + (($timers | ForEach-Object { "$($_.old_state)->$($_.new_state):$($_.action_name):interval-ms=$($_.notification_interval_ms):api=$($_.timer_api_result)" }) -join ';')
    } else {
      $lines += '- target_timer_states: absent-in-decoded-payload'
    }
    $progression = @($summary.target_progression_events)
    if ($progression.Count) {
      $lastProgress = $progression[-1]
      $lines += "- target_progression: count=$($progression.Count) reasons=$(@($progression | ForEach-Object { $_.reason_name }) -join ',') last_completion=$($lastProgress.completion_index) last_packet_low16=$($lastProgress.packet_counter_low16) linear_low32=$($lastProgress.linear_position_low32) presentation_low32=$($lastProgress.presentation_position_low32) write_low32=$($lastProgress.write_position_low32) last_os_read_low32=$($lastProgress.last_os_read_packet_low32)"
    } else {
      $lines += '- target_progression: absent-in-decoded-payload'
    }
    $zeroRanges = @($summary.zero_range_events)
    if ($zeroRanges.Count) {
      $lines += "- zero_ranges: count=$($zeroRanges.Count) " + (($zeroRanges | ForEach-Object { "unit=$($_.quantum_unit_name):bytes-per-quantum=$($_.bytes_per_quantum):start=$($_.zero_start_byte):end=$($_.zero_end_byte)" }) -join ';')
    } else {
      $lines += '- zero_ranges: absent-in-decoded-payload'
    }
    $zeroReasons = @($summary.zero_range_derivation_events)
    if ($zeroReasons.Count) {
      $lines += "- zero_range_derivations: count=$($zeroReasons.Count) " + (($zeroReasons | ForEach-Object { "$($_.reason_name):unit=$($_.quantum_unit_name):notifications=$($_.notification_count):scenario=$($_.scenario):start-byte=$($_.zero_start_byte):end-byte=$($_.zero_end_byte)" }) -join ';')
    } else {
      $lines += '- zero_range_derivations: absent-in-decoded-payload'
    }
    $frameEvents = @($summary.target_frame_quantum_provenance_events)
    if ($frameEvents.Count) {
      $lines += "- frame_quantum_provenance: count=$($frameEvents.Count) " + (($frameEvents | ForEach-Object { "$($_.reason_name):unit=$($_.quantum_unit_name):start-frame=$($_.start_frame):frame-count=$($_.frame_count):block-align=$($_.block_align)" }) -join ';')
    } else {
      $lines += '- frame_quantum_provenance: absent-in-decoded-payload'
    }
    if (@($summary.notes).Count) { $lines += "- notes: $($summary.notes -join ',')" }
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

function Write-XrunScenarioRegistry([int]$scenario, [int]$startPacket, [int]$packetCount, [uint64]$startFrame, [uint64]$frameCount) {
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
      if ($scenario -eq 1) {
        $key.SetValue('RvfXrunStartPacket', $startPacket, [Microsoft.Win32.RegistryValueKind]::DWord)
        $key.SetValue('RvfXrunPacketCount', $packetCount, [Microsoft.Win32.RegistryValueKind]::DWord)
        $key.DeleteValue('RvfXrunStartFrame', $false)
        $key.DeleteValue('RvfXrunFrameCount', $false)
      } elseif ($scenario -eq 2) {
        $key.SetValue('RvfXrunStartFrame', $startFrame, [Microsoft.Win32.RegistryValueKind]::QWord)
        $key.SetValue('RvfXrunFrameCount', $frameCount, [Microsoft.Win32.RegistryValueKind]::QWord)
        $key.DeleteValue('RvfXrunStartPacket', $false)
        $key.DeleteValue('RvfXrunPacketCount', $false)
      }
    } finally {
      $key.Close()
    }
    $after = [ordered]@{}
    $ok = $true
    foreach ($name in $script:XrunValues) {
      $after[$name] = Get-XrunRegistryValueState $name
      Write-XrunLog "registry after-write $name=$(Format-XrunRegistryState $after[$name])"
    }
    if (-not $after['RvfXrunScenario'].Present -or $after['RvfXrunScenario'].Kind -ne [Microsoft.Win32.RegistryValueKind]::DWord -or [int]$after['RvfXrunScenario'].Value -ne $scenario) { $ok = $false }
    if ($scenario -eq 1) {
      foreach ($name in @('RvfXrunStartPacket', 'RvfXrunPacketCount')) {
        if (-not $after[$name].Present -or $after[$name].Kind -ne [Microsoft.Win32.RegistryValueKind]::DWord) { $ok = $false }
      }
      if ([int]$after['RvfXrunStartPacket'].Value -ne $startPacket -or [int]$after['RvfXrunPacketCount'].Value -ne $packetCount) { $ok = $false }
      if ($after['RvfXrunStartFrame'].Present -or $after['RvfXrunFrameCount'].Present) { $ok = $false }
    } elseif ($scenario -eq 2) {
      foreach ($name in @('RvfXrunStartFrame', 'RvfXrunFrameCount')) {
        if (-not $after[$name].Present -or $after[$name].Kind -ne [Microsoft.Win32.RegistryValueKind]::QWord) { $ok = $false }
      }
      if ([uint64]$after['RvfXrunStartFrame'].Value -ne $startFrame -or [uint64]$after['RvfXrunFrameCount'].Value -ne $frameCount) { $ok = $false }
      if ($after['RvfXrunStartPacket'].Present -or $after['RvfXrunPacketCount'].Present) { $ok = $false }
    }
    $result.applied = $ok
    if (-not $ok) { $result.error = 'registry-write-verification-failed' }
  } catch {
    $result.error = $_.Exception.Message
  }
  Write-XrunLog "registry write scenario=$scenario start_packet=$startPacket packet_count=$packetCount start_frame=$startFrame frame_count=$frameCount applied=$($result.applied) error=$($result.error)"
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
  $injection = Get-MapValue $observation 'injection'
  $caseName = "$(Get-ObservationValue $observation 'case.name' '')"
  $unit = "$(Get-MapValue $injection 'authoritative_unit')"
  if ($caseName -eq 'capture-content-gap-input-negative') {
    if ($unit -ne 'capture-frame') { $problems += 'bad-negative-authoritative-unit' }
    foreach ($key in 'start_frame', 'frame_count') {
      if ($null -eq (Get-MapValue $injection $key)) { $problems += "missing-injection-$key" }
    }
  } elseif ($caseName -eq 'capture-overflow-drop-input') {
    if ($unit -ne 'notification-completion') { $problems += 'bad-positive-authoritative-unit' }
    foreach ($key in 'start_packet', 'packet_count') {
      if ($null -eq (Get-MapValue $injection $key)) { $problems += "missing-injection-$key" }
    }
  } else {
    $problems += 'unknown-case-name'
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
    'injection.control_surface', 'injection.scenario', 'injection.authoritative_unit', 'injection.applied', 'injection.cleanup', 'injection.reload_boundary',
    'oracle.typed_xruns', 'oracle.clock_discontinuities', 'oracle.stream_invalidated', 'oracle.backend_errors', 'oracle.input_callbacks', 'oracle.output_callbacks', 'oracle.forward_frame_position_gaps', 'oracle.max_forward_gap_frames', 'oracle.sample_gap_detected', 'oracle.max_callback_stall_ms',
    'artifacts.raw_stdout', 'artifacts.raw_stderr', 'artifacts.controller_log'
  )) {
    if ($null -eq (Get-ObservationValue $caseObject $path $null)) { $problems += "missing-$path" }
  }
  if ((Get-ObservationValue $caseObject 'case.result' '') -notin @('Pass', 'Fail', 'NotRun', 'Unsupported')) { $problems += 'bad-case-result' }
  if ((Get-ObservationValue $caseObject 'injection.cleanup' '') -notin @('cleared', 'clear_failed', 'not_applicable')) { $problems += 'bad-cleanup-vocabulary' }
  if ((Get-ObservationValue $caseObject 'case.detail' '') -eq '') { $problems += 'empty-detail' }
  $unit = "$(Get-ObservationValue $caseObject 'injection.authoritative_unit' '')"
  $caseName = "$(Get-ObservationValue $caseObject 'case.name' '')"
  if ($caseName -eq 'capture-content-gap-input-negative') {
    if ($unit -ne 'capture-frame') { $problems += 'bad-negative-authoritative-unit' }
    foreach ($path in 'injection.start_frame', 'injection.frame_count') {
      if ($null -eq (Get-ObservationValue $caseObject $path $null)) { $problems += "missing-$path" }
    }
    foreach ($path in 'injection.start_packet', 'injection.packet_count') {
      if ($null -ne (Get-ObservationValue $caseObject $path $null)) { $problems += "unexpected-negative-$path" }
    }
  } else {
    if ($unit -ne 'notification-completion') { $problems += 'bad-positive-authoritative-unit' }
    foreach ($path in 'injection.start_packet', 'injection.packet_count') {
      if ($null -eq (Get-ObservationValue $caseObject $path $null)) { $problems += "missing-$path" }
    }
    foreach ($path in 'injection.start_frame', 'injection.frame_count') {
      if ($null -ne (Get-ObservationValue $caseObject $path $null)) { $problems += "unexpected-positive-$path" }
    }
  }
  return ,$problems
}

function Get-XrunTriggerStatus([string]$caseName, [bool]$applied, $trace) {
  if (-not $applied) { return 'not-configured' }
  if ((Get-MapValue $trace 'decode_status') -ne 'decoded') { return 'unverified' }
  if ($caseName -eq 'capture-content-gap-input-negative') {
    if ((Get-MapValue $trace 'hit_ids') -contains '0x1004') { return 'driver-zero-fill-observed' }
    return 'unverified'
  }

  $summary = Get-MapValue $trace 'diagnostic_summary'
  $progress = @($summary.target_progression_events | Where-Object { $_.capture -and $_.injection_target })
  if ($progress.reason_name -contains 'suppression-entry') { return 'notification-suppression-observed' }
  $allocations = @($summary.allocation_events | Where-Object { $_.capture -and $_.injection_target })
  $skipped = @($summary.target_timer_state_events | Where-Object { $_.action_name -eq 'skipped-zero-interval' })
  if ($allocations.Count -eq 1 -and
      $allocations[0].allocation_path_name -eq 'allocate-audio-buffer-non-notification' -and
      $allocations[0].status -eq '0x00000000' -and
      $allocations[0].notification_interval_ms -eq 0 -and
      $skipped.Count -gt 0 -and $progress.Count -gt 0 -and
      -not ($progress | Where-Object { $_.completion_index -ne 0 -or $_.packet_counter_low16 -ne 0 })) {
    return 'blocked-by-non-notification-allocation'
  }
  return 'unverified'
}

function Resolve-XrunPositiveFinalVerdict([string]$caseName, [string]$result, [string]$detail, $observation, [string]$triggerStatus) {
  $unchanged = [ordered]@{ result = $result; detail = $detail }
  if ($caseName -ne 'capture-overflow-drop-input' -or $result -ne 'Fail') { return $unchanged }
  if ($triggerStatus -ne 'blocked-by-non-notification-allocation') { return $unchanged }
  if ($detail -notlike 'positive-oracle-not-met*') { return $unchanged }
  $typedXruns = [int](Get-ObservationValue $observation 'oracle.typed_xruns' 0)
  $clockDiscontinuities = [int](Get-ObservationValue $observation 'oracle.clock_discontinuities' 0)
  $forwardGaps = [int](Get-ObservationValue $observation 'oracle.forward_frame_position_gaps' 0)
  $maxForwardGap = [int](Get-ObservationValue $observation 'oracle.max_forward_gap_frames' 0)
  $streamInvalidated = [int](Get-ObservationValue $observation 'oracle.stream_invalidated' 0)
  $backendErrors = [int](Get-ObservationValue $observation 'oracle.backend_errors' 0)
  $inputCallbacks = [int](Get-ObservationValue $observation 'oracle.input_callbacks' 0)
  $outputCallbacks = [int](Get-ObservationValue $observation 'oracle.output_callbacks' 0)
  if ($typedXruns -eq 0 -and $clockDiscontinuities -eq 0 -and
      $forwardGaps -eq 0 -and $maxForwardGap -eq 0 -and
      $streamInvalidated -eq 0 -and $backendErrors -eq 0 -and
      $inputCallbacks -gt 0 -and $outputCallbacks -gt 0) {
    return [ordered]@{
      result = 'Unsupported'
      detail = "unsupported-positive-overflow-non-notification-allocation;original=$detail"
    }
  }
  return $unchanged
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
      authoritative_unit = if ($caseName -eq 'capture-content-gap-input-negative') { 'capture-frame' } else { 'notification-completion' }
      start_packet = if ($caseName -eq 'capture-overflow-drop-input') { $StartPacket } else { $null }
      packet_count = if ($caseName -eq 'capture-overflow-drop-input') { $PacketCount } else { $null }
      start_frame = if ($caseName -eq 'capture-content-gap-input-negative') { $StartFrame } else { $null }
      frame_count = if ($caseName -eq 'capture-content-gap-input-negative') { $FrameCount } else { $null }
      applied = $applied
      trigger_status = Get-XrunTriggerStatus $caseName $applied $trace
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
          diagnostic_summary = (Get-MapValue $trace 'diagnostic_summary')
        }
      } else {
        [ordered]@{
          status = 'not_started'; detail = 'case-ended-before-trace-start'; etl = $null; xml = $null; provider_log = $null
          provider_file = $null; decode_log = $null; decode_json = $null; provider = 'PortClsEvent/{9502CBC6-AA74-4eff-BA91-D9329BCCE758}'
          providers = $null; decode_status = 'not_started'; decode_summary = 'case-ended-before-trace-start'; ihv_event_hits = 0; hit_ids = @()
          diagnostic_summary = $null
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
    diagnostic_summary = $null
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
        $trace.diagnostic_summary = $decode.diagnostic_summary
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

  $validation = Test-XrunScenarioParameters ([int]$definition.scenario) $StartPacket $PacketCount $StartFrame $FrameCount
  if (-not $validation.valid) {
    Write-XrunLog "case $caseName validation failed: $($validation.reason); registry not written"
    return New-XrunFinalCase $caseName $definition.scenario_name 'NotRun' "scenario-validation-failed:$($validation.reason)" $false 'not_applicable' $null $stdoutName $stderrName $controllerName
  }

  Write-XrunLog "--- case $caseName scenario=$($definition.scenario) start_packet=$StartPacket packet_count=$PacketCount start_frame=$StartFrame frame_count=$FrameCount ---"
  $write = [ordered]@{ attempted = $false; applied = $false; before = $null; error = 'not-attempted' }
  $cleanup = [ordered]@{ state = 'not_applicable'; errors = @() }
  $process = $null
  $measurementStarted = $false
  $trace = [ordered]@{ status = 'not_started'; detail = 'trace-not-attempted'; etl_name = $null; xml_name = $null }
  try {
    $write = Write-XrunScenarioRegistry ([int]$definition.scenario) $StartPacket $PacketCount $StartFrame $FrameCount
    if (-not $write.applied) {
      Write-XrunLog "case $caseName registry write not applied: $($write.error)"
    } else {
      $harnessEnv = [ordered]@{
        RUVIFORM_RF1009_XRUN_CASE = $caseName
        RUVIFORM_RF1009_XRUN_RESULT_FILE = $resultFile
        RUVIFORM_RF1009_INJECTION_SCENARIO = "$($definition.scenario)"
      }
      if ($definition.scenario -eq 1) {
        $harnessEnv.RUVIFORM_RF1009_INJECTION_START_PACKET = "$StartPacket"
        $harnessEnv.RUVIFORM_RF1009_INJECTION_PACKET_COUNT = "$PacketCount"
      } else {
        $harnessEnv.RUVIFORM_RF1009_INJECTION_START_FRAME = "$StartFrame"
        $harnessEnv.RUVIFORM_RF1009_INJECTION_FRAME_COUNT = "$FrameCount"
      }
      foreach ($pair in $harnessEnv.GetEnumerator()) { Set-Item -Path "Env:$($pair.Key)" -Value $pair.Value }
      try {
        $mise = (Get-Command mise -ErrorAction Stop).Source
        $args = @('exec', '--', 'cargo', 'test', '-p', 'ruviform-audio-device', '--features', 'real-device', '--test', 'virtual_endpoint', $definition.test, '--', '--ignored', '--test-threads=1', '--nocapture')
        $trace = Start-XrunDriverTrace $caseName
        $process = Start-Process -FilePath $mise -ArgumentList $args -WorkingDirectory "$PWD" -RedirectStandardOutput $stdoutFile -RedirectStandardError $stderrFile -NoNewWindow -PassThru
        $measurementStarted = $true
        Write-XrunLog "case $caseName harness process id=$($process.Id) started after registry write"
      } finally {
        Remove-Item Env:RUVIFORM_RF1009_XRUN_CASE, Env:RUVIFORM_RF1009_XRUN_RESULT_FILE, Env:RUVIFORM_RF1009_INJECTION_SCENARIO, Env:RUVIFORM_RF1009_INJECTION_START_PACKET, Env:RUVIFORM_RF1009_INJECTION_PACKET_COUNT, Env:RUVIFORM_RF1009_INJECTION_START_FRAME, Env:RUVIFORM_RF1009_INJECTION_FRAME_COUNT -ErrorAction SilentlyContinue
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
  $triggerStatus = Get-XrunTriggerStatus $caseName $true $trace
  $verdict = Resolve-XrunPositiveFinalVerdict $caseName $result $detail $observation $triggerStatus
  if ($verdict.result -ne $result) {
    Write-XrunLog "case $caseName reclassified: $result -> $($verdict.result) trigger_status=$triggerStatus"
    $result = $verdict.result
    $detail = $verdict.detail
  }
  return New-XrunFinalCase $caseName $definition.scenario_name $result $detail $true $cleanup.state $observation $stdoutName $stderrName $controllerName $trace
}

function Invoke-XrunValidateOnly {
  $checks = @()
  foreach ($item in @(
    @{ s = 1; st = 20; c = 3; sf = [uint64]960; fc = [uint64]1440; expect = $true; label = 'valid-positive-packet-scenario' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]960; fc = [uint64]1440; expect = $true; label = 'valid-negative-frame-scenario' },
    @{ s = 99; st = 20; c = 3; sf = [uint64]960; fc = [uint64]1440; expect = $false; label = 'unknown-scenario' },
    @{ s = 1; st = 4096; c = 3; sf = [uint64]960; fc = [uint64]1440; expect = $true; label = 'start-packet-upper-limit' },
    @{ s = 1; st = 4097; c = 3; sf = [uint64]960; fc = [uint64]1440; expect = $false; label = 'start-packet-above-limit' },
    @{ s = 1; st = 20; c = 1; sf = [uint64]960; fc = [uint64]1440; expect = $true; label = 'packet-count-lower-limit' },
    @{ s = 1; st = 20; c = 16; sf = [uint64]960; fc = [uint64]1440; expect = $true; label = 'packet-count-upper-limit' },
    @{ s = 1; st = 20; c = 0; sf = [uint64]960; fc = [uint64]1440; expect = $false; label = 'packet-count-below-limit' },
    @{ s = 1; st = 20; c = 17; sf = [uint64]960; fc = [uint64]1440; expect = $false; label = 'packet-count-above-limit' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]1099511627775; fc = [uint64]1; expect = $true; label = 'start-frame-upper-limit' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]1099511627776; fc = [uint64]1; expect = $false; label = 'start-frame-above-limit' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]960; fc = [uint64]0; expect = $false; label = 'frame-count-below-limit' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]960; fc = [uint64]1048576; expect = $true; label = 'frame-count-upper-limit' },
    @{ s = 2; st = 20; c = 3; sf = [uint64]960; fc = [uint64]1048577; expect = $false; label = 'frame-count-above-limit' }
  )) {
    $validation = Test-XrunScenarioParameters $item.s $item.st $item.c $item.sf $item.fc
    $ok = ($validation.valid -eq $item.expect)
    $checks += [ordered]@{ label = $item.label; valid = $validation.valid; expected = $item.expect; result = $ok; reason = $validation.reason }
  }
  foreach ($item in @(
    @{ sf = [uint64]960; fc = [uint64]1440; ba = [uint64]16; expect = $true; label = 'frame-byte-range-valid' },
    @{ sf = [uint64]0; fc = [uint64]1440; ba = [uint64]0; expect = $false; label = 'frame-byte-range-zero-block-align' },
    @{ sf = [uint64]18446744073709551615; fc = [uint64]1; ba = [uint64]1; expect = $false; label = 'frame-byte-range-end-overflow' },
    @{ sf = [uint64]1844674407370955160; fc = [uint64]1; ba = [uint64]16; expect = $false; label = 'frame-byte-range-byte-overflow' }
  )) {
    $validation = Test-XrunFrameByteRange $item.sf $item.fc $item.ba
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

  $allocationData2 = [uint64]2 + ([uint64]1 -shl 8) + ([uint64]1 -shl 9)
  $allocationData3 = ([uint64]48000 -shl 32) + [uint64]48000
  $allocationPayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x1006) + (ConvertTo-XrunU64LEHex $allocationData2) + (ConvertTo-XrunU64LEHex $allocationData3) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0)
  $allocationHits = @(Get-XrunTracePayloadHitsFromHex $allocationPayload)
  $allocationDecoded = if ($allocationHits.Count) { Decode-XrunIhvHit $allocationHits[0] } else { $null }
  $allocationValid = ($null -ne $allocationDecoded -and $allocationDecoded.allocation_path_name -eq 'allocate-audio-buffer-non-notification' -and $allocationDecoded.capture -and $allocationDecoded.injection_target -and $allocationDecoded.actual_size -eq 48000 -and $allocationDecoded.notification_interval_ms -eq 0)
  $checks += [ordered]@{ label = 'synthetic-allocation-mode-decode'; valid = $allocationValid; expected = $true; result = $allocationValid; reason = 'allocation-path-requested-actual-count-interval-scan' }

  $timerData2 = [uint64]3 + ([uint64]2 -shl 8) + ([uint64]3 -shl 16) + ([uint64]1 -shl 25) + ([uint64]1 -shl 26)
  $timerPayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x1008) + (ConvertTo-XrunU64LEHex $timerData2) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0)
  $timerHits = @(Get-XrunTracePayloadHitsFromHex $timerPayload)
  $timerDecoded = if ($timerHits.Count) { Decode-XrunIhvHit $timerHits[0] } else { $null }
  $timerValid = ($null -ne $timerDecoded -and $timerDecoded.action_name -eq 'skipped-zero-interval' -and $timerDecoded.capture -and $timerDecoded.injection_target -and $timerDecoded.notification_interval_ms -eq 0)
  $checks += [ordered]@{ label = 'synthetic-timer-state-decode'; valid = $timerValid; expected = $true; result = $timerValid; reason = 'timer-arm-cancel-interval-scan' }

  $progressData2 = [Convert]::ToUInt64('c000000000000000', 16) + [uint64]7 + ([uint64]1 -shl 8) + ([uint64]5 -shl 16) + ([uint64]9 -shl 40)
  $progressData3 = ([uint64]123456 -shl 32) + [uint64]123000
  $progressData4 = ([uint64]4096 -shl 32) + [uint64]8
  $progressPayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x1009) + (ConvertTo-XrunU64LEHex $progressData2) + (ConvertTo-XrunU64LEHex $progressData3) + (ConvertTo-XrunU64LEHex $progressData4) + (ConvertTo-XrunU64LEHex 0)
  $progressHits = @(Get-XrunTracePayloadHitsFromHex $progressPayload)
  $progressDecoded = if ($progressHits.Count) { Decode-XrunIhvHit $progressHits[0] } else { $null }
  $progressValid = ($null -ne $progressDecoded -and $progressDecoded.reason_name -eq 'polling-position' -and $progressDecoded.completion_index -eq 5 -and $progressDecoded.packet_counter_low16 -eq 9 -and $progressDecoded.linear_position_low32 -eq 123456 -and $progressDecoded.last_os_read_packet_low32 -eq 8)
  $checks += [ordered]@{ label = 'synthetic-progression-decode'; valid = $progressValid; expected = $true; result = $progressValid; reason = 'completion-packet-position-progression-scan' }

  $zeroData2 = [uint64]6 + ([uint64]2 -shl 32) + ([uint64]2 -shl 40)
  $zeroPayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x100A) + (ConvertTo-XrunU64LEHex $zeroData2) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0) + (ConvertTo-XrunU64LEHex 0)
  $zeroHits = @(Get-XrunTracePayloadHitsFromHex $zeroPayload)
  $zeroDecoded = if ($zeroHits.Count) { Decode-XrunIhvHit $zeroHits[0] } else { $null }
  $zeroValid = ($null -ne $zeroDecoded -and $zeroDecoded.reason_name -eq 'invalid-frame-input-or-byte-overflow' -and $zeroDecoded.scenario -eq 2 -and $zeroDecoded.quantum_unit_name -eq 'capture-frame' -and -not $zeroDecoded.PSObject.Properties['start_packet'])
  $checks += [ordered]@{ label = 'synthetic-zero-range-frame-decode'; valid = $zeroValid; expected = $true; result = $zeroValid; reason = 'zero-range-unit-reason-byte-scan' }

  $frameData2 = [Convert]::ToUInt64('c000000000000000', 16) + [uint64]2 + ([uint64]2 -shl 8) + ([uint64]0 -shl 16) + ([uint64]16 -shl 32)
  $framePayload = (ConvertTo-XrunU64LEHex 0x60) + (ConvertTo-XrunU64LEHex 0x100B) + (ConvertTo-XrunU64LEHex $frameData2) + (ConvertTo-XrunU64LEHex 4294967297) + (ConvertTo-XrunU64LEHex 1440) + (ConvertTo-XrunU64LEHex 0)
  $frameHits = @(Get-XrunTracePayloadHitsFromHex $framePayload)
  $frameDecoded = if ($frameHits.Count) { Decode-XrunIhvHit $frameHits[0] } else { $null }
  $frameValid = ($null -ne $frameDecoded -and $frameDecoded.quantum_unit_name -eq 'capture-frame' -and $frameDecoded.start_frame -eq [uint64]4294967297 -and $frameDecoded.frame_count -eq [uint64]1440 -and $frameDecoded.block_align -eq 16)
  $checks += [ordered]@{ label = 'synthetic-frame-provenance-decode'; valid = $frameValid; expected = $true; result = $frameValid; reason = 'frame-quantum-64bit-provenance-scan' }

  $summaryProbe = Get-XrunDiagnosticSummary @($allocationHits[0], $timerHits[0], $progressHits[0], $zeroHits[0], $frameHits[0])
  $summaryValid = ($null -ne $summaryProbe.target_allocation -and $summaryProbe.target_allocation.allocation_path_name -eq 'allocate-audio-buffer-non-notification' -and @($summaryProbe.target_timer_state_events).Count -eq 1 -and @($summaryProbe.target_progression_events).Count -eq 1 -and @($summaryProbe.target_frame_quantum_provenance_events).Count -eq 1)
  $checks += [ordered]@{ label = 'synthetic-diagnostic-summary'; valid = $summaryValid; expected = $true; result = $summaryValid; reason = 'artifact-summary-target-allocation-timer-progression' }

  $triggerTrace = @{ decode_status = 'decoded'; diagnostic_summary = $summaryProbe; hit_ids = @() }
  $positiveName = 'capture-overflow-drop-input'
  $triggerValid = (Get-XrunTriggerStatus $positiveName $true $triggerTrace) -eq 'unverified'
  $summaryProbe.target_progression_events[0].completion_index = 0
  $summaryProbe.target_progression_events[0].packet_counter_low16 = 0
  $summaryProbe.target_allocation.status = '0x00000000'
  $triggerValid = $triggerValid -and
    (Get-XrunTriggerStatus $positiveName $true $triggerTrace) -eq 'blocked-by-non-notification-allocation'
  $summaryProbe.target_progression_events[0].reason_name = 'suppression-entry'
  $triggerValid = $triggerValid -and
    (Get-XrunTriggerStatus $positiveName $true $triggerTrace) -eq 'notification-suppression-observed' -and
    (Get-XrunTriggerStatus $positiveName $false $triggerTrace) -eq 'not-configured' -and
    (Get-XrunTriggerStatus $positiveName $true $null) -eq 'unverified'
  $triggerTrace.hit_ids = @('0x1004')
  $triggerValid = $triggerValid -and
    (Get-XrunTriggerStatus 'capture-content-gap-input-negative' $true $triggerTrace) -eq 'driver-zero-fill-observed'
  $checks += [ordered]@{ label = 'driver-trigger-evidence'; valid = $triggerValid; expected = $true; result = $triggerValid; reason = 'driver-trigger-status-independent-of-registry-write-and-oracle' }

  $positiveDetailSample = 'positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero'
  $zeroOracleObs = @{
    oracle = @{
      typed_xruns = 0; clock_discontinuities = 0; forward_frame_position_gaps = 0
      max_forward_gap_frames = 0; stream_invalidated = 0; backend_errors = 0
      input_callbacks = 210; output_callbacks = 302
    }
  }
  $reclassified = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $zeroOracleObs 'blocked-by-non-notification-allocation'
  $classifyValid = ($reclassified.result -eq 'Unsupported' -and $reclassified.detail -like 'unsupported-positive-overflow-non-notification-allocation*')
  $negativeUntouched = Resolve-XrunPositiveFinalVerdict 'capture-content-gap-input-negative' 'Fail' $positiveDetailSample $zeroOracleObs 'blocked-by-non-notification-allocation'
  $classifyValid = $classifyValid -and $negativeUntouched.result -eq 'Fail' -and $negativeUntouched.detail -eq $positiveDetailSample
  $signalObs = @{ oracle = @{ typed_xruns = 1; clock_discontinuities = 0; forward_frame_position_gaps = 0; max_forward_gap_frames = 0; stream_invalidated = 0; backend_errors = 0; input_callbacks = 210; output_callbacks = 302 } }
  $withSignal = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $signalObs 'blocked-by-non-notification-allocation'
  $classifyValid = $classifyValid -and $withSignal.result -eq 'Fail'
  $errorObs = @{ oracle = @{ typed_xruns = 0; clock_discontinuities = 0; forward_frame_position_gaps = 0; max_forward_gap_frames = 0; stream_invalidated = 0; backend_errors = 1; input_callbacks = 210; output_callbacks = 302 } }
  $withError = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $errorObs 'blocked-by-non-notification-allocation'
  $classifyValid = $classifyValid -and $withError.result -eq 'Fail'
  $noCallbackObs = @{ oracle = @{ typed_xruns = 0; clock_discontinuities = 0; forward_frame_position_gaps = 0; max_forward_gap_frames = 0; stream_invalidated = 0; backend_errors = 0; input_callbacks = 0; output_callbacks = 302 } }
  $noCallback = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $noCallbackObs 'blocked-by-non-notification-allocation'
  $classifyValid = $classifyValid -and $noCallback.result -eq 'Fail'
  $suppressedTrigger = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $zeroOracleObs 'notification-suppression-observed'
  $classifyValid = $classifyValid -and $suppressedTrigger.result -eq 'Fail'
  $unverifiedTrigger = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' $positiveDetailSample $zeroOracleObs 'unverified'
  $classifyValid = $classifyValid -and $unverifiedTrigger.result -eq 'Fail'
  $otherDetail = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Fail' 'harness-nonzero-exit-1; original=x' $zeroOracleObs 'blocked-by-non-notification-allocation'
  $classifyValid = $classifyValid -and $otherDetail.result -eq 'Fail'
  $passResult = Resolve-XrunPositiveFinalVerdict 'capture-overflow-drop-input' 'Pass' 'positive-oracle-met' $zeroOracleObs 'notification-suppression-observed'
  $classifyValid = $classifyValid -and $passResult.result -eq 'Pass'
  $checks += [ordered]@{ label = 'positive-unsupported-reclassification'; valid = $classifyValid; expected = $true; result = $classifyValid; reason = 'blocked-non-notification-zero-oracle-unsupported-only-when-clean' }

  $registryNamesValid = (@('RvfXrunScenario', 'RvfXrunStartPacket', 'RvfXrunPacketCount', 'RvfXrunStartFrame', 'RvfXrunFrameCount') | Where-Object { $_ -notin $script:XrunValues }).Count -eq 0
  $checks += [ordered]@{ label = 'registry-surface-names'; valid = $registryNamesValid; expected = $true; result = $registryNamesValid; reason = 'packet-and-frame-values-cleanup-readback-surface' }

  $sample = New-XrunFinalCase 'capture-overflow-drop-input' 'capture-overflow-drop' 'NotRun' 'validate-only-no-runtime-evidence' $false 'not_applicable' $null 'validate-only.stdout.txt' 'validate-only.stderr.txt' 'validate-only-controller.txt'
  $schemaProblems = Test-XrunFinalSchema $sample
  $negativeSample = New-XrunFinalCase 'capture-content-gap-input-negative' 'capture-content-gap' 'NotRun' 'validate-only-no-runtime-evidence' $false 'not_applicable' $null 'validate-only.stdout.txt' 'validate-only.stderr.txt' 'validate-only-controller.txt'
  $schemaProblems += Test-XrunFinalSchema $negativeSample
  $packetConfusedNegative = $negativeSample.PSObject.Copy()
  $packetConfusedNegative.injection.start_frame = $null
  $packetConfusedNegative.injection.start_packet = 20
  if (-not ((Test-XrunFinalSchema $packetConfusedNegative) -contains 'unexpected-negative-injection.start_packet')) {
    $schemaProblems += 'negative-packet-unit-confusion-not-rejected'
  }
  $sample.case.result = 'Unsupported'
  $unsupportedSchemaProblems = Test-XrunFinalSchema $sample
  if (@($unsupportedSchemaProblems).Count) { $schemaProblems += "unsupported-result-schema-$($unsupportedSchemaProblems -join ';')" }
  $sample.case.result = 'NotRun'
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
