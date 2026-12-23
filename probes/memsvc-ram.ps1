# Memory helper (paceline-memsvc) footprint: starts `paceline-memsvc serve` hidden, samples its own
# process (working set = what helper_status.ram_mb reports, and private bytes) once a second, then
# ends that process by its pid. Prints "MEMSVC RAM samples=<n> ws_mb avg=<a> max=<m> private_mb max=<p>".
# Exit 0 = measured, 2 = unmeasured (binary missing or it did not stay up).
param([string]$Exe = (Join-Path $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }) 'paceline-memsvc.exe'), [int]$Seconds = 20)
if (-not (Test-Path $Exe)) { "unmeasured: $Exe missing (cargo build --release)"; exit 2 }
$p = Start-Process -FilePath $Exe -ArgumentList 'serve' -WindowStyle Hidden -PassThru
$ws = @(); $pv = @()
try {
    Start-Sleep -Seconds 2
    for ($i = 0; $i -lt $Seconds; $i++) {
        $g = Get-Process -Id $p.Id -ErrorAction SilentlyContinue
        if (-not $g) { break }
        $ws += $g.WorkingSet64 / 1MB; $pv += $g.PrivateMemorySize64 / 1MB
        Start-Sleep -Seconds 1
    }
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -Confirm:$false }
}
if ($ws.Count -lt 3) { "unmeasured: the helper exited after $($ws.Count) samples"; exit 2 }
$m = $ws | Measure-Object -Average -Maximum
"MEMSVC RAM machine=$env:COMPUTERNAME samples=$($ws.Count) ws_mb avg={0:N1} max={1:N1} private_mb max={2:N1}" -f $m.Average, $m.Maximum, ($pv | Measure-Object -Maximum).Maximum
exit 0