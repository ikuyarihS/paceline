# Probe: the PC chokes (src/pressure.rs), on a real engine with dummy programs and made-up readings.
# An engine on a scratch root (own ports, own mutex names, own governor2 log), built with the cargo feature probe-faults: it
# reads CPU, disk, memory and "a game runs" from state\probe-readings.json and may touch only programs whose name starts with
# this run's own prefix (c<4 digits>-). No real pressure is made and no program of this PC is changed. The dummies are started through WMI and use next to nothing.
#   fine     a full PC without paging: nothing is slowed
#   disk     queue 109, CPU 9%: within 5 s both processes of the busy app are slowed (CPU, memory priority, cores; never the disk priority), an
#            app with a rule and one on Never touch are not; status and journal say why
#   child    what a slowed program starts gets its own journal row
#   kill     the engine is killed in the middle: the next engine puts everything back, a child without a row too
#   pause    calming does not help: only the named job is paused; governor2 holding lets it go; the engine killed: it runs at once
#   game     a game runs: slowed before anything chokes, put back after it; the RAM note comes once
#   stop     state\stop while slowed: everything back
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
$id = [guid]::NewGuid().ToString('N').Substring(0, 8); $x = "c$($id.Substring(0, 4))-"
$R = Join-Path $Scratch "s40-$id"; $J = Join-Path $R 'jobs'; $N = Join-Path $R 'apps'
New-Item -ItemType Directory -Force "$R\data", "$R\state", $J, $N | Out-Null
# (two runs at once, or a build into the same folder meanwhile, never meet: own port, own copy of the engine, own names)
function Get-FreePort { $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0; $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
if (-not $Port) { $Port = Get-FreePort }; $Bus = Get-FreePort
Copy-Item "$Bin\paceline-engine.exe" $R
$src = @'
using System; using System.Diagnostics; using System.IO; using System.Threading;
static class P {
  static byte[] ram;
  static void Main(string[] a) {
    string dir = Path.GetDirectoryName(Process.GetCurrentProcess().MainModule.FileName);
    if (a.Length > 1 && a[0] == "parent") Process.Start(new ProcessStartInfo(Path.Combine(dir, a[1]), "io") { UseShellExecute = false, CreateNoWindow = true });
    ram = new byte[1 << 20];
    using (var f = new FileStream(Path.Combine(dir, "io" + Process.GetCurrentProcess().Id + ".tmp"), FileMode.Create, FileAccess.Write, FileShare.Read, 1)) {
      var b = new byte[4096]; var end = DateTime.UtcNow.AddMinutes(10); var made = 0;
      while (DateTime.UtcNow < end) {
        for (int i = 0; i < 24; i++) f.Write(b, 0, b.Length);
        f.Position = 0; Thread.Sleep(50);
        // a file named spawn-<n> beside it: start one more program
        if (a[0] == "parent" && File.Exists(Path.Combine(dir, "spawn-" + made))) { made++; Process.Start(new ProcessStartInfo(Path.Combine(dir, a[2]), "io") { UseShellExecute = false, CreateNoWindow = true }); }
      }
    }
  }
}
'@
Add-Type -TypeDefinition $src -OutputAssembly "$N\${x}app.exe" -OutputType WindowsApplication
foreach ($c in "${x}part.exe", "${x}ruled.exe", "${x}never.exe", "${x}kid.exe", "${x}game.exe") { Copy-Item "$N\${x}app.exe" "$N\$c" }
Copy-Item "$N\${x}app.exe" "$J\${x}job.exe"
Add-Type -Namespace S40 -Name Nt -MemberDefinition @'
[DllImport("ntdll.dll")] public static extern int NtQueryInformationProcess(IntPtr h, int c, ref int v, int n, IntPtr r);
[DllImport("kernel32.dll")] public static extern bool GetProcessInformation(IntPtr h, int c, ref int v, int n);
[DllImport("kernel32.dll")] public static extern bool GetProcessDefaultCpuSets(IntPtr h, uint[] ids, uint n, out uint need);
'@
$mine = New-Object System.Collections.Generic.List[int]
function Start-Dummy([string]$name, [string]$run, [string]$dir = $N) {
  $si = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ CreateFlags = [uint32]8; ShowWindow = [uint16]0 }
  $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = "`"$dir\$name`" $run"; CurrentDirectory = $dir; ProcessStartupInformation = $si }
  if ($r.ReturnValue -ne 0) { throw "could not start $name ($($r.ReturnValue))" }
  $mine.Add([int]$r.ProcessId); [int]$r.ProcessId
}
function Get-Child1([int]$p, [string]$name) { $c = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$p" | Where-Object Name -eq $name | Sort-Object CreationDate)[-1]; if ($c) { if (-not $mine.Contains([int]$c.ProcessId)) { $mine.Add([int]$c.ProcessId) }; [int]$c.ProcessId } }
function Get-Prio([int]$p) {
  $q = Get-Process -Id $p -ErrorAction SilentlyContinue; if (-not $q) { return 'gone' }
  $v = 9; $m = 9; $need = [uint32]0; [void][S40.Nt]::NtQueryInformationProcess($q.Handle, 33, [ref]$v, 4, [IntPtr]::Zero); [void][S40.Nt]::GetProcessInformation($q.Handle, 0, [ref]$m, 4)
  [void][S40.Nt]::GetProcessDefaultCpuSets($q.Handle, (New-Object uint32[] 256), 256, [ref]$need); "$($q.PriorityClass)/$v/$m/$need"
}
function Test-Paused([int]$p) { $q = Get-Process -Id $p -ErrorAction SilentlyContinue; if (-not $q) { return $false }; @($q.Threads | Where-Object { -not ($_.ThreadState -eq 'Wait' -and $_.WaitReason -eq 'Suspended') }).Count -eq 0 }
function Wait-For([scriptblock]$c, [double]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 200 }; [bool](& $c) }
function Get-State { try { (Invoke-RestMethod "http://127.0.0.1:$Port/api/status" -TimeoutSec 2).status } catch { $null } }
# one object a row: a line of kind "many" stands for many (src/shadow.rs, Many)
function Read-Journal {
  @(Get-ChildItem "$R\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json } | ForEach-Object {
    if ($_.kind -ne 'many') { return $_ }
    $m = $_
    foreach ($n in $m.new) {
      $own = @($n).Count -gt 4
      [pscustomobject]@{ id = $n[0]; ts = $m.ts; kind = 'live'; feature = $m.feature; pid = $n[1]; exe = $n[3]; action = $m.act; reason = $m.reason; before = $(if ($own) { $n[4] } else { $m.before }) }
      if ($m.cores) { [pscustomobject]@{ id = $n[0] + 1; ts = $m.ts; kind = 'live'; feature = $m.feature; pid = $n[1]; exe = $n[3]; action = $m.cores; reason = $m.cores_why; before = $(if ($own) { $n[5] } else { '' }) } }
    }
    if ($m.gone) { foreach ($g in $m.gone.PSObject.Properties) { foreach ($r in $g.Value) { foreach ($i in $r[0]..$r[1]) { [pscustomobject]@{ ts = $m.ts; kind = 'dropped'; feature = $m.feature; exe = $g.Name; undo_of = $i } } } } }
  })
}
function Read-Chokes { @(Get-Content "$R\data\store\chokes-*.jsonl" -ErrorAction SilentlyContinue | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json }) }
function Set-Readings([string]$json) { [IO.File]::WriteAllText("$R\state\r.tmp", '{"only":"' + $x + '",' + $json + '}'); Move-Item -Force "$R\state\r.tmp" "$R\state\probe-readings.json" }
$fine = '"cpu":9,"disk_ms":0.4,"queue":0,"free_mb":900,"pageins":20,"late":2'
$stuck = '"cpu":9,"disk_ms":180,"queue":109,"per_sec":600,"free_mb":3900,"pageins":2400,"late":80'
function Start-Engine {
  $si = New-Object Diagnostics.ProcessStartInfo "$R\paceline-engine.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.EnvironmentVariables['PACELINE_ROOT'] = $R; $si.EnvironmentVariables['PACELINE_INSTANCE'] = "s40-$id"; $si.EnvironmentVariables['PACELINE_GOV2_LOG'] = "$R\governor.log"
  $si.EnvironmentVariables['PACELINE_RUN_KEY'] = "HKCU\Software\PacelineProbe-s40-$id\Run"
  $p = [Diagnostics.Process]::Start($si); $mine.Add($p.Id)
  if (-not (Wait-For { $null -ne (Get-State).ts } 40)) { throw "the engine does not answer: $(Get-Content "$R\data\engine-error.txt" -ErrorAction SilentlyContinue)" }
  $p
}
$root = [regex]::Escape("s40-$id") + '[\\\\/]jobs[\\\\/]'
@"
{"view":{"port":$Port},"bus":{"port":$Bus},"restraint":{"proc_cpu_pct":100},"power":{"enabled":false},"learner":{"enabled":false},"memory":{"enabled":false},"update":{"auto":false},"collective":{"download_packs":false},
"rules":[{"name":"${x}ruled.exe","priority":"normal"}],"exclusions":["${x}never.exe"],"hold":{"enabled":true,"job_roots":["$root"]}}
"@ | Set-Content -Encoding ascii "$R\data\config.json"
'{"steer":"on","pause_after_secs":5}' | Set-Content -Encoding ascii "$R\data\pressure.json"
Set-Readings $fine
$gov = $null
try {
  $app = Start-Dummy "${x}app.exe" "parent ${x}part.exe ${x}kid.exe"; $ruled = Start-Dummy "${x}ruled.exe" 'io'; $never = Start-Dummy "${x}never.exe" 'io'; $job = Start-Dummy "${x}job.exe" 'io' $J
  [void](Wait-For { Get-Child1 $app "${x}part.exe" } 10); $part = Get-Child1 $app "${x}part.exe"
  $was = Get-Prio $app
  # beside an installed kernel anti-cheat Paceline opens no program younger than 60 s
  Start-Sleep 62
  $e = Start-Engine
  Start-Sleep 12
  Test-Row ((Get-Prio $app) -eq $was -and @(Read-Journal | Where-Object feature -eq 'calm').Count -eq 0) "fine: RAM full, no paging, nothing slowed ($was)"
  Set-Readings $stuck; $t = [Diagnostics.Stopwatch]::StartNew()
  $low = { (Get-Prio $app) -like 'BelowNormal/2/4/*' -and (Get-Prio $part) -like 'BelowNormal/2/4/*' }
  $ok = Wait-For $low 8; $secs = [Math]::Round($t.Elapsed.TotalSeconds, 1)
  Test-Row ($ok -and $secs -le 5) "disk: the app and its second process slowed after $secs s: $(Get-Prio $app), $(Get-Prio $part)"
  $few = [int]((Get-Prio $app) -split '/')[3]; $all = [Environment]::ProcessorCount
  Test-Row ($few -gt 0 -and $few -lt $all) "disk: it runs on $few of $all logical processors, the rest stay free"
  Test-Row ((Get-Prio $ruled) -eq $was -and (Get-Prio $never) -eq $was) "disk: with a rule $(Get-Prio $ruled), on Never touch $(Get-Prio $never)"
  $row = @(Read-Journal | Where-Object { $_.feature -eq 'calm' -and $_.pid -eq $part })[0]
  Test-Row ($row.reason -match "109 requests waiting.*${x}app\.exe \(2 processes\).*MB/s disk") "disk: why: $($row.reason)"
  [void](Wait-For { (Get-State).choke.now } 4); $c = (Get-State).choke
  Test-Row (@($c.active) -contains 'disk' -and @($c.now.calmed).Count -ge 1 -and $c.now.nothing -eq '') "disk: status says '$($c.now.words)', slowed $(@($c.now.calmed) -join ' | ')"
  Test-Row (Wait-For { $r = @(Read-Chokes); $r.Count -ge 1 -and $null -eq $r[-1].end -and $r[-1].seen -ge $r[-1].ts } 4) 'disk: on record while it still runs, with no end yet'
  # child
  Set-Content "$N\spawn-0" ''
  [void](Wait-For { Get-Child1 $app "${x}kid.exe" } 5); $kid = Get-Child1 $app "${x}kid.exe"
  Test-Row (Wait-For { @(Read-Journal | Where-Object { $_.feature -eq 'calm' -and $_.pid -eq $kid -and $_.before -eq '0x20,2' }).Count -ge 1 } 75) "child: started slowed ($(Get-Prio $kid)), with a row that puts it back to normal"
  # kill
  Stop-Process -Id $e.Id -Force; $e.WaitForExit()
  Set-Content "$N\spawn-1" ''; [void](Wait-For { (Get-Child1 $app "${x}kid.exe") -ne $kid } 5); $late = Get-Child1 $app "${x}kid.exe"
  $lp = Get-Prio $late
  Set-Readings $fine
  $e = Start-Engine
  $back = { @($app, $part, $kid, $late, $job | Where-Object { (Get-Prio $_) -ne $was }).Count -eq 0 }
  $cut = @((Get-State).choke.past)[0]
  Test-Row ($cut.cut -eq $true -and $cut.ts -eq $c.now.ts) 'kill: the overload it was in is known after the restart, as one that was cut off'
  Test-Row (Wait-For $back 75) "kill: after the restart $(Get-Prio $app), $(Get-Prio $part), $(Get-Prio $kid), started with no engine there ($lp): $(Get-Prio $late)"
  # pause
  Set-Readings $stuck
  Test-Row (Wait-For { Test-Paused $job } 25) 'pause: the named job waits when slowing did not help'
  Test-Row (-not (Test-Paused $app) -and -not (Test-Paused $part) -and -not (Test-Paused $ruled)) 'pause: no other program is paused'
  Stop-Process -Id $e.Id -Force; $e.WaitForExit()
  Test-Row (Wait-For { -not (Test-Paused $job) } 2) 'pause: the engine killed, the job runs again at once'
  $e = Start-Engine
  [void](Wait-For { Test-Paused $job } 25)
  # a PowerShell whose command line names governor2, and its log line: it holds our jobs
  $si = New-Object Diagnostics.ProcessStartInfo 'powershell.exe', '-NoProfile -Command "Start-Sleep 120 # governor2 stand-in"'; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $gov = [Diagnostics.Process]::Start($si); $mine.Add($gov.Id); Start-Sleep 1
  $held = Test-Paused $job
  Set-Content "$R\governor.log" "10:00:00 governor v2.6 start pid=$($gov.Id)`n10:00:01 SUSPEND 1 procs GAME (flag=False game=x gpu3d=9% disk0idle=9%) quiet=60s"
  Test-Row ($held -and (Wait-For { -not (Test-Paused $job) } 8)) "pause: governor2 holds: Paceline's own pause ends (held before: $held)"
  Start-Sleep 12
  Test-Row (-not (Test-Paused $job)) 'pause: and none is made while governor2 holds'
  Stop-Process -Id $gov.Id -Force; Remove-Item "$R\governor.log"
  Set-Readings $fine
  Test-Row (Wait-For $back 40) "pause: all back once the disk is fine: $(Get-Prio $app), $(Get-Prio $job)"
  # game
  $game = Start-Dummy "${x}game.exe" 'io'; Set-Readings ($fine.Replace('"free_mb":900', '"free_mb":1640') + ',"game":"' + $x + 'game.exe"'); $t = [Diagnostics.Stopwatch]::StartNew()
  # an app counts for a game from 1% CPU, 1 MB/s or 300 MB on: these write about 2 MB a second to one small file
  $slow = Wait-For { (Get-Prio $app) -like 'BelowNormal/2/4/*' -or (Get-Prio $part) -like 'BelowNormal/2/4/*' } 8
  $s = Get-State
  Test-Row ($s.notice.title -eq "Only 1.6 GB of RAM free for ${x}game.exe" -and $s.notice.text -match 'Most RAM is held by') "game: the note: $($s.notice.title). $($s.notice.text)"
  Test-Row ((Get-Prio $game) -eq $was -and $slow) "game: itself untouched ($(Get-Prio $game)); slowed for it within $([Math]::Round($t.Elapsed.TotalSeconds,1)) s: $slow, $(@($s.choke.for_game) -join ' | ')"
  Test-Row ($null -eq $s.choke.now) 'game: no choke is claimed'
  Start-Sleep 6; Test-Row (@(Get-Content "$R\data\store\events-*.jsonl" -ErrorAction SilentlyContinue | Where-Object { $_ -match 'little free RAM' }).Count -le 1 -and (Get-State).notice.id -eq $s.notice.id) 'game: said once'
  Stop-Process -Id $game -Force; Set-Readings $fine
  Test-Row (Wait-For $back 45) 'game: all back after it'
  # stop
  Set-Readings $stuck; [void](Wait-For $low 8); $mid = Get-Prio $app
  Set-Content "$R\state\stop" 'stop'
  Test-Row ((Wait-For { $e.HasExited } 75) -and (& $back)) "stop: $mid before, $(Get-Prio $app) after, the engine gone"
  $rows = Read-Journal; $closed = @($rows | Where-Object undo_of | ForEach-Object undo_of)
  Test-Row (@($rows | Where-Object { $_.kind -eq 'live' -and $closed -notcontains $_.id }).Count -eq 0) "stop: no change left open among $($rows.Count) journal rows"
  $ep = Read-Chokes
  Test-Row ($ep.Count -ge 2 -and $ep[-1].late_before -eq 80) "stop: $($ep.Count) times it choked are stored, with the delay before ($($ep[-1].late_before) ms)"
} finally {
  foreach ($p in $mine) { try { Stop-Process -Id $p -Force -ErrorAction Stop } catch {} }
  Get-CimInstance Win32_Process -Filter "Name LIKE '${x}%'" | Where-Object { $_.ExecutablePath -like "$R\*" } | ForEach-Object { try { Stop-Process -Id $_.ProcessId -Force -ErrorAction Stop } catch {} }
  Remove-Item "HKCU:\Software\PacelineProbe-s40-$id" -Recurse -Force -ErrorAction SilentlyContinue
  Start-Sleep 1; Remove-Item $R -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S40 FAIL: $($fail.Count)"; exit 1 } else { 'S40 PASS'; exit 0 }
