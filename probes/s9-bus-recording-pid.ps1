# Probe: "the bus trusts recording.pid from any local publisher". Any local program can POST to the
# hub's bus, so the engine must hold jobs and raise a pid for RecBox only when that pid is the running installed
# RecBox (its exe path: plugins::recbox::is_recbox; PACELINE_RECBOX_EXE points it at this probe's stand-in).
# A stand-in bus (node, this probe's own) serves recording.active = true with:
#   spoof    recording.pid = a ping.exe this probe started: the engine reports no recording and never raises it
#   elsewhere recording.pid = ping.exe copied as RecBox.exe in another folder: the right name at the wrong path is
#            not RecBox, so no recording and no raise
#   control  recording.pid = the same ping.exe copied as RecBox.exe at the RecBox path: the engine reports recording and raises it to
#            AboveNormal once the anti-cheat wait for a new process is over (proves the path is live, not vacuous)
#   undo     recording.active = false: the change is undone (its priority from before)
# Scratch root, own mutex names (PACELINE_INSTANCE), own ports; every acting part off except the hold with NO job
# roots (it can suspend nothing). Exit 0 = pass, 1 = fail, 2 = unmeasured. Ends only its own processes, by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47697,
  [int]$BusPort = 47698
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
foreach ($f in "$Bin\paceline.exe", "$Bin\paceline-engine.exe") { if (-not (Test-Path $f)) { "unmeasured: missing $f"; exit 2 } }
$node = (Get-Command node -ErrorAction SilentlyContinue).Source
if (-not $node) { "unmeasured: no node.exe for the stand-in bus"; exit 2 }
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = Join-Path $Scratch "s9-$tag"
$env:PACELINE_INSTANCE = "s9-$tag"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbeS9-$tag\Run"
Remove-Item Env:PACELINE_ROOT -ErrorAction SilentlyContinue
$env:PACELINE_RECBOX_EXE = "$root\RecBox.exe"
$mine = New-Object System.Collections.Generic.List[int]
function Get-Prio([int]$id) { try { (Get-Process -Id $id -ErrorAction Stop).PriorityClass.ToString() } catch { 'gone' } }
function Get-Status { try { (Invoke-RestMethod -TimeoutSec 2 "http://127.0.0.1:$Port/api/status").status } catch { $null } }
function Set-Bus([bool]$active, [int]$recPid) {
  $o = @{ signals = @{ 'recording.active' = @{ value = $active; from = 'recbox'; age_s = 0 }; 'recording.pid' = @{ value = $recPid; from = 'recbox'; age_s = 0 } }; plugins = @{} }
  [IO.File]::WriteAllText("$root\bus.json", ($o | ConvertTo-Json -Depth 5))
}
function Wait-For([scriptblock]$cond, [int]$sec) { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.Elapsed.TotalSeconds -lt $sec) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 500 }; return [bool](& $cond) }
try {
  New-Item -ItemType Directory -Force "$root\data", "$root\state" | Out-Null
  Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $root
  Copy-Item "$env:WINDIR\System32\PING.EXE" "$root\RecBox.exe"
  New-Item -ItemType Directory -Force "$root\elsewhere" | Out-Null
  Copy-Item "$env:WINDIR\System32\PING.EXE" "$root\elsewhere\RecBox.exe"
  $cfg = '{"view":{"port":' + $Port + '},"bus":{"port":' + $BusPort + '},"update":{"auto":false},"collective":{"download_packs":false},"restraint":{"enabled":false},"power":{"enabled":false},"hold":{"enabled":true,"job_roots":[]},"learner":{"enabled":false}}'
  [IO.File]::WriteAllText("$root\data\config.json", $cfg)
  $stub = @"
const http = require('http'), fs = require('fs');
http.createServer((q, s) => {
  if (q.method === 'POST') { q.resume(); q.on('end', () => { s.writeHead(200, {'Content-Type': 'application/json', 'Content-Length': 11}); s.end('{"ok":true}'); }); return; }
  let b = '{"signals":{},"plugins":{}}'; try { b = fs.readFileSync(process.argv[2], 'utf8'); } catch {}
  s.writeHead(200, {'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(b)}); s.end(b);
}).listen($BusPort, '127.0.0.1');
"@
  [IO.File]::WriteAllText("$root\bus-stub.js", $stub)
  $ping = Start-Process "$env:WINDIR\System32\PING.EXE" -ArgumentList '-n', '400', '127.0.0.1' -WindowStyle Hidden -PassThru; $mine.Add($ping.Id)
  $other = Start-Process "$root\elsewhere\RecBox.exe" -ArgumentList '-n', '400', '127.0.0.1' -WindowStyle Hidden -PassThru; $mine.Add($other.Id)
  Set-Bus $true $ping.Id
  $bus = Start-Process $node -ArgumentList "`"$root\bus-stub.js`"", "`"$root\bus.json`"" -WindowStyle Hidden -PassThru; $mine.Add($bus.Id)
  $eng = Start-Process "$root\paceline-engine.exe" -WorkingDirectory $root -PassThru; $mine.Add($eng.Id)
  if (-not (Wait-For { $s0 = Get-Status; $null -ne $s0 -and $s0.bus -eq $true } 40)) { "unmeasured: the engine did not answer or never read the stand-in bus"; exit 2 }
  $before = Get-Prio $ping.Id
  # spoof: past the 60 s anti-cheat wait for a new process plus a few ticks
  Start-Sleep 75
  $st = Get-Status
  "spoof: recording=$($st.recording) ping $($ping.Id) priority $before -> $(Get-Prio $ping.Id)"
  Test-Row ($st -and $st.recording -eq $false) "spoof: a recording.pid that is not RecBox.exe is not a recording"
  Test-Row ((Get-Prio $ping.Id) -eq $before) "spoof: the engine never raises a pid another program named on the bus"
  # elsewhere: RecBox.exe by name, not at RecBox's path (old enough by now: past the anti-cheat wait)
  $otherBefore = Get-Prio $other.Id
  Set-Bus $true $other.Id
  Start-Sleep 12
  $st = Get-Status
  "elsewhere: recording=$($st.recording) RecBox.exe (other folder) $($other.Id) priority $otherBefore -> $(Get-Prio $other.Id)"
  Test-Row ($st -and $st.recording -eq $false) "elsewhere: a RecBox.exe outside RecBox's install path is not a recording"
  Test-Row ((Get-Prio $other.Id) -eq $otherBefore) "elsewhere: it is never raised"
  # control: the same exe named RecBox.exe
  $rec = Start-Process "$root\RecBox.exe" -ArgumentList '-n', '400', '127.0.0.1' -WindowStyle Hidden -PassThru; $mine.Add($rec.Id)
  Start-Sleep 1
  $recBefore = Get-Prio $rec.Id
  Set-Bus $true $rec.Id
  $raised = Wait-For { (Get-Prio $rec.Id) -eq 'AboveNormal' } 100
  $st = Get-Status
  "control: recording=$($st.recording) RecBox $($rec.Id) priority $recBefore -> $(Get-Prio $rec.Id)"
  Test-Row ($st -and $st.recording -eq $true) "control: the running RecBox at its install path, recording, is seen"
  Test-Row $raised "control: RecBox is raised to AboveNormal"
  Set-Bus $false $rec.Id
  $undone = Wait-For { (Get-Prio $rec.Id) -eq $recBefore } 30
  "undo: RecBox priority now $(Get-Prio $rec.Id)"
  Test-Row $undone "undo: when the recording ends the priority goes back ($recBefore)"
} finally {
  & "$root\paceline.exe" stop 2>$null | Out-Null
  Start-Sleep 4
  foreach ($id in $mine) { try { Stop-Process -Id $id -Force -ErrorAction Stop } catch {} }
  Start-Sleep 1
  Remove-Item "HKCU:\Software\PacelineProbeS9-$tag" -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item Env:PACELINE_RECBOX_EXE -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S9 FAIL: $($fail.Count) row(s)"; exit 1 }
'S9 PASS'; exit 0