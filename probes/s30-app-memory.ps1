# Probe ("PacelineApp uses about 320 MB"): the desktop app's memory, measured. Runs a
# PacelineApp.exe as the owner runs it (the window, then closed to the tray), on a desktop of its own (never seen,
# never in the taskbar or the tray) against the live fixture: ui/fixtures/status.json served live over HTTP at
# /api/status (the engine's reply) with ui/fixtures/data as its data folder. Same view for every build: the window as
# it opens (Overview), SettleSecs after start; then the window closed to the tray, TraySecs later.
# Prints private bytes and working set for both, as one line "MEM window_private=.. window_ws=.. tray_private=.. tray_ws=.." (MB).
# -MaxTrayPrivateMb: pass when the tray private bytes are at most this (0 = measure only). Exit 0 = pass, 1 = fail,
# 2 = unmeasured. The app is two processes while its window is open (the window is a child of the tray program): both count.
# -Live: the live fixture is this PC's running engine instead (its /api/status at -LivePort, read only, GET; nothing is
# posted) with a copy of its data folder (-LiveData); the app's own ports stay apart from the live app's.
# -EngineBin: a real engine of that build folder on the scratch root instead (own ports, every part that acts switched off),
# with -LiveData copied in: live data that changes, as the owner's does. Then CPU is measured too: the app's own CPU time over
# -CpuSecs with the window open and again in the tray, in % of one core ("window_cpu=.. tray_cpu=..").
# -Status: the fixture server gives this saved reply instead (e.g. the "full" state of ui/fixtures/orbit), with the data folder
# beside it, and CPU is measured with it. Since the window draws nothing that cannot be seen, and nobody sees this desktop,
# window_cpu is the cost of a hidden window; -Seen measures it as if it were on the screen (PACELINE_SEEN, probes only).
# -State: a state of ui/fixtures/orbit/status-orbit.json (or of the -Status file) as the reply, no other file needed: calm = 6%
# load, full = 90% and everything moves, helped = programs slowed for a game.
# The app always runs from a copy that is alone in the probe's own folder: no paceline.exe or engine stands beside it.
# -Ring: what goes around the orbit (gauges, fullest, actions, nothing); without it the app's own choice.
# -Look: how the tile Programs shows them (water, floor, blocks); -Layout: how the first page is laid out (tidy, wide, sea).
# -Vary: every reply differs a little from the one before (load, answer time, graphics, heat), as a living PC's does.
# -Visible: on the desktop in front of you instead, for what only a screen shows: "DWM window_cpu=.. tray_cpu=.. window_gpu=..
# tray_gpu=..", what Windows' compositor (dwm.exe) and the graphics card use while the window is open and after it closed; the
# difference is what the window costs there. Touch nothing meanwhile: every other window counts too.
param([switch]$Seen, [switch]$Vary, [switch]$Visible, [ValidateSet('', 'gauges', 'fullest', 'actions', 'nothing')][string]$Ring = '', [ValidateSet('', 'water', 'floor', 'blocks')][string]$Look = '', [ValidateSet('', 'tidy', 'wide', 'sea')][string]$Layout = '', [string]$Status = '', [ValidateSet('', 'calm', 'full', 'helped')][string]$State = '', [string]$EngineBin = '', [int]$CpuSecs = 60, [string]$Exe = '', [string]$Out = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }), [int]$SettleSecs = 45, [int]$TraySecs = 30, [double]$MaxTrayPrivateMb = 0, [int]$Port = 47691, [switch]$Live, [int]$LivePort = 47610, [string]$LiveData = $env:PACELINE_LIVE_DATA)
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }) 'PacelineApp.exe' }
if (-not (Test-Path $Exe)) { "unmeasured: no $Exe"; exit 2 }
if ($State -and -not $Status) { $Status = Join-Path $repo 'ui\fixtures\orbit\status-orbit.json' }
if (-not (Get-Command node -ErrorAction SilentlyContinue)) { "unmeasured: node missing (the fixture server)"; exit 2 }
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public static class S30Desk {
  [DllImport("user32.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreateDesktop(string name, IntPtr dev, IntPtr mode, int flags, uint access, IntPtr sa);
  [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct SI { public int cb; public string reserved; public string desktop; public string title; public int x, y, xs, ys, xc, yc, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] public struct PI { public IntPtr hp, ht; public int pid, tid; }
  [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)] static extern bool CreateProcess(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string dir, ref SI si, out PI pi);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr d, EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static int Start(string desk, string exe) {
    var si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); si.desktop = @"WinSta0\" + desk;
    PI pi;
    // BELOW_NORMAL_PRIORITY_CLASS
    if (!CreateProcess(exe, new StringBuilder("\"" + exe + "\""), IntPtr.Zero, IntPtr.Zero, false, 0x4000, IntPtr.Zero, System.IO.Path.GetDirectoryName(exe), ref si, out pi)) return -Marshal.GetLastWin32Error();
    CloseHandle(pi.ht); CloseHandle(pi.hp); return pi.pid;
  }
  // the visible titled top-level windows of pid on the desktop
  public static List<IntPtr> Windows(IntPtr desk, int[] pids) {
    var r = new List<IntPtr>();
    EnumDesktopWindows(desk, (h, l) => { int p; GetWindowThreadProcessId(h, out p); var sb = new StringBuilder(256); GetWindowText(h, sb, 256); if (Array.IndexOf(pids, p) >= 0 && IsWindowVisible(h) && sb.Length > 0) r.Add(h); return true; }, IntPtr.Zero);
    return r;
  }
  public static void Close(IntPtr h) { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); }
}
"@
New-Item -ItemType Directory -Force $Out | Out-Null
$root = Join-Path $Out ('s30-root-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force "$root\data", "$root\app" | Out-Null
Copy-Item $Exe "$root\app\PacelineApp.exe"; $Exe = "$root\app\PacelineApp.exe"
if ($Live) {
    try { $null = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$LivePort/api/status" -TimeoutSec 3 } catch { "unmeasured: no live engine at 127.0.0.1:$LivePort"; exit 2 }
    if (-not $LiveData -or -not (Test-Path $LiveData)) { "unmeasured: no live data at '$LiveData' (-LiveData or PACELINE_LIVE_DATA: the install's data folder)"; exit 2 }
    Get-ChildItem $LiveData -Force | Where-Object { $_.Name -notin 'config.json', 'app.json' } | Copy-Item -Destination "$root\data" -Recurse
    $viewPort = $LivePort
} else {
    $fxData = if ($Status) { Join-Path (Split-Path $Status) 'data' } else { Join-Path $repo 'ui\fixtures\data' }
    if (Test-Path $fxData) { Copy-Item -Recurse "$fxData\*" "$root\data" }
    $viewPort = $Port
}
[IO.File]::WriteAllText("$root\data\config.json", "{`"view`":{`"port`":$viewPort},`"bus`":{`"port`":$($Port + 1)}$(if ($EngineBin) { ',"restraint":{"enabled":false},"power":{"enabled":false},"hold":{"enabled":false},"learner":{"enabled":false},"memory":{"enabled":false},"update":{"auto":false},"collective":{"download_packs":false}' })}")
$engine = $null
if ($EngineBin) {
    if ($LiveData) { New-Item -ItemType Directory -Force "$root\data\store" | Out-Null; Get-ChildItem "$LiveData\store" | Sort-Object LastWriteTime | Select-Object -Last 24 | Copy-Item -Destination "$root\data\store" }
    Copy-Item "$EngineBin\paceline.exe", "$EngineBin\paceline-engine.exe" $root
    $si = New-Object Diagnostics.ProcessStartInfo "$root\paceline-engine.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
    $si.EnvironmentVariables['PACELINE_ROOT'] = $root; $si.EnvironmentVariables['PACELINE_INSTANCE'] = 's30-' + (Split-Path $root -Leaf); $si.EnvironmentVariables['PACELINE_GOV2_LOG'] = "$root\none.log"; $si.EnvironmentVariables['PACELINE_RUN_KEY'] = 'HKCU\Software\PacelineProbeS30\Run'
    $engine = [Diagnostics.Process]::Start($si)
}
function Get-Parts { @($appPid) + @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$appPid and Name='PacelineApp.exe'" | ForEach-Object { [int]$_.ProcessId }) }
function Get-Sum([string]$what) { (Get-Process -Id (Get-Parts) -ErrorAction SilentlyContinue | Measure-Object -Property $what -Sum).Sum }
# (dwm.exe in % of one core, the graphics card in % of its busiest kind of work, both on average over $secs)
function Get-Dwm([int]$secs) {
    $ids = @(Get-Process dwm -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    $c = @(Get-Counter '\Process(dwm*)\% Processor Time', '\GPU Engine(*)\Utilization Percentage' -SampleInterval 1 -MaxSamples $secs -ErrorAction SilentlyContinue)
    $n = [Math]::Max(1, $c.Count); $all = $c | ForEach-Object { $_.CounterSamples }
    $gpu = $all | Where-Object { $_.InstanceName -match '^pid_(\d+)_.*engtype_(.+)$' -and [int]$Matches[1] -in $ids } | Group-Object { $_.InstanceName -replace '^.*engtype_', '' } | ForEach-Object { ($_.Group | Measure-Object CookedValue -Sum).Sum / $n } | Sort-Object -Descending | Select-Object -First 1
    @((($all | Where-Object { $_.Path -match '\\process\(' } | Measure-Object CookedValue -Sum).Sum / $n), [double]$gpu)
}
function Get-CpuPct([int]$secs) { $ids = Get-Parts; function Get-Used { (Get-Process -Id $ids -ErrorAction SilentlyContinue | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum }; $a = Get-Used; $t = [Diagnostics.Stopwatch]::StartNew(); if ($Visible) { $script:dwm = Get-Dwm $secs } else { Start-Sleep -Seconds $secs }; ((Get-Used) - $a) / $t.Elapsed.TotalSeconds * 100 }
[IO.File]::WriteAllText("$root\data\app.json", ('{"pacelineOn":true,"startWithWindows":false' + $(if ($Ring) { ',"orbitRing":"' + $Ring + '"' }) + $(if ($Look) { ',"programsLook":"' + $Look + '"' }) + $(if ($Layout) { ',"overviewLayout":"' + $Layout + '"' }) + '}'))
$srv = Join-Path $root 'serve.js'
$hits = Join-Path $root 'hits.txt'
[IO.File]::WriteAllText($srv, @"
const http = require('http'), fs = require('fs');
// (the reply names this probe's folder: without it the app takes a reply for that of any other engine that runs on this PC, and
// says "Not running")
const saved = JSON.parse(fs.readFileSync(process.argv[2]).toString().replace(/^\uFEFF/, ''));
const state = process.argv[6];
if (state !== 'none') Object.assign(saved.status, ((saved.states || {})[state] || {}).status);
if (state === 'calm') saved.status.cpu_total = 6;
if (saved.status) saved.status.root = __dirname;
const status = JSON.stringify(saved), vary = process.argv[5] === 'vary';
const near = (v, by) => typeof v === 'number' ? Math.max(0, Math.round((v + (Math.random() - 0.5) * 2 * by) * 10) / 10) : v;
let n = 0;
http.createServer((q, r) => {
  if (q.url.startsWith('/api/status')) {
    n++; fs.writeFileSync(process.argv[3], String(n));
    let out = status;
    if (vary) { const o = structuredClone(saved), s = o.status; s.ts = Math.floor(Date.now() / 1000); s.cpu_total = near(s.cpu_total, 2); s.gpu = near(s.gpu, 1); s.temp_cpu = Math.round(near(s.temp_cpu, 1)); if (s.choke) s.choke.late_ms = near(s.choke.late_ms, 0.5); out = JSON.stringify(o); }
    // (with its length: the app reads no reply that comes in pieces, and would say "Not running")
    r.writeHead(200, {'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(out)}); r.end(out); return;
  }
  if (q.method === 'POST') { r.writeHead(200, {'Content-Type': 'application/json'}); r.end('{}'); return; }
  r.writeHead(404); r.end();
}).listen(+process.argv[4], '127.0.0.1');
"@)
$server = if ($Live -or $EngineBin) { $null } else { Start-Process node -ArgumentList "`"$srv`"", "`"$(if ($Status) { $Status } else { Join-Path $repo 'ui\fixtures\status.json' })`"", "`"$hits`"", $Port, $(if ($Vary) { 'vary' } else { 'same' }), $(if ($State) { $State } else { 'none' }) -WindowStyle Hidden -PassThru }
$deskName = if ($Visible) { 'Default' } else { 'PacelineS30-' + [guid]::NewGuid().ToString('N').Substring(0, 6) }
$desk = if ($Visible) { [IntPtr]::Zero } else { [S30Desk]::CreateDesktop($deskName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x10000000, [IntPtr]::Zero) }
if (-not $Visible -and $desk -eq [IntPtr]::Zero) { if ($server) { Stop-Process -Id $server.Id -Force }; "unmeasured: no desktop of its own"; exit 2 }
$env:PACELINE_ROOT = $root
if ($Seen -or $Visible) { $env:PACELINE_INSTANCE = 's30-' + (Split-Path $root -Leaf) }
if ($Seen) { $env:PACELINE_SEEN = '1' }
$env:PACELINE_RUN_KEY = 'HKCU\Software\PacelineProbeS30\Run'
$env:PACELINE_APPROVED_KEY = 'HKCU\Software\PacelineProbeS30\Approved'
$appPid = [S30Desk]::Start($deskName, (Resolve-Path $Exe).Path)
$res = $null
try {
    if ($appPid -le 0) { "unmeasured: the app did not start (error $(-$appPid))"; exit 2 }
    Start-Sleep -Seconds $SettleSecs
    $p = Get-Process -Id $appPid -ErrorAction SilentlyContinue
    if (-not $p) { "unmeasured: the app ended"; exit 2 }
    $w = @([S30Desk]::Windows($desk, [int[]](Get-Parts)))
    $n = if ($Live -or $EngineBin) { 1 } elseif (Test-Path $hits) { [int](Get-Content $hits) } else { 0 }
    if ($w.Count -eq 0 -or $n -eq 0) { "unmeasured: window shown $($w.Count), status reads $n"; exit 2 }
    $winPriv = (Get-Sum PrivateMemorySize64) / 1MB; $winWs = (Get-Sum WorkingSet64) / 1MB
    $winCpu = if ($EngineBin -or $Status) { Get-CpuPct $CpuSecs } else { 0 }
    $open = $dwm
    foreach ($h in $w) { [S30Desk]::Close($h) }
    Start-Sleep -Seconds $TraySecs
    $p.Refresh()
    if ($p.HasExited) { "unmeasured: the app ended when closed"; exit 2 }
    if (@([S30Desk]::Windows($desk, [int[]](Get-Parts))).Count -ne 0) { "unmeasured: the window did not go to the tray"; exit 2 }
    $trayPriv = (Get-Sum PrivateMemorySize64) / 1MB; $trayWs = (Get-Sum WorkingSet64) / 1MB
    if ($EngineBin -or $Status) { $trayCpu = Get-CpuPct ([Math]::Min($CpuSecs, 20)); "CPU window_cpu={0:N2} tray_cpu={1:N2} (% of one core over {2} s each)" -f $winCpu, $trayCpu, $CpuSecs }
    if ($Visible -and $open) { "DWM window_cpu={0:N2} tray_cpu={1:N2} window_gpu={2:N2} tray_gpu={3:N2} (% of one core, % of the card)" -f $open[0], $dwm[0], $open[1], $dwm[1] }
    $res = "MEM window_private={0:N1} window_ws={1:N1} tray_private={2:N1} tray_ws={3:N1} status_reads={4}" -f $winPriv, $winWs, $trayPriv, $trayWs, $(if ($Live -or $EngineBin) { 'live' } else { [int](Get-Content $hits) })
    $res
}
finally {
    if ($appPid -gt 0) { Stop-Process -Id $appPid -Force -ErrorAction SilentlyContinue }
    if ($server) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
    if ($engine) { Stop-Process -Id $engine.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    if (-not $Visible) { [void][S30Desk]::CloseDesktop($desk) }
    foreach ($k in 'HKCU:\Software\PacelineProbeS30') { if (Test-Path $k) { Remove-Item -Recurse -Force $k } }
}
if ($MaxTrayPrivateMb -gt 0) {
    if ($trayPriv -gt $MaxTrayPrivateMb) { "FAIL: tray private bytes {0:N1} MB over {1} MB" -f $trayPriv, $MaxTrayPrivateMb; exit 1 }
    "PASS"
}
exit 0
