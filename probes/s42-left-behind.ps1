# Probe: which programs the game hold takes besides the jobs a pattern names (governor::Orphans, own_work, launchers), on a
# real engine with a scratch root and programs this probe builds and starts itself.
#   lane     a program whose starter has ended, in the console of its own job: held
#   free     what an ended job left behind that is not plainly its own work runs on: started detached, with a console of its
#            own, listening on a TCP or UDP port, serving a named pipe (waited at in two ways, both ways or only read or only written), a program for windows and the
#            console program above it
#   game     such a program for windows on the "Always a game" list is still seen as a game
#   bank     with -Vault (a folder with bin\hook.mjs and bin\memd.mjs, copied first): a job runs a hook, the hook starts its
#            server detached, hook and job end. The server runs on and the next hook is as fast as before
#   starter  a script above a job is held, also one that reads what its job says; pythonw, a Claude session run by node, one in
#            hold.skip and one that serves a named pipe are not
#   burst    twelve left-behind servers that block at their pipes cost no look of the engine 1.5 s
#   restart  another engine: the lane, whose starter ended before it began, is held again
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid. No window opens.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [string]$Vault = '',
  # (the one in WindowsApps only opens the store)
  [string]$Python = $(@(@(Get-Command python -All -ErrorAction SilentlyContinue | ForEach-Object Source) + @(Get-ChildItem "$env:LOCALAPPDATA\Python\*\python.exe", "$env:LOCALAPPDATA\Programs\Python\*\python.exe" -ErrorAction SilentlyContinue | ForEach-Object FullName) | Where-Object { $_ -and $_ -notlike '*\WindowsApps\*' })[0])
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
$node = (Get-Command node -ErrorAction SilentlyContinue).Source
if (-not $node) { 'unmeasured: no node'; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s42-$id"; $J = "$R\jobs"; $N = "$R\other"; $cli = "$N\node_modules\@anthropic-ai\claude-code"
New-Item -ItemType Directory -Force "$R\data", "$R\state", $J, $N, $cli | Out-Null
function Get-FreePort { $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0; $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
$Port = Get-FreePort; $Bus = Get-FreePort
Copy-Item "$Bin\paceline-engine.exe" $R
$src = @'
using System; using System.Diagnostics; using System.IO; using System.IO.Pipes; using System.Net; using System.Net.Sockets; using System.Runtime.InteropServices; using System.Text; using System.Threading;
static class P {
  [StructLayout(LayoutKind.Sequential)] struct SI { public int cb; public IntPtr a, b, c; public int x, y, xs, ys, xc, yc, f, fl; public short sw, r; public IntPtr r2, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr p, t; public int pid, tid; }
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool CreateProcessW(string n, StringBuilder c, IntPtr a, IntPtr b, bool i, int f, IntPtr e, string d, ref SI s, out PI p);
  // 0: in this console; 8: detached; 0x8000000: a console of its own, without a window
  static void Start(string exe, string args, int flags) {
    var s = new SI(); s.cb = Marshal.SizeOf(s); PI p; string dir = Path.GetDirectoryName(Process.GetCurrentProcess().MainModule.FileName);
    if (!CreateProcessW(null, new StringBuilder("\"" + Path.GetFullPath(Path.Combine(dir, exe)) + "\" " + args), IntPtr.Zero, IntPtr.Zero, false, flags, IntPtr.Zero, null, ref s, out p)) throw new Exception(exe + " " + Marshal.GetLastWin32Error());
  }
  static void Main(string[] a) {
    string o = Path.Combine("..", "other");
    switch (a[0]) {
      // one job: starts the program, stays until the engine has seen both, ends
      case "job": Start(Path.Combine(o, a[1]), a[2], int.Parse(a[3])); Thread.Sleep(9000); return;
      case "starts": Start(Path.Combine(Path.Combine("..", a[1]), a[2]), "idle", 0); break;
      case "game": Start("s42win.exe", "idle", 0); break;
      case "tcp": new TcpListener(IPAddress.Loopback, 0).Start(); break;
      case "udp": new UdpClient(0); break;
      case "pipe": new NamedPipeServerStream("s42-" + Process.GetCurrentProcess().Id).WaitForConnection(); break;
      case "pipe2": new NamedPipeServerStream("s42-" + Process.GetCurrentProcess().Id, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous).BeginWaitForConnection(null, null); break;
      case "pipein": new NamedPipeServerStream("s42-" + Process.GetCurrentProcess().Id, PipeDirection.In).WaitForConnection(); break;
      case "pipein2": new NamedPipeServerStream("s42-" + Process.GetCurrentProcess().Id, PipeDirection.In, 4).WaitForConnection(); break;
      case "pipeout": new NamedPipeServerStream("s42-" + Process.GetCurrentProcess().Id, PipeDirection.Out, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous).BeginWaitForConnection(null, null); break;
      case "app.pyw": Start(Path.Combine(Path.Combine("..", "jobs"), "s42kid.exe"), "idle", 0); break;
    }
    Thread.Sleep(900000);
  }
}
'@
Add-Type -TypeDefinition $src -OutputAssembly "$N\s42con.exe" -OutputType ConsoleApplication
Add-Type -TypeDefinition $src.Replace('static class P', 'static class W') -OutputAssembly "$N\s42win.exe" -OutputType WindowsApplication
$left = 'lane', 'detached', 'own', 'tcp', 'udp', 'pipe', 'pipe2', 'pipein', 'pipein2', 'pipeout', 'over'
foreach ($c in $left) { Copy-Item "$N\s42con.exe" "$N\s42$c.exe" }
Copy-Item "$N\s42con.exe" "$N\s42burst.exe"
foreach ($c in 's42job.exe', 's42kid.exe') { Copy-Item "$N\s42con.exe" "$J\$c" }
Copy-Item "$N\s42win.exe" "$N\pythonw.exe"
# (without the job's path in its own command line, or it would be a job by the pattern)
$run = "require('child_process').spawn(process.cwd()+'/jobs/s42kid.exe',['idle'],{stdio:'ignore'});setInterval(()=>{},1000);"
foreach ($f in "$N\plain.js", "$N\skipme.js", "$cli\cli.js") { [IO.File]::WriteAllText($f, $run) }
[IO.File]::WriteAllText("$N\up.cmd", '"%CD%\jobs\s42kid.exe" idle')
[IO.File]::WriteAllText("$N\for.cmd", '@for /f %%i in (''"%CD%\jobs\s42kid.exe" idle'') do @rem')
$kid = "[os.path.join(os.getcwd(), 'jobs', 's42kid.exe'), 'idle']"
[IO.File]::WriteAllText("$N\up1.py", "import os, subprocess`np = subprocess.Popen($kid, stdout=subprocess.PIPE, stderr=subprocess.PIPE)`np.communicate()`n")
[IO.File]::WriteAllText("$N\up2.py", "import asyncio, os`nasync def m():`n    p = await asyncio.create_subprocess_exec(*$kid, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)`n    await p.communicate()`nasyncio.run(m())`n")
[IO.File]::WriteAllText("$N\up3.py", "import multiprocessing, os, subprocess, sys`nsys.stderr = open(os.devnull, 'w')`ndef f(i): subprocess.run($kid, stdout=subprocess.PIPE)`nif __name__ == '__main__':`n    with multiprocessing.Pool(2) as p: p.map(f, [1, 2])`n")
[IO.File]::WriteAllText("$N\up.ps1", '& "$PWD\jobs\s42kid.exe" idle | Out-Null')
[IO.File]::WriteAllText("$N\up.sh", '"$PWD/jobs/s42kid.exe" idle; true')
[IO.File]::WriteAllText("$N\piped.js", $run.Replace("'ignore'", "'pipe'"))
[IO.File]::WriteAllText("$N\serves.js", "require('net').createServer(()=>{}).listen('\\\\.\\pipe\\s42-serves-'+process.pid);" + $run)
# (the hook gets its input late, so the engine has seen it before it starts its server and ends)
[IO.File]::WriteAllText("$J\hooks.mjs", "import {spawn} from 'node:child_process';const h=spawn(process.execPath,[process.argv[2],'post-tool'],{stdio:['pipe','ignore','ignore']});setTimeout(()=>h.stdin.end('{}'),6000);h.on('exit',()=>{});")
$mine = New-Object System.Collections.Generic.List[int]
$vars = @{ PACELINE_ROOT = $R; PACELINE_INSTANCE = "s42-$id"; PACELINE_GOV2_LOG = "$R\governor.log"; PACELINE_RUN_KEY = "HKCU\Software\PacelineProbe-s42-$id\Run"; MEMORY_BANK_ROOT = "$R\vault"; MEMORY_BANK_RESIDENT_PARENT = "$PID" }
function Start-Mine([string]$exe, [string]$run) {
  $si = New-Object Diagnostics.ProcessStartInfo $exe, $run; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.WorkingDirectory = $R; $si.RedirectStandardInput = $true
  foreach ($k in $vars.Keys) { $si.EnvironmentVariables[$k] = $vars[$k] }
  $p = [Diagnostics.Process]::Start($si); $p.StandardInput.Close(); $mine.Add($p.Id); $p
}
function Get-Mine([string]$like) { @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Replace('/', '\').Contains($R) -and $_.CommandLine -like $like -and $_.Name -ne 'conhost.exe' }) }
function Test-Paused([int]$p) { $q = Get-Process -Id $p -ErrorAction SilentlyContinue; if (-not $q) { return $false }; @($q.Threads | Where-Object { -not ($_.ThreadState -eq 'Wait' -and $_.WaitReason -eq 'Suspended') }).Count -eq 0 }
# paused now, or ever by this engine: the threads of one that waits at its pipe do not show it, the journal does
function Test-Taken([int]$p) { (Test-Paused $p) -or @(Get-ChildItem "$R\data\store\journal-*.jsonl" -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ -like "*`"pid`":$p,*`"action`":`"suspend`"*" }).Count -gt 0 }
function Wait-For([scriptblock]$c, [double]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 300 }; [bool](& $c) }
function Get-State { try { (Invoke-RestMethod "http://127.0.0.1:$Port/api/status" -TimeoutSec 2).status } catch { $null } }
function Start-Engine { $p = Start-Mine "$R\paceline-engine.exe" ''; if (-not (Wait-For { $null -ne (Get-State).ts } 40)) { throw 'the engine does not answer' }; $p }
function Stop-Engine($p) { Set-Content "$R\state\stop" 'stop'; if (-not $p.WaitForExit(60000)) { throw 'the engine does not end' } }
$root = [regex]::Escape("s42-$id") + '[\\\\/]jobs[\\\\/]'
$file = "$R\HOLD-NOW"
@"
{"view":{"port":$Port},"bus":{"port":$Bus},"restraint":{"enabled":false},"power":{"enabled":false},"learner":{"enabled":false},"memory":{"enabled":false},"update":{"auto":false},"collective":{"download_packs":false},"games":{"always":["s42win.exe"]},
"hold":{"enabled":true,"job_roots":["$root"],"skip":["skipme"],"claude_jobs":true,"pause_file":"$($file.Replace('\', '\\'))","free_memory":false}}
"@ | Set-Content -Encoding ascii "$R\data\config.json"
try {
  $e = Start-Engine
  if ($Vault) {
    New-Item -ItemType Directory -Force "$R\vault" | Out-Null; Copy-Item "$Vault\bin" "$R\vault\bin" -Recurse
    $null = Start-Mine $node "`"$J\hooks.mjs`" `"$R\vault\bin\hook.mjs`""
  }
  foreach ($c in 'lane', 'tcp', 'udp', 'pipe', 'pipe2', 'pipein', 'pipein2', 'pipeout') { $null = Start-Mine "$J\s42job.exe" "job s42$c.exe $c 0" }
  $null = Start-Mine "$J\s42job.exe" 'job s42detached.exe idle 8'
  $null = Start-Mine "$J\s42job.exe" 'job s42own.exe idle 134217728'
  $null = Start-Mine "$J\s42job.exe" 'job s42over.exe game 0'
  foreach ($c in 1..12) { $null = Start-Mine "$J\s42job.exe" "job s42burst.exe $(if ($c -gt 8) { 'pipein' } else { 'pipe' }) 0" }
  $s = @{ piped = (Start-Mine $node "`"$N\piped.js`"").Id; serves = (Start-Mine $node "`"$N\serves.js`"").Id; plain = (Start-Mine $node "`"$N\plain.js`"").Id; skipped = (Start-Mine $node "`"$N\skipme.js`"").Id; claude = (Start-Mine $node "`"$cli\cli.js`"").Id; pythonw = (Start-Mine "$N\pythonw.exe" 'app.pyw').Id }
  $sh = @{ cmd = (Start-Mine "$env:SystemRoot\System32\cmd.exe" "/c `"$N\up.cmd`"").Id; powershell = (Start-Mine "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" "-NoProfile -ExecutionPolicy Bypass -File `"$N\up.ps1`"").Id }
  $sh['cmd for /f'] = (Start-Mine "$env:SystemRoot\System32\cmd.exe" "/c `"$N\for.cmd`"").Id
  if ($Python) {
    $sh['python subprocess'] = (Start-Mine $Python "`"$N\up1.py`"").Id; $sh['python asyncio'] = (Start-Mine $Python "`"$N\up2.py`"").Id; $sh['python multiprocessing'] = (Start-Mine $Python "`"$N\up3.py`"").Id
  } else { 'unmeasured: no Python (-Python <python.exe>)' }
  $g = (Get-Command git -ErrorAction SilentlyContinue).Source; while ($g -and -not (Test-Path "$g\bin\bash.exe")) { $g = Split-Path $g }
  $bash = "$g\bin\bash.exe"
  if ($g) { $sh.bash = (Start-Mine $bash "`"$($N.Replace('\', '/'))/up.sh`"").Id } else { 'unmeasured: no Git bash' }
  Start-Sleep 16
  $of = @{}; foreach ($c in $left) { $of[$c] = [int]@(Get-Mine "*\s42$c.exe*" | Where-Object { $_.Name -eq "s42$c.exe" })[0].ProcessId }
  $win = [int]@(Get-CimInstance Win32_Process -Filter "Name='s42win.exe'" | Where-Object { $_.ParentProcessId -eq $of['over'] })[0].ProcessId
  Test-Row (@(Get-Process s42job -ErrorAction SilentlyContinue).Count -eq 0 -and @($of.Values | Where-Object { -not $_ }).Count -eq 0 -and $win) 'every job has ended, what it started runs'
  Test-Row (@((Get-State).games) -contains 's42win.exe') "game: a game that a left-behind program started is seen ($(@((Get-State).games) -join ', '))"
  Set-Content $file ''
  Test-Row (Wait-For { Test-Paused $of['lane'] } 12) 'lane: in the console of its ended job, held'
  Start-Sleep 6
  foreach ($c in $left | Where-Object { $_ -ne 'lane' }) { Test-Row (-not (Test-Taken $of[$c])) "free: $c runs on" }
  Test-Row (-not (Test-Taken $win)) 'free: the program for windows under a console program runs on'
  Test-Row (Test-Paused $s.plain) 'starter: a script above a job is held'
  Test-Row (Test-Paused $s.piped) 'starter: and one that reads what its job says'
  foreach ($c in $sh.Keys) { Test-Row (Test-Taken $sh[$c]) "starter: a $c script above a job is held" }
  $b = @(Get-Process s42burst -ErrorAction SilentlyContinue)
  Test-Row ($b.Count -eq 12 -and @($b | Where-Object { Test-Taken $_.Id }).Count -eq 0) "burst: $($b.Count) servers run on"
  foreach ($c in 'pythonw', 'claude', 'skipped', 'serves') { Test-Row (-not (Test-Taken $s[$c])) "starter: $c runs on" }
  if ($Vault) {
    $srv = @(Get-Mine '*memd.mjs*')
    $t = [Diagnostics.Stopwatch]::StartNew(); $h = Start-Mine $node "`"$R\vault\bin\hook.mjs`" post-tool"; $ended = $h.WaitForExit(20000); $sec = $t.Elapsed.TotalSeconds
    Test-Row ($srv.Count -ge 1 -and @($srv | Where-Object { Test-Taken $_.ProcessId }).Count -eq 0) "bank: $($srv.Count) server(s), $(@($srv | Where-Object { Test-Taken $_.ProcessId }).Count) paused"
    Test-Row ($ended -and $sec -lt 3) "bank: a hook of another session takes $([math]::Round($sec, 2)) s"
  }
  Stop-Engine $e
  $slow = @(Get-ChildItem "$R\data\store\events-*.jsonl" -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ -like '*a slow step*' -and $_ -like '*"programs"*' })
  Test-Row ($slow.Count -eq 0) "burst: no look was held up ($($slow -join ' '))"
  Test-Row (-not (Test-Paused $of['lane']) -and -not (Test-Paused $s.plain)) 'restart: the engine ended, nothing is paused'
  $e = Start-Engine
  Test-Row (Wait-For { Test-Paused $of['lane'] } 15) 'restart: the next engine holds the lane again'
  Test-Row (-not (Test-Taken $of['detached']) -and -not (Test-Taken $of['pipe']) -and -not (Test-Taken $win)) 'restart: and nothing that ran on before'
  Stop-Engine $e
  Test-Row (-not (Test-Paused $of['lane'])) 'the engine ended, nothing is paused'
} catch {
  Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
} finally {
  # the engine first and by its stop file: it lets go what it holds
  if ($e -and -not $e.HasExited) { Set-Content "$R\state\stop" 'stop'; if (-not $e.WaitForExit(30000)) { Stop-Process -Id $e.Id -Force } }
  foreach ($q in Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and (($_.ExecutablePath -and $_.ExecutablePath.StartsWith("$R\", 'OrdinalIgnoreCase')) -or ($_.Name -in 'node.exe', 'cmd.exe', 'powershell.exe', 'bash.exe', 'python.exe' -and $_.CommandLine -and $_.CommandLine.Replace('/', '\').Contains("$R\"))) }) { Stop-Process -Id $q.ProcessId -Force -ErrorAction SilentlyContinue }
  if (Test-Path "HKCU:\Software\PacelineProbe-s42-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s42-$id" -Recurse -Force }
  Start-Sleep 1; if (-not $fail.Count) { Remove-Item $R -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($fail.Count) { "S42 FAIL: $($fail.Count) row(s), kept: $R"; exit 1 }
'S42 PASS'; exit 0
