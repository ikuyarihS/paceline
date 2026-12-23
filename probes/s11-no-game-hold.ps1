# Probe: a hold never runs with no game running. An installed engine once held our jobs for 2.5 h with no game:
# a RecBox recording (a probe's stand-in) started a hold, the recording's pid was kept like a game's pid
# for as long as it ran, and every job held after the recording ended was logged as "game running". This probe runs a
# scratch engine with the hold ON and real job roots (its own worker, a claude.exe and a child under it), a stand-in
# RecBox at RecBox's path (PACELINE_RECBOX_EXE) and its own stand-in bus (recording.active as this probe sets it):
#   nogame   no game for 90 s while the bus says recording.active with the pid of a RecBox.exe in another folder (the
#            incident's trigger: a stand-in, not the installed RecBox): zero hold rows in the journal and no job suspended
#            (exit 2 when the engine sees a game: then the PC is not in the no-game state this probe needs)
#   claude   a recording starts a hold: the worker is suspended with a reason that names RecBox.exe; claude.exe and the
#            process under it are never suspended (no hold row, no suspended thread)
#   release  the recording ends while the stand-in RecBox keeps running: the quiet window passes and the hold is
#            released (the worker runs again); no hold row ever says "game running"
# Scratch root, own mutex names (PACELINE_INSTANCE), own ports; restraint, power, learner off.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Ends only its own processes, by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47699,
  [int]$BusPort = 47700
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
foreach ($f in "$Bin\paceline.exe", "$Bin\paceline-engine.exe") { if (-not (Test-Path $f)) { "unmeasured: missing $f"; exit 2 } }
$node = (Get-Command node -ErrorAction SilentlyContinue).Source
if (-not $node) { "unmeasured: no node.exe for the stand-in bus"; exit 2 }
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = Join-Path $Scratch "s11-$tag"
$env:PACELINE_INSTANCE = "s11-$tag"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbeS11-$tag\Run"
Remove-Item Env:PACELINE_ROOT -ErrorAction SilentlyContinue
$env:PACELINE_RECBOX_EXE = "$root\RecBox.exe"
$mine = New-Object System.Collections.Generic.List[int]
function Get-Status { try { Invoke-RestMethod -TimeoutSec 2 "http://127.0.0.1:$Port/api/status" } catch { $null } }
function Set-Bus([bool]$active, [int]$recPid) {
  $o = @{ signals = @{ 'recording.active' = @{ value = $active; from = 'recbox'; age_s = 0 }; 'recording.pid' = @{ value = $recPid; from = 'recbox'; age_s = 0 } }; plugins = @{} }
  [IO.File]::WriteAllText("$root\bus.json", ($o | ConvertTo-Json -Depth 5))
}
function Wait-For([scriptblock]$cond, [int]$sec) { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.Elapsed.TotalSeconds -lt $sec) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 500 }; return [bool](& $cond) }
# the journal is written and synced at once (shadow::Enforcer), so the file is the record
function Get-Hold { @(Get-ChildItem "$root\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | ForEach-Object { Get-Content $_.FullName } | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object { $_.feature -eq 'hold' }) }
# a hold never touches a Claude session tree, and this probe itself may run under one (a Claude Code shell): the jobs are
# started through WMI (parent WmiPrvSE, no console), so only the claude.exe stand-in makes a Claude tree
function Start-Outside([string]$cmd) {
  $si = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ ShowWindow = [uint16]0; CreateFlags = [uint32]8 }
  $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $cmd; ProcessStartupInformation = $si }
  if ($r.ReturnValue -ne 0) { throw "Win32_Process.Create $($r.ReturnValue): $cmd" }
  [int]$r.ProcessId
}
function Test-Suspended([int]$id) { try { $t = (Get-Process -Id $id -ErrorAction Stop).Threads; $t.Count -gt 0 -and @($t | Where-Object { $_.WaitReason -eq 'Suspended' }).Count -eq $t.Count } catch { $false } }
try {
  New-Item -ItemType Directory -Force "$root\data", "$root\state", "$root\job" | Out-Null
  Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $root
  Copy-Item "$env:WINDIR\System32\PING.EXE" "$root\RecBox.exe"
  # the jobs are node.exe copies: worker.exe idles; claude.exe starts child.exe under itself (a Claude session tree)
  foreach ($n in 'worker', 'claude', 'child') { Copy-Item $node "$root\job\$n.exe" }
  New-Item -ItemType Directory -Force "$root\elsewhere" | Out-Null
  Copy-Item $node "$root\elsewhere\RecBox.exe"
  [IO.File]::WriteAllText("$root\job\idle.js", 'setInterval(() => {}, 1000)')
  [IO.File]::WriteAllText("$root\job\session.js", "require('child_process').spawn(process.argv[2], [process.argv[3]], { windowsHide: true, stdio: 'ignore' }); setInterval(() => {}, 1000)")
  # job roots: this probe's job folder (a regex over the command line)
  $cfg = '{"view":{"port":' + $Port + '},"bus":{"port":' + $BusPort + '},"update":{"auto":false},"collective":{"download_packs":false},"restraint":{"enabled":false},"power":{"enabled":false},"hold":{"enabled":true,"job_roots":["s11-' + $tag + '[\\\\/]job[\\\\/]"]},"learner":{"enabled":false}}'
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
  # the jobs first, so they are past the anti-cheat wait for new processes (60 s) when the hold starts
  $worker = [pscustomobject]@{ Id = (Start-Outside "`"$root\job\worker.exe`" `"$root\job\idle.js`"") }; $mine.Add($worker.Id)
  $claude = [pscustomobject]@{ Id = (Start-Outside "`"$root\job\claude.exe`" `"$root\job\session.js`" `"$root\job\child.exe`" `"$root\job\idle.js`"") }; $mine.Add($claude.Id)
  $rec = Start-Process "$root\RecBox.exe" -ArgumentList '-n', '600', '127.0.0.1' -WindowStyle Hidden -PassThru; $mine.Add($rec.Id)
  Start-Sleep 2
  $child = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($claude.Id)" | Where-Object { $_.Name -eq 'child.exe' })
  if ($child.Count -ne 1) { "unmeasured: the process under claude.exe did not start"; exit 2 }
  $childId = [int]$child[0].ProcessId; $mine.Add($childId)
  $fake = Start-Process "$root\elsewhere\RecBox.exe" -ArgumentList "`"$root\job\idle.js`"" -WindowStyle Hidden -PassThru; $mine.Add($fake.Id)
  Set-Bus $true $fake.Id
  $bus = Start-Process $node -ArgumentList "`"$root\bus-stub.js`"", "`"$root\bus.json`"" -WindowStyle Hidden -PassThru; $mine.Add($bus.Id)
  $eng = Start-Process "$root\paceline-engine.exe" -WorkingDirectory $root -WindowStyle Hidden -PassThru; $mine.Add($eng.Id)
  if (-not (Wait-For { $s0 = Get-Status; $null -ne $s0 -and $null -ne $s0.status -and $s0.status.bus -eq $true } 40)) { "unmeasured: the engine did not answer or never read the stand-in bus $(Get-Content "$root\data\engine-error.txt" -ErrorAction SilentlyContinue)"; exit 2 }
  "jobs: worker $($worker.Id), claude.exe $($claude.Id) -> child.exe $childId; RecBox stand-in $($rec.Id); engine $($eng.Id)"

  # nogame: 90 s with no game; the bus names a RecBox.exe that is not the installed RecBox
  $seen = New-Object System.Collections.Generic.HashSet[string]
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.Elapsed.TotalSeconds -lt 90) { $s = Get-Status; if ($s -and $s.status -and $s.status.games) { foreach ($g in @($s.status.games)) { [void]$seen.Add([string]$g) } }; Start-Sleep 2 }
  if ($seen.Count) { "unmeasured: the engine saw a game ($($seen -join ', ')): this PC is not in the no-game state"; exit 2 }
  $h = Get-Hold
  "nogame: engine recording=$($s.status.recording); hold rows after 90 s with no game = $($h.Count); worker suspended = $(Test-Suspended $worker.Id)"
  Test-Row ($h.Count -eq 0) "nogame: no game (a RecBox.exe elsewhere on the bus is no recording): zero hold suspends in the journal"
  Test-Row (-not (Test-Suspended $worker.Id) -and -not (Test-Suspended $claude.Id) -and -not (Test-Suspended $childId)) "nogame: no job is suspended"

  # claude: a recording starts a hold
  Set-Bus $true $rec.Id
  $held = Wait-For { @(Get-Hold | Where-Object { $_.kind -eq 'live' -and $_.pid -eq $worker.Id }).Count -ge 1 } 150
  $wrow = @(Get-Hold | Where-Object { $_.kind -eq 'live' -and $_.pid -eq $worker.Id }) | Select-Object -First 1
  Start-Sleep 4
  $st = Get-Status
  "claude: engine recording=$($st.status.recording) hold mode=$($st.status.modes.hold) hold_state=$($st.status.hold_state | ConvertTo-Json -Compress) status age=$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [long]$st.status.ts) s journal files: $((Get-ChildItem "$root\data" -Recurse -Filter 'journal*' | ForEach-Object Name) -join ',')"
  "claude: worker row [$($wrow.reason)] suspended=$(Test-Suspended $worker.Id); claude.exe suspended=$(Test-Suspended $claude.Id), child.exe suspended=$(Test-Suspended $childId)"
  Test-Row ($held -and (Test-Suspended $worker.Id)) "claude: the recording holds the worker job"
  Test-Row ($wrow -and $wrow.reason -match 'RecBox\.exe') "claude: the hold reason names RecBox.exe"
  $cl = @(Get-Hold | Where-Object { $_.pid -in @($claude.Id, $childId) })
  Test-Row ($cl.Count -eq 0 -and -not (Test-Suspended $claude.Id) -and -not (Test-Suspended $childId)) "claude: claude.exe and the process under it are never suspended (hold rows: $($cl.Count))"

  # release: the recording ends, the stand-in RecBox keeps running
  Set-Bus $false $rec.Id
  $released = Wait-For { @(Get-Hold | Where-Object { $_.kind -eq 'undo' -and $_.pid -eq $worker.Id }).Count -ge 1 -and -not (Test-Suspended $worker.Id) } 120
  $urow = @(Get-Hold | Where-Object { $_.kind -eq 'undo' -and $_.pid -eq $worker.Id }) | Select-Object -First 1
  "release: RecBox alive=$([bool](Get-Process -Id $rec.Id -ErrorAction SilentlyContinue)); undo [$($urow.reason)] worker suspended=$(Test-Suspended $worker.Id)"
  Test-Row ($released -and (Get-Process -Id $rec.Id -ErrorAction SilentlyContinue)) "release: the hold ends after the quiet window while RecBox still runs"
  $bad = @(Get-Hold | Where-Object { $_.reason -match 'game running' })
  Test-Row ($bad.Count -eq 0) "release: no hold row says a game runs (rows: $($bad.Count))"
} finally {
  & "$root\paceline.exe" stop 2>$null | Out-Null
  Start-Sleep 4
  foreach ($id in $mine) { try { Stop-Process -Id $id -Force -ErrorAction Stop } catch {} }
  Start-Sleep 1
  Remove-Item "HKCU:\Software\PacelineProbeS11-$tag" -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item Env:PACELINE_RECBOX_EXE -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S11 FAIL: $($fail.Count) row(s)"; exit 1 }
'S11 PASS'; exit 0