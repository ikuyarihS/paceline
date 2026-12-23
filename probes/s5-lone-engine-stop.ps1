# Probe: The stop-file rule for an engine run on its own (`paceline.exe engine`,
# no launcher of this session): it judges a stop file it finds once, at its own start. Dropped:
# one written before it started, and one stamped later than now (written before the clock was set
# back). Obeyed: one written after it started.
# Cases (real release binaries, own scratch root each):
#   old     stop file stamped 60 min back, then the engine starts: runs on, file dropped, 1 event;
#           a fresh stop then stops it (exit 0: no launcher to read 5)
#   future  stop file stamped 60 min ahead, then the engine starts: runs on, file dropped, 1 event;
#           a fresh stop then stops it
#   fresh   the engine starts, a stop is written 300 ms later: it stops, no stale event
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47644
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline.exe")) { "unmeasured: no launcher at $Bin"; exit 2 }
function New-Root([string]$case) {
  $r = Join-Path $Scratch ("s5-$case-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
  New-Item -ItemType Directory -Force "$r\data\store", "$r\state" | Out-Null
  Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $r
  "{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$r\data\config.json"
# day-1 defaults act (power plan, game hold of governor2's jobs): every acting part is off here; own mutex names and
# bus port, because the owner's running Paceline holds the default ones
$env:PACELINE_INSTANCE = Split-Path $r -Leaf
  $r
}
function Get-Own([string]$r) { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($r + '\', 'OrdinalIgnoreCase') }) }
function Get-StaleEvents([string]$r) { $f = Get-ChildItem "$r\data" -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match 'events' }; @($f | Get-Content -ErrorAction SilentlyContinue | Select-String 'stale stop').Count }
function Start-Lone([string]$r) { Start-Process "$r\paceline.exe" -ArgumentList 'engine' -WindowStyle Hidden -PassThru -RedirectStandardOutput "$r\engine.out" -RedirectStandardError "$r\engine.err" }
function Wait-Exit($p, [int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec -and -not $p.HasExited) { Start-Sleep -Milliseconds 300 }; $p.HasExited }
$roots = @()
try {
  foreach ($case in 'old', 'future') {
    $r = New-Root $case; $roots += $r
    'stop' | Set-Content "$r\state\stop"
    $shift = if ($case -eq 'old') { -60 } else { 60 }
    (Get-Item "$r\state\stop").LastWriteTime = (Get-Date).AddMinutes($shift)
    $p = Start-Lone $r
    Start-Sleep 6
    "$case t=6s alive=$(-not $p.HasExited) stopfile=$(Test-Path "$r\state\stop") staleEvents=$(Get-StaleEvents $r)"
    Test-Row (-not $p.HasExited) "$case : the lone engine runs on (a stop stamped $shift min from now is not a request to it)"
    Test-Row (-not (Test-Path "$r\state\stop")) "$case : the stale stop file was dropped"
    Test-Row ((Get-StaleEvents $r) -eq 1) "$case : one 'stale stop file ignored at start' event"
    if ($true) { # every lone case: a fresh stop ends it (also frees the one-engine mutex for the next case)
      & "$r\paceline.exe" stop
      $gone = Wait-Exit $p 20
      "$case after fresh stop: exited=$gone out=[$((Get-Content "$r\engine.out" -ErrorAction SilentlyContinue) -join ' ')]"
      Test-Row ($gone -and ((Get-Content "$r\engine.out" -ErrorAction SilentlyContinue) -join ' ') -match 'engine exited 0') "$case : a stop written after the start stops it (engine exited 0)"
    }
  }
  $r = New-Root 'fresh'; $roots += $r
  $p = Start-Lone $r
  Start-Sleep -Milliseconds 300
  & "$r\paceline.exe" stop
  $gone = Wait-Exit $p 20
  "fresh: exited=$gone out=[$((Get-Content "$r\engine.out" -ErrorAction SilentlyContinue) -join ' ')] stopfile=$(Test-Path "$r\state\stop") staleEvents=$(Get-StaleEvents $r)"
  Test-Row ($gone -and ((Get-Content "$r\engine.out" -ErrorAction SilentlyContinue) -join ' ') -match 'engine exited 0') 'fresh : a stop written 300 ms after the start stops it (engine exited 0)'
  Test-Row ((Get-StaleEvents $r) -eq 0) 'fresh : no stale stop event'
  Test-Row (-not (Test-Path "$r\state\stop")) 'fresh : stop file consumed'
} finally {
  foreach ($r in $roots) { foreach ($q in Get-Own $r) { taskkill /PID $q.ProcessId /F 2>$null | Out-Null } }
}
if ($fail.Count) { "S5 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S5 PASS'; exit 0 }