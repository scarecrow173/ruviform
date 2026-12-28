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
    $first = $rounds[0]
    $initial = $observed.steps | Where-Object step -eq 'host_popup_before_open_hit_test'
    $baseline = $observed.steps | Where-Object step -eq 'host_popup_pixel_baseline'
    $screen = $observed.steps | Where-Object step -eq 'host_popup_screen_pixels'
    $children = ($observed.steps | Where-Object step -eq 'child_enumerated').children
    if (-not $initial.owner_hwnd -or $initial.editor_root -ne $initial.owner_hwnd -or
        $children.hwnd -notcontains $initial.editor_hwnd -or $baseline.verdict -ne 'pass' -or
        $baseline.hit_before -ne $initial.editor_hwnd -or $baseline.hit_after -ne $initial.editor_hwnd -or
        $baseline.editor_color -ne 'green' -or $baseline.editor_pixels -ne 144 -or
        $baseline.total_pixels -ne 144) {
        throw "Missing visible VST3 editor at the first-round sample in $file"
    }
    if ($first.pixels.changed -ne $true -or $screen.hit_before -ne $first.hwnd -or
        $screen.hit_after -ne $first.hwnd -or
        $screen.verdict -ne 'pass' -or $screen.pixels.changed -ne $true) {
        throw "Missing first-round popup pixel change in $file"
    }
    if ($observed.steps.step -contains 'deocclusion_apply_topmost') {
        $restore = $observed.steps | Where-Object step -eq 'deocclusion_restore'
        if ($restore.verdict -ne 'pass') { throw "Missing owner restoration in $file" }
    }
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
