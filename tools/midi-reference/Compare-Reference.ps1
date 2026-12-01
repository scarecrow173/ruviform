[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$InputDir,
    [Parameter(Mandatory)][string]$OutputDir
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Loopback.ps1"

$subjects = [ordered]@{
    'rvfmidi-x64' = 'rvfmidi'
    'bloop-x64' = 'bloop'
    'bloop-arm64' = 'bloop'
}
$legs = @{}
foreach ($lane in @('rvfmidi', 'bloop')) {
    $path = Join-Path $InputDir "midi-reference-$lane-$env:GITHUB_RUN_ATTEMPT/leg.json"
    if (-not (Test-Path -LiteralPath $path)) { continue }
    $leg = Get-Content -Raw -LiteralPath $path | ConvertFrom-Json
    if ($leg.schema -cne 'rf762-midi-reference-leg/v1' -or $leg.sha -cne $env:GITHUB_SHA -or
        $leg.run_id -cne $env:GITHUB_RUN_ID -or $leg.run_attempt -cne $env:GITHUB_RUN_ATTEMPT) {
        throw "Refusing to compare mismatched evidence: $path"
    }
    $legs[$lane] = $leg
}
$rows = [ordered]@{}
foreach ($id in $subjects.Keys) {
    $leg = $legs[$subjects[$id]]
    $row = $leg.rows | Where-Object { $_.id -ceq $id }
    $rows[$id] = if ($row) {
        [ordered]@{
            runner = $leg.runner
            image_version = $leg.image_version
            os_build = $leg.os_build
            os_arch = $leg.os_arch
            endpoint_role = $leg.endpoint_role
            provisioning = $leg.provisioning
            cleanup = $leg.cleanup
            measurement = $row
        }
    } else {
        [ordered]@{ measurement = @{ id = $id; status = 'unconfirmed'; detail = 'Leg evidence was not uploaded.' } }
    }
}
$report = [ordered]@{
    schema = 'rf762-midi-reference-comparison/v1'
    sha = $env:GITHUB_SHA
    run_url = "$env:GITHUB_SERVER_URL/$env:GITHUB_REPOSITORY/actions/runs/$env:GITHUB_RUN_ID"
    run_attempt = $env:GITHUB_RUN_ATTEMPT
    scope = 'BLOOP is reference-only. These runner observations are not a product acceptance verdict.'
    oracle = 'loopback_round_trip: ordered subsequence and WinMM stamp contract'
    fixture_index = @('93 3C 64', 'B3 0A 5A', 'E3 00 54', '83 3C 40')
    clock_note = 'WinMM input ticks are relative to midiInStart; domain IDs are local to each measurement. Deltas are not cross-run clock offsets or latency.'
    primary = @('rvfmidi-x64', 'bloop-x64')
    supplemental = @('bloop-arm64')
    rows = $rows
}

function Format-Cell($Value) {
    if ($null -eq $Value -or @($Value).Count -eq 0) { return 'unobserved' }
    return (($Value -join ', ') -replace '\|', '\|' -replace '[\r\n]+', ' ')
}

function Format-Table([string[]]$Ids) {
    $projections = [ordered]@{
        'Status' = { param($r) $r.measurement.status }
        'Detail' = { param($r) $r.measurement.detail }
        'Image / OS build' = { param($r) if ($r.runner) { "$($r.runner) $($r.image_version) / $($r.os_build)" } }
        'OS / observed process arch' = { param($r) if ($r.os_arch) {
            $processArch = Format-Cell $r.measurement.observation.process_arch
            "$($r.os_arch) / $processArch ($($r.measurement.execution))"
        } }
        'Exact-name input / output count' = { param($r)
            $o = $r.measurement.observation
            if ($null -ne $o.matching_inputs) { "$($o.matching_inputs) / $($o.matching_outputs)" }
        }
        'Sent / expected payloads seen' = { param($r)
            $o = $r.measurement.observation
            if ($null -ne $o.sent) { "$($o.sent) / $($o.expected_payloads_seen)" }
        }
        'Ordered subsequence' = { param($r) $r.measurement.observation.ordered_subsequence }
        'Declared clock domain (local ID)' = { param($r) $r.measurement.observation.declared_domain }
        'Stamps match declared domain' = { param($r) $r.measurement.observation.domain_matches_declaration }
        'Time base (seconds/tick)' = { param($r) $r.measurement.observation.events.time_base | Select-Object -Unique }
        'Carried provenance' = { param($r) $r.measurement.observation.carried_provenance }
        'Non-decreasing ticks' = { param($r) $r.measurement.observation.ticks_nondecreasing }
        'Adjacent deltas (ticks)' = { param($r) $r.measurement.observation.adjacent_delta_ticks }
        'Cleanup' = { param($r) if ($r.cleanup) { "$($r.cleanup.status): $($r.cleanup.detail)" } }
    }
    "| Observation | $($Ids -join ' | ') |"
    "| --- | $(($Ids | ForEach-Object { '---' }) -join ' | ') |"
    foreach ($label in $projections.Keys) {
        $cells = foreach ($id in $Ids) { Format-Cell (& $projections[$label] $rows[$id]) }
        "| $label | $($cells -join ' | ') |"
    }
}

New-Item -ItemType Directory -Force $OutputDir | Out-Null
Write-ReferenceJson $report (Join-Path $OutputDir 'comparison.json')
$markdown = @(
    '# MIDI reference comparison', '',
    "Commit: $($report.sha). Run: $($report.run_url) (attempt $($report.run_attempt)).", '',
    $report.scope, '', '## Primary: x64 processes', '',
    (Format-Table $report.primary), '', '## Supplemental: native ARM64', '',
    (Format-Table $report.supplemental), '',
    $report.clock_note, '',
    'Status: confirmed = observed with the oracle; unconfirmed = incomplete or unmet observation; unsupported = demonstrated execution limitation.'
)
$markdown | Set-Content -LiteralPath (Join-Path $OutputDir 'comparison.md') -Encoding utf8
if ($env:GITHUB_STEP_SUMMARY) { $markdown | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8 }
