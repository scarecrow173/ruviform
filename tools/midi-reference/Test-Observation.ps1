$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Loopback.ps1"

$header = @('test loopback_round_trip ... RF762 arch x86_64', 'RF762 enum 1 1',
    'RF762 declared_domain 7', 'RF762 counts 4 0 0')
$events = @('RF762 event 0 10 7 Carried 1 1000', 'RF762 event 1 40 7 Carried 1 1000',
    'RF762 event 2 70 7 Carried 1 1000', 'RF762 event 3 70 7 Carried 1 1000')
$pass = Read-LoopbackObservation ($header + $events + 'RF762 complete') 0 'x86_64'
if (-not $pass.oracle_completed -or -not $pass.ordered_subsequence -or
    -not $pass.domain_matches_declaration -or -not $pass.carried_provenance -or
    -not $pass.ticks_nondecreasing -or ($pass.adjacent_delta_ticks -join ',') -ne '30,30,0') {
    throw 'A complete ordered stream must preserve the same-domain deltas, including zero.'
}
$unordered = Read-LoopbackObservation ($header + $events[1,0,2,3]) 101 'x86_64'
if ($unordered.expected_payloads_seen -ne 4 -or $unordered.ordered_subsequence -ne $false -or
    $unordered.ticks_nondecreasing -ne $false -or $unordered.oracle_completed) {
    throw 'Delivery, order, monotonicity and verifier completion must remain separate.'
}
$changedDomain = Read-LoopbackObservation ($header + $events[0] + 'RF762 event 1 40 8 Derived 1 1000') 101 'x86_64'
if ($changedDomain.domain_matches_declaration -ne $false -or $changedDomain.carried_provenance -ne $false -or
    $null -ne $changedDomain.adjacent_delta_ticks -or $null -ne $changedDomain.ticks_nondecreasing) {
    throw 'Do not derive tick deltas across domains or hide stamp deviations.'
}
$absent = Read-LoopbackObservation @('RF762 arch x86_64', 'RF762 enum 0 0') 0 'x86_64'
if ($absent.oracle_completed -or $null -ne $absent.sent -or
    -not (Test-LoopbackPortCount @{ expected_arch = 'x86_64' } $absent 0) -or
    (Test-LoopbackPortCount @{ expected_arch = 'aarch64' } $absent 0)) {
    throw 'An enumeration-only exit is not a round-trip, and cannot substitute for another architecture.'
}
'Observation contract passed.'
