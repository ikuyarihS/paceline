# Probe: what uses the CPU (the top processes, where they come from, their priority and cores).
# PacelineApp.exe --sample-procs <file> --secs N writes the busy card's numbers as
# JSON (src/app/window/procs.rs); this probe checks them against Windows' own counters, Task Manager's math.
#   total     the machine's busy share agrees with 100 - \Processor(_Total)\% Idle Time over the same window
#             (within 10 points, best of 3: the two windows are not the same instant)
#   adds-up   the exe groups plus the "short-lived and ended" share add up to the total, in cores
#   cores     one bar per logical core (= [Environment]::ProcessorCount); their average is the total
#   grouped   one row per exe name, with the process count (svchost.exe counts many); System is in the list even
#             though no handle can be opened on it (protected and system processes included)
#   measured  a busy loop the probe starts inside the window (its own copy of cmd.exe, under a scratch name) shows
#             up with its CPU in cores, its path and its priority
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid; no suspend, no HKCU.
param(
  [string]$App = '',
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' })
)
$ErrorActionPreference = 'Stop'
if (-not $App) { $App = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }) }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$App\PacelineApp.exe")) { "unmeasured: no built app at $App (cargo build --release)"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$D = Join-Path $Scratch "s12-$id"
New-Item -ItemType Directory -Force $D | Out-Null
Copy-Item "$env:SystemRoot\System32\cmd.exe" "$D\s12busy.exe"
function Start-Hidden([string]$file, [string]$argv) {
  $si = New-Object Diagnostics.ProcessStartInfo $file, $argv
  $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
  [Diagnostics.Process]::Start($si)
}
function Invoke-Sample([string]$out, [int]$secs) {
  $p = Start-Hidden "$App\PacelineApp.exe" "--sample-procs `"$out`" --secs $secs"
  @{ P = $p }
}
$busy = $null
try {
  # total: three tries, each with the idle counter over the same window
  $best = 999; $last = $null
  for ($i = 1; $i -le 3 -and $best -gt 10; $i++) {
    $out = "$D\total-$i.json"
    $s = Invoke-Sample $out 4
    $c = Get-Counter '\Processor(_Total)\% Idle Time' -SampleInterval 4 -MaxSamples 1
    if (-not $s.P.WaitForExit(30000)) { $s.P.Kill(); Test-Row $false 'total: --sample-procs did not finish in 30 s'; break }
    if ($s.P.ExitCode -ne 0 -or -not (Test-Path $out)) { Test-Row $false "total: --sample-procs exit $($s.P.ExitCode), no result ($($s.P.StandardError.ReadToEnd().Trim()))"; break }
    $j = Get-Content $out -Raw | ConvertFrom-Json
    $idle = $c.CounterSamples[0].CookedValue
    $diff = [math]::Abs($j.total_pct - (100 - $idle))
    "     try $i : Paceline $([math]::Round($j.total_pct,1))%, 100 - idle time $([math]::Round(100 - $idle,1))%"
    if ($diff -lt $best) { $best = $diff; $last = $j }
  }
  if ($last) {
    Test-Row ($best -le 10) "total: busy share within 10 points of 100 - % Idle Time (closest $([math]::Round($best,1)))"
    $j = $last
    $n = [Environment]::ProcessorCount
    $sum = ($j.groups | Measure-Object -Property cores -Sum).Sum + $j.other_cores
    $totCores = $j.total_pct * $j.cores / 100
    Test-Row ([math]::Abs($sum - $totCores) -le [math]::Max(0.05, $totCores * 0.01)) "adds-up: groups $([math]::Round($sum - $j.other_cores,2)) + short-lived $([math]::Round($j.other_cores,2)) = $([math]::Round($sum,2)) of $([math]::Round($totCores,2)) cores"
    $avg = ($j.core_pct | Measure-Object -Average).Average
    Test-Row ($j.cores -eq $n -and @($j.core_pct).Count -eq $n) "cores: $(@($j.core_pct).Count) core bars, $($j.cores) cores, machine has $n"
    Test-Row ([math]::Abs($avg - $j.total_pct) -le 3) "cores: per-core average $([math]::Round($avg,1))% vs total $([math]::Round($j.total_pct,1))%"
    $names = @($j.groups | ForEach-Object { $_.name.ToLowerInvariant() })
    Test-Row ($names.Count -eq @($names | Select-Object -Unique).Count) "grouped: one row per exe name ($($names.Count) rows)"
    $svc = @($j.groups | Where-Object { $_.name -eq 'svchost.exe' })
    Test-Row ($svc.Count -eq 1 -and $svc[0].count -gt 1) "grouped: svchost.exe is one row counting $($svc[0].count) processes"
    $sys = @($j.groups | Where-Object { $_.name -eq 'System' })
    Test-Row ($sys.Count -eq 1 -and $sys[0].cat -eq 'system') 'grouped: System (protected, no handle) is in the list, as Windows'
  }
  # measured: a busy loop started inside the sampling window is counted with all its CPU
  $out = "$D\busy.json"
  $s = Invoke-Sample $out 5
  Start-Sleep -Milliseconds 1500
  $busy = Start-Hidden "$D\s12busy.exe" '/d /c "for /L %i in (1,1,2000000000) do @set x=%i"'
  try { $busy.PriorityClass = 'Normal' } catch {}
  if (-not $s.P.WaitForExit(30000)) { $s.P.Kill() }
  $busy.Refresh(); $prio = "$($busy.PriorityClass)"; $busy.Kill(); $busy.WaitForExit(5000) | Out-Null
  $cpu = $busy.TotalProcessorTime.TotalSeconds
  if ($s.P.ExitCode -eq 0 -and (Test-Path $out)) {
    $j = Get-Content $out -Raw | ConvertFrom-Json
    $b = @($j.groups | Where-Object { $_.name -eq 's12busy.exe' })
    $got = if ($b.Count) { $b[0].cores * $j.secs } else { -1 }
    Test-Row ($b.Count -eq 1 -and $cpu -ge 0.5 -and [math]::Abs($got - $cpu) -le 0.5) "measured: s12busy.exe used $([math]::Round($got,2)) s of CPU in the window by Paceline, $([math]::Round($cpu,2)) s by Windows (started inside the window, ended just after)"
    Test-Row ($b.Count -eq 1 -and $b[0].path -eq "$D\s12busy.exe") "measured: from where = $(if ($b.Count) { $b[0].path })"
    $want = @{ Idle = 'Low'; BelowNormal = 'Below normal'; Normal = 'Normal'; AboveNormal = 'Above normal'; High = 'High'; RealTime = 'Realtime' }[$prio]
    Test-Row ($b.Count -eq 1 -and $b[0].priority -eq $want -and $b[0].count -eq 1) "measured: priority $(if ($b.Count) { $b[0].priority }) (Windows: $prio), $(if ($b.Count) { $b[0].count }) process"
  } else { Test-Row $false "measured: --sample-procs exit $($s.P.ExitCode)" }
}
finally {
  if ($busy -and -not $busy.HasExited) { $busy.Kill(); $busy.WaitForExit(5000) | Out-Null }
  Remove-Item -Recurse -Force $D -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S12 FAIL: $($fail.Count) row(s)"; exit 1 }
'S12 PASS'; exit 0