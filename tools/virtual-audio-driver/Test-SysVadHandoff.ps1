# Offline fixture for review/CI. Never loads, installs, or provisions a driver.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/RvfSysVadHandoff.ps1"

$rev = '1' * 40
$origin = 'https://github.com/example/ruviform'
$root = Join-Path ([IO.Path]::GetTempPath()) ("rvf-sysvad-handoff-" + [Guid]::NewGuid().ToString('N'))
$script:count = 0
function Assert-Decision([bool]$Pass, [string]$Name) {
    if (-not $Pass) { throw "fixture failed: $Name" }
    $script:count++
    "Pass: $Name"
}
function Test-HandoffFixture([string]$Name, [scriptblock]$Edit, [bool]$Ready = $false, [bool]$ContractError = $false) {
    $evidence = Join-Path $root $Name
    $unprovision = Join-Path $evidence 'rvf-unprovision-evidence'
    New-Item -ItemType Directory -Path $unprovision -Force | Out-Null
    $control = @{
        schema = 'rf1118-rvf-cpal-control-leg/v1'
        status = 'Pass'
        unprovision_exit = 0
        stages = @(@{ stage = 'unprovision'; status = 'ok'; exit_code = 0 })
    }
    $receipt = @{
        schema = 'rvf-virtual-audio-provisioning/v1'
        operation = 'unprovision'
        status = 'ok'
        exit_code = 0
        source = @{ repo_url = "$origin.git"; checkout_rev = $rev; expected_rev = $rev }
        inputs = @{ cleanup_mode = 'Full' }
        cleanup = @{ mode = 'Full'; leftovers = @(); errors = @(); stages = @(@{ stage = 'residue-check'; status = 'ok' }) }
    }
    $controlPath = Join-Path $evidence 'rvf-control-leg-state.json'
    $receiptPath = Join-Path $unprovision 'unprovision-state.json'
    & $Edit $control $receipt
    if ($control.Count) { $control | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $controlPath }
    if ($receipt.Count) { $receipt | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $receiptPath }
    $decision = Get-RvfSysVadHandoff -ControlEvidence $evidence -ExpectedSourceRev $rev -ExpectedOrigin $origin
    Assert-Decision ($decision.ready -eq $Ready -and $decision.contract_error -eq $ContractError) "$Name ($($decision.detail))"
}
try {
    Test-HandoffFixture 'full-cleanup' { } $true
    Test-HandoffFixture 'partial-control-but-clean' { param($c,$r) $c.status = 'NotRun' } $true
    Test-HandoffFixture 'collection-pass-cleanup-failed' { param($c,$r) $c.unprovision_exit = 1 }
    Test-HandoffFixture 'collection-pass-cleanup-timeout' { param($c,$r) $c.unprovision_exit = 124 }
    Test-HandoffFixture 'collection-pass-cleanup-contract-error' { param($c,$r) $c.unprovision_exit = 2 } $false $true
    Test-HandoffFixture 'string-exit-not-numeric' { param($c,$r) $c.unprovision_exit = '0' }
    Test-HandoffFixture 'missing-control' { param($c,$r) $c.Clear() }
    Test-HandoffFixture 'duplicated-control-stage' { param($c,$r) $c.stages += $c.stages[0] }
    Test-HandoffFixture 'missing-unprovision' { param($c,$r) $r.Clear() }
    Test-HandoffFixture 'corrupt-receipt' { param($c,$r) $r.Clear(); '[' | Set-Content -LiteralPath $receiptPath }
    Test-HandoffFixture 'wrong-schema' { param($c,$r) $r.schema = 'lookalike/v1' }
    Test-HandoffFixture 'wrong-operation' { param($c,$r) $r.operation = 'provision' }
    Test-HandoffFixture 'wrong-origin' { param($c,$r) $r.source.repo_url = 'https://github.com/example/another' }
    Test-HandoffFixture 'wrong-checkout' { param($c,$r) $r.source.checkout_rev = '2' * 40 }
    Test-HandoffFixture 'wrong-expected-rev' { param($c,$r) $r.source.expected_rev = '2' * 40 }
    Test-HandoffFixture 'report-only' { param($c,$r) $r.inputs.cleanup_mode = 'ReportOnly' }
    Test-HandoffFixture 'receipt-error' { param($c,$r) $r.status = 'error'; $r.exit_code = 1 }
    Test-HandoffFixture 'receipt-contract-error' { param($c,$r) $r.status = 'error'; $r.exit_code = 2 } $false $true
    Test-HandoffFixture 'residue' { param($c,$r) $r.cleanup.leftovers = @('fixture') }
    Test-HandoffFixture 'cleanup-errors' { param($c,$r) $r.cleanup.errors = @('fixture') }
    Test-HandoffFixture 'missing-errors-array' { param($c,$r) $r.cleanup.Remove('errors') }
    Test-HandoffFixture 'missing-residue-stage' { param($c,$r) $r.cleanup.stages = @() }
    Test-HandoffFixture 'failed-residue-stage' { param($c,$r) $r.cleanup.stages[0].status = 'error' }

    $state = [pscustomobject]@{
        schema = 'upstream-sysvad-comparison/v1'
        status = 'pass'
        cleanup = [pscustomobject]@{ attempted = $true; problems = @() }
        stages = @([pscustomobject]@{ stage = 'cleanup'; status = 'ok' })
    }
    Assert-Decision ((Get-RvfUpstreamCleanupObservation $state).status -eq 'ok') 'upstream clean'
    $state.cleanup.problems = @('fixture')
    Assert-Decision ((Get-RvfUpstreamCleanupObservation $state).status -eq 'error') 'upstream acquisition pass is not cleanup pass'
    $state.cleanup.problems = @()
    $state.cleanup.attempted = $false
    Assert-Decision ((Get-RvfUpstreamCleanupObservation $state).status -eq 'error') 'upstream cleanup not attempted'
    "$script:count Green fixtures; no device activity"
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
