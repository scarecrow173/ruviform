[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('arm64', 'x64')]
    [string]$Architecture,
    [Parameter(Mandatory)]
    [string]$WorkDirectory,
    [switch]$BuildOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$version = '0.99.92-preview.11'
$archiveHash = '13afc6e6da2adac309ab8c174352f46f1c0ebe2d79e65475bd6274defb73df74'
$archiveName = "Windows.Devices.Midi2.$version.nupkg"
$url = "https://github.com/microsoft/MIDI/releases/download/inbox-preview-11/$archiveName"
$stages = 'apartment', 'activation', 'origin', 'service', 'start', 'transport', 'creation', 'winmm', 'round-trip', 'cleanup'

function Invoke-Checked {
    param([string]$Program, [string[]]$Arguments)
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program exit=$LASTEXITCODE"
    }
}

function Get-PEMachine {
    param([string]$Path)
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadInt32()
        if ($reader.ReadUInt32() -ne 0x4550) {
            throw "Invalid PE signature: $Path"
        }
        return $reader.ReadUInt16()
    } finally {
        $reader.Dispose()
    }
}

$stage = 'provision'
try {
    $root = (New-Item -Path $WorkDirectory -ItemType Directory -ErrorAction Stop).FullName
    $archive = Join-Path $root $archiveName
    $package = Join-Path $root 'package'
    $run = (New-Item -Path (Join-Path $root 'run') -ItemType Directory).FullName
    "package_version=$version url=$url expected_sha256=$archiveHash"
    Invoke-WebRequest -Uri $url -OutFile $archive -TimeoutSec 120
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash
    "package_sha256=$actual"
    if ($actual -ne $archiveHash) {
        throw 'NuGet archive digest does not match the pin'
    }
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $package)
    [xml]$nuspec = Get-Content -Raw -LiteralPath (Join-Path $package 'Windows.Devices.Midi2.nuspec')
    "nuspec_license=$($nuspec.package.metadata.license.'#text') release_terms=https://github.com/microsoft/MIDI/releases/tag/inbox-preview-11#developer-go-live-agreement"
    $metadata = Join-Path $package 'ref/native/Windows.Devices.Midi2.winmd'
    $runtime = Join-Path $package "runtimes/win-$Architecture/native"
    foreach ($file in 'Windows.Devices.Midi2.dll', 'Windows.Devices.Midi2.pri') {
        Copy-Item -LiteralPath (Join-Path $runtime $file) -Destination $run
    }
    $dll = Join-Path $run 'Windows.Devices.Midi2.dll'
    foreach ($file in $metadata, $dll, (Join-Path $run 'Windows.Devices.Midi2.pri')) {
        "file=$file sha256=$((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash)"
    }
    'stage=provision verdict=Pass'

    $stage = 'build'
    $native = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    "os_arch=$native target_arch=$Architecture"
    if ($native -ne $Architecture) {
        throw 'Probe requires a native compiler target matching the runner OS'
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $component = if ($Architecture -eq 'arm64') { 'ARM64' } else { 'x86.x64' }
    $vs = & $vswhere -latest -products '*' -requires "Microsoft.VisualStudio.Component.VC.Tools.$component" -property installationPath
    if (!$vs) {
        throw "Visual Studio C++ toolchain not found for $Architecture"
    }
    $vsArch = if ($Architecture -eq 'arm64') { 'arm64' } else { 'amd64' }
    & (Join-Path $vs 'Common7/Tools/Launch-VsDevShell.ps1') -Arch $vsArch -HostArch $vsArch -SkipAutomaticLocation
    $cppwinrt = Join-Path $env:WindowsSdkVerBinPath "$native/cppwinrt.exe"
    $sdkWinmd = Join-Path $env:WindowsSdkDir "UnionMetadata/$($env:WindowsSDKVersion.TrimEnd('\'))/Windows.winmd"
    $projection = Join-Path $root 'projection'
    Invoke-Checked $cppwinrt @('-input', $metadata, $sdkWinmd, '-output', $projection)
    $exe = Join-Path $run 'probe.exe'
    Invoke-Checked 'cl.exe' @('/nologo', '/std:c++20', '/EHsc', '/W4', '/WX', '/utf-8', '/MT',
        "/I$projection", "/Fo$(Join-Path $root 'probe.obj')", "/Fe$exe", (Join-Path $PSScriptRoot 'probe.cpp'),
        '/link', 'windowsapp.lib', 'winmm.lib', 'advapi32.lib', 'ole32.lib')
    $exeMachine = Get-PEMachine $exe
    'runtime_pe_machine=0x{0:x4} executable_pe_machine=0x{1:x4}' -f (Get-PEMachine $dll), $exeMachine
    $expectedMachine = if ($Architecture -eq 'arm64') { 0xaa64 } else { 0x8664 }
    if ($exeMachine -ne $expectedMachine) {
        throw 'Executable PE machine does not match requested native architecture'
    }
    'stage=build verdict=Pass'
} catch {
    "stage=$stage verdict=Fail"
    "error=$($_.Exception.Message)"
    if ($stage -eq 'provision') { 'stage=build verdict=NotRun' }
    foreach ($name in $stages) { "stage=$name verdict=NotRun" }
    exit 2
}

if ($BuildOnly) {
    foreach ($name in $stages) { "stage=$name verdict=NotRun" }
    exit 0
}

# Keep the raw evidence even if the executable terminates before publishing a verdict.
$lines = [System.Collections.Generic.List[string]]::new()
$probeExit = $null
try {
    & $exe 2>&1 | ForEach-Object {
        $line = [string]$_
        $lines.Add($line)
        $line
    }
    $probeExit = $LASTEXITCODE
} catch {
    "error=$($_.Exception.Message)"
}
"probe_exit=$probeExit"
$started = $lines | Where-Object { $_ -match '^begin=' } | Select-Object -Last 1
foreach ($name in $stages) {
    if (!($lines -match "^stage=$name verdict=")) {
        $verdict = if ((!$started -and $name -eq 'apartment') -or $started -eq "begin=$name") { 'Fail' } else { 'NotRun' }
        "stage=$name verdict=$verdict"
    }
}
if ($null -eq $probeExit) { exit 2 }
exit $probeExit
