# Manual Windows regression for #1910. The full VST3 lane uses real mouse and keyboard input.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$head = git rev-parse HEAD
if ($LASTEXITCODE -ne 0) { throw 'Cannot identify the revision under test' }

$source = 'evidence/rf631/plugin-dock-real-scenario.jsonl'
$series = New-Item -ItemType Directory -Path "evidence/rf631/host-popup-$([guid]::NewGuid())"
Write-Output "Saving full VST3 runs in $($series.FullName)"

foreach ($run in 1..3) {
    $start = [DateTime]::UtcNow
    mise run test-ui-plugin-dock-real
    $status = $LASTEXITCODE
    if ((Get-Item -LiteralPath $source).LastWriteTimeUtc -lt $start) {
        throw "Run $run did not write a new report"
    }
    $file = Join-Path $series.FullName "$run.jsonl"
    Copy-Item -LiteralPath $source -Destination $file
    if ($status -ne 0) { throw "Run $run exited with $status. See $file" }
    $rows = Get-Content -LiteralPath $file -Encoding UTF8 | ForEach-Object { $_ | ConvertFrom-Json }
    if ($rows[0].os -ne 'windows' -or $rows[0].repo.sha -ne $head -or
        $rows[0].lane -ne 'test-ui-plugin-dock-real' -or $rows.case -notcontains 'real-os-input') {
        throw "Expected the full Windows VST3 lane at $head in $file"
    }
    $popup = @($rows | Where-Object case -eq 'real-host-popup')
    if ($popup.Count -ne 1 -or $popup[0].verdict -ne 'pass' -or
        $popup[0].environment.environment_kind -ne 'real-window') {
        throw "Missing real-host-popup pass in $file"
    }

    $observed = $popup[0].observed
    $rounds = $observed.host_popups
    $retired = @($observed.steps | Where-Object step -eq 'host_popup_retired_owner_responsive')
    if ($rounds.Count -ne 2 -or $retired.Count -ne 2 -or
        $rounds[0].close_reason -ne 'Escape' -or $rounds[1].close_reason -ne 'OutsideClick') {
        throw "Expected Escape and OutsideClick rounds in $file"
    }
    if ($rounds[0].pixels.changed -ne $true) { throw "Missing first-round pixel change in $file" }
    foreach ($i in 0, 1) {
        $hwnd = $rounds[$i].hwnd
        if (-not $hwnd -or $rounds[$i].hit_test.hwnd -ne $hwnd -or
            $retired[$i].verdict -ne 'pass' -or $retired[$i].closed_hwnd -ne $hwnd -or
            $retired[$i].owner_paint_observed -ne $true) {
            throw "Missing hit-test, retirement or owner response for popup $hwnd in $file"
        }
    }
    $focus = ($observed.steps | Where-Object step -eq 'host_popup_focus_restore').verdict
    Write-Output "Run $run real-host-popup passed both rounds. Focus restoration $($focus -join ', ')"
}
