# Read-only evidence checks for the manual upstream-comparison workflow.
function Test-RvfSysVadEvidenceText($Value, [string]$Expected) {
    return ($Value -is [string] -and $Value -ceq $Expected)
}

function Test-RvfSysVadEvidenceExit($Value, [int]$Expected) {
    return (($Value -is [int] -or $Value -is [long]) -and $Value -eq $Expected)
}

function Get-RvfSysVadHandoff {
    param(
        [Parameter(Mandatory)][string]$ControlEvidence,
        [Parameter(Mandatory)][string]$ExpectedSourceRev,
        [Parameter(Mandatory)][string]$ExpectedOrigin
    )

    $decision = @{ ready = $false; contract_error = $false; detail = 'CONTROL_STATE_UNAVAILABLE' }
    try {
        $control = Get-Content -LiteralPath (Join-Path $ControlEvidence 'rvf-control-leg-state.json') -Raw -Encoding UTF8 -ErrorAction Stop |
            ConvertFrom-Json -AsHashtable -ErrorAction Stop
    } catch { return $decision }
    if ($control -isnot [System.Collections.IDictionary] -or
        -not (Test-RvfSysVadEvidenceText $control.schema 'rf1118-rvf-cpal-control-leg/v1')) {
        return $decision
    }

    if (Test-RvfSysVadEvidenceExit $control.unprovision_exit 2) {
        $decision.contract_error = $true
        $decision.detail = 'CONTROL_CLEANUP_CONTRACT_ERROR'
        return $decision
    }
    $decision.detail = 'CONTROL_CLEANUP_FAILED_OR_INCOMPLETE'
    if (-not (Test-RvfSysVadEvidenceExit $control.unprovision_exit 0)) { return $decision }
    $unprovision = @($control.stages | Where-Object { Test-RvfSysVadEvidenceText $_.stage 'unprovision' })
    if ($unprovision.Count -ne 1 -or -not (Test-RvfSysVadEvidenceText $unprovision[0].status 'ok') -or
        -not (Test-RvfSysVadEvidenceExit $unprovision[0].exit_code 0)) { return $decision }

    $decision.detail = 'UNPROVISION_STATE_UNAVAILABLE'
    try {
        $receipt = Get-Content -LiteralPath (Join-Path $ControlEvidence 'rvf-unprovision-evidence/unprovision-state.json') -Raw -Encoding UTF8 -ErrorAction Stop |
            ConvertFrom-Json -AsHashtable -ErrorAction Stop
    } catch { return $decision }
    if ($receipt -isnot [System.Collections.IDictionary] -or
        -not (Test-RvfSysVadEvidenceText $receipt.schema 'rvf-virtual-audio-provisioning/v1') -or
        -not (Test-RvfSysVadEvidenceText $receipt.operation 'unprovision')) { return $decision }

    $decision.detail = 'UNPROVISION_SOURCE_MISMATCH'
    $origin = $receipt.source.repo_url
    if ($ExpectedSourceRev -cnotmatch '^[0-9a-f]{40}$' -or
        -not (Test-RvfSysVadEvidenceText $receipt.source.checkout_rev $ExpectedSourceRev) -or
        -not (Test-RvfSysVadEvidenceText $receipt.source.expected_rev $ExpectedSourceRev) -or
        $origin -isnot [string] -or $origin -notin @($ExpectedOrigin, "$ExpectedOrigin.git")) { return $decision }

    if (Test-RvfSysVadEvidenceExit $receipt.exit_code 2) {
        $decision.contract_error = $true
        $decision.detail = 'CONTROL_CLEANUP_CONTRACT_ERROR'
        return $decision
    }

    $decision.detail = 'FULL_CLEANUP_NOT_PROVEN'
    if (-not (Test-RvfSysVadEvidenceText $receipt.status 'ok') -or
        -not (Test-RvfSysVadEvidenceExit $receipt.exit_code 0) -or
        -not (Test-RvfSysVadEvidenceText $receipt.inputs.cleanup_mode 'Full') -or
        -not (Test-RvfSysVadEvidenceText $receipt.cleanup.mode 'Full') -or
        $receipt.cleanup.errors -isnot [array] -or $receipt.cleanup.errors.Count -ne 0 -or
        $receipt.cleanup.leftovers -isnot [array] -or $receipt.cleanup.leftovers.Count -ne 0) { return $decision }

    $residue = @($receipt.cleanup.stages | Where-Object { Test-RvfSysVadEvidenceText $_.stage 'residue-check' })
    if ($residue.Count -ne 1 -or -not (Test-RvfSysVadEvidenceText $residue[0].status 'ok')) { return $decision }
    $instanceId = $receipt.os_state.instance_id
    $publishedInf = $receipt.os_state.inf_published
    if ($instanceId -isnot [string] -or $instanceId -notmatch '^ROOT\\[^\\]+\\[^\\]+$' -or
        $publishedInf -isnot [string] -or $publishedInf -notmatch '^oem[0-9]+[.]inf$') {
        $decision.detail = 'CLEANUP_TARGET_IDENTITY_MISSING'
        return $decision
    }
    return @{
        ready = $true; contract_error = $false; detail = 'FULL_CLEANUP_RECEIPT_VERIFIED'
        instance_id = $instanceId; published_inf = $publishedInf
    }
}

function Get-RvfUpstreamCleanupObservation {
    param([object]$State)

    $stages = @($State.stages | Where-Object { Test-RvfSysVadEvidenceText $_.stage 'cleanup' })
    if (-not (Test-RvfSysVadEvidenceText $State.schema 'upstream-sysvad-comparison/v1') -or
        $State.cleanup.attempted -isnot [bool] -or -not $State.cleanup.attempted -or
        $State.cleanup.problems -isnot [array] -or $State.cleanup.problems.Count -ne 0 -or
        $stages.Count -ne 1 -or -not (Test-RvfSysVadEvidenceText $stages[0].status 'ok')) {
        return @{ status = 'error'; detail = 'UPSTREAM_CLEANUP_FAILED_OR_UNVERIFIED' }
    }
    return @{ status = 'ok'; detail = 'Existing upstream primitive reported successful cleanup' }
}
