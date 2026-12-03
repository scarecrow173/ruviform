[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RvfEvidenceDir,
    [Parameter(Mandatory)][string]$UpstreamEvidenceDir,
    [Parameter(Mandatory)][string]$UpstreamStatePath,
    [Parameter(Mandatory)][string]$OutputDir
)

$ErrorActionPreference = 'Stop'

function Read-Json([string]$Path) {
    Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
}

function Read-PrimitiveState([string]$Path) {
    try { Read-Json $Path } catch {
        [pscustomobject]@{ status = 'absent'; detail = $_.Exception.Message }
    }
}

$rvf = Read-PrimitiveState (Join-Path $RvfEvidenceDir 'rvf-control-leg-state.json')
$upstream = Read-PrimitiveState $UpstreamStatePath
$legs = @(
    @{ driver = 'rvf-virtual-audio'; api = 'cpal'; dir = (Join-Path $RvfEvidenceDir 'rvf-cpal-wasapi-probe'); state = $rvf; endpoint = $rvf.native.endpoint_id },
    @{ driver = 'rvf-virtual-audio'; api = 'native'; dir = (Join-Path $RvfEvidenceDir 'native-wasapi-probe'); state = $rvf.native; endpoint = $rvf.native.endpoint_id },
    @{ driver = 'upstream-sysvad'; api = 'cpal'; dir = (Join-Path $UpstreamEvidenceDir 'cpal-wasapi-probe'); state = $upstream; endpoint = $upstream.endpoint.matched_id },
    @{ driver = 'upstream-sysvad'; api = 'native'; dir = (Join-Path $UpstreamEvidenceDir 'native-wasapi-probe'); state = $upstream.native; endpoint = $upstream.endpoint.matched_id }
)

function Read-Case($Leg, [string]$Label, [int]$Delay, $PostDelay) {
    $native = $Leg.api -eq 'native'
    $prefix = if ($native) { 'native-wasapi' } else { 'cpal-wasapi' }
    $summaryPath = Join-Path $Leg.dir "$prefix-summary-$Label.json"
    $eventsPath = Join-Path $Leg.dir "$prefix-events-$Label.jsonl"
    $row = [ordered]@{
        driver = $Leg.driver; api = $Leg.api; label = $Label
        status = 'NotRun'; reason = $null; primitive_status = $Leg.state.status
        summary_path = $summaryPath; events_path = $eventsPath
    }
    try {
        if (-not (Test-Path -LiteralPath $summaryPath -PathType Leaf)) {
            $reason = if ($Leg.state.detail) { $Leg.state.detail } else { 'primitive state absent' }
            throw "summary absent ($reason)"
        }
        $summary = Read-Json $summaryPath
        $row.summary_sha256 = (Get-FileHash -LiteralPath $summaryPath).Hash.ToLowerInvariant()
        if (-not (Test-Path -LiteralPath $eventsPath -PathType Leaf)) { throw 'event artifact absent' }
        $row.events_sha256 = (Get-FileHash -LiteralPath $eventsPath).Hash.ToLowerInvariant()
        $row.facts = $summary.facts
        $row.analysis = $summary.analysis
        $row.fixed_conditions = $summary.fixed_conditions
        if ($summary.schema -ne "rf1118-$prefix-case-summary/v1" -or $summary.case_label -ne $Label) {
            throw 'summary schema or case label mismatch'
        }
        if ($summary.comparison_leg.driver_kind -ne $Leg.driver -or -not $Leg.endpoint) {
            throw 'driver or provisioned endpoint provenance absent'
        }
        $expectedId = if ($native) { $Leg.endpoint } else { 'DeviceId("wasapi:' + $Leg.endpoint + '")' }
        if ($summary.facts.endpoint_id -ne $expectedId) { throw 'probe endpoint differs from provisioned endpoint' }
        $metadataFiles = @(Get-ChildItem -LiteralPath $Leg.dir -Filter 'run-metadata-*.json' -File)
        if ($metadataFiles.Count -ne 1) { throw 'unique run metadata absent' }
        $metadata = Read-Json $metadataFiles[0].FullName
        if (-not $env:GITHUB_SHA -or -not $env:GITHUB_REPOSITORY -or
            $metadata.sha -ne $env:GITHUB_SHA -or $metadata.repo -ne $env:GITHUB_REPOSITORY -or
            $metadata.level -ne 'ext-l3' -or $metadata.environment_kind -ne 'virtual-os-endpoint') {
            throw 'run metadata provenance mismatch'
        }
        $row.metadata_sha256 = (Get-FileHash -LiteralPath $metadataFiles[0].FullName).Hash.ToLowerInvariant()
        if ($native -and ($summary.comparison_leg.expected_endpoint_id -ne $Leg.endpoint -or
                $summary.comparison_leg.sha -ne $metadata.sha -or $summary.comparison_leg.repo -ne $metadata.repo)) {
            throw 'Native case provenance mismatch'
        }
        $conditions = $summary.fixed_conditions
        if ($conditions.observation_ms -ne 1200 -or $conditions.sample_rate -ne 48000 -or
            $conditions.channels -ne 2 -or $conditions.format -ne 'f32' -or
            $conditions.requested_buffer_frames -ne 480 -or $summary.requested_delay_us -ne $Delay -or
            $summary.post_burst_requested_delay_us -ne $PostDelay) {
            throw 'fixed conditions mismatch'
        }
        if ($native) {
            if ($Leg.state.status -ne 'ok' -or $metadata.result -ne 'pass' -or $summary.facts.execution_error -or
                $summary.event_overflow_count -ne 0 -or $summary.analysis.write_events -lt 2) {
                throw "Native capture incomplete ($($Leg.state.detail); $($summary.facts.execution_error))"
            }
            $expectedCount = $summary.event_count
            $kind = 'write_chunk'
            $row.iaudioclock2 = $summary.facts.iaudioclock2_availability
        } else {
            if ($summary.verdict.status -ne 'Pass' -or $summary.cpal_events.overflow_count -ne 0 -or
                $summary.cpal_events.file.parse_error_count -ne 0 -or $summary.adapter_log.overflow_count -ne 0) {
                throw "CPAL capture incomplete ($($summary.verdict.status); $($summary.verdict.reasons -join ', '))"
            }
            $expectedCount = $summary.cpal_events.event_count
            $kind = 'output_callback'
            $row.iaudioclock2 = $summary.analysis.iaudioclock2_availability
        }
        $events = @(Get-Content -LiteralPath $eventsPath -Encoding UTF8 | ForEach-Object { $_ | ConvertFrom-Json })
        if ($events.Count -eq 0 -or $events.Count -ne $expectedCount) { throw 'event artifact count mismatch' }
        $writes = @($events | Where-Object kind -eq $kind)
        $row.observed = [ordered]@{
            write_events = $writes.Count
            stream_position_qpc = @($writes | Where-Object { $null -ne $_.stream_position_frames -and $null -ne $_.stream_position_qpc_100ns }).Count
            host_qpc = @($writes | Where-Object { $null -ne $_.host_qpc_before -and $null -ne $_.host_qpc_after -and $_.host_qpc_frequency -gt 0 }).Count
            padding = @($writes | Where-Object { $null -ne $_.padding_frames }).Count
            supplied_frames = @($writes | Where-Object { $_.released_frames -gt 0 }).Count
            api_status = @($writes | Where-Object { $_.stream_position_status -and $_.get_buffer_status -and $_.release_buffer_status }).Count
            device_position_qpc = @($writes | Where-Object { $null -ne $_.device_position_frames -and $null -ne $_.device_position_qpc_100ns }).Count
            cpal_callback_playback = if ($native) { $null } else { @($writes | Where-Object { $null -ne $_.callback_timestamp_nanoseconds -and $null -ne $_.playback_timestamp_nanoseconds }).Count }
            adapter_callbacks = if ($native) { $null } else { $summary.analysis.adapter_callback_events }
        }
        foreach ($key in 'stream_position_qpc','host_qpc','padding','supplied_frames','api_status') {
            if ($row.observed[$key] -lt 2) { throw "insufficient comparable observations: $key" }
        }
        if (-not $native -and ($row.observed.cpal_callback_playback -lt 2 -or $row.observed.adapter_callbacks -lt 2)) {
            throw 'CPAL callback/playback or adapter timestamps absent'
        }
        $row.status = 'Pass'
    } catch {
        $row.reason = $_.Exception.Message
    }
    [pscustomobject]$row
}

$cases = @(
    @{ cpal = 'r01-control'; native = 'r01-control'; delay = 0; post = $null },
    @{ cpal = 'r03-post8_47ms'; native = 'r03-post8_47ms'; delay = 25000; post = 8470 },
    @{ cpal = 'r08-cpal-raw'; native = 'r08-native'; delay = 0; post = $null }
)
$rows = @(foreach ($case in $cases) {
    foreach ($leg in $legs) { Read-Case $leg $case[$leg.api] $case.delay $case.post }
})
$missing = @($rows | Where-Object status -ne 'Pass')
$status = if ($missing.Count) { 'NotRun' } else { 'Pass' }
$result = [ordered]@{
    schema = 'rf1118-rvf-upstream-audio-comparison/v1'
    status = $status
    pass_meaning = 'Complete bounded acquisition of the comparison series'
    run = @{ repo = $env:GITHUB_REPOSITORY; sha = $env:GITHUB_SHA; id = $env:GITHUB_RUN_ID; attempt = $env:GITHUB_RUN_ATTEMPT; runner_os = $env:RUNNER_OS; runner_arch = $env:RUNNER_ARCH }
    upstream_rev = $upstream.upstream.checkout_rev
    upstream_package = $upstream.package
    rows = $rows
    cause_attribution = 'NotRun'
    observation_limits = @(
        'Raw clock, host QPC, padding, supplied frames and API status are recorded per sequential call. Compare within-stream deltas only.'
        'Burst/NoTrigger/Unsupported use different trigger mechanisms. Native drains period-sized chunks; CPAL drains available frames in one write.'
        'CPAL callback/playback synthesis and adapter values are CPAL-leg observations. Native has no CPAL timestamp synthesis. An independent pre-correction playback timestamp is unavailable.'
        'IAudioClock2 is optional. Availability and device-position counts are per case; unavailable values leave attribution below IAudioClock open.'
        'Driver/ETW observation is NotRun. Isolated streams cannot correlate the same regression event across layers.'
    )
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$result | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath (Join-Path $OutputDir 'audio-comparison.json') -Encoding utf8
$lines = @(
    '# rf1118 RVF / upstream SysVAD × CPAL / Native WASAPI'
    ''
    "取得判定 $status。原因帰属 NotRun。"
    ''
    '| Case | Driver | API | Acquisition | Trigger | Raw QPC / Stream position regressions | Clock2 / samples |'
    '| --- | --- | --- | --- | --- | --- | --- |'
)
foreach ($row in $rows) {
    $reason = ($row.reason -replace '\|', '\|' -replace '[\r\n]+', ' ')
    $acquisition = if ($reason) { "$($row.status) ($reason)" } else { $row.status }
    $trigger = if ($row.status -eq 'Pass') { $row.analysis.trigger_status } else { '—' }
    $regressions = if ($row.status -eq 'Pass') { "$($row.analysis.raw_qpc_regressions) / $($row.analysis.stream_position_regressions)" } else { '—' }
    $clock2 = if ($row.status -eq 'Pass') { "$($row.iaudioclock2) / $($row.observed.device_position_qpc)" } else { '—' }
    $lines += "| $($row.label) | $($row.driver) | $($row.api) | $acquisition | $trigger | $regressions | $clock2 |"
}
$lines += '', '## 観測範囲', ''
$lines += @($result.observation_limits | ForEach-Object { "- $_" })
$lines | Set-Content -LiteralPath (Join-Path $OutputDir 'audio-comparison.md') -Encoding utf8
Write-Host "audio_comparison_status=$status missing_cases=$($missing.Count)"
if ($missing.Count) { exit 1 }
exit 0
