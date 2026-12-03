# Keep the 11.3 GiB gpt-oss-20b download alive until it finishes.
# `nexus download` is resumable: every restart continues from the .part on disk.
# A single-shot process silently stopped once, so this loop re-runs it on any
# non-zero exit (network drop, killed process) and stops only on success.

$ErrorActionPreference = "Continue"
$dir = "D:\GitHub Desktop\Nexus"
$exe = Join-Path $dir "target\debug\nexus.exe"
$log = Join-Path $dir ".local-data\logs\download-20b.log"
$env:NEXUS_DATA_DIR = Join-Path $dir ".local-data"

$attempt = 0
while ($true) {
    $attempt++
    "[loop] attempt $attempt starting $(Get-Date -Format o)" | Out-File -Append -Encoding utf8 $log
    & $exe download gpt-oss-20b *>> $log
    $code = $LASTEXITCODE
    "[loop] attempt $attempt exited with $code $(Get-Date -Format o)" | Out-File -Append -Encoding utf8 $log
    if ($code -eq 0) {
        "[loop] download reported success; stopping" | Out-File -Append -Encoding utf8 $log
        break
    }
    Start-Sleep -Seconds 15
}
