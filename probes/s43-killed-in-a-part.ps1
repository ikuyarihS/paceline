# Probe: an engine killed while it takes a part of a large paused program out of RAM (actuate::empty_memory) leaves no hard
# memory limit behind. A real engine with a scratch root holds one dummy job of -Mb MB through its pause file; the engine is
# ended -At ms after the job begins to shrink, once per value, each time with a new job. After each kill: the job runs, has no hard limit and gets
# all its memory back. The next engine empties it to the end.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid. No window opens.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Mb = 900,
  [int[]]$At = @(0, 0, 0, 3, 6, 9, 12, 16, 20)
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
if ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB -lt $Mb + 2048) { 'unmeasured: too little free RAM'; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s43-$id"; $J = "$R\jobs"
New-Item -ItemType Directory -Force "$R\data", "$R\state", $J | Out-Null
Copy-Item "$Bin\paceline-engine.exe" $R
Add-Type -OutputAssembly "$J\s43job.exe" -OutputType ConsoleApplication -TypeDefinition @'
using System;
static class P { static void Main(string[] a) {
  var b = new byte[(long)int.Parse(a[0]) << 20]; long s = 0;
  for (int i = 0; i < b.Length; i += 4096) b[i] = (byte)(i >> 12 | 1);
  for (;;) { for (int i = 0; i < b.Length; i += 4096) s += b[i]; System.Threading.Thread.Sleep(200); }
} }
'@
Add-Type @'
using System; using System.Diagnostics; using System.Runtime.InteropServices;
public static class S43 {
  [DllImport("kernel32.dll")] static extern bool GetProcessWorkingSetSizeEx(IntPtr h, out IntPtr a, out IntPtr b, out int f);
  [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr h, int c);
  [DllImport("psapi.dll")] static extern bool GetProcessMemoryInfo(IntPtr h, long[] m, int n);
  public static long Ws(IntPtr h) { var m = new long[9]; GetProcessMemoryInfo(h, m, 72); return m[2]; }
  public static long[] Limits(IntPtr h) { IntPtr a, b; int f; GetProcessWorkingSetSizeEx(h, out a, out b, out f); return new long[] { (long)a, (long)b, f }; }
  // ends the engine that many ms after the job has lost its first 2 MB, or a limit of it changed; what the job held then, MB
  public static long Kill(IntPtr job, IntPtr engine, double ms, int sec) {
    long most = Ws(job), max = Limits(job)[1]; var t = Stopwatch.StartNew();
    while (t.Elapsed.TotalSeconds < sec) {
      long w = Ws(job); if (w > most) most = w;
      if (w < most - (2 << 20) || Limits(job)[1] != max) { var k = Stopwatch.StartNew(); while (k.Elapsed.TotalMilliseconds < ms) { } TerminateProcess(engine, 1); return Ws(job) >> 20; }
    }
    return -1;
  }
}
'@
function Get-FreePort { $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0; $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
$Port = Get-FreePort; $Bus = Get-FreePort; $file = "$R\HOLD-NOW"
$vars = @{ PACELINE_ROOT = $R; PACELINE_INSTANCE = "s43-$id"; PACELINE_GOV2_LOG = "$R\governor.log"; PACELINE_RUN_KEY = "HKCU\Software\PacelineProbe-s43-$id\Run" }
function Start-Mine([string]$exe, [string]$run) {
  $si = New-Object Diagnostics.ProcessStartInfo $exe, $run; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.WorkingDirectory = $R
  foreach ($k in $vars.Keys) { $si.EnvironmentVariables[$k] = $vars[$k] }
  $p = [Diagnostics.Process]::Start($si); $null = $p.Handle; $p
}
function Wait-For([scriptblock]$c, [double]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 200 }; [bool](& $c) }
function Start-Engine { $p = Start-Mine "$R\paceline-engine.exe" ''; if (-not (Wait-For { try { $null -ne (Invoke-RestMethod "http://127.0.0.1:$Port/api/status" -TimeoutSec 2).status.ts } catch { $false } } 40)) { throw 'the engine does not answer' }; $p }
$root = [regex]::Escape("s43-$id") + '[\\\\/]jobs[\\\\/]'
@"
{"view":{"port":$Port},"bus":{"port":$Bus},"restraint":{"enabled":false},"power":{"enabled":false},"learner":{"enabled":false},"memory":{"enabled":false},"update":{"auto":false},"collective":{"download_packs":false},
"hold":{"enabled":true,"job_roots":["$root"],"claude_jobs":true,"pause_file":"$($file.Replace('\', '\\'))"}}
"@ | Set-Content -Encoding ascii "$R\data\config.json"
$e = $null; $job = $null
try {
  foreach ($ms in $At) {
    if ($job) { Stop-Process -Id $job.Id -Force; $job.WaitForExit() }
    $job = Start-Mine "$J\s43job.exe" "$Mb"
    if (-not (Wait-For { [S43]::Ws($job.Handle) -gt $Mb * 1MB } 30)) { throw 'the job does not fill its memory' }
    $e = Start-Engine
    Set-Content $file ''
    $w = [S43]::Kill($job.Handle, $e.Handle, $ms, 60)
    if ($w -lt 0) { throw 'no part left RAM within 60 s (a busy disk?)' }
    $null = $e.WaitForExit(10000); Remove-Item $file
    $l = [S43]::Limits($job.Handle); $hard = ($l[2] -band 5) -ne 0
    $back = Wait-For { [S43]::Ws($job.Handle) -gt $Mb * 1MB } 5
    Test-Row (-not $hard -and $back) "killed after $ms ms at $w MB: most $([math]::Round($l[1] / 1MB)) MB, $(if ($hard) { 'HARD' } else { 'soft' }), holds $([S43]::Ws($job.Handle) -shr 20) MB again"
  }
  $e = Start-Engine; Set-Content $file ''
  $all = Wait-For { [S43]::Ws($job.Handle) -lt 20MB } 60
  $l = [S43]::Limits($job.Handle)
  Test-Row ($all -and ($l[2] -band 5) -eq 0) "the next engine empties it: $([S43]::Ws($job.Handle) -shr 20) MB left"
} catch { Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)" } finally {
  if ($e -and -not $e.HasExited) { Set-Content "$R\state\stop" 'stop'; if (-not $e.WaitForExit(30000)) { Stop-Process -Id $e.Id -Force } }
  if ($job -and -not $job.HasExited) { Stop-Process -Id $job.Id -Force }
  if (Test-Path "HKCU:\Software\PacelineProbe-s43-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s43-$id" -Recurse -Force }
  Start-Sleep 1; if (-not $fail.Count) { Remove-Item $R -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($fail.Count) { "S43 FAIL: $($fail.Count) row(s), kept: $R"; exit 1 }
'S43 PASS'; exit 0
