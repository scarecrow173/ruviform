function Write-ReferenceJson($Value, [string]$Path) {
    ConvertTo-Json -InputObject $Value -Depth 20 | Set-Content -LiteralPath $Path -Encoding utf8
}

function Read-LoopbackObservation($Lines, [int]$ExitCode, [string]$ExpectedArch) {
    $observation = [ordered]@{
        process_arch = $null
        exit_code = $ExitCode
        matching_inputs = $null
        matching_outputs = $null
        sent = $null
        dropped = $null
        unsupported_messages = $null
        declared_domain = $null
        events = @()
        expected_payloads_seen = $null
        ordered_subsequence = $null
        domain_matches_declaration = $null
        carried_provenance = $null
        ticks_nondecreasing = $null
        adjacent_delta_ticks = $null
        oracle_completed = $false
    }
    foreach ($line in $Lines) {
        switch -Regex ([string]$line) {
            '(?:^| \.\.\. )RF762 arch (\S+)$' { $observation.process_arch = $Matches[1] }
            '^RF762 enum (\d+) (\d+)$' {
                $observation.matching_inputs = [int]$Matches[1]
                $observation.matching_outputs = [int]$Matches[2]
            }
            '^RF762 declared_domain (\d+)$' { $observation.declared_domain = [uint64]$Matches[1] }
            '^RF762 counts (\d+) (\d+) (\d+)$' {
                $observation.sent = [int]$Matches[1]
                $observation.dropped = [uint64]$Matches[2]
                $observation.unsupported_messages = [uint64]$Matches[3]
            }
            '^RF762 event (-?\d+) (\d+) (\d+) (\S+) (\d+) (\d+)$' {
                $observation.events += [ordered]@{
                    fixture_index = [int]$Matches[1]
                    ticks = [uint64]$Matches[2]
                    domain = [uint64]$Matches[3]
                    provenance = $Matches[4]
                    time_base = "$($Matches[5])/$($Matches[6])"
                }
            }
            '^RF762 complete$' {
                $observation.oracle_completed = $ExitCode -eq 0 -and $observation.process_arch -eq $ExpectedArch
            }
        }
    }
    if ($null -ne $observation.sent) {
        $next = 0
        $indexSet = @($observation.events | ForEach-Object { $_.fixture_index } |
            Where-Object { $_ -in 0..3 } | Sort-Object -Unique)
        $observation.expected_payloads_seen = $indexSet.Count
        foreach ($event in $observation.events) {
            if ($event.fixture_index -eq $next) { $next++ }
        }
        $observation.ordered_subsequence = $next -eq 4
    }
    if ($observation.events.Count -gt 0) {
        $firstEvent = $observation.events[0]
        $observation.domain_matches_declaration = $null -ne $observation.declared_domain -and
            @($observation.events | Where-Object { $_.domain -ne $observation.declared_domain }).Count -eq 0
        $observation.carried_provenance =
            @($observation.events | Where-Object { $_.provenance -cne 'Carried' }).Count -eq 0
        # A cross-domain or cross-time-base subtraction is not a tick delta.
        if (@($observation.events | Where-Object {
            $_.domain -ne $firstEvent.domain -or $_.time_base -ne $firstEvent.time_base
        }).Count -eq 0 -and $observation.events.Count -ge 2) {
            $deltas = @(for ($i = 1; $i -lt $observation.events.Count; $i++) {
                [decimal]$observation.events[$i].ticks - [decimal]$observation.events[$i - 1].ticks
            })
            $observation.adjacent_delta_ticks = $deltas
            $observation.ticks_nondecreasing = @($deltas | Where-Object { $_ -lt 0 }).Count -eq 0
        }
    }
    return $observation
}

function Invoke-LoopbackOracle($Row, [string]$Log, [switch]$EnumerateOnly) {
    $env:RVF_MIDI_REFERENCE_PORT = $Row.port_name
    $env:RVF_MIDI_REFERENCE_ENUM_ONLY = if ($EnumerateOnly) { '1' } else { $null }
    try {
        $lines = @(& mise run test ruviform-midi-device --target $Row.target --test loopback -- -- `
            loopback_round_trip --exact --ignored --nocapture 2>&1)
        $code = $LASTEXITCODE
        $lines | Add-Content -LiteralPath $Log -Encoding utf8
        Read-LoopbackObservation $lines $code $Row.expected_arch
    } finally {
        $env:RVF_MIDI_REFERENCE_ENUM_ONLY = $null
        $env:RVF_MIDI_REFERENCE_PORT = $null
    }
}

function Wait-LoopbackPortCount($Row, [int]$ExpectedCount, [string]$Log) {
    for ($attempt = 1; $attempt -le 10; $attempt++) {
        $observation = Invoke-LoopbackOracle $Row $Log -EnumerateOnly
        if ($observation.exit_code -ne 0 -or $observation.process_arch -ne $Row.expected_arch) { break }
        if ($observation.matching_inputs -eq $ExpectedCount -and $observation.matching_outputs -eq $ExpectedCount) {
            break
        }
        Start-Sleep -Milliseconds 500
    }
    $observation
}

function Test-LoopbackPortCount($Row, $Observation, [int]$ExpectedCount) {
    $Observation.exit_code -eq 0 -and $Observation.process_arch -eq $Row.expected_arch -and
        $Observation.matching_inputs -eq $ExpectedCount -and $Observation.matching_outputs -eq $ExpectedCount
}
