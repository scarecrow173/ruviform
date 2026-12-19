# Offline fixture for review/CI. Never loads, installs, or provisions a driver.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/RvfSysVadHandoff.ps1"
. "$PSScriptRoot/RvfSysVadResidue.ps1"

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
        os_state = @{ instance_id = 'ROOT\MEDIA\0001'; inf_published = 'oem19.inf' }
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

    Test-HandoffFixture 'receipt-without-device-identity' { param($c,$r) $r.os_state.Remove('instance_id') }
    Test-HandoffFixture 'receipt-without-published-inf' { param($c,$r) $r.os_state.Remove('inf_published') }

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
    $driverClear = { [pscustomobject]@{ Driver = 'oem2.inf'; OriginalFileName = 'C:\Windows\Store\unrelated.inf' } }
    $deviceClear = { [pscustomobject]@{ InstanceId = 'ROOT\MEDIA\0077' } }
    $hardwareClear = {
        param($id)
        [pscustomobject]@{ InstanceId = $id; KeyName = 'DEVPKEY_Device_HardwareIds'; Type = 'StringList'; Data = @('ROOT\Unrelated') }
    }
    function Test-ResidueFixture([string]$Name, [string]$Status, [string]$Reason, $Drivers = $driverClear,
        $Devices = $deviceClear, $HardwareIds = $hardwareClear) {
        $r = Get-RvfSysVadResidue -InstanceId 'ROOT\MEDIA\0001' -PublishedInf 'oem19.inf' `
            -ReadDrivers $Drivers -ReadDevices $Devices -ReadHardwareIds $HardwareIds
        Assert-Decision ($r.status -eq $Status -and $r.detail.Contains($Reason)) "$Name ($($r.detail))"
    }
    Test-ResidueFixture 'independent inventories both succeeded' 'clear' 'DRIVER_STORE_OBSERVED_CLEAR'
    Test-ResidueFixture 'driver-store terminating error' 'unavailable' 'DRIVER_STORE_QUERY_FAILED' { throw 'fixture' }
    Test-ResidueFixture 'driver-store emits rows then errors' 'unavailable' 'DRIVER_STORE_QUERY_FAILED' { & $driverClear; Write-Error 'fixture' }
    Test-ResidueFixture 'driver-store has no rows' 'unavailable' 'DRIVER_STORE_EMPTY' { }
    Test-ResidueFixture 'driver-store has corrupt row' 'unavailable' 'DRIVER_STORE_ROW_INVALID' { [pscustomobject]@{ Driver = 'oem2.inf' } }
    Test-ResidueFixture 'recorded INF still installed' 'residue' 'RVF_DRIVER_STORE_RESIDUE' {
        [pscustomobject]@{ Driver = 'OEM19.inf'; OriginalFileName = 'unanticipated.inf' }
    }
    Test-ResidueFixture 'product INF remains under another published name' 'residue' 'RVF_DRIVER_STORE_RESIDUE' {
        [pscustomobject]@{ Driver = 'oem123.inf'; OriginalFileName = 'C:\Windows\Store\RvfVirtualAudio.inf' }
    }
    Test-ResidueFixture 'device enumeration error' 'unavailable' 'DEVNODE_QUERY_FAILED' $driverClear { throw 'fixture' }
    Test-ResidueFixture 'device enumeration has no rows' 'unavailable' 'DEVNODE_INVENTORY_EMPTY' $driverClear { }
    Test-ResidueFixture 'device enumeration malformed' 'unavailable' 'DEVNODE_ROW_INVALID' $driverClear { [pscustomobject]@{ Device = 'invalid' } }
    Test-ResidueFixture 'recorded instance still exists but is not present' 'residue' 'RVF_DEVNODE_INSTANCE_RESIDUE' $driverClear {
        [pscustomobject]@{ InstanceId = 'ROOT\MEDIA\0001'; Present = $false }
    }
    Test-ResidueFixture 'hardware-ID query errors after enumeration' 'unavailable' 'DEVNODE_HARDWARE_ID_QUERY_FAILED' $driverClear $deviceClear { throw 'fixture' }
    Test-ResidueFixture 'hardware-ID query has no rows' 'unavailable' 'DEVNODE_HARDWARE_ID_RESULT_INVALID' $driverClear $deviceClear { }
    Test-ResidueFixture 'hardware-ID query gives corrupt data instead of a string list' 'unavailable' 'DEVNODE_HARDWARE_ID_RESULT_INVALID' $driverClear $deviceClear {
        param($id)
        [pscustomobject]@{ InstanceId = $id; KeyName = 'DEVPKEY_Device_HardwareIds'; Type = 'StringList'; Data = 'corrupt' }
    }
    Test-ResidueFixture 'hardware-ID query gives another device' 'unavailable' 'DEVNODE_HARDWARE_ID_RESULT_INVALID' $driverClear $deviceClear {
        [pscustomobject]@{ InstanceId = 'ROOT\MEDIA\0088'; KeyName = 'DEVPKEY_Device_HardwareIds'; Type = 'StringList'; Data = @('ROOT\Unrelated') }
    }
    Test-ResidueFixture 'product hardware ID remains under another instance' 'residue' 'RVF_DEVNODE_HARDWARE_ID_RESIDUE' $driverClear $deviceClear {
        param($id)
        [pscustomobject]@{ InstanceId = $id; KeyName = 'DEVPKEY_Device_HardwareIds'; Type = 'StringList'; Data = @('ROOT\RvfVirtualAudio') }
    }
    "$script:count Green fixtures; no device activity"
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
