param(
    [Parameter(Mandatory = $true)]
    [string]$Os
)

# rf#1118 CPAL raw probe controller。native-wasapi-scheduling-probe と
# 同じ copy 契約で、vendored CPAL 内診断フックが記録した raw event 系列と
# case summary を `cpal-wasapi-probe-$Os` へ集約する。fail-closed 判定は
# workflow stage が所有し、この controller は cargo 出力・exit code・
# copy 件数を忠実に surface して常に 0 で終了する。

$ErrorActionPreference = 'Continue'
$collect = "cpal-wasapi-probe-$Os"
New-Item -ItemType Directory -Force $collect | Out-Null

$out = @(& mise exec -- cargo test -p ruviform-audio-test --test cpal_wasapi_clock_probe cpal_wasapi_scheduling_probe -- --ignored --test-threads=1 --nocapture 2>&1)
$testExit = $LASTEXITCODE
foreach ($line in $out) { "$line" }
"cpal_probe_exit=$testExit"

$copied = 0
$copyFailures = 0
foreach ($line in $out) {
    $text = "$line"
    if ($text -match '^run_metadata_path:\s*(.+?)\s*$') {
        $source = $Matches[1]
        try {
            if (-not (Test-Path -LiteralPath $source)) { throw "run metadata source missing: $source" }
            Copy-Item -LiteralPath $source -Destination $collect -Force -ErrorAction Stop
            $copied += 1
            "copied_run_metadata=$source"
        } catch {
            $copyFailures += 1
            "copy_error=run_metadata: $($_.Exception.Message)"
        }
    }
    if ($text -match '^cpal_wasapi_probe_artifact:\s*case=(\S+)\s+events=(.+?)\s+summary=(.+?)\s*$') {
        $case = $Matches[1]
        foreach ($source in @($Matches[2], $Matches[3])) {
            try {
                if (-not (Test-Path -LiteralPath $source)) { throw "artifact source missing: $source" }
                Copy-Item -LiteralPath $source -Destination $collect -Force -ErrorAction Stop
                $copied += 1
                "copied_artifact=${case}:$source"
            } catch {
                $copyFailures += 1
                "copy_error=${case}: $($_.Exception.Message)"
            }
        }
    }
}
"cpal_probe_copied=$copied"
"cpal_probe_copy_failures=$copyFailures"

# The workflow owns fail-closed stage classification. This controller exits
# zero after faithfully surfacing cargo output, exit code, and copy counts.
exit 0
