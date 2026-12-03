# Invoke-RvfCpalControlLeg.ps1
# rf#1118 upstream comparison の RVF control leg。既存 RVF provisioning primitive を
# 変更せずに provision → bounded CPAL 3 case → unprovision を sequential に実行し、
# upstream leg と同一 case/filter/artifact 形状の RVF 側証跡を EvidenceDir へ残す。
# exit 0=control artifact 取得、exit 1=blocked/error/not_run の観測結果、exit 2=contract violation。

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$SourceRoot,
    [Parameter(Mandatory)][string]$ExpectedSourceRev,
    [Parameter(Mandatory)][string]$WorkspaceRoot,
    [Parameter(Mandatory)][string]$EvidenceDir,
    [ValidateSet('x64')][string]$Arch = 'x64',
    [ValidateSet('Release')][string]$Configuration = 'Release',
    [int]$TimeoutSeconds = 3600,
    [switch]$IncludeNative
)

$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory -Force -Path $WorkspaceRoot, $EvidenceDir | Out-Null
$logPath = Join-Path $EvidenceDir 'rvf-control-leg.log'
New-Item -ItemType File -Force -Path $logPath | Out-Null
function Write-RvfControlLog([AllowEmptyString()][string]$Line = '') {
    Write-Host $Line
    Add-Content -LiteralPath $logPath -Value $Line -Encoding utf8
}
function Invoke-RvfControlProcess([string]$FilePath, [string[]]$Arguments, [int]$Timeout, [string]$WorkingDirectory = $null) {
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $FilePath
    $quoted = foreach ($arg in $Arguments) { if ($arg -match '[\s"]') { '"' + ($arg -replace '"', '\"') + '"' } else { $arg } }
    $psi.Arguments = ($quoted -join ' ')
    $psi.UseShellExecute = $false; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.CreateNoWindow = $true
    if ($WorkingDirectory) { $psi.WorkingDirectory = $WorkingDirectory }
    try { $p = [Diagnostics.Process]::Start($psi) } catch { return [pscustomobject]@{ exit_code = 1; output = @($_.Exception.Message) } }
    $outTask = $p.StandardOutput.ReadToEndAsync(); $errTask = $p.StandardError.ReadToEndAsync()
    [void]$p.WaitForExit([Math]::Max(1, $Timeout) * 1000)
    if (-not $p.HasExited) { try { $p.Kill($true) } catch { try { $p.Kill() } catch {} }; try { $p.WaitForExit() } catch {} }
    $lines = @()
    foreach ($text in @($outTask.GetAwaiter().GetResult(), $errTask.GetAwaiter().GetResult())) {
        if ($text) { $lines += @($text -split "`r?`n" | Where-Object { $_ -ne '' }) }
    }
    $code = if ($p.HasExited) { $p.ExitCode } else { 124 }
    try { $p.Dispose() } catch {}
    return [pscustomobject]@{ exit_code = $code; output = $lines }
}

$state = [pscustomobject][ordered]@{
    schema = 'rf1118-rvf-cpal-control-leg/v1'
    status = 'NotRun'
    detail = 'UNSET'
    provision_exit = $null
    probe_exit = $null
    unprovision_exit = $null
    copied_artifacts = 0
    native = [pscustomobject]@{ status = 'not_run'; detail = 'RVF provisioning did not complete'; endpoint_id = $null }
    stages = @()
}
function Add-RvfControlStage([string]$Stage, [string]$Status, [string]$Detail, [object]$ExitCode = $null) {
    $state.stages = @($state.stages) + [pscustomobject]@{ stage = $Stage; status = $Status; detail = $Detail; exit_code = $ExitCode; recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
    Write-RvfControlLog "stage=$Stage status=$Status detail=$Detail"
}
function Save-RvfControlState {
    [IO.File]::WriteAllText((Join-Path $EvidenceDir 'rvf-control-leg-state.json'), ($state | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))
}

$pwsh = (Get-Command pwsh -ErrorAction SilentlyContinue).Source
if (-not $pwsh) { Write-RvfControlLog 'pwsh absent'; exit 2 }
$provisionState = Join-Path $WorkspaceRoot 'rvf-provision-state.json'
$provisionEvidence = Join-Path $WorkspaceRoot 'rvf-provision-evidence'
$provisionWorkspace = Join-Path $WorkspaceRoot 'rvf-provision-workspace'
New-Item -ItemType Directory -Force $provisionEvidence, $provisionWorkspace | Out-Null
$provisionExit = 1; $probeExit = 1; $unprovisionExit = $null
try {
    $provisionArgs = @('-NoProfile','-NonInteractive','-File',(Join-Path $SourceRoot 'tools\virtual-audio-driver\Provision-RvfVirtualAudioEndpoint.ps1'),'-SourceRoot',$SourceRoot,'-ExpectedSourceRev',$ExpectedSourceRev,'-WorkspaceRoot',$provisionWorkspace,'-StatePath',$provisionState,'-EvidenceDir',$provisionEvidence,'-Arch',$Arch,'-Configuration',$Configuration,'-TimeoutSeconds',"$TimeoutSeconds",'-CleanupOnFailure','Full','-AllowWdkInstall','-AllowMicConsentProvisioning')
    $provision = Invoke-RvfControlProcess -FilePath $pwsh -Arguments $provisionArgs -Timeout $TimeoutSeconds -WorkingDirectory $SourceRoot
    $provisionExit = $provision.exit_code; $state.provision_exit = $provisionExit
    foreach ($line in @($provision.output)) { Write-RvfControlLog "provision: $line" }
    if ($provisionExit -eq 2) { Add-RvfControlStage 'provision' 'error' 'PROVISION_CONTRACT_VIOLATION' $provisionExit; exit 2 }
    if ($provisionExit -ne 0) {
        Add-RvfControlStage 'provision' 'error' "RVF_PROVISION_NOT_OK exit=$provisionExit" $provisionExit
    } else {
        Add-RvfControlStage 'provision' 'ok' 'RVF endpoint provisioned' $provisionExit
        $env:RF1118_CPAL_CASES = 'r01-control,r03-post8_47ms,r08-cpal-raw'
        Remove-Item Env:RF1118_OUTPUT_ENDPOINT_NAME -ErrorAction SilentlyContinue
        Remove-Item Env:RF1118_OUTPUT_ENDPOINT_HINTS -ErrorAction SilentlyContinue
        $env:RF1118_COMPARISON_DRIVER_KIND = 'rvf-virtual-audio'
        $controller = Join-Path $SourceRoot 'tools\virtual-audio-driver\Invoke-CpalWasapiClockProbe.ps1'
        $probe = Invoke-RvfControlProcess -FilePath $pwsh -Arguments @('-NoProfile','-NonInteractive','-File',$controller,'-Os','windows-2025') -Timeout ([Math]::Min(1800,$TimeoutSeconds)) -WorkingDirectory $SourceRoot
        $probeExit = $probe.exit_code; $state.probe_exit = $probeExit
        foreach ($line in @($probe.output)) { Write-RvfControlLog "probe: $line" }
        $probeDir = Join-Path $SourceRoot 'cpal-wasapi-probe-windows-2025'
        $dest = Join-Path $EvidenceDir 'rvf-cpal-wasapi-probe'
        if (Test-Path -LiteralPath $probeDir) {
            if (Test-Path -LiteralPath $dest) { Remove-Item -LiteralPath $dest -Recurse -Force }
            Copy-Item -LiteralPath $probeDir -Destination $dest -Recurse -Force
            Remove-Item -LiteralPath $probeDir -Recurse -Force -ErrorAction SilentlyContinue
        }
        $copyLine = @($probe.output | Where-Object { $_ -match '^cpal_probe_copied=(\d+)' } | Select-Object -Last 1) -join ''
        $copied = 0; if ($copyLine -match '^cpal_probe_copied=(\d+)') { $copied = [int]$Matches[1] }
        $state.copied_artifacts = $copied
        $passCount = 0
        foreach ($label in 'r01-control','r03-post8_47ms','r08-cpal-raw') {
            $summaryPath = Join-Path $dest "cpal-wasapi-summary-$label.json"
            if (Test-Path -LiteralPath $summaryPath) {
                try { if ((Get-Content -LiteralPath $summaryPath -Raw -Encoding UTF8 | ConvertFrom-Json).verdict.status -eq 'Pass') { $passCount++ } } catch {}
            }
        }
        if ($copied -ge 3 -and $passCount -eq 3) { Add-RvfControlStage 'cpal-probe' 'ok' "copied=$copied pass_cases=$passCount exit=$probeExit" $probeExit } else { Add-RvfControlStage 'cpal-probe' 'error' "CPAL_ARTIFACT_INCOMPLETE copied=$copied pass_cases=$passCount" $probeExit }
        if ($IncludeNative) {
            $state.native.detail = 'RVF provisioned render endpoint ID absent or ambiguous'
            try {
                $provisioned = Get-Content -LiteralPath $provisionState -Raw -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop
                $pairs = @($provisioned.endpoint.pairs | Where-Object { $_.render -like '*Ruviform Cable Input*' -and $_.render_id })
                if ($pairs.Count -eq 1) {
                    $state.native.endpoint_id = $pairs[0].render_id
                    $controller = Join-Path $SourceRoot 'tools/virtual-audio-driver/Invoke-NativeWasapiClockProbe.ps1'
                    $native = Invoke-RvfControlProcess -FilePath $pwsh -Arguments @(
                        '-NoProfile', '-NonInteractive', '-File', $controller, '-Os', 'windows-2025',
                        '-EvidenceDir', (Join-Path $EvidenceDir 'native-wasapi-probe'), '-EndpointId', $state.native.endpoint_id
                    ) -Timeout ([Math]::Min(1800,$TimeoutSeconds)) -WorkingDirectory $SourceRoot
                    foreach ($line in $native.output) { Write-RvfControlLog "native: $line" }
                    $state.native.status = if ($native.exit_code -eq 0) { 'ok' } else { 'not_run' }
                    $state.native.detail = "native controller exit=$($native.exit_code)"
                }
            } catch {
                $state.native.detail = $_.Exception.Message
            }
            Add-RvfControlStage 'native-probe' $state.native.status $state.native.detail
        }
    }
} finally {
    $unprovisionEvidence = Join-Path $WorkspaceRoot 'rvf-unprovision-evidence'
    New-Item -ItemType Directory -Force $unprovisionEvidence | Out-Null
    $unArgs = @('-NoProfile','-NonInteractive','-File',(Join-Path $SourceRoot 'tools\virtual-audio-driver\Unprovision-RvfVirtualAudioEndpoint.ps1'),'-StatePath',$provisionState,'-WorkspaceRoot',$provisionWorkspace,'-EvidenceDir',$unprovisionEvidence,'-CleanupMode','Full','-TimeoutSeconds',"$([Math]::Min(900,$TimeoutSeconds))")
    $un = Invoke-RvfControlProcess -FilePath $pwsh -Arguments $unArgs -Timeout ([Math]::Min(900,$TimeoutSeconds)) -WorkingDirectory $SourceRoot
    $unprovisionExit = $un.exit_code; $state.unprovision_exit = $unprovisionExit
    foreach ($line in @($un.output)) { Write-RvfControlLog "unprovision: $line" }
    Add-RvfControlStage 'unprovision' ($(if ($unprovisionExit -eq 0) {'ok'} else {'error'})) "exit=$unprovisionExit" $unprovisionExit
    foreach ($key in 'RF1118_CPAL_CASES','RF1118_OUTPUT_ENDPOINT_NAME','RF1118_OUTPUT_ENDPOINT_HINTS','RF1118_COMPARISON_DRIVER_KIND') { Remove-Item "Env:$key" -ErrorAction SilentlyContinue }
    Copy-Item -LiteralPath $provisionState -Destination (Join-Path $EvidenceDir 'rvf-provision-state.json') -Force -ErrorAction SilentlyContinue
    Copy-Item -LiteralPath $provisionEvidence -Destination (Join-Path $EvidenceDir 'rvf-provision-evidence') -Recurse -Force -ErrorAction SilentlyContinue
    Copy-Item -LiteralPath $unprovisionEvidence -Destination (Join-Path $EvidenceDir 'rvf-unprovision-evidence') -Recurse -Force -ErrorAction SilentlyContinue
    if ($state.copied_artifacts -ge 3 -and $passCount -eq 3) { $state.status = 'Pass'; $state.detail = 'RVF control bounded artifacts acquired' }
    elseif ($provisionExit -eq 2 -or $unprovisionExit -eq 2) { $state.status = 'Error'; $state.detail = 'primitive contract violation' }
    else { $state.status = 'NotRun'; $state.detail = "control artifacts incomplete provision=$provisionExit probe=$probeExit copied=$($state.copied_artifacts)" }
    Save-RvfControlState
}
if ($state.status -eq 'Pass') { exit 0 }
if ($state.detail -eq 'primitive contract violation') { exit 2 }
exit 1
