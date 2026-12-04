# rf#1118 removal gate lifecycle ETW capture control.
# ETW sessions/processes are owned here; parsing and gate decisions live in
# RvfRemovalQuiescence.psm1.

Import-Module "$PSScriptRoot/RvfRemovalQuiescence.psm1" -DisableNameChecking

function Invoke-RvfRemovalGateCommand([string]$Exe, [string[]]$CommandArgs) {
  $output = @(& $Exe @CommandArgs 2>&1)
  return [ordered]@{ exit = $LASTEXITCODE; output = ($output | Out-String).Trim() }
}

function Start-RvfRemovalGateCapture {
  [CmdletBinding()]
  param([Parameter(Mandatory)][string]$BasePath)

  foreach ($suffix in @('-rt.csv', '-rt.stdout.log', '-rt.stderr.log', '-deferred.etl', '-deferred.csv', '-deferred-summary.txt', '-deferred.etl-summary.txt', '-gate-providers.txt')) {
    Remove-Item -LiteralPath "$BasePath$suffix" -Force -ErrorAction SilentlyContinue
  }
  $providerFile = "$BasePath-gate-providers.txt"
  $providerGuid = Get-RvfRemovalLifecycleProviderGuid
  "`"$providerGuid`" 0x0 0x5" | Set-Content -LiteralPath $providerFile -Encoding ascii
  $capture = [ordered]@{
    started_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    stopped_utc = ''
    provider_file = $providerFile
    realtime = [ordered]@{
      source_mode = 'realtime-csv'
      session = "RvfRemovalRt-$PID"
      logman_start_exit = $null
      session_started = $false
      consumer_started = $false
      consumer_process_id = $null
      consumer_exit = $null
      csv_path = "$BasePath-rt.csv"
      stdout_path = "$BasePath-rt.stdout.log"
      stderr_path = "$BasePath-rt.stderr.log"
      stdout = ''
      stderr = ''
      event_loss = $null
      error = ''
      process = $null
    }
    deferred = [ordered]@{
      source_mode = 'deferred-file-csv'
      session = "RvfRemovalFile-$PID"
      logman_start_exit = $null
      session_started = $false
      etl_path = "$BasePath-deferred.etl"
      csv_path = "$BasePath-deferred.csv"
      decode_exit = $null
      decode_output = ''
      event_loss = $null
      error = ''
    }
  }
  try {
    $rtStart = Invoke-RvfRemovalGateCommand 'logman.exe' @(
      'create', 'trace', $capture.realtime.session, '-rt', '-pf', $providerFile, '-ets'
    )
    $capture.realtime.logman_start_exit = $rtStart.exit
    $capture.realtime.session_started = ($rtStart.exit -eq 0)
    if ($capture.realtime.session_started) {
      $consumerArgs = @('-rt', $capture.realtime.session, '-o', $capture.realtime.csv_path, '-of', 'CSV', '-y')
      $process = Start-Process -FilePath 'tracerpt.exe' -ArgumentList $consumerArgs -WindowStyle Hidden `
        -RedirectStandardOutput $capture.realtime.stdout_path -RedirectStandardError $capture.realtime.stderr_path -PassThru
      $capture.realtime.process = $process
      $capture.realtime.consumer_process_id = $process.Id
      Start-Sleep -Milliseconds 500
      $process.Refresh()
      if ($process.HasExited) {
        $capture.realtime.consumer_exit = $process.ExitCode
        $capture.realtime.error = "consumer-exited-before-collection-$($process.ExitCode)"
      } else {
        $capture.realtime.consumer_started = $true
      }
    } else {
      $capture.realtime.error = "logman-start-exit-$($rtStart.exit): $($rtStart.output)"
    }
  } catch {
    $capture.realtime.error = $_.Exception.Message
  }
  try {
    $fileStart = Invoke-RvfRemovalGateCommand 'logman.exe' @(
      'create', 'trace', $capture.deferred.session, '-o', $capture.deferred.etl_path, '-pf', $providerFile,
      '-f', 'bincirc', '-max', '4', '-ets'
    )
    $capture.deferred.logman_start_exit = $fileStart.exit
    $capture.deferred.session_started = ($fileStart.exit -eq 0)
    if (-not $capture.deferred.session_started) {
      $capture.deferred.error = "logman-start-exit-$($fileStart.exit): $($fileStart.output)"
    }
  } catch {
    $capture.deferred.error = $_.Exception.Message
  }
  return $capture
}

function Stop-RvfRemovalGateCapture {
  [CmdletBinding()]
  param([Parameter(Mandatory)][object]$Capture)

  if ($Capture.stopped_utc) { return $Capture }
  if ($Capture.realtime.session_started) {
    $Capture.realtime.event_loss = Get-RvfRemovalEtwSessionLoss $Capture.realtime.session
    $rtStop = Invoke-RvfRemovalGateCommand 'logman.exe' @('stop', $Capture.realtime.session, '-ets')
    if ($rtStop.exit -ne 0 -and -not $Capture.realtime.error) { $Capture.realtime.error = "logman-stop-exit-$($rtStop.exit): $($rtStop.output)" }
  }
  if ($Capture.realtime.process) {
    $process = $Capture.realtime.process
    Wait-Process -Id $process.Id -Timeout 10 -ErrorAction SilentlyContinue
    $process.Refresh()
    if (-not $process.HasExited) {
      Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
      $process.Refresh()
    }
    if ($process.HasExited) {
      $Capture.realtime.consumer_exit = $process.ExitCode
    } elseif (-not $Capture.realtime.error) {
      $Capture.realtime.error = 'consumer-did-not-exit'
    }
  }
  foreach ($pathKey in @('stdout_path', 'stderr_path')) {
    $outKey = $pathKey -replace '_path$', ''
    $path = $Capture.realtime[$pathKey]
    if (Test-Path -LiteralPath $path) {
      $content = Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue
      $Capture.realtime[$outKey] = if ($null -eq $content) { '' } else { $content.Trim() }
    }
  }
  if ($Capture.deferred.session_started) {
    $Capture.deferred.event_loss = Get-RvfRemovalEtwSessionLoss $Capture.deferred.session
    $fileStop = Invoke-RvfRemovalGateCommand 'logman.exe' @('stop', $Capture.deferred.session, '-ets')
    if ($fileStop.exit -ne 0 -and -not $Capture.deferred.error) { $Capture.deferred.error = "logman-stop-exit-$($fileStop.exit): $($fileStop.output)" }
  }
  if (Test-Path -LiteralPath $Capture.deferred.etl_path) {
    $decode = Invoke-RvfRemovalGateCommand 'tracerpt.exe' @(
      $Capture.deferred.etl_path, '-o', $Capture.deferred.csv_path, '-of', 'CSV',
      '-summary', "$($Capture.deferred.etl_path)-summary.txt", '-y'
    )
    $Capture.deferred.decode_exit = $decode.exit
    $Capture.deferred.decode_output = $decode.output
  } elseif (-not $Capture.deferred.error) {
    $Capture.deferred.error = 'etl-missing'
  }
  $Capture.stopped_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
  return $Capture
}

function Build-RvfRemovalGateSource {
  [CmdletBinding()]
  param(
    [Parameter(Mandatory)][ValidateSet('realtime-csv', 'deferred-file-csv')][string]$Mode,
    [Parameter(Mandatory)][object]$Capture,
    [Parameter(Mandatory)][long]$SinceFileTime
  )

  $spec = if ($Mode -eq 'realtime-csv') { $Capture.realtime } else { $Capture.deferred }
  $started = [bool]$spec.session_started
  $decodeCompleted = $false
  $errors = @()
  if ($spec.error) { $errors += $spec.error }
  if (-not $started) { $errors += 'session-not-started' }
  if ($Mode -eq 'realtime-csv') {
    if (-not $spec.consumer_started) { $errors += 'consumer-not-started' }
    if ($null -eq $spec.consumer_exit) {
      $errors += 'consumer-exit-missing'
    } elseif ($spec.consumer_exit -ne 0) {
      $errors += "consumer-exit-$($spec.consumer_exit)"
    } else {
      $decodeCompleted = $true
    }
  } else {
    if ($null -eq $spec.decode_exit) {
      $errors += 'decode-exit-missing'
    } elseif ($spec.decode_exit -ne 0) {
      $errors += "decode-exit-$($spec.decode_exit)"
    } else {
      $decodeCompleted = $true
    }
  }
  if (-not $spec.event_loss) {
    $spec.event_loss = [ordered]@{ queried = $false; status = 'unknown'; events_lost = $null; log_buffers_lost = $null; real_time_buffers_lost = $null; error = 'not-queried' }
  }
  $read = Read-RvfLifecycleCsv -Path $spec.csv_path -SinceFileTime $SinceFileTime
  $evaluation = Get-RvfRemovalQuiescenceEvaluation -Facts $read.facts
  return [ordered]@{
    source_mode = $Mode
    attempted = $true
    started = $started
    decode_completed = $decodeCompleted
    error = ($errors -join ';')
    event_loss = $spec.event_loss
    csv = $read
    evaluation = $evaluation
  }
}

function Get-RvfRemovalGateCaptureSummary {
  [CmdletBinding()]
  param([Parameter(Mandatory)][object]$Capture)

  return [ordered]@{
    started_utc = $Capture.started_utc
    stopped_utc = $Capture.stopped_utc
    provider_file = $Capture.provider_file
    realtime = [ordered]@{
      session = $Capture.realtime.session
      logman_start_exit = $Capture.realtime.logman_start_exit
      session_started = $Capture.realtime.session_started
      consumer_started = $Capture.realtime.consumer_started
      consumer_process_id = $Capture.realtime.consumer_process_id
      consumer_exit = $Capture.realtime.consumer_exit
      csv_path = $Capture.realtime.csv_path
      stdout_path = $Capture.realtime.stdout_path
      stderr_path = $Capture.realtime.stderr_path
      event_loss = $Capture.realtime.event_loss
      error = $Capture.realtime.error
    }
    deferred = [ordered]@{
      session = $Capture.deferred.session
      logman_start_exit = $Capture.deferred.logman_start_exit
      session_started = $Capture.deferred.session_started
      etl_path = $Capture.deferred.etl_path
      csv_path = $Capture.deferred.csv_path
      decode_exit = $Capture.deferred.decode_exit
      event_loss = $Capture.deferred.event_loss
      error = $Capture.deferred.error
    }
  }
}

Export-ModuleMember -Function @(
  'Start-RvfRemovalGateCapture',
  'Stop-RvfRemovalGateCapture',
  'Build-RvfRemovalGateSource',
  'Get-RvfRemovalGateCaptureSummary'
)
