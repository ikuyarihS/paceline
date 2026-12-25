# Probe: what Paceline does for your own background jobs (src/jobs.rs, engine.rs), on a real engine with dummy jobs.
# An engine on a scratch root (own ports, own mutex names, own governor2 log) and dummy programs this probe builds and starts
# itself (through WMI, so they stand in no job tree of the PC): idle, one that writes many small pieces, one whose memory
# grows (committed, never touched, so no RAM is used), a claude.exe stand-in with a child, a script that starts one memory server
# after another, a bash.exe stand-in that grows past 4 GB. Disk speed and free RAM come from state\probe-readings.json, which
# only an engine built with the cargo feature probe-faults reads.
#   low      every job at the lowest CPU and disk priority, claude.exe normal, a program that is no job untouched;
#            a job with a priority in a rule gets back what it inherited before the rule acts; the engine itself stays normal
#   file     the pause file pauses every job, the claude.exe child too, never claude.exe; status says what, why, since when
#   kill     the engine is killed while it holds: every job runs again at once, with no Paceline left
#   again    a new engine closes the rows it cannot hold any more and, with the file still there, holds again
#   release  the file gone: held through the quiet minute, then let go
#   disk     slow disk: only the heavy job is paused, runs again within 30 s though the disk stays slow, and then 30 s at least
#   gov2     governor2 runs: no disk pause, and an open one ends; its game hold ends a memory pause
#   memory   low RAM: the growing job and a new start are paused, the starter of a burst and never a server; back in order
#   shell    the bash.exe stand-in is reported over 2 GB and ended over 4 GB with RAM low
#   both     governor2's light hold and staged release beside the pause file: no job is ever paused by both
#   never    an app on Never touch is let go while the pause file holds the rest
#   stop     state\stop: every priority back, nothing paused, the engine gone
#   log      all of it in the file of hold.log_file, in the lines other tools read
#   late     the same with 40 jobs and three that keep starting programs: what they start during the undo is put back too
# A tool that pauses this probe's engine from outside (governor2, or a job runner on a busy PC: up to a minute each time) makes
# rows fail that say nothing about the engine: look in that tool's log for the time of the row, then run it again.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 0
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin (cargo build --release --features probe-faults)"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s38-$id"; $J = Join-Path $R 'jobs'; $N = Join-Path $R 'other'
New-Item -ItemType Directory -Force "$R\data", "$R\state", $J, $N | Out-Null
# (two runs at once, or a build into the same folder meanwhile, never meet: own port, own copy of the engine)
function Get-FreePort { $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0; $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
if (-not $Port) { $Port = Get-FreePort }; $Bus = Get-FreePort
Copy-Item "$Bin\paceline-engine.exe" $R
$src = @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.IO; using System.Runtime.InteropServices; using System.Threading;
static class P {
  static List<IntPtr> keep = new List<IntPtr>();
  static void Grow(int mbPerSec, int max) { for (int mb = 0; mb < max; mb += mbPerSec / 5) { keep.Add(Marshal.AllocHGlobal(mbPerSec / 5 * 1048576)); Thread.Sleep(200); } }
  static Process Start(string exe, string args) { return Process.Start(new ProcessStartInfo(exe, args) { UseShellExecute = false, CreateNoWindow = true }); }
  static void Main(string[] a) {
    string me = Process.GetCurrentProcess().MainModule.FileName, dir = Path.GetDirectoryName(me);
    switch (a[0]) {
      case "io": using (var f = new FileStream(Path.Combine(dir, "io.tmp"), FileMode.Create, FileAccess.Write, FileShare.Read, 1)) { var b = new byte[16]; while (true) { for (int i = 0; i < 20; i++) f.Write(b, 0, 16); f.Position = 0; Thread.Sleep(30); } }
      case "grow": Grow(int.Parse(a[1]), int.Parse(a[2])); break;
      case "parent": Start(Path.Combine(dir, a[1]), a[2]); break;
      case "launch": Thread.Sleep(3000); Start(Path.Combine(dir, a[1]), a[2]); break;
      case "script": for (int i = 0; i < 40; i++) { Start(Path.Combine(dir, "plserver.exe"), "server"); Thread.Sleep(3000); } break;
      case "spawn": while (true) { Start(Path.Combine(dir, "plkid.exe"), "kid"); Thread.Sleep(200); }
      case "kid": Thread.Sleep(40000); return;
      case "server": Grow(100, 200); Thread.Sleep(6000); return;
    }
    Thread.Sleep(600000);
  }
}
'@
$exe = "$J\pljob.exe"
Add-Type -TypeDefinition $src -OutputAssembly $exe -OutputType WindowsApplication
foreach ($c in 'plio.exe', 'plgrow.exe', 'plnew.exe', 'plscript.exe', 'plserver.exe', 'plchild.exe', 'plrule.exe', 'plspawn.exe', 'plkid.exe', 'claude.exe', 'bash.exe') { Copy-Item $exe "$J\$c" }
Copy-Item $exe "$N\plother.exe"; Copy-Item $exe "$N\plorphan.exe"; Copy-Item $exe "$J\plwrap.exe"
Add-Type -Namespace S38 -Name Nt -MemberDefinition @'
[DllImport("ntdll.dll")] public static extern int NtQueryInformationProcess(IntPtr h, int c, ref int v, int n, IntPtr r);
'@
$mine = New-Object System.Collections.Generic.List[int]
function Start-Dummy([string]$name, [string]$run, [string]$dir = $J) {
  # DETACHED_PROCESS, hidden: nothing on the screen; WMI's own process is the parent
  $si = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ CreateFlags = [uint32]8; ShowWindow = [uint16]0 }
  $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = "`"$dir\$name`" $run"; CurrentDirectory = $dir; ProcessStartupInformation = $si }
  if ($r.ReturnValue -ne 0) { throw "could not start $name ($($r.ReturnValue))" }
  $mine.Add([int]$r.ProcessId); [int]$r.ProcessId
}
function Test-Paused([int]$p) { $q = Get-Process -Id $p -ErrorAction SilentlyContinue; if (-not $q) { return $false }; @($q.Threads | Where-Object { -not ($_.ThreadState -eq 'Wait' -and $_.WaitReason -eq 'Suspended') }).Count -eq 0 }
function Get-Prio([int]$p) { $q = Get-Process -Id $p; $v = 9; [void][S38.Nt]::NtQueryInformationProcess($q.Handle, 33, [ref]$v, 4, [IntPtr]::Zero); "$($q.PriorityClass)/$v" }
function Wait-For([scriptblock]$c, [double]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 300 }; [bool](& $c) }
function Get-State { try { (Invoke-RestMethod "http://127.0.0.1:$Port/api/status" -TimeoutSec 2).status } catch { $null } }
function Read-Journal { @(Get-ChildItem "$R\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json }) }
function Set-Readings([double]$ms, [double]$queue, [double]$free) { [IO.File]::WriteAllText("$R\state\r.tmp", "{`"disk_ms`":$ms,`"queue`":$queue,`"free_mb`":$free}"); Move-Item -Force "$R\state\r.tmp" "$R\state\probe-readings.json" }
function Start-Engine {
  $si = New-Object Diagnostics.ProcessStartInfo "$R\paceline-engine.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.EnvironmentVariables['PACELINE_ROOT'] = $R; $si.EnvironmentVariables['PACELINE_INSTANCE'] = "s38-$id"; $si.EnvironmentVariables['PACELINE_GOV2_LOG'] = "$R\governor.log"
  $si.EnvironmentVariables['PACELINE_RUN_KEY'] = "HKCU\Software\PacelineProbe-s38-$id\Run"
  $p = [Diagnostics.Process]::Start($si); $mine.Add($p.Id)
  if (-not (Wait-For { $null -ne (Get-State).ts } 40)) { throw "the engine does not answer: $(Get-Content "$R\data\engine-error.txt" -ErrorAction SilentlyContinue)" }
  $p
}
$root = [regex]::Escape("s38-$id") + '[\\\\/]jobs[\\\\/]'
$file = "$R\HOLD-NOW"
@"
{"view":{"port":$Port},"bus":{"port":$Bus},"restraint":{"enabled":false},"power":{"enabled":false},"learner":{"enabled":false},"memory":{"enabled":false},"update":{"auto":false},"collective":{"download_packs":false},"rules":[{"name":"plrule.exe","priority":"above_normal"}],
"hold":{"enabled":true,"job_roots":["$root"],"pause_file":"$($file.Replace('\', '\\'))","log_file":"$("$R\holds.log".Replace('\', '\\'))","claude_jobs":true,"disk":true,"memory":true,"low_priority":true}}
"@ | Set-Content -Encoding ascii "$R\data\config.json"
Set-Readings 0.5 0 9000
$gov = $null
try {
  $idle = Start-Dummy 'pljob.exe' 'idle'; $io = Start-Dummy 'plio.exe' 'io'; $claude = Start-Dummy 'claude.exe' 'parent plchild.exe idle'; $other = Start-Dummy 'plother.exe' 'idle' $N
  Start-Sleep 1
  $child = [int](Get-CimInstance Win32_Process -Filter "ParentProcessId=$claude").ProcessId; $mine.Add($child)
  $before = Get-Prio $idle
  $e = Start-Engine
  # low
  Test-Row (Wait-For { (Get-Prio $idle) -eq 'Idle/0' -and (Get-Prio $io) -eq 'Idle/0' -and (Get-Prio $child) -eq 'Idle/0' } 20) "low: jobs at $(Get-Prio $idle), $(Get-Prio $io), $(Get-Prio $child) (before: $before)"
  Test-Row ((Get-Prio $claude) -eq 'Normal/2' -and (Get-Prio $other) -eq 'Normal/2') "low: claude.exe $(Get-Prio $claude), no job $(Get-Prio $other)"
  Test-Row ((Get-State).modes.jobs -eq 'live' -and (Get-State).hold_state.low_priority -ge 3) 'low: status counts them'
  $e.PriorityClass = 'Idle'; $was = Get-Prio $e.Id
  Test-Row ($was -like 'Idle/*' -and (Wait-For { (Get-Prio $e.Id) -eq 'Normal/2' } 8)) "low: the engine itself, lowered from outside ($was), is at $(Get-Prio $e.Id) again"
  $wrap = Start-Dummy 'plwrap.exe' 'launch plrule.exe idle'
  $ruled = 0; [void](Wait-For { $script:ruled = [int](Get-CimInstance Win32_Process -Filter "ParentProcessId=$wrap").ProcessId; $script:ruled } 10); $mine.Add($ruled)
  [void](Wait-For { (Get-Prio $ruled) -eq 'AboveNormal/2' } 8)
  $was = @(Read-Journal | Where-Object { $_.pid -eq $ruled -and $_.feature -eq 'rules' })
  Test-Row ((Get-Prio $wrap) -eq 'Idle/0' -and (Get-Prio $ruled) -eq 'AboveNormal/2' -and $was.Count -eq 1 -and $was[0].before -eq '0x20') "low: a job started by a lowered one, with a rule: $(Get-Prio $ruled), its own value from before '$($was[0].before)'"
  Stop-Process -Id $ruled, $wrap -Force

  # file
  Set-Content $file ''
  $held = Wait-For { (Test-Paused $idle) -and (Test-Paused $io) -and (Test-Paused $child) } 15
  Test-Row $held 'file: every job paused, the child of claude.exe too'
  Test-Row (-not (Test-Paused $claude) -and -not (Test-Paused $other)) 'file: claude.exe and a program that is no job run on'
  $g = @((Get-State).hold_state.paused)
  Test-Row ($g.Count -eq 1 -and $g[0].count -eq 3 -and $g[0].why -match 'your pause file is there \(HOLD-NOW\)' -and $g[0].since -gt 1700000000) "file: status says $($g[0].count) paused, why '$($g[0].why)', since $($g[0].since)"
  # kill
  Stop-Process -Id $e.Id -Force; $e.WaitForExit()
  Test-Row (Wait-For { -not (Test-Paused $idle) -and -not (Test-Paused $io) -and -not (Test-Paused $child) } 2) 'kill: the engine is killed while it holds, every job runs again at once'
  # again
  $e = Start-Engine
  Test-Row (Wait-For { (Test-Paused $idle) -and (Test-Paused $io) -and (Test-Paused $child) } 15) 'again: the next engine holds again, the file is still there'
  $rows = Read-Journal; $closed = @($rows | Where-Object { $_.undo_of } | ForEach-Object undo_of)
  $open = @($rows | Where-Object { $_.kind -eq 'live' -and $_.action -eq 'suspend' -and $closed -notcontains $_.id })
  Test-Row ($open.Count -eq 3 -and @($rows | Where-Object { $_.reason -match 'Windows let this process run' }).Count -eq 3) "again: the killed engine's 3 rows are closed, 3 new ones open ($($open.Count))"
  # release
  Remove-Item $file; $t = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep 45
  Test-Row ((Test-Paused $idle) -and (Test-Paused $io)) 'release: still held 45 s after the file is gone'
  $free = Wait-For { -not (Test-Paused $idle) -and -not (Test-Paused $io) -and -not (Test-Paused $child) } 60
  Test-Row $free "release: all run again after $([int]$t.Elapsed.TotalSeconds) s"
  Test-Row (Wait-For { @((Get-State).hold_state.paused).Count -eq 0 } 5) 'release: status says nothing is paused'

  # disk
  Set-Readings 12 3 9000
  Test-Row (Wait-For { Test-Paused $io } 10) 'disk: slow, the heavy job is paused'
  $t = [Diagnostics.Stopwatch]::StartNew()
  Test-Row (-not (Test-Paused $idle) -and -not (Test-Paused $child) -and -not (Test-Paused $claude)) 'disk: jobs that write little run on'
  $g = @((Get-State).hold_state.paused)
  Test-Row ($g.Count -eq 1 -and $g[0].part -eq 'hold-disk' -and $g[0].why -match 'the disk is slow: 12 ms per transfer') "disk: status says '$($g[0].why)'"
  $go = Wait-For { -not (Test-Paused $io) } 40; $s = $t.Elapsed.TotalSeconds
  Test-Row ($go -and $s -lt 36) "disk: it runs again after $([int]$s) s though the disk is still slow"
  $again = Wait-For { Test-Paused $io } 27
  Test-Row (-not $again) 'disk: and then runs for 27 s and more'
  Test-Row (Wait-For { Test-Paused $io } 15) 'disk: paused again later while the disk stays slow'
  # a job only through its parent, which ends while the job is paused: nothing would let it go later
  $wrap = Start-Dummy 'plwrap.exe' "parent $N\plorphan.exe io"; Start-Sleep 1
  $orphan = [int](Get-CimInstance Win32_Process -Filter "ParentProcessId=$wrap").ProcessId; $mine.Add($orphan)
  Test-Row (Wait-For { Test-Paused $orphan } 12) 'disk: a program a job started is paused too'
  Stop-Process -Id $wrap -Force
  Test-Row (Wait-For { -not (Test-Paused $orphan) } 5) 'disk: the job that started it ends, it runs again at once'
  Test-Row (-not (Wait-For { Test-Paused $orphan } 6)) 'disk: and is left alone from then on'
  Stop-Process -Id $orphan -Force
  # gov2: a PowerShell that names governor2, and a log of our own
  [IO.File]::WriteAllText("$R\governor.log", "$(Get-Date -Format HH:mm:ss) governor v2.6 start pid=1`r`n")
  $gov = Start-Process powershell -ArgumentList '-NoProfile', '-Command', 'Start-Sleep 600 # governor2' -WindowStyle Hidden -PassThru; $mine.Add($gov.Id)
  Test-Row (Wait-For { -not (Test-Paused $io) -and (Get-State).hold_state.governor2_runs } 12) 'gov2: governor2 runs, no disk pause stays open'
  Test-Row (-not (Wait-For { Test-Paused $io } 45)) 'gov2: 45 s of a slow disk and Paceline pauses nothing beside it'
  Set-Readings 0.5 0 9000

  # memory (governor2 has no memory rule: Paceline's acts beside it)
  $grow = Start-Dummy 'plgrow.exe' 'grow 40 1600'
  Start-Sleep 8
  Set-Readings 0.5 0 1500
  Test-Row (Wait-For { Test-Paused $grow } 20) 'memory: RAM low, the growing job is paused'
  $new = Start-Dummy 'plnew.exe' 'idle'
  Test-Row (Wait-For { Test-Paused $new } 8) 'memory: a new job start waits'
  Test-Row (-not (Test-Paused $idle) -and -not (Test-Paused $io) -and -not (Test-Paused $claude) -and -not (Test-Paused $other)) 'memory: jobs that do not grow, claude.exe and a program that is no job run on'
  $why = @((Get-State).hold_state.paused | ForEach-Object why) -join ' | '
  Test-Row ($why -match 'largest job still growing' -and $why -match 'new job starts wait') "memory: status says '$why'"
  # governor2 holds for a game now: its own suspend is not made here, only its log line
  [IO.File]::AppendAllText("$R\governor.log", "$(Get-Date -Format HH:mm:ss) SUSPEND 5 procs GAME (flag=False game=X gpu3d=50%) quiet=60s`r`n")
  Test-Row (Wait-For { -not (Test-Paused $grow) -and -not (Test-Paused $new) } 8) "gov2: it holds for a game, Paceline's memory pauses step aside"
  Stop-Process -Id $gov.Id -Force; Remove-Item "$R\governor.log"
  Set-Readings 0.5 0 9000; Start-Sleep 14
  $script = Start-Dummy 'plscript.exe' 'script'; Start-Sleep 11
  Set-Readings 0.5 0 1500
  Test-Row (Wait-For { Test-Paused $script } 15) 'memory: a burst of memory servers, the script that starts them is paused'
  $srv = @(Get-Process plserver -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$J\*" })
  Test-Row ($srv.Count -gt 0 -and @($srv | Where-Object { Test-Paused $_.Id }).Count -eq 0) "memory: its $($srv.Count) servers run on"
  Test-Row (Wait-For { @(Get-Process plserver -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$J\*" }).Count -eq 0 } 20) 'memory: they end and give their memory back'
  Set-Readings 0.5 0 3500
  Test-Row (Wait-For { -not (Test-Paused $script) } 40) 'memory: RAM is back, it runs again'
  Stop-Process -Id $script, $grow, $new -Force -ErrorAction SilentlyContinue

  # shell: 4.6 GB of commit, only with room for it
  $os = Get-CimInstance Win32_OperatingSystem
  if ($os.FreeVirtualMemory / 1MB -lt 12) { "unmeasured: shell (only $([int]($os.FreeVirtualMemory / 1MB)) GB of commit left)" } else {
    Set-Readings 0.5 0 9000
    $sh = Start-Dummy 'bash.exe' 'grow 150 4700'
    Test-Row (Wait-For { @(Read-Journal | Where-Object { $_.kind -eq 'reported' -and $_.pid -eq $sh }).Count -ge 1 } 35) 'shell: over 2 GB and growing, reported in the journal'
    [void](Wait-For { (Get-Process -Id $sh).PrivateMemorySize64 -gt 4300MB } 30)
    Test-Row ($null -ne (Get-Process -Id $sh -ErrorAction SilentlyContinue)) 'shell: over 4 GB with RAM free, still running'
    Set-Readings 0.5 0 1500
    Test-Row (Wait-For { -not (Get-Process -Id $sh -ErrorAction SilentlyContinue) } 8) 'shell: RAM low, ended'
    $x = @(Read-Journal | Where-Object { $_.kind -eq 'ended' })
    Test-Row ($x.Count -eq 1 -and $x[0].pid -eq $sh) "shell: journaled '$($x[0].reason)'"
  }
  # both: governor2 light-holds one job, then the pause file: every other job is Paceline's, that one only when governor2
  # lets it go; while governor2 lets its game hold go in stages, none is
  $gov = Start-Process powershell -ArgumentList '-NoProfile', '-Command', 'Start-Sleep 600 # governor2' -WindowStyle Hidden -PassThru; $mine.Add($gov.Id)
  function Add-Gov($t) { [IO.File]::AppendAllText("$R\governor.log", "$(Get-Date -Format HH:mm:ss) $t`r`n") }
  Add-Gov 'governor v2.6 start pid=1'; Add-Gov "SUSPEND disk0 idle 0%: $idle plidle <=30s"
  Set-Content $file ''
  Test-Row ((Wait-For { Test-Paused $io } 10) -and -not (Wait-For { Test-Paused $idle } 5)) 'both: the pause file is there, the job governor2 pauses is left to it'
  Add-Gov 'RESUME 1 procs (disk0 idle 90%, held 9s, 0 still held)'
  Test-Row (Wait-For { Test-Paused $idle } 6) 'both: governor2 let it go, Paceline pauses it'
  Add-Gov "SUSPEND disk0 idle 0%: $idle plidle <=30s"
  Test-Row (Wait-For { -not (Test-Paused $idle) -and (Test-Paused $io) } 6) 'both: governor2 light-holds one Paceline holds, Paceline lets that one go'
  Add-Gov 'SUSPEND 5 procs GAME (flag=True game= gpu3d=0%) quiet=60s'
  Test-Row (Wait-For { -not (Test-Paused $idle) -and -not (Test-Paused $io) } 12) 'both: governor2 holds, Paceline steps aside'
  Add-Gov 'RELEASE start 5 procs staged, 0 disk tools last (disk0 idle 90%, held 9s)'
  Test-Row (-not (Wait-For { (Test-Paused $idle) -or (Test-Paused $io) } 8)) 'both: governor2 lets them go in stages, Paceline pauses none of them'
  Add-Gov 'RESUME 5 procs GAME over, staged 8s (disk0 idle 90%, held 9s)'
  Test-Row (Wait-For { (Test-Paused $idle) -and (Test-Paused $io) } 10) 'both: the last one went, the file is still there: Paceline holds'
  # Never touch: no hold pauses it, not even this one
  $c = [IO.File]::ReadAllText("$R\data\config.json"); [IO.File]::WriteAllText("$R\data\config.json", '{"exclusions":["' + (Get-Process -Id $io).ProcessName + '.exe"],' + $c.TrimStart().Substring(1))
  Test-Row ((Wait-For { -not (Test-Paused $io) } 10) -and (Test-Paused $idle)) 'never: put on Never touch while it is held, it runs again, the others stay held'
  [IO.File]::WriteAllText("$R\data\config.json", $c); [void](Wait-For { Test-Paused $io } 10)
  # stop, with something paused; a young child of a lowered job has no row of its own yet
  Set-Content "$R\state\stop" 'stop'
  Test-Row ($e.WaitForExit(30000)) 'stop: the engine ends'
  Test-Row (-not (Test-Paused $idle) -and -not (Test-Paused $io) -and -not (Test-Paused $child)) 'stop: nothing stays paused'
  # log: hold.log_file, what the other tools read. The killed engine wrote no end: the next start line closes its pause
  $log = @(Get-Content "$R\holds.log" | ForEach-Object { $_.Substring(9) })
  Test-Row ($log[0] -match '^governor paceline \S+ start pid=\d+$' -and $log[-1] -eq 'governor paceline stop' -and @($log | Where-Object { $_ -match '^governor paceline \S+ start' }).Count -ge 2) "log: starts '$($log[0])', ends '$($log[-1])'"
  Test-Row (@($log | Where-Object { $_ -match '^SUSPEND \d procs GAME \(paceline flag=True game=\)$' }).Count -ge 2 -and @($log | Where-Object { $_ -match '^RESUME \d procs GAME over \(paceline, held \d+s\)$' }).Count -ge 1) 'log: the pause file, on and over'
  Test-Row (@($log | Where-Object { $_ -match "^SUSPEND disk0 \(paceline, busy disk\): .*\b$io \S+ <=30s" }).Count -ge 1 -and @($log | Where-Object { $_ -match "^SUSPEND disk0 \(paceline, low memory\): .*\b$grow \S+ <=600s" }).Count -ge 1 -and @($log | Where-Object { $_ -match '0 still held\)$' }).Count -ge 1) 'log: the disk and memory pauses by pid, and their end'
  Test-Row ((Get-Prio $idle) -eq $before -and (Get-Prio $io) -eq $before -and (Get-Prio $child) -eq 'Normal/2') "stop: priorities back ($(Get-Prio $idle), $(Get-Prio $io), $(Get-Prio $child))"
  $other2 = @(Read-Journal | Where-Object { $_.exe -eq 'plother.exe' -or ($_.exe -eq 'claude.exe' -and $_.action -eq 'suspend') })
  Test-Row ($other2.Count -eq 0) 'the journal never names the program that is no job, nor a pause of claude.exe'
  # late
  Remove-Item $file -Force; Stop-Process -Id $gov.Id -Force; Remove-Item "$R\governor.log"
  1..40 | ForEach-Object { $null = Start-Dummy 'pljob.exe' 'idle' }; 1..3 | ForEach-Object { $null = Start-Dummy 'plspawn.exe' 'spawn' }
  $e = Start-Engine; Start-Sleep 12
  function Get-Low { @(Get-Process pljob, plspawn, plkid -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$J\*" -and "$($_.PriorityClass)" -eq 'Idle' }) }
  $low = (Get-Low).Count
  Set-Content "$R\state\stop" 'stop'; $t = [Diagnostics.Stopwatch]::StartNew(); $ended = $e.WaitForExit(30000); $s = $t.Elapsed.TotalSeconds; Start-Sleep 2
  $left = Get-Low
  Get-Process plspawn -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$J\*" } | Stop-Process -Force # before the sweep below lists what is left
  Test-Row ($low -gt 60 -and $ended -and $left.Count -eq 0) "late: $low ran low, the engine ended after $([math]::Round($s, 1)) s, $($left.Count) still low"
} catch {
  Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)$(if ($e -and $e.HasExited) { "; the engine had ended, exit code $($e.ExitCode)" })"
} finally {
  foreach ($q in Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith("$R\", 'OrdinalIgnoreCase') }) { $mine.Add([int]$q.ProcessId) }
  foreach ($q in $mine | Select-Object -Unique) { $h = Get-Process -Id $q -ErrorAction SilentlyContinue; if ($h -and ($h.Path -like "$R\*" -or ($gov -and $q -eq $gov.Id))) { Stop-Process -Id $q -Force -ErrorAction SilentlyContinue } }
  if (Test-Path "HKCU:\Software\PacelineProbe-s38-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s38-$id" -Recurse -Force }
  Start-Sleep 1; if (-not $fail.Count) { Remove-Item $R -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($fail.Count) { "S38 FAIL: $($fail.Count) row(s), kept: $R"; exit 1 }
'S38 PASS'; exit 0
