# Comparison-only post-unprovision proof. No changes to drivers/devices.
# Queries use typed Windows PowerShell providers, not localized table text.
function Get-RvfSysVadResidue {
    param(
        [Parameter(Mandatory)][string]$InstanceId,
        [Parameter(Mandatory)][string]$PublishedInf,
        [scriptblock]$ReadDrivers = { Get-WindowsDriver -Online -All -ErrorAction Stop },
        [scriptblock]$ReadDevices = { Get-PnpDevice -ErrorAction Stop },
        [scriptblock]$ReadHardwareIds = {
            param([string]$Id)
            Get-PnpDeviceProperty -InstanceId $Id -KeyName 'DEVPKEY_Device_HardwareIds' -ErrorAction Stop
        }
    )
    $ErrorActionPreference = 'Stop'
    $store = @{ status = 'unavailable'; detail = 'DRIVER_STORE_QUERY_FAILED'; count = $null }
    try {
        $rows = @(& $ReadDrivers)
        $store.count = $rows.Count
        if ($rows.Count -eq 0) {
            $store.detail = 'DRIVER_STORE_EMPTY'
        } elseif (@($rows | Where-Object {
            $_.Driver -isnot [string] -or $_.Driver -notmatch '^[^\\/\r\n]+[.]inf$' -or
            $_.OriginalFileName -isnot [string] -or $_.OriginalFileName -notmatch '[.]inf$'
        }).Count) {
            $store.detail = 'DRIVER_STORE_ROW_INVALID'
        } elseif (@($rows | Where-Object {
            $_.Driver -ieq $PublishedInf -or $_.OriginalFileName -match '(^|[\\/])rvfvirtualaudio[.]inf$'
        }).Count) {
            $store.status = 'residue'
            $store.detail = 'RVF_DRIVER_STORE_RESIDUE'
        } else {
            $store.status = 'clear'
            $store.detail = 'DRIVER_STORE_OBSERVED_CLEAR'
        }
    } catch { }

    $devices = @{ status = 'unavailable'; detail = 'DEVNODE_QUERY_FAILED'; count = $null; hardware_id_queries = 0 }
    try {
        # No -PresentOnly: an unstarted/non-present devnode is still residue.
        $rows = @(& $ReadDevices)
        $devices.count = $rows.Count
        if ($rows.Count -eq 0) {
            $devices.detail = 'DEVNODE_INVENTORY_EMPTY'
        } elseif (@($rows | Where-Object { $_.InstanceId -isnot [string] -or $_.InstanceId -notmatch '^[^\\]+\\[^\\]+\\[^\\]+$' }).Count) {
            $devices.detail = 'DEVNODE_ROW_INVALID'
        } elseif (@($rows | Where-Object { $_.InstanceId -ieq $InstanceId }).Count) {
            $devices.status = 'residue'
            $devices.detail = 'RVF_DEVNODE_INSTANCE_RESIDUE'
        } else {
            $devices.status = 'clear'
            $devices.detail = 'DEVNODE_INVENTORY_OBSERVED_CLEAR'
            foreach ($node in $rows | Where-Object { $_.InstanceId -like 'ROOT\*' }) {
                $devices.hardware_id_queries++
                # Save the fail-closed state before any command that can throw.
                $devices.status = 'unavailable'
                $devices.detail = 'DEVNODE_HARDWARE_ID_QUERY_FAILED'
                $props = @(& $ReadHardwareIds $node.InstanceId)
                if ($props.Count -ne 1 -or $props[0].InstanceId -ine $node.InstanceId -or
                    $props[0].KeyName -cne 'DEVPKEY_Device_HardwareIds' -or
                    $props[0].Type -cne 'StringList' -or $props[0].Data -isnot [array] -or
                    -not $props[0].Data.Count -or @($props[0].Data | Where-Object { $_ -isnot [string] -or [string]::IsNullOrWhiteSpace($_) }).Count) {
                    $devices.detail = 'DEVNODE_HARDWARE_ID_RESULT_INVALID'
                    break
                }
                if ($props[0].Data -icontains 'ROOT\RvfVirtualAudio') {
                    $devices.status = 'residue'
                    $devices.detail = 'RVF_DEVNODE_HARDWARE_ID_RESIDUE'
                    break
                }
                $devices.status = 'clear'
                $devices.detail = 'DEVNODE_INVENTORY_OBSERVED_CLEAR'
            }
        }
    } catch { }

    $result = if ($store.status -eq 'residue' -or $devices.status -eq 'residue') { 'residue' }
        elseif ($store.status -eq 'clear' -and $devices.status -eq 'clear') { 'clear' }
        else { 'unavailable' }
    return @{
        status = $result; detail = "$($store.detail); $($devices.detail)"
        driver_store = $store; devnodes = $devices
    }
}
