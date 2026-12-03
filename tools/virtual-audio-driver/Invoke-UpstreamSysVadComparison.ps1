# Invoke-UpstreamSysVadComparison.ps1
# rf#1118 upstream SysVAD bounded comparison primitive。
# unmodified microsoft/Windows-driver-samples SysVAD を ephemeral runner 上で
# source build/test-sign/install し、CPAL render-only 3 case を観測する。
# state schema: upstream-sysvad-comparison/v1。exit 0=bounded observation 完走、
# exit 1=blocked/unsupported/not_run/error の観測結果、exit 2=primitive contract 違反。

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$SourceRoot,
    [Parameter(Mandatory)][string]$ExpectedSourceRev,
    [Parameter(Mandatory)][string]$WorkspaceRoot,
    [Parameter(Mandatory)][string]$StatePath,
    [Parameter(Mandatory)][string]$EvidenceDir,
    [string]$UpstreamRepoUrl = 'https://github.com/microsoft/Windows-driver-samples.git',
    [string]$UpstreamCommit = 'd49bb7d72f3651952b2b6e4ad28d14fe2247eb69',
    [ValidateSet('x64')][string]$Arch = 'x64',
    [ValidateSet('Release', 'Debug')][string]$Configuration = 'Release',
    [int]$TimeoutSeconds = 3600,
    [switch]$AllowWdkInstall,
    [switch]$IncludeNative,
    [switch]$SelfTest
)

$ErrorActionPreference = 'Continue'
$script:LogPath = $null
$script:StageLogPath = $null

function Write-UscLog([AllowEmptyString()][string]$Message = '') {
    Write-Host $Message
    if ($script:LogPath) { Add-Content -LiteralPath $script:LogPath -Value $Message -Encoding utf8 }
    if ($script:StageLogPath) { Add-Content -LiteralPath $script:StageLogPath -Value $Message -Encoding utf8 }
}
function Start-UscStage([string]$Stage) {
    $script:StageLogPath = Join-Path $EvidenceDir "stage-$Stage.log"
    New-Item -ItemType File -Force -Path $script:StageLogPath | Out-Null
}
function Stop-UscStage { $script:StageLogPath = $null }
function Add-UscStage([object]$State, [string]$Stage, [ValidateSet('ok','absent','blocked','not_run','error')][string]$Status, [string]$Detail = '', [object]$ExitCode = $null) {
    $State.stages = @($State.stages) + [pscustomobject][ordered]@{
        stage = $Stage; status = $Status; detail = $Detail; exit_code = $ExitCode
        recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    }
    Write-UscLog "stage=$Stage status=$Status detail=$Detail"
}
function Save-UscState([object]$State) {
    $State.recorded_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    $parent = Split-Path -Parent $StatePath
    if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
    [IO.File]::WriteAllText($StatePath, ($State | ConvertTo-Json -Depth 14), [Text.UTF8Encoding]::new($false))
}
function Get-UscHash([string]$Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { return $null }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Invoke-UscProcess([string]$FilePath, [string[]]$Arguments = @(), [int]$Timeout = 300, [string]$WorkingDirectory = $null) {
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $FilePath
    $quoted = foreach ($arg in $Arguments) {
        if ($arg -match '[\s"]') { '"' + ($arg -replace '"', '\"') + '"' } else { $arg }
    }
    $psi.Arguments = ($quoted -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    if ($WorkingDirectory) { $psi.WorkingDirectory = $WorkingDirectory }
    try { $p = [Diagnostics.Process]::Start($psi) } catch {
        return [pscustomobject]@{ exit_code = 1; timed_out = $false; output = @("process start error: $($_.Exception.Message)") }
    }
    $outTask = $p.StandardOutput.ReadToEndAsync(); $errTask = $p.StandardError.ReadToEndAsync()
    $timedOut = -not $p.WaitForExit([Math]::Max(1, $Timeout) * 1000)
    if ($timedOut) { try { $p.Kill($true) } catch { try { $p.Kill() } catch {} } }
    try { $p.WaitForExit() } catch {}
    $lines = @()
    foreach ($text in @($outTask.GetAwaiter().GetResult(), $errTask.GetAwaiter().GetResult())) {
        if ($text) { $lines += @($text -split "`r?`n" | Where-Object { $_ -ne '' }) }
    }
    if ($timedOut) { $lines += "process timeout after $Timeout seconds" }
    $code = if ($timedOut) { 124 } else { $p.ExitCode }
    try { $p.Dispose() } catch {}
    return [pscustomobject]@{ exit_code = $code; timed_out = $timedOut; output = $lines }
}
function Write-UscOutput([object]$Result, [string]$Prefix = '  ') {
    foreach ($line in @($Result.output)) { Write-UscLog "$Prefix$line" }
}
function Get-UscPeMachine([string]$Path) {
    try {
        $stream = [IO.File]::OpenRead($Path)
        try {
            $headers = [System.Reflection.PortableExecutable.PEHeaders]::new($stream)
            $machine = [int]$headers.CoffHeader.Machine
        } finally {
            $stream.Dispose()
        }
        if ($machine -eq 0x8664) { return 'x64' }
        if ($machine -eq 0x014c) { return 'x86' }
        if ($machine -eq 0xaa64) { return 'arm64' }
        return ('pe_machine_0x{0:x4}' -f $machine)
    } catch {
        return 'unknown'
    }
}
function Get-UscToolCandidates([string]$Name) {
    $paths = @()
    foreach ($cmd in @(Get-Command $Name -ErrorAction SilentlyContinue)) {
        if ($cmd.Source) { $paths += $cmd.Source }
    }
    foreach ($root in @("${env:ProgramFiles(x86)}\Windows Kits\10\bin", "${env:ProgramFiles}\Windows Kits\10\bin") | Where-Object { $_ -and (Test-Path $_) }) {
        $paths += @(Get-ChildItem $root -Recurse -Depth 3 -Filter $Name -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName)
    }
    $paths = @($paths | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
    return @($paths | ForEach-Object { [pscustomobject]@{ path = $_; machine = Get-UscPeMachine $_ } })
}
function Select-UscHostCompatibleTool([object[]]$Candidates) {
    $compatible = @($Candidates | Where-Object { $_.machine -in @('x64','x86') })
    $x64 = @($compatible | Where-Object { $_.machine -eq 'x64' } | Select-Object -First 1)
    if ($x64.Count) { return $x64[0] }
    if ($compatible.Count) { return $compatible[0] }
    return $null
}
function Find-UscTool([string]$Name) {
    $candidates = @(Get-UscToolCandidates $Name)
    return [pscustomobject]@{
        candidates = $candidates
        selected = Select-UscHostCompatibleTool $candidates
    }
}
function Get-UscBuildSurface([string]$Arch) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vsInstall = $null; $msbuild = $null
    if (Test-Path $vswhere) {
        $vsInstall = @(& $vswhere -latest -products * -property installationPath 2>$null | Select-Object -First 1) -join ''
        $candidates = @(& $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' 2>$null)
        foreach ($candidate in @($candidates)) {
            $amd64 = $candidate -replace 'Bin\\MSBuild\.exe$', 'Bin\amd64\MSBuild.exe'
            if ($amd64 -ne $candidate -and (Test-Path $amd64)) { $msbuild = $amd64; break }
        }
        if (-not $msbuild) { $msbuild = @($candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1) -join '' }
    }
    if (-not $msbuild) { $cmd = Get-Command msbuild -ErrorAction SilentlyContinue; if ($cmd) { $msbuild = $cmd.Source } }
    $msbuildHostArch = 'unknown'
    if ($msbuild -match '\\Bin\\amd64\\MSBuild\.exe$') { $msbuildHostArch = 'amd64' }
    elseif ($msbuild -match '\\Bin\\MSBuild\.exe$') { $msbuildHostArch = 'x86' }
    $toolsets = @()
    if ($vsInstall) { $toolsets = @(Get-ChildItem "$vsInstall\MSBuild\Microsoft\VC\*\Platforms\$Arch\PlatformToolsets\WindowsKernelModeDriver*" -Directory -ErrorAction SilentlyContinue) }
    $kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10"
    $includeRoot = Join-Path $kitsRoot 'Include'
    $kmHeaders = 0
    foreach ($header in 'wdm.h','wdf.h','portcls.h','stdunk.h') {
        if (Test-Path $includeRoot) { $kmHeaders += @(Get-ChildItem $includeRoot -Recurse -Depth 2 -Filter $header -ErrorAction SilentlyContinue).Count }
    }
    $libRoot = Join-Path $kitsRoot 'Lib'
    $kmLibs = 0
    if (Test-Path $libRoot) { $kmLibs = @(Get-ChildItem $libRoot -Recurse -Depth 2 -Directory -ErrorAction SilentlyContinue | Where-Object FullName -Match '\\km\\').Count }
    $buildRoot = Join-Path $kitsRoot 'build'
    $infVerifX64 = 0; $infVerifX86 = 0
    if (Test-Path $buildRoot) {
        $infVerifHits = @(Get-ChildItem $buildRoot -Recurse -Depth 3 -Filter 'InfVerif.dll' -ErrorAction SilentlyContinue)
        $infVerifX64 = @($infVerifHits | Where-Object { $_.FullName -match '\\x64\\' }).Count
        $infVerifX86 = @($infVerifHits | Where-Object { $_.FullName -match '\\x86\\' }).Count
    }
    $binRoot = Join-Path $kitsRoot 'bin'
    $apiValidatorX64 = 0; $apiValidatorX86 = 0; $aitStaticX64 = 0; $aitStaticX86 = 0
    if (Test-Path $binRoot) {
        $apiValidatorHits = @(Get-ChildItem $binRoot -Recurse -Depth 3 -Filter 'ApiValidator.exe' -ErrorAction SilentlyContinue)
        $apiValidatorX64 = @($apiValidatorHits | Where-Object { $_.FullName -match '\\x64\\' }).Count
        $apiValidatorX86 = @($apiValidatorHits | Where-Object { $_.FullName -match '\\x86\\' }).Count
        $aitStaticHits = @(Get-ChildItem $binRoot -Recurse -Depth 3 -Filter 'aitstatic.exe' -ErrorAction SilentlyContinue)
        $aitStaticX64 = @($aitStaticHits | Where-Object { $_.FullName -match '\\x64\\' }).Count
        $aitStaticX86 = @($aitStaticHits | Where-Object { $_.FullName -match '\\x86\\' }).Count
    }
    return [pscustomobject]@{
        vs_install = $vsInstall; msbuild = $msbuild; msbuild_host_arch = $msbuildHostArch
        toolset_count = $toolsets.Count; km_headers = $kmHeaders; km_libs = $kmLibs
        infverif_x64 = $infVerifX64; infverif_x86 = $infVerifX86
        apivalidator_x64 = $apiValidatorX64; apivalidator_x86 = $apiValidatorX86
        aitstatic_x64 = $aitStaticX64; aitstatic_x86 = $aitStaticX86
    }
}
function Copy-UscDriverKitTasks([string]$MSBuildPath) {
    $probe = Invoke-UscProcess -FilePath $MSBuildPath -Arguments @('-version','-nologo') -Timeout 60
    $version = (@($probe.output | Select-Object -Last 1) -join '') -as [version]
    if (-not $version) { return }
    foreach ($binDir in @(Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\build\*\bin" -Directory -ErrorAction SilentlyContinue)) {
        foreach ($src in @(Get-ChildItem $binDir.FullName -Filter 'Microsoft.DriverKit.Build.Tasks*.dll' -ErrorAction SilentlyContinue)) {
            if ($src.Name -notmatch '\.\d+\.0\.dll$' -or $src.Name -match "\.$($version.Major)\.0\.dll$") { continue }
            $dst = Join-Path $binDir.FullName ($src.Name -replace '\.\d+\.0\.dll$', ".$($version.Major).0.dll")
            if (-not (Test-Path $dst)) { Copy-Item $src.FullName $dst -ErrorAction SilentlyContinue }
        }
    }
}
function Get-UscDriverStoreEntries {
    $result = Invoke-UscProcess -FilePath 'pnputil.exe' -Arguments @('/enum-drivers') -Timeout 60
    $entries = @(); $current = $null
    foreach ($line in @($result.output)) {
        if ($line -match '^\s*Published Name:\s*(\S+)') {
            if ($current) { $entries += [pscustomobject]$current }
            $current = [ordered]@{ published_name = $Matches[1]; original_name = ''; raw = @() }
        }
        if ($current) {
            $current.raw += $line
            if ($line -match '^\s*Original Name:\s*(\S+)') { $current.original_name = $Matches[1] }
        }
    }
    if ($current) { $entries += [pscustomobject]$current }
    return [pscustomobject]@{ output = $result.output; entries = $entries }
}
function Get-UscEndpointSnapshot {
    Import-Module (Join-Path $SourceRoot 'tools\virtual-audio-driver\RvfVirtualAudioProvisioning.psm1') -Force -ErrorAction Stop
    Initialize-RvfMmDeviceProbeType
    return @([RvfMmDeviceProbe]::EnumerateActive())
}

function Get-UscEndpointContract {
    $deviceDescription = 'Virtual Audio Device (WDM) - Tablet Sample'
    return [pscustomobject][ordered]@{
        device_description = $deviceDescription
        hardware_id = 'ROOT\sysvad_ComponentizedAudioSample'
        render_direction = 'render'
        wave_interface_refstring = 'WaveSpeaker'
        topology_interface_refstring = 'TopologySpeaker'
        topology_pairing_source = 'ENDPOINT_MINIPAIR SpeakerMiniports'
        mmdevice_topology_backlink_required = $false
        wave_inf_friendly_name = 'SYSVAD Wave Speaker'
        topology_inf_friendly_name = 'SYSVAD Topology Speaker'
        mmdevice_render_name = "Speakers ($deviceDescription)"
        jack_subtype_name = 'KSNODETYPE_SPEAKER'
        jack_subtype_guid = '{DFF21CE1-F70F-11D0-B917-00A0C9223196}'
        topology_channel_config = 'KSAUDIO_SPEAKER_STEREO'
        topology_port_connection = 'ePortConnIntegratedDevice'
    }
}
function ConvertTo-UscText($Value) {
    if ($null -eq $Value) { return $null }
    if ($Value -is [array]) { return (@($Value) -join ';') }
    return [string]$Value
}
function Get-UscRegistryPropertyValue([object]$Properties, [string]$Guid, [int]$PropertyId) {
    if (-not $Properties) { return $null }
    $wanted = "{$Guid},$PropertyId"
    foreach ($property in $Properties.PSObject.Properties) {
        if ($property.Name -ieq $wanted) { return ConvertTo-UscText $property.Value }
    }
    return $null
}
function Get-UscEndpointRegistryEvidence([object]$Endpoint) {
    $result = [pscustomobject][ordered]@{
        jack_sub_type = $null
        device_desc = $null
        parent_device_reference = $null
        wave_interface_reference = $null
        topology_interface_reference = $null
        registry_error = $null
    }
    if (-not $Endpoint.Id) { $result.registry_error = 'endpoint id absent'; return $result }
    if ($Endpoint.Id -notmatch '^\{0\.0\.[01]\.00000000\}\.(\{[0-9a-fA-F-]{36}\})$') {
        $result.registry_error = "unexpected endpoint id shape: $($Endpoint.Id)"
        return $result
    }
    $guidKey = $Matches[1]
    $flowKey = if ($Endpoint.FlowName -eq 'render') { 'Render' } elseif ($Endpoint.FlowName -eq 'capture') { 'Capture' } else { $null }
    if (-not $flowKey) { $result.registry_error = "unexpected flow: $($Endpoint.FlowName)"; return $result }
    $path = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$flowKey\$guidKey\Properties"
    try {
        if (-not (Test-Path -LiteralPath $path)) { $result.registry_error = "registry properties absent: $path"; return $result }
        $properties = Get-ItemProperty -LiteralPath $path -ErrorAction Stop
        $result.jack_sub_type = Get-UscRegistryPropertyValue $properties '1da5d803-d492-4edd-8c23-e0c0ffee7f0e' 8
        $result.device_desc = Get-UscRegistryPropertyValue $properties 'a45c254e-df1c-4efd-8020-67d146a850e0' 2
        $result.parent_device_reference = Get-UscRegistryPropertyValue $properties 'b3f8fa53-0004-438e-9003-51a46e139bfc' 2
        $result.topology_interface_reference = Get-UscRegistryPropertyValue $properties 'b3f8fa53-0004-438e-9003-51a46e139bfc' 11
        $result.wave_interface_reference = Get-UscRegistryPropertyValue $properties '233164c8-1b2c-4c7d-bc68-b671687a2567' 1
    } catch {
        $result.registry_error = $_.Exception.Message
    }
    return $result
}
function Test-UscEndpointContractMatch([object]$Endpoint, [object]$Contract, [string]$ExpectedInstanceId) {
    $expectedParentReference = '{1}.' + $ExpectedInstanceId
    $deviceSuffix = ' (' + $Contract.device_description + ')'
    $checks = [ordered]@{
        flow = ($Endpoint.FlowName -eq $Contract.render_direction)
        device_identity = ($Endpoint.Name -and $Endpoint.Name.EndsWith($deviceSuffix, [StringComparison]::OrdinalIgnoreCase))
        jack_subtype = ($Endpoint.jack_sub_type -ieq $Contract.jack_subtype_guid)
        wave_interface_reference = ($Endpoint.wave_interface_reference -and ($Endpoint.wave_interface_reference -imatch ('[\\/]' + [regex]::Escape($Contract.wave_interface_refstring) + '$')))
        parent_instance = ($Endpoint.parent_device_reference -and ($Endpoint.parent_device_reference -ieq $expectedParentReference))
    }
    $failed = @($checks.GetEnumerator() | Where-Object { -not $_.Value } | ForEach-Object Name)
    return [pscustomobject][ordered]@{
        name = $Endpoint.Name; id = $Endpoint.Id; state = $Endpoint.State; flow = $Endpoint.FlowName
        jack_sub_type = $Endpoint.jack_sub_type
        parent_device_reference = $Endpoint.parent_device_reference
        wave_interface_reference = $Endpoint.wave_interface_reference
        topology_interface_reference = $Endpoint.topology_interface_reference
        registry_error = $Endpoint.registry_error
        checks = [pscustomobject]$checks
        failed_checks = $failed
        contract_match = ($failed.Count -eq 0)
    }
}
function Select-UscSpeakerEndpoint([object[]]$Endpoints, [string]$ExpectedInstanceId) {
    $contract = Get-UscEndpointContract
    $evaluations = @()
    foreach ($endpoint in @($Endpoints)) {
        if ($endpoint.FlowName -ne 'render') { continue }
        $evaluations += Test-UscEndpointContractMatch -Endpoint $endpoint -Contract $contract -ExpectedInstanceId $ExpectedInstanceId
    }
    $matches = @($evaluations | Where-Object contract_match)
    $suffix = ' (' + $contract.device_description + ')'
    $upstreamRender = @($Endpoints | Where-Object { $_.FlowName -eq 'render' -and $_.Name -and $_.Name.EndsWith($suffix, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { [pscustomobject]@{ name = $_.Name; id = $_.Id; state = $_.State } })
    $reasonCounts = [ordered]@{}
    foreach ($evaluation in @($evaluations | Where-Object { -not $_.contract_match })) {
        foreach ($failedCheck in @($evaluation.failed_checks)) {
            if (-not $reasonCounts.Contains($failedCheck)) { $reasonCounts[$failedCheck] = 0 }
            $reasonCounts[$failedCheck]++
        }
    }
    $status = if ($matches.Count -eq 1) { 'ok' } elseif ($matches.Count -eq 0) { 'absent' } else { 'ambiguous' }
    return [pscustomobject][ordered]@{
        status = $status
        endpoint = $(if ($matches.Count -eq 1) { $matches[0] } else { $null })
        matches = $matches
        evaluations = $evaluations
        upstream_render = $upstreamRender
        rejected_reason_counts = [pscustomobject]$reasonCounts
        contract = $contract
    }
}
function Read-UscTextFile([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -ge 2 -and $bytes[0] -eq 0xff -and $bytes[1] -eq 0xfe) {
        return [Text.Encoding]::Unicode.GetString($bytes)
    }
    $probeLen = [Math]::Min(200, $bytes.Length - 1)
    $oddNulls = 0
    for ($i = 1; $i -lt $probeLen; $i += 2) { if ($bytes[$i] -eq 0) { $oddNulls++ } }
    if ($probeLen -gt 20 -and $oddNulls -gt ($probeLen / 4)) {
        return [Text.Encoding]::Unicode.GetString($bytes)
    }
    return [Text.Encoding]::UTF8.GetString($bytes)
}
function Test-UscEndpointContractSource([string]$UpstreamRoot, [string]$GeneratedInfPath) {
    $requirements = @(
        [pscustomobject]@{ id = 'inf-render-interface'; path = $GeneratedInfPath; needle = 'AddInterface=%KSCATEGORY_RENDER%, %KSNAME_WaveSpeaker%, SYSVAD.I.WaveSpeaker' },
        [pscustomobject]@{ id = 'inf-topology-interface'; path = $GeneratedInfPath; needle = 'AddInterface=%KSCATEGORY_TOPOLOGY%, %KSNAME_TopologySpeaker%, SYSVAD.I.TopologySpeaker' },
        [pscustomobject]@{ id = 'inf-wave-refstring'; path = $GeneratedInfPath; needle = 'KSNAME_WaveSpeaker="WaveSpeaker"' },
        [pscustomobject]@{ id = 'inf-topology-refstring'; path = $GeneratedInfPath; needle = 'KSNAME_TopologySpeaker="TopologySpeaker"' },
        [pscustomobject]@{ id = 'inf-wave-friendly-name'; path = $GeneratedInfPath; needle = 'SYSVAD.WaveSpeaker.szPname="SYSVAD Wave Speaker"' },
        [pscustomobject]@{ id = 'inf-device-description'; path = $GeneratedInfPath; needle = 'SYSVAD_SA.DeviceDesc="Virtual Audio Device (WDM) - Tablet Sample"' },
        [pscustomobject]@{ id = 'source-speaker-miniport-wave'; path = (Join-Path $UpstreamRoot 'audio\sysvad\TabletAudioSample\minipairs.h'); needle = 'L"WaveSpeaker"' },
        [pscustomobject]@{ id = 'source-speaker-miniport-topology'; path = (Join-Path $UpstreamRoot 'audio\sysvad\TabletAudioSample\minipairs.h'); needle = 'L"TopologySpeaker"' },
        [pscustomobject]@{ id = 'source-speaker-render-list'; path = (Join-Path $UpstreamRoot 'audio\sysvad\TabletAudioSample\minipairs.h'); needle = '&SpeakerMiniports' },
        [pscustomobject]@{ id = 'source-speaker-minipair-pairing'; path = (Join-Path $UpstreamRoot 'audio\sysvad\TabletAudioSample\minipairs.h'); regex = '(?ms)PHYSICALCONNECTIONTABLE\s+SpeakerTopologyPhysicalConnections\[\]\s*=\s*\{.*?CONNECTIONTYPE_WAVE_OUTPUT.*?\};.*?ENDPOINT_MINIPAIR\s+SpeakerMiniports\s*=\s*\{.*?L"TopologySpeaker".*?L"WaveSpeaker".*?SpeakerTopologyPhysicalConnections.*?\};' },
        [pscustomobject]@{ id = 'source-speaker-jack-category'; path = (Join-Path $UpstreamRoot 'audio\sysvad\EndpointsCommon\speakertoptable.h'); needle = '&KSNODETYPE_SPEAKER' },
        [pscustomobject]@{ id = 'source-speaker-jack-config'; path = (Join-Path $UpstreamRoot 'audio\sysvad\EndpointsCommon\speakertoptable.h'); needle = 'KSAUDIO_SPEAKER_STEREO' },
        [pscustomobject]@{ id = 'source-speaker-port-connection'; path = (Join-Path $UpstreamRoot 'audio\sysvad\EndpointsCommon\speakertoptable.h'); needle = 'ePortConnIntegratedDevice' }
    )
    $textCache = @{}
    $checks = @(); $missing = @()
    foreach ($requirement in $requirements) {
        $found = $false; $readError = $null
        try {
            if (-not $textCache.ContainsKey($requirement.path)) {
                $textCache[$requirement.path] = if (Test-Path -LiteralPath $requirement.path) { Read-UscTextFile $requirement.path } else { $null }
            }
            $text = $textCache[$requirement.path]
            if ($null -eq $text) {
                $found = $false
            } elseif ($requirement.PSObject.Properties['regex']) {
                $found = [regex]::IsMatch($text, $requirement.regex)
            } else {
                $found = $text.Contains($requirement.needle)
            }
        } catch { $readError = $_.Exception.Message }
        $checks += [pscustomobject]@{ id = $requirement.id; path = $requirement.path; needle = $(if ($requirement.PSObject.Properties['regex']) { $requirement.regex } else { $requirement.needle }); found = $found; error = $readError }
        if (-not $found) { $missing += $requirement.id }
    }
    return [pscustomobject]@{ pass = ($missing.Count -eq 0); missing = $missing; checks = $checks }
}
function Invoke-UscEndpointSelectionSelfTest {
    $instanceId = 'ROOT\MEDIA\0000'
    $valid = [pscustomobject]@{
        FlowName = 'render'; Name = 'Speakers (Virtual Audio Device (WDM) - Tablet Sample)'; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000001}'; State = 1
        jack_sub_type = '{DFF21CE1-F70F-11D0-B917-00A0C9223196}'
        parent_device_reference = '{1}.ROOT\MEDIA\0000'
        wave_interface_reference = '{2}.\\?\ROOT#MEDIA#0000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\WaveSpeaker'
        topology_interface_reference = '{2}.\\?\ROOT#MEDIA#0000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\TopologySpeaker'
        registry_error = $null
    }
    $artifactSpeaker = [pscustomobject]@{
        FlowName = $valid.FlowName; Name = $valid.Name; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000003}'; State = $valid.State
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $null; registry_error = $null
    }
    $artifactHeadphone = [pscustomobject]@{
        FlowName = 'render'; Name = 'Headphones (Virtual Audio Device (WDM) - Tablet Sample)'; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000004}'; State = 1
        jack_sub_type = '{DFF21CE2-F70F-11D0-B917-00A0C9223196}'; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = ($valid.wave_interface_reference -replace 'WaveSpeaker$', 'wavespeakerheadphone'); topology_interface_reference = $null; registry_error = $null
    }
    $artifactSpdif = [pscustomobject]@{
        FlowName = 'render'; Name = 'SPDIF Interface (Virtual Audio Device (WDM) - Tablet Sample)'; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000005}'; State = 1
        jack_sub_type = '{DFF21FE5-F70F-11D0-B917-00A0C9223196}'; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = ($valid.wave_interface_reference -replace 'WaveSpeaker$', 'wavespdif'); topology_interface_reference = $null; registry_error = $null
    }
    $artifactHdmi = [pscustomobject]@{
        FlowName = 'render'; Name = 'SinkDescription Sample (Virtual Audio Device (WDM) - Tablet Sample)'; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000006}'; State = 1
        jack_sub_type = '{D1B9CC2A-F519-417F-91C9-55FA65481001}'; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = ($valid.wave_interface_reference -replace 'WaveSpeaker$', 'wavehdmi')
        topology_interface_reference = ($valid.topology_interface_reference -replace 'TopologySpeaker$', 'topologyhdmi'); registry_error = $null
    }
    $oldName = [pscustomobject]@{
        FlowName = 'render'; Name = 'SYSVAD Wave Speaker'; Id = $valid.Id; State = 1
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $valid.topology_interface_reference; registry_error = $null
    }
    $headphone = [pscustomobject]@{
        FlowName = 'render'; Name = $valid.Name; Id = $valid.Id; State = 1
        jack_sub_type = '{DFF21CE2-F70F-11D0-B917-00A0C9223196}'; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = '{2}.\\?\ROOT#MEDIA#0000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\WaveSpeakerHeadphone'
        topology_interface_reference = $null
        registry_error = $null
    }
    $captureShape = [pscustomobject]@{
        FlowName = 'capture'; Name = $valid.Name; Id = $valid.Id; State = 1
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $null; registry_error = $null
    }
    $wrongParent = [pscustomobject]@{
        FlowName = 'render'; Name = $valid.Name; Id = $valid.Id; State = 1
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = '{1}.ROOT\MEDIA\9999'
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $valid.topology_interface_reference; registry_error = $null
    }
    $localizedPrefix = [pscustomobject]@{
        FlowName = 'render'; Name = 'Lautsprecher (Virtual Audio Device (WDM) - Tablet Sample)'; Id = $valid.Id; State = 1
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $valid.topology_interface_reference; registry_error = $null
    }
    $valid2 = [pscustomobject]@{
        FlowName = 'render'; Name = $valid.Name; Id = '{0.0.0.00000000}.{00000000-0000-0000-0000-000000000002}'; State = 1
        jack_sub_type = $valid.jack_sub_type; parent_device_reference = $valid.parent_device_reference
        wave_interface_reference = $valid.wave_interface_reference; topology_interface_reference = $valid.topology_interface_reference; registry_error = $null
    }
    $cases = @(
        [pscustomobject]@{ name = 'valid_unique'; expected = 'ok'; endpoints = @($valid) },
        [pscustomobject]@{ name = 'artifact_shape_null_topology_ok'; expected = 'ok'; endpoints = @($artifactSpeaker) },
        [pscustomobject]@{ name = 'artifact_render_set_unique_ok'; expected = 'ok'; endpoints = @($artifactSpeaker,$artifactHeadphone,$artifactSpdif,$artifactHdmi) },
        [pscustomobject]@{ name = 'localized_prefix_ok'; expected = 'ok'; endpoints = @($localizedPrefix) },
        [pscustomobject]@{ name = 'old_wave_friendly_name_absent'; expected = 'absent'; endpoints = @($oldName) },
        [pscustomobject]@{ name = 'wrong_headphone_identity_absent'; expected = 'absent'; endpoints = @($headphone) },
        [pscustomobject]@{ name = 'capture_direction_absent'; expected = 'absent'; endpoints = @($captureShape) },
        [pscustomobject]@{ name = 'wrong_parent_absent'; expected = 'absent'; endpoints = @($wrongParent) },
        [pscustomobject]@{ name = 'duplicate_ambiguous'; expected = 'ambiguous'; endpoints = @($valid, $valid2) }
    )
    $failed = @()
    foreach ($case in $cases) {
        $selection = Select-UscSpeakerEndpoint -Endpoints $case.endpoints -ExpectedInstanceId $instanceId
        $pass = ($selection.status -eq $case.expected)
        Write-Host "selftest_$($case.name)=$($selection.status) expected=$($case.expected) result=$(if ($pass) {'pass'} else {'fail'})"
        if (-not $pass) { $failed += $case.name }
    }
    if ($failed.Count) { Write-Host "endpoint_selection_selftest=fail failed=$($failed -join ',')"; return 1 }
    Write-Host 'endpoint_selection_selftest=pass'
    return 0
}

function Add-UscArtifactManifest([object]$State) {
    $files = @(Get-ChildItem -LiteralPath $EvidenceDir -Recurse -File -ErrorAction SilentlyContinue | Sort-Object FullName)
    $State.artifacts = @($files | ForEach-Object { [pscustomobject]@{ path = $_.FullName; sha256 = Get-UscHash $_.FullName; bytes = $_.Length } })
}
function Invoke-UscCleanup([object]$State) {
    Start-UscStage 'cleanup'
    $problems = @()
    if ($State.os_state.instance_id) {
        $remove = Invoke-UscProcess -FilePath (Get-Command pwsh -ErrorAction SilentlyContinue).Source -Arguments @('-NoProfile','-NonInteractive','-File',(Join-Path $SourceRoot 'tools\testsigned-driver\TestDevice.ps1'),'-Action','remove','-InstanceId',$State.os_state.instance_id) -Timeout 120 -WorkingDirectory $SourceRoot
        Write-UscOutput $remove '  '
        if ($remove.exit_code -ne 0) { $problems += "devnode_remove_exit=$($remove.exit_code)" }
    }
    if ($State.os_state.inf_published) {
        $delete = Invoke-UscProcess -FilePath 'pnputil.exe' -Arguments @('/delete-driver', $State.os_state.inf_published, '/uninstall', '/force') -Timeout 180
        Write-UscOutput $delete '  '
        if ($delete.exit_code -ne 0) { $problems += "driver_delete_exit=$($delete.exit_code)" }
    }
    if ($State.os_state.cert_thumbprint) {
        foreach ($store in 'Root','TrustedPublisher','My') {
            $path = "Cert:\LocalMachine\$store\$($State.os_state.cert_thumbprint)"
            try { if (Test-Path $path) { Remove-Item -LiteralPath $path -Force -ErrorAction Stop } } catch { $problems += "cert_${store}_remove_error" }
        }
    }
    if ($State.os_state.instance_id -or $State.os_state.inf_published -or $State.os_state.cert_thumbprint) {
        foreach ($service in 'AudioEndpointBuilder','Audiosrv') {
            try { Restart-Service $service -Force -ErrorAction Stop } catch { $problems += "svc_${service}_restart_error" }
        }
    }
    $State.cleanup = [pscustomobject]@{ attempted = $true; problems = $problems }
    Add-UscStage -State $State -Stage 'cleanup' -Status ($(if ($problems.Count) {'error'} else {'ok'})) -Detail ($(if ($problems.Count) {$problems -join ','} else {'OS mutations removed best-effort'}))
    Stop-UscStage
}

if ($SelfTest) {
    exit (Invoke-UscEndpointSelectionSelfTest)
}

New-Item -ItemType Directory -Force -Path $WorkspaceRoot, $EvidenceDir | Out-Null
$script:LogPath = Join-Path $EvidenceDir 'upstream-sysvad-comparison.log'
New-Item -ItemType File -Force -Path $script:LogPath | Out-Null
$state = [pscustomobject][ordered]@{
    schema = 'upstream-sysvad-comparison/v1'; operation = 'compare'; status = 'not_run'; detail = 'UNSET'; exit_code = 1
    started_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'); recorded_utc = $null
    inputs = [pscustomobject]@{ source_root = $SourceRoot; expected_source_rev = $ExpectedSourceRev; upstream_repo_url = $UpstreamRepoUrl; upstream_commit = $UpstreamCommit; arch = $Arch; configuration = $Configuration; timeout_seconds = $TimeoutSeconds }
    upstream = [pscustomobject]@{ checkout_rev = $null; wil_submodule_rev = $null; license_sha256 = $null; sparse_paths = @('audio/sysvad','wil'); prebuilt_binary_used = $false }
    runner = [pscustomobject]@{}
    toolchain = [pscustomobject]@{}
    package = [pscustomobject]@{ solution_path = $null; generated_inf = $null; package_dir = $null; staged_package_dir = $null; sys_sha256 = $null; inf_sha256 = $null; cat_sha256 = $null; cert_thumbprint = $null; file_hashes = @() }
    endpoint = [pscustomobject]@{ contract = Get-UscEndpointContract; expected_render_name = (Get-UscEndpointContract).mmdevice_render_name; selection_status = 'not_run'; selection_detail = ''; matched = $false; matched_name = $null; matched_id = $null; render = @(); sysvad_render = @(); candidates = @(); contract_evidence = $null }
    native = [pscustomobject]@{ status = 'not_run'; detail = 'upstream endpoint selection did not complete'; endpoint_id = $null }
    comparison = [pscustomobject]@{ schema = 'rf1118-upstream-sysvad-comparison/v1'; status = 'NotRun'; bounded_cases = @('r01-control','r03-post8_47ms','r08-cpal-raw'); case_mapping_note = 'task label R08-idle-recovery は既存 bounded case family には存在しないため、追加観測を作らず既存 R08 CPAL raw case r08-cpal-raw に conservative mapping した'; cases = @(); rvf_comparison = 'NotRun: this primitive observes upstream leg only; RVF artifacts are compared by evidence/document layer' }
    os_state = [pscustomobject]@{ instance_id = $null; inf_published = $null; cert_thumbprint = $null }
    stages = @(); artifacts = @(); cleanup = $null
}

$mutated = $false; $terminalStatus = 'error'; $terminalDetail = 'UNSET'
try {
    Start-UscStage 'environment'
    $os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $bcd = Invoke-UscProcess -FilePath 'bcdedit.exe' -Arguments @('/enum') -Timeout 20
    $state.runner = [pscustomobject]@{ os_caption = $os.Caption; os_build = $os.BuildNumber; arch = $env:PROCESSOR_ARCHITECTURE; github_actions = $env:GITHUB_ACTIONS; runner_environment = $env:RUNNER_ENVIRONMENT; admin = $admin; testsigning = [bool](@($bcd.output | Where-Object { $_ -match 'testsigning\s+Yes' }).Count) }
    Write-UscLog "os=$($os.Caption) build=$($os.BuildNumber) arch=$($env:PROCESSOR_ARCHITECTURE) admin=$admin testsigning=$($state.runner.testsigning)"
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or -not $admin -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or "$($os.Caption)" -notmatch 'Windows Server 2025') {
        Add-UscStage -State $state -Stage 'environment' -Status 'blocked' -Detail 'UNSUPPORTED_ENVIRONMENT: ephemeral github-hosted Windows Server 2025 x64 admin runner required'
        $terminalStatus = 'blocked'; $terminalDetail = 'UNSUPPORTED_ENVIRONMENT'; throw 'USC_STAGE_STOP'
    }
    Add-UscStage -State $state -Stage 'environment' -Status 'ok' -Detail "build=$($os.BuildNumber); testsigning=$($state.runner.testsigning)"
    Stop-UscStage

    Start-UscStage 'source-acquire'
    $ruviformRev = Invoke-UscProcess -FilePath 'git.exe' -Arguments @('-C',$SourceRoot,'rev-parse','HEAD') -Timeout 30
    $ruviformHead = (@($ruviformRev.output) | Select-Object -First 1)
    Write-UscLog "  ruviform head=$ruviformHead expected=$ExpectedSourceRev"
    if ($ruviformRev.exit_code -ne 0 -or $ruviformHead -ne $ExpectedSourceRev) {
        Add-UscStage -State $state -Stage 'source-acquire' -Status 'error' -Detail "RUVIFORM_SOURCE_REV_MISMATCH expected=$ExpectedSourceRev actual=$ruviformHead"
        $terminalStatus = 'error'; $terminalDetail = 'RUVIFORM_SOURCE_REV_MISMATCH'; throw 'USC_STAGE_STOP'
    }
    $upstreamRoot = Join-Path $WorkspaceRoot 'windows-driver-samples'
    if (Test-Path -LiteralPath $upstreamRoot) { Remove-Item -LiteralPath $upstreamRoot -Recurse -Force }
    $gitSteps = @(
        @('clone','--filter=blob:none','--no-checkout', $UpstreamRepoUrl, $upstreamRoot),
        @('-C', $upstreamRoot, 'sparse-checkout','init','--cone'),
        @('-C', $upstreamRoot, 'sparse-checkout','set','audio/sysvad','wil'),
        @('-C', $upstreamRoot, 'fetch','--depth','1','origin', $UpstreamCommit),
        @('-C', $upstreamRoot, 'checkout','--detach', $UpstreamCommit),
        @('-C', $upstreamRoot, 'submodule','update','--init','--depth','1','wil')
    )
    $gitFailed = $false
    foreach ($args in $gitSteps) {
        $r = Invoke-UscProcess -FilePath 'git.exe' -Arguments $args -Timeout ([Math]::Min(900,$TimeoutSeconds)) -WorkingDirectory $WorkspaceRoot
        Write-UscOutput $r '  git: '
        Write-UscLog "  git exit=$($r.exit_code) args=$($args -join ' ')"
        if ($r.exit_code -ne 0) { $gitFailed = $true; break }
    }
    $rev = Invoke-UscProcess -FilePath 'git.exe' -Arguments @('-C',$upstreamRoot,'rev-parse','HEAD') -Timeout 30
    $state.upstream.checkout_rev = (@($rev.output) | Select-Object -First 1)
    $sub = Invoke-UscProcess -FilePath 'git.exe' -Arguments @('-C',$upstreamRoot,'submodule','status','--','wil') -Timeout 30
    $subLine = (@($sub.output) | Select-Object -First 1) -join ''
    if ($subLine -match '([0-9a-f]{40})') { $state.upstream.wil_submodule_rev = $Matches[1] }
    $license = Join-Path $upstreamRoot 'LICENSE'
    $state.upstream.license_sha256 = Get-UscHash $license
    if ($gitFailed -or $state.upstream.checkout_rev -ne $UpstreamCommit) {
        Add-UscStage -State $state -Stage 'source-acquire' -Status 'error' -Detail "UPSTREAM_SOURCE_ACQUIRE_FAILED rev=$($state.upstream.checkout_rev)"
        $terminalStatus = 'error'; $terminalDetail = 'UPSTREAM_SOURCE_ACQUIRE_FAILED'; throw 'USC_STAGE_STOP'
    }
    Add-UscStage -State $state -Stage 'source-acquire' -Status 'ok' -Detail "rev=$UpstreamCommit; wil=$($state.upstream.wil_submodule_rev); license_sha256=$($state.upstream.license_sha256)"
    Stop-UscStage

    Start-UscStage 'wdk'
    $surface = Get-UscBuildSurface -Arch $Arch
    $wdkInstallNeeded = (-not $surface.msbuild -or -not $surface.toolset_count -or -not $surface.km_headers -or -not $surface.infverif_x64 -or -not $surface.apivalidator_x64 -or -not $surface.aitstatic_x64)
    if ($wdkInstallNeeded -and $AllowWdkInstall) {
        $winget = Get-Command winget -ErrorAction SilentlyContinue
        if ($winget) {
            $install = Invoke-UscProcess -FilePath $winget.Source -Arguments @('install','--id','Microsoft.WindowsWDK.10.0.26100','--exact','--accept-source-agreements','--accept-package-agreements','--disable-interactivity') -Timeout 1800
            Write-UscOutput $install '  winget: '
        }
        $surface = Get-UscBuildSurface -Arch $Arch
    }
    if ($surface.msbuild) { Copy-UscDriverKitTasks -MSBuildPath $surface.msbuild }
    $state.toolchain = $surface
    $missing = @()
    if (-not $surface.msbuild) { $missing += 'msbuild=absent' }
    elseif ($surface.msbuild_host_arch -ne 'amd64') { $missing += "msbuild_host_arch=$($surface.msbuild_host_arch)" }
    if (-not $surface.toolset_count) { $missing += 'kernel_toolset=absent' }
    if (-not $surface.km_headers) { $missing += 'km_headers=absent' }
    if (-not $surface.infverif_x64) { $missing += 'infverif_x64=absent' }
    if (-not $surface.apivalidator_x64) { $missing += 'apivalidator_x64=absent' }
    if (-not $surface.aitstatic_x64) { $missing += 'aitstatic_x64=absent' }
    if ($missing.Count) {
        Add-UscStage -State $state -Stage 'wdk' -Status 'absent' -Detail "WDK_TOOLCHAIN_INCOMPLETE $($missing -join ','); msbuild=$($surface.msbuild); toolsets=$($surface.toolset_count); kmHeaders=$($surface.km_headers)"
        $terminalStatus = 'blocked'; $terminalDetail = 'WDK_TOOLCHAIN_INCOMPLETE'; throw 'USC_STAGE_STOP'
    }
    Add-UscStage -State $state -Stage 'wdk' -Status 'ok' -Detail "msbuild=$($surface.msbuild); msbuildHostArch=$($surface.msbuild_host_arch); toolsets=$($surface.toolset_count); kmHeaders=$($surface.km_headers); kmLibs=$($surface.km_libs); infverifX64=$($surface.infverif_x64); apiValidatorX64=$($surface.apivalidator_x64); aitstaticX64=$($surface.aitstatic_x64)"
    Stop-UscStage

    Start-UscStage 'driver-build'
    $solution = Join-Path $upstreamRoot 'audio\sysvad\sysvad.sln'
    $state.package.solution_path = $solution
    $build = Invoke-UscProcess -FilePath $surface.msbuild -Arguments @($solution,"/p:Configuration=$Configuration","/p:Platform=$Arch",'/v:m','/nologo') -Timeout ([Math]::Min(2400,$TimeoutSeconds)) -WorkingDirectory (Join-Path $upstreamRoot 'audio\sysvad')
    Write-UscOutput $build '  '
    Write-UscLog "  msbuild exit=$($build.exit_code) timed_out=$($build.timed_out)"
    $generatedInfs = @(Get-ChildItem -LiteralPath (Join-Path $upstreamRoot 'audio\sysvad') -Recurse -Filter 'ComponentizedAudioSample.inf' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending)
    if ($build.exit_code -ne 0 -or -not $generatedInfs.Count) {
        Add-UscStage -State $state -Stage 'driver-build' -Status 'error' -Detail "UPSTREAM_DRIVER_BUILD_FAILED msbuild_exit=$($build.exit_code) generated_inf=$($generatedInfs.Count)" -ExitCode $build.exit_code
        $terminalStatus = 'error'; $terminalDetail = 'UPSTREAM_DRIVER_BUILD_FAILED'; throw 'USC_STAGE_STOP'
    }
    $generatedInf = $null
    $candidateDetails = @()
    foreach ($candidate in $generatedInfs) {
        $candidateDir = $candidate.Directory.FullName
        $missing = @(@('tabletaudiosample.sys','keywordDetectorContosoAdapter.dll','sysvad.cat') | Where-Object { -not (Test-Path -LiteralPath (Join-Path $candidateDir $_)) })
        $candidateDetails += "$candidateDir missing=$($missing -join ',')"
        if (-not $missing.Count) { $generatedInf = $candidate; break }
    }
    foreach ($candidateDetail in $candidateDetails) { Write-UscLog "  package candidate: $candidateDetail" }
    if (-not $generatedInf) {
        Add-UscStage -State $state -Stage 'driver-build' -Status 'error' -Detail "UPSTREAM_PACKAGE_INCOMPLETE candidates=$($generatedInfs.Count)"
        $terminalStatus = 'error'; $terminalDetail = 'UPSTREAM_PACKAGE_INCOMPLETE'; throw 'USC_STAGE_STOP'
    }
    $state.package.generated_inf = $generatedInf.FullName
    $outDir = $generatedInf.Directory.FullName
    $state.package.package_dir = $outDir
    Add-UscStage -State $state -Stage 'driver-build' -Status 'ok' -Detail "outDir=$outDir" -ExitCode $build.exit_code
    Stop-UscStage

    Start-UscStage 'package-stage'
    $pkgDir = Join-Path $WorkspaceRoot 'upstream-sysvad-pkg'
    New-Item -ItemType Directory -Force -Path $pkgDir | Out-Null
    foreach ($f in @(Get-ChildItem -LiteralPath $outDir -File -ErrorAction SilentlyContinue | Where-Object { $_.Extension -in '.inf','.sys','.cat','.dll' })) { Copy-Item -LiteralPath $f.FullName -Destination $pkgDir -Force }
    $infPath = Join-Path $pkgDir 'ComponentizedAudioSample.inf'
    $sysPath = Join-Path $pkgDir 'tabletaudiosample.sys'
    $catPath = Join-Path $pkgDir 'sysvad.cat'
    $dllPath = Join-Path $pkgDir 'keywordDetectorContosoAdapter.dll'
    $state.package.staged_package_dir = $pkgDir
    $state.package.inf_sha256 = Get-UscHash $infPath
    $state.package.sys_sha256 = Get-UscHash $sysPath
    $state.package.cat_sha256 = Get-UscHash $catPath
    foreach ($path in @($infPath,$sysPath,$catPath,$dllPath)) {
        if (-not (Test-Path -LiteralPath $path)) {
            Add-UscStage -State $state -Stage 'package-stage' -Status 'error' -Detail "PACKAGE_STAGE_MISSING $path"
            $terminalStatus = 'error'; $terminalDetail = 'PACKAGE_STAGE_MISSING'; throw 'USC_STAGE_STOP'
        }
    }
    $state.package.file_hashes = @(@($infPath,$sysPath,$catPath,$dllPath) | ForEach-Object { [pscustomobject]@{ path = $_; sha256 = Get-UscHash $_ } })
    Add-UscStage -State $state -Stage 'package-stage' -Status 'ok' -Detail "inf_sha256=$($state.package.inf_sha256); sys_sha256=$($state.package.sys_sha256); cat_sha256=$($state.package.cat_sha256)"
    Stop-UscStage

    Start-UscStage 'endpoint-contract'
    $contractEvidence = Test-UscEndpointContractSource -UpstreamRoot $upstreamRoot -GeneratedInfPath $infPath
    $state.endpoint.contract_evidence = $contractEvidence
    if (-not $contractEvidence.pass) {
        Add-UscStage -State $state -Stage 'endpoint-contract' -Status 'error' -Detail "UPSTREAM_ENDPOINT_CONTRACT_UNPROVEN missing=$($contractEvidence.missing -join ',')"
        $terminalStatus = 'error'; $terminalDetail = 'UPSTREAM_ENDPOINT_CONTRACT_UNPROVEN'; throw 'USC_STAGE_STOP'
    }
    Add-UscStage -State $state -Stage 'endpoint-contract' -Status 'ok' -Detail "WaveSpeaker/TopologySpeaker minipair contract proven from generated INF and pinned source; wave_friendly_name=$($state.endpoint.contract.wave_inf_friendly_name) is not the MMDevice endpoint name; MMDevice topology backlink is not required"
    Stop-UscStage

    Start-UscStage 'cert-sign'
    try {
        $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Upstream SysVAD Comparison (rf1118)' -CertStoreLocation 'Cert:\LocalMachine\My' -KeyLength 2048 -HashAlgorithm sha256 -KeyExportPolicy Exportable -NotAfter (Get-Date).AddDays(2) -ErrorAction Stop
        $cerPath = Join-Path $EvidenceDir 'upstream-sysvad-cert.cer'
        Export-Certificate -Cert $cert -FilePath $cerPath -ErrorAction Stop | Out-Null
        foreach ($store in 'Root','TrustedPublisher') { Import-Certificate -FilePath $cerPath -CertStoreLocation "Cert:\LocalMachine\$store" -ErrorAction Stop | Out-Null }
        $mutated = $true
        $state.os_state.cert_thumbprint = $cert.Thumbprint
        $state.package.cert_thumbprint = $cert.Thumbprint
    } catch {
        Add-UscStage -State $state -Stage 'cert-sign' -Status 'error' -Detail "CERT_CREATE_OR_INSTALL_FAILED $($_.Exception.Message)"
        $terminalStatus = 'error'; $terminalDetail = 'CERT_CREATE_OR_INSTALL_FAILED'; throw 'USC_STAGE_STOP'
    }
    $signtoolResolution = Find-UscTool 'signtool.exe'
    foreach ($candidate in @($signtoolResolution.candidates)) { Write-UscLog "  signtool candidate: machine=$($candidate.machine) path=$($candidate.path)" }
    $signtoolCandidate = $signtoolResolution.selected
    if (-not $signtoolCandidate) {
        $machineCounts = @($signtoolResolution.candidates | Group-Object machine | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Count)" })
        $candidateSummary = if ($machineCounts.Count) { $machineCounts -join ',' } else { 'none' }
        $reason = if (@($signtoolResolution.candidates).Count) { 'SIGNTOOL_HOST_COMPATIBLE_ABSENT' } else { 'SIGNTOOL_ABSENT' }
        Add-UscStage -State $state -Stage 'cert-sign' -Status 'absent' -Detail "$reason candidates=$candidateSummary"
        $terminalStatus = 'blocked'; $terminalDetail = $reason; throw 'USC_STAGE_STOP'
    }
    $signtool = $signtoolCandidate.path
    Write-UscLog "  signtool selected: machine=$($signtoolCandidate.machine) path=$signtool"
    $signSum = 0
    foreach ($target in @($sysPath,$dllPath,$catPath)) {
        $sign = Invoke-UscProcess -FilePath $signtool -Arguments @('sign','/fd','sha256','/sha1',$cert.Thumbprint,'/sm','/v',$target) -Timeout 300
        Write-UscOutput $sign '  '
        $signSum += $sign.exit_code
        $verify = Invoke-UscProcess -FilePath $signtool -Arguments @('verify','/pa','/v',$target) -Timeout 300
        Write-UscOutput $verify '  verify: '
        $signSum += $verify.exit_code
    }
    if ($signSum -ne 0) {
        Add-UscStage -State $state -Stage 'cert-sign' -Status 'error' -Detail "SIGN_OR_VERIFY_FAILED exit_sum=$signSum" -ExitCode $signSum
        $terminalStatus = 'error'; $terminalDetail = 'SIGN_OR_VERIFY_FAILED'; throw 'USC_STAGE_STOP'
    }
    Add-UscStage -State $state -Stage 'cert-sign' -Status 'ok' -Detail "thumbprint=$($cert.Thumbprint); targets=sys,dll,cat; signtool_machine=$($signtoolCandidate.machine); signtool=$signtool"
    Stop-UscStage

    Start-UscStage 'driver-install'
    $add = Invoke-UscProcess -FilePath 'pnputil.exe' -Arguments @('/add-driver',$infPath,'/install') -Timeout 600
    Write-UscOutput $add '  '
    $published = $null
    foreach ($line in @($add.output)) { if ($line -match 'Published Name\s*:\s*(oem\d+\.inf)') { $published = $Matches[1] } }
    if (-not $published) {
        $entries = Get-UscDriverStoreEntries
        foreach ($entry in @($entries.entries)) { if ($entry.original_name -ieq 'componentizedaudiosample.inf') { $published = $entry.published_name; break } }
    }
    if ($add.exit_code -ne 0 -or -not $published) {
        Add-UscStage -State $state -Stage 'driver-install' -Status 'error' -Detail "DRIVER_STORE_STAGE_FAILED exit=$($add.exit_code) published=$published" -ExitCode $add.exit_code
        $terminalStatus = 'error'; $terminalDetail = 'DRIVER_STORE_STAGE_FAILED'; throw 'USC_STAGE_STOP'
    }
    $mutated = $true
    $state.os_state.inf_published = $published
    $hwid = 'ROOT\sysvad_ComponentizedAudioSample'
    $dev = Invoke-UscProcess -FilePath (Get-Command pwsh).Source -Arguments @('-NoProfile','-NonInteractive','-File',(Join-Path $SourceRoot 'tools\testsigned-driver\TestDevice.ps1'),'-Action','create','-HardwareId',$hwid,'-ClassName','MEDIA','-ClassGuid','4d36e96c-e325-11ce-bfc1-08002be10318','-DeviceDescription','Virtual Audio Device (WDM) - Tablet Sample','-InfPath',$infPath) -Timeout 300 -WorkingDirectory $SourceRoot
    Write-UscOutput $dev '  '
    $instance = $null
    foreach ($line in @($dev.output)) { if ($line -match '^instance_id=(.+)$') { $instance = $Matches[1].Trim() } }
    if ($dev.exit_code -ne 0 -or -not $instance) {
        Add-UscStage -State $state -Stage 'driver-install' -Status 'error' -Detail "DEVNODE_CREATE_FAILED exit=$($dev.exit_code) instance=$instance" -ExitCode $dev.exit_code
        $terminalStatus = 'error'; $terminalDetail = 'DEVNODE_CREATE_FAILED'; throw 'USC_STAGE_STOP'
    }
    $mutated = $true
    $state.os_state.instance_id = $instance
    Add-UscStage -State $state -Stage 'driver-install' -Status 'ok' -Detail "published=$published; instance=$instance"
    Stop-UscStage

    Start-UscStage 'endpoint-readiness'
    foreach ($service in 'AudioEndpointBuilder','Audiosrv') { try { Restart-Service $service -Force -ErrorAction Stop } catch {} }
    $selection = $null; $endpointRows = @(); $allEndpoints = @()
    for ($i = 0; $i -lt 15; $i++) {
        try {
            $allEndpoints = @(Get-UscEndpointSnapshot)
            $endpointRows = @()
            foreach ($endpoint in @($allEndpoints)) {
                $registryEvidence = Get-UscEndpointRegistryEvidence $endpoint
                $endpointRows += [pscustomobject]@{
                    FlowName = $endpoint.FlowName; Name = $endpoint.Name; Id = $endpoint.Id; State = $endpoint.State
                    jack_sub_type = $registryEvidence.jack_sub_type
                    device_desc = $registryEvidence.device_desc
                    parent_device_reference = $registryEvidence.parent_device_reference
                    wave_interface_reference = $registryEvidence.wave_interface_reference
                    topology_interface_reference = $registryEvidence.topology_interface_reference
                    registry_error = $registryEvidence.registry_error
                }
            }
            $selection = Select-UscSpeakerEndpoint -Endpoints $endpointRows -ExpectedInstanceId $state.os_state.instance_id
            if ($selection.status -ne 'absent') { break }
        } catch { Write-UscLog "  endpoint enumeration error: $($_.Exception.Message)" }
        Start-Sleep -Seconds 2
    }
    if (-not $selection) { $selection = Select-UscSpeakerEndpoint -Endpoints @() -ExpectedInstanceId $state.os_state.instance_id }
    $state.endpoint.render = @($endpointRows | Where-Object FlowName -eq 'render' | ForEach-Object { [pscustomobject]@{ name = $_.Name; id = $_.Id; state = $_.State; jack_sub_type = $_.jack_sub_type; parent_device_reference = $_.parent_device_reference; wave_interface_reference = $_.wave_interface_reference; topology_interface_reference = $_.topology_interface_reference; registry_error = $_.registry_error } })
    $state.endpoint.sysvad_render = $selection.upstream_render
    $state.endpoint.candidates = $selection.evaluations
    $state.endpoint.selection_status = $selection.status
    $state.endpoint.matched = ($selection.status -eq 'ok')
    if ($selection.endpoint) {
        $state.endpoint.matched_name = $selection.endpoint.name
        $state.endpoint.matched_id = $selection.endpoint.id
    }
    foreach ($ep in $selection.upstream_render) { Write-UscLog "  upstream sysvad render: $($ep.name) state=$($ep.state) id=$($ep.id)" }
    foreach ($evaluation in $selection.evaluations) { Write-UscLog "  endpoint candidate: name=$($evaluation.name) match=$($evaluation.contract_match) failed=$($evaluation.failed_checks -join ',') id=$($evaluation.id)" }
    if ($selection.status -eq 'ambiguous') {
        $detail = "UPSTREAM_RENDER_ENDPOINT_AMBIGUOUS expected=$($state.endpoint.expected_render_name); matches=$($selection.matches.Count); sysvad_render=$($selection.upstream_render.Count)"
        $state.endpoint.selection_detail = $detail
        Add-UscStage -State $state -Stage 'endpoint-readiness' -Status 'blocked' -Detail $detail
        $terminalStatus = 'blocked'; $terminalDetail = 'UPSTREAM_RENDER_ENDPOINT_AMBIGUOUS'; throw 'USC_STAGE_STOP'
    }
    if ($selection.status -ne 'ok') {
        $detail = "UPSTREAM_RENDER_ENDPOINT_ABSENT expected=$($state.endpoint.expected_render_name); sysvad_render=$($selection.upstream_render.Count); wave_ref=$($state.endpoint.contract.wave_interface_refstring); paired_topo_ref=$($state.endpoint.contract.topology_interface_refstring); jack=$($state.endpoint.contract.jack_subtype_name)"
        $state.endpoint.selection_detail = $detail
        Add-UscStage -State $state -Stage 'endpoint-readiness' -Status 'absent' -Detail $detail
        $terminalStatus = 'blocked'; $terminalDetail = 'UPSTREAM_RENDER_ENDPOINT_ABSENT'; throw 'USC_STAGE_STOP'
    }
    $detail = "endpoint=$($selection.endpoint.name); id=$($selection.endpoint.id); sysvad_render=$($selection.upstream_render.Count); jack=$($selection.endpoint.jack_sub_type); parent=$($selection.endpoint.parent_device_reference)"
    $state.endpoint.selection_detail = $detail
    Add-UscStage -State $state -Stage 'endpoint-readiness' -Status 'ok' -Detail $detail
    Stop-UscStage

    Start-UscStage 'cpal-probe'
    $env:RF1118_CPAL_CASES = 'r01-control,r03-post8_47ms,r08-cpal-raw'
    $env:RF1118_OUTPUT_ENDPOINT_NAME = $state.endpoint.matched_name
    $env:RF1118_COMPARISON_DRIVER_KIND = 'upstream-sysvad'
    $controller = Join-Path $SourceRoot 'tools\virtual-audio-driver\Invoke-CpalWasapiClockProbe.ps1'
    $cpal = Invoke-UscProcess -FilePath (Get-Command pwsh).Source -Arguments @('-NoProfile','-NonInteractive','-File',$controller,'-Os','windows-2025') -Timeout ([Math]::Min(1800,$TimeoutSeconds)) -WorkingDirectory $SourceRoot
    Write-UscOutput $cpal '  '
    $probeDir = Join-Path $SourceRoot 'cpal-wasapi-probe-windows-2025'
    $evidenceProbeDir = Join-Path $EvidenceDir 'cpal-wasapi-probe'
    if (Test-Path -LiteralPath $probeDir) { Copy-Item -LiteralPath $probeDir -Destination $evidenceProbeDir -Recurse -Force }
    $copied = (@($cpal.output | Where-Object { $_ -match '^cpal_probe_copied=(\d+)' } | Select-Object -Last 1) -join '')
    $copyCount = 0; if ($copied -match '^cpal_probe_copied=(\d+)') { $copyCount = [int]$Matches[1] }
    if ($copyCount -lt 3) {
        Add-UscStage -State $state -Stage 'cpal-probe' -Status 'error' -Detail "CPAL_ARTIFACT_INCOMPLETE copied=$copyCount controller_exit=$($cpal.exit_code)" -ExitCode $cpal.exit_code
    } else {
        Add-UscStage -State $state -Stage 'cpal-probe' -Status 'ok' -Detail "copied=$copyCount; controller_exit=$($cpal.exit_code)" -ExitCode $cpal.exit_code
    }
    Stop-UscStage
    if ($IncludeNative) {
        Start-UscStage 'native-probe'
        $state.native.endpoint_id = $state.endpoint.matched_id
        try {
            $controller = Join-Path $SourceRoot 'tools/virtual-audio-driver/Invoke-NativeWasapiClockProbe.ps1'
            $native = Invoke-UscProcess -FilePath (Get-Command pwsh).Source -Arguments @(
                '-NoProfile', '-NonInteractive', '-File', $controller, '-Os', 'windows-2025',
                '-EvidenceDir', (Join-Path $EvidenceDir 'native-wasapi-probe'), '-EndpointId', $state.native.endpoint_id
            ) -Timeout ([Math]::Min(1800,$TimeoutSeconds)) -WorkingDirectory $SourceRoot
            Write-UscOutput $native '  '
            $state.native.status = if ($native.exit_code -eq 0) { 'ok' } else { 'not_run' }
            $state.native.detail = "native controller exit=$($native.exit_code)"
        } catch {
            $state.native.detail = $_.Exception.Message
        }
        Add-UscStage -State $state -Stage 'native-probe' -Status $state.native.status -Detail $state.native.detail
        Stop-UscStage
    }
    if ($copyCount -lt 3) {
        $terminalStatus = 'error'; $terminalDetail = 'CPAL_ARTIFACT_INCOMPLETE'; throw 'USC_STAGE_STOP'
    }

    Start-UscStage 'comparison-analysis'
    $caseResults = @(); $bad = @()
    foreach ($label in @('r01-control','r03-post8_47ms','r08-cpal-raw')) {
        $summaryPath = Join-Path $evidenceProbeDir "cpal-wasapi-summary-$label.json"
        $eventsPath = Join-Path $evidenceProbeDir "cpal-wasapi-events-$label.jsonl"
        if (-not (Test-Path -LiteralPath $summaryPath)) {
            $caseResults += [pscustomobject]@{ label = $label; status = 'NotRun'; reason = 'summary artifact absent' }
            $bad += "$label=summary-absent"; continue
        }
        $summary = Get-Content -LiteralPath $summaryPath -Raw -Encoding UTF8 | ConvertFrom-Json
        $corr = $summary.cpal_raw_comparison.supply_frame_correlation
        $events = @()
        if (Test-Path -LiteralPath $eventsPath) {
            foreach ($line in Get-Content -LiteralPath $eventsPath -Encoding UTF8 -ErrorAction SilentlyContinue) {
                if ($line.Trim()) { try { $events += ($line | ConvertFrom-Json) } catch {} }
            }
        }
        $paddingValues = @($events | Where-Object { $_.kind -eq 'output_callback' -and $null -ne $_.padding_frames } | ForEach-Object { [uint32]$_.padding_frames })
        $ordinal = @($events | Where-Object { $_.kind -eq 'output_callback' } | ForEach-Object { [uint64]$_.process_ordinal })
        $orderViolations = 0; for ($i = 1; $i -lt $ordinal.Count; $i++) { if ($ordinal[$i] -lt $ordinal[$i-1]) { $orderViolations++ } }
        $record = [pscustomobject][ordered]@{
            label = $label
            status = $summary.verdict.status
            endpoint_name = $summary.facts.endpoint_name
            endpoint_selection = $summary.facts.endpoint_selection
            fixed_conditions = $summary.fixed_conditions
            write_window = [pscustomobject]@{
                output_callback_events = $summary.analysis.output_callback_events
                cpal_write_windows = $corr.cpal_write_windows
                occurrence_rate = $(if ($summary.analysis.output_callback_events) { [double]$corr.cpal_write_windows / [double]$summary.analysis.output_callback_events } else { $null })
                complete_adapter_matches = $corr.complete_adapter_matches
                frame_count_mismatches = $corr.frame_count_mismatches
                adapter_cursor_mismatches = $corr.adapter_cursor_mismatches
                unconsumed_adapter_callbacks = $corr.unconsumed_adapter_callbacks
                invalid_or_empty_write_windows = $corr.invalid_or_empty_write_windows
            }
            regressions = [pscustomobject]@{
                raw_callback_timestamp = $summary.analysis.callback_timestamp_regressions
                raw_playback_timestamp = $summary.analysis.playback_timestamp_regressions
                adapter_callback_timestamp = $summary.analysis.adapter_callback_timestamp_regressions
                adapter_playback_timestamp = $summary.analysis.adapter_playback_timestamp_regressions
                stream_position = $summary.analysis.stream_position_regressions
                device_position = $summary.analysis.device_position_regressions
                raw_qpc = $summary.analysis.raw_qpc_regressions
            }
            position_padding_call_order = [pscustomobject]@{
                output_callback_events_in_jsonl = @($events | Where-Object kind -eq 'output_callback').Count
                padding_observed_count = $paddingValues.Count
                padding_min = $(if ($paddingValues.Count) { ($paddingValues | Measure-Object -Minimum).Minimum } else { $null })
                padding_max = $(if ($paddingValues.Count) { ($paddingValues | Measure-Object -Maximum).Maximum } else { $null })
                process_ordinal_order_violations = $orderViolations
                stream_position_regressions = $summary.analysis.stream_position_regressions
                device_position_regressions = $summary.analysis.device_position_regressions
            }
            trigger_status = $summary.analysis.trigger_status
            summary_sha256 = Get-UscHash $summaryPath
            events_sha256 = Get-UscHash $eventsPath
        }
        $caseResults += $record
        if ($record.status -ne 'Pass') { $bad += "$label=$($record.status)" }
    }
    $state.comparison.cases = $caseResults
    if ($bad.Count) {
        $state.comparison.status = 'NotRun'
        Add-UscStage -State $state -Stage 'comparison-analysis' -Status 'error' -Detail "BOUNDED_CASE_INCOMPLETE $($bad -join ',')"
        $terminalStatus = 'error'; $terminalDetail = 'BOUNDED_CASE_INCOMPLETE'; throw 'USC_STAGE_STOP'
    }
    $state.comparison.status = 'Pass'
    $comparisonJson = Join-Path $EvidenceDir 'upstream-sysvad-comparison.json'
    [IO.File]::WriteAllText($comparisonJson, ($state.comparison | ConvertTo-Json -Depth 12), [Text.UTF8Encoding]::new($false))
    Add-UscStage -State $state -Stage 'comparison-analysis' -Status 'ok' -Detail 'bounded 3 cases observed; Pass means acquisition only, not absence of regressions'
    $terminalStatus = 'ok'; $terminalDetail = 'BOUNDED_COMPARISON_OBSERVED'
    Stop-UscStage
} catch {
    if ($_.Exception.Message -ne 'USC_STAGE_STOP') {
        Write-UscLog "primitive error: $($_.Exception.Message)"
        $terminalStatus = 'error'; $terminalDetail = 'PRIMITIVE_CONTRACT_ERROR'
    }
} finally {
    Stop-UscStage
    Invoke-UscCleanup -State $state
    if ($state.package.staged_package_dir -and (Test-Path -LiteralPath $state.package.staged_package_dir)) {
        Copy-Item -LiteralPath $state.package.staged_package_dir -Destination (Join-Path $EvidenceDir 'package') -Recurse -Force -ErrorAction SilentlyContinue
    }
    $state.status = $(if ($terminalStatus -eq 'ok') {'pass'} elseif ($terminalStatus -eq 'blocked') {'blocked'} else {$terminalStatus})
    $state.detail = $terminalDetail
    $state.exit_code = $(if ($terminalStatus -eq 'ok') {0} else {1})
    if ($terminalDetail -eq 'PRIMITIVE_CONTRACT_ERROR') { $state.exit_code = 2 }
    Add-UscArtifactManifest -State $state
    Save-UscState -State $state
    foreach ($key in 'RF1118_CPAL_CASES','RF1118_OUTPUT_ENDPOINT_NAME','RF1118_COMPARISON_DRIVER_KIND') { Remove-Item "Env:$key" -ErrorAction SilentlyContinue }
}
exit $state.exit_code
