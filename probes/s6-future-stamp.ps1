# Probe: A stop file stamped a little in the future (less than the old 2 s slack)
# when a session starts was written before the clock was set back, so before the session: it must
# be dropped like any stale stop, not obeyed. On NTFS/ReFS the slack is 0 (util::file_time_slack_ms).
# Cases: chain (`paceline-engine.exe run`) with the stop stamped +500, +1000, +1900 ms; an engine
# run on its own (`paceline.exe engine`) with +1000 ms. Expect each: still running at t=8s, the stop
# file dropped, one "stale stop file ignored at start" event; a fresh stop then ends it.
# Exit 0 = pass, 1 = fail, 2 = unmeasured (root volume not NTFS/ReFS, or no binaries).
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47645
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
New-Item -ItemType Directory -Force $Scratch | Out-Null
$fs = (Get-CimInstance Win32_Volume | Where-Object { $_.DriveLetter -and $Scratch.StartsWith($_.DriveLetter, 'OrdinalIgnoreCase') } | Select-Object -First 1).FileSystem
if ($fs -notin 'NTFS', 'ReFS') { "unmeasured: $Scratch is on $fs (2 s slack there by design)"; exit 2 }
function Get-Own([string]$r) { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($r + '\', 'OrdinalIgnoreCase') }) }
function Get-StaleEvents([string]$r) { $f = Get-ChildItem "$r\data" -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match 'events' }; @($f | Get-Content -ErrorAction SilentlyContinue | Select-String 'stale stop').Count }
function Wait-Gone([string]$r, [int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec -and @(Get-Own $r).Count) { Start-Sleep -Milliseconds 300 }; @(Get-Own $r).Count -eq 0 }
$cases = @(@{ Kind = 'chain'; Ms = 500 }, @{ Kind = 'chain'; Ms = 1000 }, @{ Kind = 'chain'; Ms = 1900 }, @{ Kind = 'lone'; Ms = 1000 })
$roots = @()
try {
  foreach ($c in $cases) {
    $tag = "$($c.Kind)+$($c.Ms)ms"
    $r = Join-Path $Scratch ("s6-$($c.Kind)-$($c.Ms)-" + [guid]::NewGuid().ToString('N').Substring(0, 6)); $roots += $r
    New-Item -ItemType Directory -Force "$r\data\store", "$r\state" | Out-Null
    Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $r
    "{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$r\data\config.json"
# day-1 defaults act (power plan, game hold of governor2's jobs): every acting part is off here; own mutex names and
# bus port, because the owner's running Paceline holds the default ones
$env:PACELINE_INSTANCE = Split-Path $r -Leaf
    'stop' | Set-Content "$r\state\stop"
    (Get-Item "$r\state\stop").LastWriteTime = (Get-Date).AddMilliseconds($c.Ms)
    if ($c.Kind -eq 'chain') { Start-Process "$r\paceline-engine.exe" -ArgumentList 'run' -WindowStyle Hidden | Out-Null }
    else { Start-Process "$r\paceline.exe" -ArgumentList 'engine' -WindowStyle Hidden -RedirectStandardOutput "$r\engine.out" | Out-Null }
    Start-Sleep 8
    $alive = @(Get-Own $r).Count
    "$tag t=8s alive=$alive stopfile=$(Test-Path "$r\state\stop") staleEvents=$(Get-StaleEvents $r)"
    Test-Row ($alive -gt 0) "$tag : still running (the future-stamped stop predates the session)"
    Test-Row (-not (Test-Path "$r\state\stop")) "$tag : the stale stop file was dropped"
    Test-Row ((Get-StaleEvents $r) -eq 1) "$tag : one stale stop event"
    & "$r\paceline.exe" stop
    Test-Row (Wait-Gone $r 25) "$tag : a fresh stop then ends it"
  }
} finally {
  foreach ($r in $roots) { foreach ($q in Get-Own $r) { taskkill /PID $q.ProcessId /F 2>$null | Out-Null } }
}
if ($fail.Count) { "S6 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S6 PASS'; exit 0 }