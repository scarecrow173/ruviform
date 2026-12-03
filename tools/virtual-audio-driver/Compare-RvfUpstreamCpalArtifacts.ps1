# Compare-RvfUpstreamCpalArtifacts.ps1
# rf#1118 RVF/upstream SysVAD CPAL bounded artifact の照合器。
# 両 leg の cpal-wasapi summary/events から case ごとの write-window、raw/adapter regression、
# position/padding/call ordering を JSON+Markdown 比較表として出力する。
# Pass は両 leg の bounded artifact 取得を意味し、regression 不存在や仮説証明を意味しない。

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RvfArtifactDir,
    [Parameter(Mandatory)][string]$UpstreamArtifactDir,
    [Parameter(Mandatory)][string]$OutputJsonPath,
    [Parameter(Mandatory)][string]$OutputMarkdownPath,
    [string[]]$Cases = @('r01-control','r03-post8_47ms','r08-cpal-raw')
)

$ErrorActionPreference = 'Stop'

function Get-CaseEvidence([string]$Dir, [string]$Label) {
    $summaryPath = Join-Path $Dir "cpal-wasapi-summary-$Label.json"
    $eventsPath = Join-Path $Dir "cpal-wasapi-events-$Label.jsonl"
    if (-not (Test-Path -LiteralPath $summaryPath)) {
        return [pscustomobject]@{ status = 'NotRun'; reason = 'summary artifact absent'; summary_path = $summaryPath }
    }
    $summary = Get-Content -LiteralPath $summaryPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $events = @()
    if (Test-Path -LiteralPath $eventsPath) {
        foreach ($line in Get-Content -LiteralPath $eventsPath -Encoding UTF8 -ErrorAction SilentlyContinue) {
            if ($line.Trim()) { try { $events += ($line | ConvertFrom-Json) } catch {} }
        }
    }
    $padding = @($events | Where-Object { $_.kind -eq 'output_callback' -and $null -ne $_.padding_frames } | ForEach-Object { [uint32]$_.padding_frames })
    $ordinals = @($events | Where-Object { $_.kind -eq 'output_callback' -and $null -ne $_.process_ordinal } | ForEach-Object { [uint64]$_.process_ordinal })
    $orderingViolations = 0
    for ($i = 1; $i -lt $ordinals.Count; $i++) { if ($ordinals[$i] -lt $ordinals[$i - 1]) { $orderingViolations++ } }
    $corr = $summary.cpal_raw_comparison.supply_frame_correlation
    return [pscustomobject][ordered]@{
        status = $summary.verdict.status
        endpoint_name = $summary.facts.endpoint_name
        endpoint_selection = $summary.facts.endpoint_selection
        output_callback_events = $summary.analysis.output_callback_events
        adapter_callback_events = $summary.analysis.adapter_callback_events
        write_window = [pscustomobject]@{
            cpal_write_windows = $corr.cpal_write_windows
            occurrence_rate = $(if ($summary.analysis.output_callback_events) { [double]$corr.cpal_write_windows / [double]$summary.analysis.output_callback_events } else { $null })
            complete_adapter_matches = $corr.complete_adapter_matches
            invalid_or_empty_write_windows = $corr.invalid_or_empty_write_windows
            frame_count_mismatches = $corr.frame_count_mismatches
            adapter_cursor_mismatches = $corr.adapter_cursor_mismatches
            unconsumed_adapter_callbacks = $corr.unconsumed_adapter_callbacks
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
            jsonl_output_callbacks = @($events | Where-Object kind -eq 'output_callback').Count
            padding_observed_count = $padding.Count
            padding_min = $(if ($padding.Count) { ($padding | Measure-Object -Minimum).Minimum } else { $null })
            padding_max = $(if ($padding.Count) { ($padding | Measure-Object -Maximum).Maximum } else { $null })
            process_ordinal_order_violations = $orderingViolations
        }
        trigger_status = $summary.analysis.trigger_status
        summary_sha256 = if (Test-Path -LiteralPath $summaryPath) { (Get-FileHash -LiteralPath $summaryPath -Algorithm SHA256).Hash.ToLowerInvariant() } else { $null }
        events_sha256 = if (Test-Path -LiteralPath $eventsPath) { (Get-FileHash -LiteralPath $eventsPath -Algorithm SHA256).Hash.ToLowerInvariant() } else { $null }
    }
}

$caseRows = @(); $missing = @()
foreach ($case in $Cases) {
    $rvf = Get-CaseEvidence -Dir $RvfArtifactDir -Label $case
    $upstream = Get-CaseEvidence -Dir $UpstreamArtifactDir -Label $case
    foreach ($side in @(@('rvf',$rvf), @('upstream',$upstream))) {
        if ($side[1].status -ne 'Pass') { $missing += "$case/$($side[0])=$($side[1].status)" }
    }
    $comparison = $null
    if ($rvf.status -eq 'Pass' -and $upstream.status -eq 'Pass') {
        $comparison = [pscustomobject]@{
            raw_callback_regression_delta = [int64]$upstream.regressions.raw_callback_timestamp - [int64]$rvf.regressions.raw_callback_timestamp
            raw_playback_regression_delta = [int64]$upstream.regressions.raw_playback_timestamp - [int64]$rvf.regressions.raw_playback_timestamp
            adapter_callback_regression_delta = [int64]$upstream.regressions.adapter_callback_timestamp - [int64]$rvf.regressions.adapter_callback_timestamp
            adapter_playback_regression_delta = [int64]$upstream.regressions.adapter_playback_timestamp - [int64]$rvf.regressions.adapter_playback_timestamp
            same_raw_regression_presence = (($rvf.regressions.raw_callback_timestamp -gt 0) -eq ($upstream.regressions.raw_callback_timestamp -gt 0)) -and (($rvf.regressions.raw_playback_timestamp -gt 0) -eq ($upstream.regressions.raw_playback_timestamp -gt 0))
            same_adapter_regression_presence = (($rvf.regressions.adapter_callback_timestamp -gt 0) -eq ($upstream.regressions.adapter_callback_timestamp -gt 0)) -and (($rvf.regressions.adapter_playback_timestamp -gt 0) -eq ($upstream.regressions.adapter_playback_timestamp -gt 0))
            write_window_occurrence_rate_delta = $(if ($null -ne $rvf.write_window.occurrence_rate -and $null -ne $upstream.write_window.occurrence_rate) { [double]$upstream.write_window.occurrence_rate - [double]$rvf.write_window.occurrence_rate } else { $null })
        }
    }
    $caseRows += [pscustomobject][ordered]@{ case = $case; rvf = $rvf; upstream_sysvad = $upstream; comparison = $comparison }
}
$status = if ($missing.Count) { 'NotRun' } else { 'Pass' }
$result = [pscustomobject][ordered]@{
    schema = 'rf1118-rvf-upstream-cpal-comparison/v1'
    status = $status
    pass_meaning = 'Pass は RVF/upstream 両 leg の bounded artifact がそろったことだけを意味し、regression 不存在・driver 原因・adapter 原因の証明を意味しない'
    bounded_cases = $Cases
    inputs = [pscustomobject]@{ rvf_artifact_dir = $RvfArtifactDir; upstream_artifact_dir = $UpstreamArtifactDir }
    missing_or_incomplete = $missing
    cases = $caseRows
    interpretation_guard = 'upstream で再現しないことは RVF driver defect の証明ではない。upstream で再現することは adapter 側 timestamp 合成が driver-independent であることの追加確認にすぎない。endpoint topology/format/share mode の完全一致は保証しない。'
}
$parent = Split-Path -Parent $OutputJsonPath
if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
[IO.File]::WriteAllText($OutputJsonPath, ($result | ConvertTo-Json -Depth 14), [Text.UTF8Encoding]::new($false))

$lines = @(
    '# rf#1118 RVF/upstream SysVAD CPAL bounded comparison',
    '',
    "- status: $status",
    '- 意味: bounded artifact の取得判定。regression 不存在や原因証明ではない。',
    '',
    '| case | leg | endpoint | write-window | raw cb/playback regression | adapter cb/playback regression | position regression | padding observed | ordering violations |',
    '| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |'
)
foreach ($row in $caseRows) {
    foreach ($side in @(@('RVF',$row.rvf), @('upstream SysVAD',$row.upstream_sysvad))) {
        $e = $side[1]
        if ($e.status -eq 'Pass') {
            $ww = '{0}/{1} ({2:P1})' -f $e.write_window.cpal_write_windows, $e.output_callback_events, $(if ($null -ne $e.write_window.occurrence_rate) { $e.write_window.occurrence_rate } else { 0 })
            $raw = "$($e.regressions.raw_callback_timestamp)/$($e.regressions.raw_playback_timestamp)"
            $ad = "$($e.regressions.adapter_callback_timestamp)/$($e.regressions.adapter_playback_timestamp)"
            $pos = "$($e.regressions.stream_position)/$($e.regressions.device_position)"
            $lines += "| $($row.case) | $($side[0]) | $($e.endpoint_name) | $ww | $raw | $ad | $pos | $($e.position_padding_call_order.padding_observed_count) | $($e.position_padding_call_order.process_ordinal_order_violations) |"
        } else {
            $lines += "| $($row.case) | $($side[0]) | $($e.status) | - | - | - | - | - | - |"
        }
    }
}
$lines += '', '## 判定 guard', '', $result.interpretation_guard
[IO.File]::WriteAllLines($OutputMarkdownPath, $lines, [Text.UTF8Encoding]::new($false))
Write-Host "comparison_status=$status json=$OutputJsonPath markdown=$OutputMarkdownPath"
if ($missing.Count) { exit 1 }
exit 0
