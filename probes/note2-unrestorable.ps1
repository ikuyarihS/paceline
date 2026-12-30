# Probe: end to end on the real release engine.
# A journal row of a live change with no `created` (round-1 shape) names a REAL running process.
# Expect: replay never writes to it (priority unchanged), the journal gets one `unrestorable` row
# closing it, a durable event names the manual fix, /api/status and `paceline status` list it
# once, and a second restart neither re-emits nor re-writes it.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47641
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
$R = Join-Path $Scratch ("note2-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force "$R\data\store" | Out-Null
Copy-Item "$Bin\paceline-engine.exe" $R  # started from here, so a build into $Bin never meets a running file
"{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$R\data\config.json"
# day-1 defaults act (power plan, game hold of governor2's jobs): every acting part is off here; own mutex names and
# bus port, because the owner's running Paceline holds the default ones
$env:PACELINE_INSTANCE = Split-Path $R -Leaf
$ping = Start-Process -FilePath ping.exe -ArgumentList '-n', '300', '127.0.0.1' -WindowStyle Hidden -PassThru
$eng = $null
try {
  Start-Sleep 1
  # Idle, as the row says it was set: the change is still in place. The job governor on a dev box (governor2) also sets
  # job children to Idle, so it cannot mask a write; replay's undo would write 0x20 (Normal)
  (Get-Process -Id $ping.Id).PriorityClass = 'Idle'
  $p0 = (Get-Process -Id $ping.Id).PriorityClass
  $ts = [int64]([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())  # after its start: an older row would be about another process
  $day = [DateTimeOffset]::FromUnixTimeSeconds($ts).UtcDateTime.ToString('yyyy-MM-dd')
  # undo would set the class back to 0x20 (Normal): any write shows as Normal
  '{"id":7,"ts":' + $ts + ',"kind":"live","feature":"rules","pid":' + $ping.Id + ',"exe":"PING.EXE","action":{"priority":"idle"},"reason":"rule ping","before":"0x20"}' | Set-Content -Encoding ascii "$R\data\store\journal-$day.jsonl"
  $env:PACELINE_ROOT = $R
  function Start-Engine { $e = Start-Process -FilePath "$R\paceline-engine.exe" -WindowStyle Hidden -PassThru; Start-Sleep 8; $e }
  function Stop-Engine($e) { & "$Bin\paceline.exe" stop | Out-Null; Start-Sleep 3; if (-not $e.HasExited) { Stop-Process -Id $e.Id -Force } }
  function Read-Journal { Get-Content "$R\data\store\journal-*.jsonl" | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json } }
  $eng = Start-Engine
  $st = (Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/status" -TimeoutSec 5).Content | ConvertFrom-Json
  $cli = (& "$Bin\paceline.exe" status) -join "`n"
  Stop-Engine $eng; $eng = $null
  $j1 = @(Read-Journal)
  $un = @($j1 | Where-Object { $_.kind -eq 'unrestorable' -and $_.undo_of -eq 7 })
  $p1 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row ($p1 -eq $p0 -and "$p1" -ne 'Normal') "no write to pid $($ping.Id): priority $p0 -> $p1"
  Test-Row ($un.Count -eq 1) "journal: one unrestorable row closing id 7 (found $($un.Count))"
  Test-Row (@($j1 | Where-Object { $_.kind -eq 'undo' -and $_.undo_of -eq 7 }).Count -eq 0) 'journal: no plain undo of id 7'
  $ev = @(Get-Content "$R\data\store\events-*.jsonl" -ErrorAction SilentlyContinue | Where-Object { $_ -match 'could not be undone' -and $_ -match 'Task Manager' })
  Test-Row ($ev.Count -ge 1) "durable event with the manual fix ($($ev.Count))"
  $listed = @($st.status.could_not_undo | Where-Object { $_.pid -eq $ping.Id })
  Test-Row ($listed.Count -eq 1) "view /api/status lists it once ($($listed.Count))"
  Test-Row ($cli -match 'PING\.EXE' -and $cli -match 'Task Manager') '`paceline status` lists it with the fix'
  $eng = Start-Engine
  $st2 = (Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/status" -TimeoutSec 5).Content | ConvertFrom-Json
  Stop-Engine $eng; $eng = $null
  $j2 = @(Read-Journal)
  Test-Row (@($j2 | Where-Object { $_.undo_of -eq 7 }).Count -eq 1) 'second restart: not re-emitted, nothing new for id 7'
  Test-Row (@($st2.status.could_not_undo | Where-Object { $_.pid -eq $ping.Id }).Count -eq 1) 'second restart: still listed once'
  $p2 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row ($p2 -eq $p0) "second restart: no write ($p2)"
} catch {
  "unmeasured: $_"; exit 2
} finally {
  if ($eng -and -not $eng.HasExited) { Stop-Process -Id $eng.Id -Force }
  if (-not $ping.HasExited) { Stop-Process -Id $ping.Id -Force }
  Remove-Item Env:PACELINE_ROOT -ErrorAction SilentlyContinue
}
if ($fail.Count) { "probe note2: $($fail.Count) failed"; exit 1 }
'probe note2: pass'; exit 0
