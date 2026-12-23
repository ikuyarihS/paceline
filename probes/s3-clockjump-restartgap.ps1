# Probe: A stop asked in a restart gap (engine crashed, launcher waiting 10 s to
# restart it) after the wall clock jumped backward must still stop the session. The jump is stood
# in for by the stop file's time: written now, then set $JumpMin minutes back, exactly what a
# clock set back by that much before `paceline stop` leaves (the system clock is never touched).
# Expect: the restarted engine obeys the stop (undo, exit 5), the launcher and starter quit
# (starter exit 0), the stop file is consumed, no "stale stop" event.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47642,
  [int]$JumpMin = 60
)
$Name = 's3-clockjump'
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
try {
  $starter = Start-Process "$R\paceline-engine.exe" -ArgumentList 'run' -WindowStyle Hidden -PassThru
  Start-Sleep 6
  $eng = @(Get-Engine $starter.Id)
  if ($eng.Count -ne 1) { "unmeasured: expected one engine at t=6s, saw [$(Show-Mine)]"; exit 2 }
  taskkill /PID $eng[0].ProcessId /F | Out-Null
  Start-Sleep 1
  "restart gap: [$(Show-Mine)]"
  & "$R\paceline.exe" stop
  (Get-Item "$R\state\stop").LastWriteTime = (Get-Date).AddMinutes(-$JumpMin)
  "stop written in the gap, clock $JumpMin min behind"
  $took = Wait-Gone 40
  "after ${took}s: alive=[$(Show-Mine)]"
  Test-Row (@(Get-Mine).Count -eq 0) 'the session ended on the stop (no starter, launcher or engine left)'
  Test-Row ($starter.HasExited -and $starter.ExitCode -eq 0) "starter exit 0 (got $(if ($starter.HasExited) { $starter.ExitCode } else { 'running' }))"
  Test-Row (-not (Test-Path "$R\state\stop")) 'stop file consumed'
  Test-Row ((Get-StopEvents) -eq 0) 'no stale stop event'
} finally {
  foreach ($p in Get-Mine) { taskkill /PID $p.ProcessId /F 2>$null | Out-Null }
}
if ($fail.Count) { "S3 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S3 PASS'; exit 0 }