# Probe: A crash while the engine obeys a stop (after the stop was read, before the
# undo finished) must not lose the stop: the engine the launcher restarts must obey it.
# Needs a build with the probe-only cargo feature `probe-faults`:
#   cargo build --release --features probe-faults --target-dir <dir> --bins
# PACELINE_PROBE_FAULT=mid-undo makes the engine abort once at that step (engine::probe_fault).
# Expect: the fault fired, the launcher restarted the engine, it undid and exited 5, launcher
# and starter quit (starter exit 0), the stop file is consumed.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47643
)
$Name = 's4-midundo'
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
$R = Join-Path $Scratch ($Name + '-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force "$R\data\store", "$R\state" | Out-Null
Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $R
"{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$R\data\config.json"
# day-1 defaults act (power plan, game hold of governor2's jobs): every acting part is off here; own mutex names and
# bus port, because the owner's running Paceline holds the default ones
$env:PACELINE_INSTANCE = Split-Path $R -Leaf
function Get-Mine { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($R + '\', 'OrdinalIgnoreCase') }) }
function Show-Mine { (Get-Mine | ForEach-Object { "$($_.ProcessId):$($_.Name -replace '\.exe$','')" }) -join ', ' }
function Get-Engine($starterId) { Get-Mine | Where-Object { $_.Name -eq 'paceline-engine.exe' -and $_.ProcessId -ne $starterId } }
function Wait-Gone([int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec -and @(Get-Mine).Count -gt 0) { Start-Sleep -Milliseconds 500 }; [int]$t.Elapsed.TotalSeconds }
function Get-StopEvents { $f = Get-ChildItem "$R\data" -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match 'events' }; @($f | Get-Content -ErrorAction SilentlyContinue | Select-String 'stale stop').Count }$starter = $null
$env:PACELINE_PROBE_FAULT = 'mid-undo'
try {
  $starter = Start-Process "$R\paceline-engine.exe" -ArgumentList 'run' -WindowStyle Hidden -PassThru
  Start-Sleep 6
  $eng = @(Get-Engine $starter.Id)
  if ($eng.Count -ne 1) { "unmeasured: expected one engine at t=6s, saw [$(Show-Mine)]"; exit 2 }
  & "$R\paceline.exe" stop
  $t = [Diagnostics.Stopwatch]::StartNew()
  while ($t.Elapsed.TotalSeconds -lt 10 -and -not (Test-Path "$R\state\fault-mid-undo")) { Start-Sleep -Milliseconds 200 }
  if (-not (Test-Path "$R\state\fault-mid-undo")) { "unmeasured: the fault never fired (build without probe-faults?) alive=[$(Show-Mine)]"; exit 2 }
  Start-Sleep 1
  "engine crashed mid-undo: alive=[$(Show-Mine)] stopfile=$(Test-Path "$R\state\stop")"
  $took = Wait-Gone 40
  "after ${took}s: alive=[$(Show-Mine)]"
  Test-Row (@(Get-Mine).Count -eq 0) 'the session ended on the stop after the crash (no starter, launcher or engine left)'
  Test-Row ($starter.HasExited -and $starter.ExitCode -eq 0) "starter exit 0 (got $(if ($starter.HasExited) { $starter.ExitCode } else { 'running' }))"
  Test-Row (-not (Test-Path "$R\state\stop")) 'stop file consumed'
} finally {
  Remove-Item Env:PACELINE_PROBE_FAULT -ErrorAction SilentlyContinue
  foreach ($p in Get-Mine) { taskkill /PID $p.ProcessId /F 2>$null | Out-Null }
}
if ($fail.Count) { "S4 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S4 PASS'; exit 0 }