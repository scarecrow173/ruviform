[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('rvfmidi', 'bloop')][string]$Lane,
    [Parameter(Mandatory)][string]$EvidenceDir
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
. "$PSScriptRoot/Loopback.ps1"

$sha = & git rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $sha -cne $env:GITHUB_SHA) { throw 'Checkout SHA does not match the dispatch.' }
New-Item -ItemType Directory -Force $EvidenceDir | Out-Null
$log = Join-Path $EvidenceDir 'leg.txt'
$os = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$rows = @(foreach ($arch in $(if ($Lane -eq 'rvfmidi') { 'x86_64' } else { 'aarch64', 'x86_64' })) {
    [ordered]@{
        id = "$Lane-$(if ($arch -eq 'x86_64') { 'x64' } else { 'arm64' })"
        expected_arch = $arch
        target = "$arch-pc-windows-msvc"
        execution = if ($Lane -eq 'bloop' -and $arch -eq 'x86_64') { 'emulated' } else { 'native' }
        port_name = if ($Lane -eq 'rvfmidi') { 'Ruviform MIDI Loopback' } else { 'RF762 BLOOP Loopback' }
        status = 'unconfirmed'
        detail = 'Toolchain or endpoint not reached.'
        toolchain_ready = $false
        before = $null
        observation = $null
        after = $null
    }
})
$result = [ordered]@{
    schema = 'rf762-midi-reference-leg/v1'
    sha = $sha
    run_id = $env:GITHUB_RUN_ID
    run_attempt = $env:GITHUB_RUN_ATTEMPT
    runner = $env:ImageOS
    image_version = $env:ImageVersion
    os_build = "$($os.CurrentBuild).$($os.UBR)"
    os_arch = [string][Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    endpoint_role = if ($Lane -eq 'rvfmidi') { 'ruviform-driver' } else { 'reference-only' }
    provisioning = [ordered]@{ status = 'unconfirmed'; detail = 'Not attempted.'; bundles = @() }
    cleanup = [ordered]@{ status = 'unconfirmed'; detail = 'Not attempted.'; runner = 'disposable' }
    rows = $rows
}

function Invoke-Logged([string]$File, [string[]]$Arguments) {
    $output = @(& $File @Arguments 2>&1)
    $code = $LASTEXITCODE
    @("$File $($Arguments -join ' ')", $output, "exit=$code") | Add-Content -LiteralPath $log -Encoding utf8
    [pscustomobject]@{ code = $code; text = $output -join "`n" }
}

function Assert-Command($Command, [string]$Step) {
    if ($Command.code -ne 0) { throw "$Step exited $($Command.code); see leg.txt." }
}

function Initialize-RustTarget($Row) {
    $targetLog = Join-Path $EvidenceDir "$($Row.id).txt"
    $command = Invoke-Logged mise @('exec', '--', 'rustup', 'target', 'add', $Row.target)
    Assert-Command $command "Rust standard library for $($Row.target)"
    if ($Row.execution -eq 'emulated') {
        $source = Join-Path $env:RUNNER_TEMP 'rf762-arch-check.rs'
        $exe = Join-Path $env:RUNNER_TEMP 'rf762-arch-check-x64.exe'
        'fn main() { println!("{}", std::env::consts::ARCH); }' | Set-Content -LiteralPath $source
        $command = Invoke-Logged mise @('exec', '--', 'rustc', '--target', $Row.target, '-o', $exe, $source)
        if ($command.code -ne 0) {
            $Row.status = 'unsupported'
            $Row.detail = 'Minimal Rust x64 program could not compile/link on this ARM runner; see leg.txt.'
            return
        }
        try {
            $command = Invoke-Logged $exe @()
            if ($command.code -ne 0 -or $command.text.Trim() -cne $Row.expected_arch) {
                throw "Expected x86_64; got exit $($command.code), output '$($command.text)'."
            }
        } catch {
            $Row.status = 'unsupported'
            $Row.detail = "Minimal Rust x64 executable did not run under emulation: $($_.Exception.Message)"
            return
        }
    }
    $Row.before = Invoke-LoopbackOracle $Row $targetLog -EnumerateOnly
    if (-not (Test-LoopbackPortCount $Row $Row.before 0)) {
        throw 'Pre-provision enumeration did not confirm zero exact-name ports in both directions.'
    }
    $Row.toolchain_ready = $true
    $Row.detail = 'Ready; waiting for provisioning.'
}

function Install-BloopBundles {
    $release = 'https://github.com/microsoft/MIDI/releases/download/inbox-preview-14'
    $bundles = [ordered]@{
        'Windows.MIDI.Services.Tools.0.99.103-preview.14-arm64.exe' =
            '1602f9784182053322711f787aed7bf0e5b4ca457801e128688c7507aab2c6c6'
        'Windows.MIDI.Services.Transports.1.0.52-preview.14-arm64.exe' =
            '056d5a5148d20bc22f0a0e9a4bbe0434950ca842b1ad97af072b5a472a2ac7ab'
    }
    $key = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock'
    if (-not (Test-Path -LiteralPath $key)) { New-Item $key -Force | Out-Null }
    New-ItemProperty $key -Name AllowDevelopmentWithoutDevLicense -Value 1 -PropertyType DWord -Force | Out-Null
    if ((Get-ItemPropertyValue $key -Name AllowDevelopmentWithoutDevLicense) -ne 1) {
        throw 'Developer Mode readback failed.'
    }
    foreach ($file in $bundles.Keys) {
        $exe = Join-Path $env:RUNNER_TEMP $file
        $url = "$release/$file"
        $installLog = Join-Path $EvidenceDir "$file.log"
        Invoke-WebRequest -Uri $url -OutFile $exe -TimeoutSec 90
        $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
        $signature = Get-AuthenticodeSignature -LiteralPath $exe
        $bundle = [ordered]@{
            url = $url
            sha256 = $hash
            expected_sha256 = $bundles[$file]
            signature = [string]$signature.Status
            signer = $signature.SignerCertificate.Subject
            exit_code = $null
        }
        $result.provisioning.bundles += $bundle
        if ($hash -ne $bundles[$file] -or $signature.Status -ne 'Valid') {
            throw "Integrity or Authenticode validation failed for $file."
        }
        $process = Start-Process $exe -ArgumentList "/install /quiet /norestart /log `"$installLog`"" -PassThru
        if (-not $process.WaitForExit(180000)) {
            $null = Invoke-Logged taskkill.exe @('/PID', $process.Id, '/T', '/F')
            throw "Installer timed out: $file."
        }
        $bundle.exit_code = $process.ExitCode
        if ($bundle.exit_code -ne 0) { throw "Quiet install of $file exited $($bundle.exit_code)." }
    }
}

$provisionAttempted = $false
$restoreServiceStopped = $false
$association = $null
$state = Join-Path $EvidenceDir 'provision-state.json'
$workspace = Join-Path $env:RUNNER_TEMP 'rf762-driver-workspace'
try {
    Assert-Command (Invoke-Logged mise @('install', '--locked', 'rust')) 'Restore pinned Rust toolchain'
    Assert-Command (Invoke-Logged mise @('exec', '--', 'rustc', '-vV')) 'Rust identity'
    foreach ($row in $rows) {
        try { Initialize-RustTarget $row }
        catch { $row.detail = $_.Exception.Message }
    }
    if (@($rows | Where-Object { $_.toolchain_ready }).Count -eq 0) {
        throw 'No test binary had a usable pre-provision WinMM enumeration.'
    }
    $provisionAttempted = $true
    if ($Lane -eq 'rvfmidi') {
        New-Item -ItemType Directory -Force $workspace | Out-Null
        $command = Invoke-Logged pwsh @(
            '-NoProfile', '-NonInteractive', '-File', './tools/virtual-audio-driver/Provision-RvfVirtualAudioEndpoint.ps1',
            '-SourceRoot', $PWD.Path, '-ExpectedSourceRev', $sha,
            '-WorkspaceRoot', $workspace, '-StatePath', $state,
            '-EvidenceDir', (Join-Path $EvidenceDir 'driver-provision'),
            '-Arch', 'x64', '-Configuration', 'Release', '-TimeoutSeconds', '3600',
            '-CleanupOnFailure', 'Preserve', '-AllowWdkInstall', '-AllowMicConsentProvisioning'
        )
        Assert-Command $command 'Ruviform driver provisioning'
    } else {
        $service = Get-Service midisrv
        if ($service.StartType -eq 'Disabled') { throw 'Inbox midisrv is disabled on this runner.' }
        $restoreServiceStopped = $service.Status -eq 'Stopped'
        Install-BloopBundles
        $service.Refresh()
        if ($service.Status -ne 'Running') { Start-Service midisrv }
        $service.WaitForStatus('Running', [TimeSpan]::FromSeconds(25))
        $midi = Join-Path $env:ProgramFiles 'Windows MIDI Services\Tools\midi.exe'
        Assert-Command (Invoke-Logged $midi @('enum', 'ep', '--all', '--verbose')) 'WMS enumeration'
        Assert-Command (Invoke-Logged $midi @('api-mode', 'get')) 'WMS API mode'
        $identifier = [guid]::NewGuid().ToString('N')
        $command = Invoke-Logged $midi @('basic-loopback', 'create', '--name', $rows[0].port_name,
            '--unique-identifier', $identifier)
        $text = $command.text -replace '\x1b\[[0-?]*[ -/]*[@-~]', ''
        if ($text -match '(?im)Association\s*Id[^\r\n]*?([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})') {
            $association = $Matches[1]
            $result.provisioning.association_id = $association
        }
        Assert-Command $command 'BLOOP creation'
        if (-not $association) { throw 'BLOOP creation did not report an association ID for cleanup.' }
        Assert-Command (Invoke-Logged $midi @('basic-loopback', 'list')) 'BLOOP list'
    }
    $result.provisioning.status = 'confirmed'
    $result.provisioning.detail = 'Provision command completed.'
    foreach ($row in $rows | Where-Object { $_.toolchain_ready }) {
        try {
            $targetLog = Join-Path $EvidenceDir "$($row.id).txt"
            $row.observation = Wait-LoopbackPortCount $row 1 $targetLog
            if (-not (Test-LoopbackPortCount $row $row.observation 1)) {
                throw 'Provisioned port did not enumerate exactly once in both directions.'
            }
            $observed = Invoke-LoopbackOracle $row $targetLog
            $row.observation = $observed
            if ($observed.oracle_completed -and (Test-LoopbackPortCount $row $observed 1) -and
                $observed.sent -eq 4 -and $observed.ordered_subsequence -and
                $observed.domain_matches_declaration -and $observed.carried_provenance -and
                $observed.ticks_nondecreasing) {
                $row.status = 'confirmed'
                $row.detail = 'Four-event subsequence and stamp contract observed.'
            } else {
                $row.detail = 'Oracle or stamp contract not confirmed; see per-metric observations and target log.'
            }
        } catch {
            $row.detail = $_.Exception.Message
        }
    }
} catch {
    $result.provisioning.detail = $_.Exception.Message
} finally {
    try {
        if ($provisionAttempted) {
            if ($Lane -eq 'rvfmidi') {
                if (-not (Test-Path -LiteralPath $state)) { throw 'No provisioning state for driver cleanup.' }
                $command = Invoke-Logged pwsh @(
                    '-NoProfile', '-NonInteractive', '-File', './tools/virtual-audio-driver/Unprovision-RvfVirtualAudioEndpoint.ps1',
                    '-StatePath', $state, '-WorkspaceRoot', $workspace,
                    '-EvidenceDir', (Join-Path $EvidenceDir 'driver-unprovision'),
                    '-CleanupMode', 'Full', '-TimeoutSeconds', '900'
                )
                Assert-Command $command 'Ruviform driver cleanup'
                $cleanupState = Get-Content -Raw -LiteralPath (Join-Path $EvidenceDir 'driver-unprovision/unprovision-state.json') |
                    ConvertFrom-Json
                if ($cleanupState.status -ne 'ok') { throw 'Driver cleanup state did not confirm residue checks.' }
            } else {
                if (-not $association) { throw 'No association ID for explicit BLOOP removal.' }
                Assert-Command (Invoke-Logged $midi @('basic-loopback', 'remove', '--association-id', $association)) 'BLOOP removal'
            }
            $missing = @(foreach ($row in $rows | Where-Object { $_.toolchain_ready }) {
                $row.after = Wait-LoopbackPortCount $row 0 (Join-Path $EvidenceDir "$($row.id).txt")
                if (-not (Test-LoopbackPortCount $row $row.after 0)) { $row.id }
            })
            if ($missing.Count -gt 0) { throw "Endpoint absence not confirmed: $($missing -join ', ')." }
            $result.cleanup.status = 'confirmed'
            $result.cleanup.detail = 'Removal completed; zero exact-name ports in both directions for the measured process targets.'
        } else {
            $result.cleanup.detail = 'No provisioning was attempted.'
        }
    } catch {
        $result.cleanup.detail = $_.Exception.Message
    } finally {
        if ($restoreServiceStopped) {
            try {
                Stop-Service midisrv
                (Get-Service midisrv).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(25))
            } catch {
                $result.cleanup.status = 'unconfirmed'
                $result.cleanup.detail += " Service stop was not confirmed: $($_.Exception.Message)"
            }
        }
        Write-ReferenceJson $result (Join-Path $EvidenceDir 'leg.json')
    }
}
