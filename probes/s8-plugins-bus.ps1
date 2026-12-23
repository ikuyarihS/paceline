# Probe: one app, many plugins. A scratch install of the built hub (PacelineApp), the engine chain
# (Process plugin) and the two adapters (Fans, RecBox), on its own ports and mutex names, every acting feature off
# except the hold with NO job roots (it can suspend nothing of the owner's). GUI starts go to an invisible desktop.
#   bus      the hub's bus answers; process, fans and recbox each publish their signals and their own cost
#   apart    each plugin is its own process, started by the hub; they never call each other (only the bus)
#   record   a stand-in RecBox (node.exe copied as RecBox.exe, writing ~200 KB/s to scratch): recording.active
#            turns true, the engine raises it to AboveNormal ("RecBox goes first") once the anti-cheat wait for a
#            new process is over; when it stops writing the change is undone (its priority from before)
#   alone    with the hub gone, the adapters end (PACELINE_HUB_PID) and the engine keeps running on its own
# -Fixture <file>: also saves the bus reply (GET /signals) there (ui/fixtures/bus.json for the app's render).
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$App = $(if ($env:PACELINE_APP) { $env:PACELINE_APP } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-app' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47695,
  [int]$BusPort = 47696,
  [string]$Fixture = ''
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
foreach ($f in "$Bin\paceline.exe", "$Bin\paceline-engine.exe", "$Bin\paceline-fans.exe", "$Bin\paceline-recbox.exe", "$App\PacelineApp.exe", "$App\plugins\fans.json") { if (-not (Test-Path $f)) { "unmeasured: missing $f"; exit 2 } }
$node = (Get-Command node -ErrorAction SilentlyContinue).Source
if (-not $node) { "unmeasured: no node.exe for the stand-in RecBox"; exit 2 }
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class S8 {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct SI { public int cb; public string r; public string desk; public string title; public int x, y, w, h, cx, cy, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] public struct PI { public IntPtr hp, ht; public int pid, tid; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktop(string name, IntPtr d, IntPtr m, int f, uint access, IntPtr sa);
  [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcess(string app, string cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref SI si, out PI pi);
  public static int Run(string cmd, string cwd, string desktop) {
    SI si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); si.desk = desktop; PI pi;
    if (!CreateProcess(null, cmd, IntPtr.Zero, IntPtr.Zero, false, 0x00000400 | 0x08000000, IntPtr.Zero, cwd, ref si, out pi)) throw new Exception("CreateProcess " + Marshal.GetLastWin32Error());
    CloseHandle(pi.ht); CloseHandle(pi.hp); return pi.pid;
  }
}
"@
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = Join-Path $Scratch "s8-$tag"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbeS8-$tag\Run"
$env:PACELINE_INSTANCE = "s8-$tag"
# the stand-in RecBox's path is RecBox's install path for this run (plugins::recbox::exe_path)
$env:PACELINE_RECBOX_EXE = "$root\rec\RecBox.exe"
$desk = "paceline-s8-$tag"
$hdesk = [S8]::CreateDesktop($desk, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x10000000, [IntPtr]::Zero)
if ($hdesk -eq [IntPtr]::Zero) { "unmeasured: CreateDesktop failed"; exit 2 }
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root + '\', 'OrdinalIgnoreCase') }) }
function Wait-For([scriptblock]$cond, [int]$sec) { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.Elapsed.TotalSeconds -lt $sec) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 500 }; return [bool](& $cond) }
function Get-Bus { try { Invoke-RestMethod -TimeoutSec 2 "http://127.0.0.1:$BusPort/signals" } catch { $null } }
function Get-Sig($b, [string]$n) { if ($b -and $b.signals.PSObject.Properties[$n]) { $b.signals.$n } }
$writer = $null
try {
  New-Item -ItemType Directory -Force "$root\data", "$root\state", "$root\rec" | Out-Null
  Copy-Item "$App\*" $root -Recurse
  Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe", "$Bin\paceline-fans.exe", "$Bin\paceline-recbox.exe" $root
  $cfg = '{"view":{"port":' + $Port + '},"bus":{"port":' + $BusPort + '},"update":{"auto":false},"collective":{"download_packs":false},"restraint":{"enabled":false},"power":{"enabled":false},"hold":{"enabled":true,"job_roots":[]},"learner":{"enabled":false}}'
  [IO.File]::WriteAllText("$root\data\config.json", $cfg)
  '{"startWithWindows": false}' | Set-Content -Encoding ascii "$root\data\app.json"
  $apid = [S8]::Run('"' + "$root\PacelineApp.exe" + '" --tray', $root, "WinSta0\$desk")
  $ok = Wait-For { $b = Get-Bus; $b -and $b.plugins.PSObject.Properties['process'] -and $b.plugins.PSObject.Properties['fans'] -and $b.plugins.PSObject.Properties['recbox'] } 45
  $b = Get-Bus
  "bus: plugins=[$(@($b.plugins.PSObject.Properties.Name) -join ',')] signals=[$(@($b.signals.PSObject.Properties.Name) -join ',')]"
  Test-Row $ok "bus: process, fans and recbox all publish on the hub's bus"
  foreach ($n in 'process', 'fans', 'recbox') { $p = $b.plugins.$n; Test-Row ($p -and $p.pid -gt 0 -and $null -ne $p.cpu_pct -and $null -ne $p.ram_mb -and $p.ram_mb -gt 0) "bus: $n reports its own cost ($($p.cpu_pct)% CPU, $($p.ram_mb) MB)" }
  Test-Row ($null -ne (Get-Sig $b 'load') -and (Get-Sig $b 'load').from -eq 'process' -and $b.signals.PSObject.Properties['game.active']) "bus: process publishes game.active and load"
  Test-Row ((Get-Sig $b 'fans.app_running').from -eq 'fans' -and $b.signals.PSObject.Properties['temps.cpu']) "bus: fans publishes temps and the fan app's state (cpu $((Get-Sig $b 'temps.cpu').value) C, running $((Get-Sig $b 'fans.app_running').value))"
  Test-Row ((Get-Sig $b 'recording.active').from -eq 'recbox' -and (Get-Sig $b 'recording.active').value -eq $false) "bus: recbox publishes recording.active (false: no RecBox)"
  $own = Get-Own
  $fans = @($own | Where-Object { $_.Name -eq 'paceline-fans.exe' }); $rb = @($own | Where-Object { $_.Name -eq 'paceline-recbox.exe' })
  Test-Row ($fans.Count -eq 1 -and $rb.Count -eq 1 -and $fans[0].ParentProcessId -eq $apid -and $rb[0].ParentProcessId -eq $apid) "apart: each adapter is one process of its own, started by the hub"
  if ($Fixture) { $raw = (Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 "http://127.0.0.1:$BusPort/signals").Content; [IO.File]::WriteAllText($Fixture, $raw); "fixture saved: $Fixture" }

  # record: a stand-in RecBox writing to disk
  Copy-Item $node "$root\rec\RecBox.exe"
  $js = "const fs=require('fs');const b=Buffer.alloc(20480);setInterval(()=>{if(!fs.existsSync('stop.txt'))fs.appendFileSync('a.bin',b)},100)"
  $writer = Start-Process "$root\rec\RecBox.exe" -ArgumentList '-e', "`"$js`"" -WorkingDirectory "$root\rec" -WindowStyle Hidden -PassThru
  $rec = Wait-For { (Get-Sig (Get-Bus) 'recording.active').value -eq $true } 30
  $before = (Get-Process -Id $writer.Id).PriorityClass
  # a new process waits out the anti-cheat grace (60 s while a kernel anti-cheat is installed) before any write open
  $raised = Wait-For { (Get-Process -Id $writer.Id).PriorityClass -eq 'AboveNormal' } 100
  $rows = @((Invoke-RestMethod -TimeoutSec 2 "http://127.0.0.1:$Port/api/status").recent | Where-Object { $_.feature -eq 'recording' })
  "record: active=$rec priority=$((Get-Process -Id $writer.Id).PriorityClass) engine rows: $(($rows | ForEach-Object { "$($_.kind) $($_.reason)" }) -join ' | ')"
  Test-Row $rec "record: recording.active turns true while RecBox writes"
  Test-Row $raised "record: the engine gives RecBox priority (AboveNormal)"
  'x' | Set-Content "$root\rec\stop.txt"
  $off = Wait-For { (Get-Sig (Get-Bus) 'recording.active').value -eq $false } 30
  $back = Wait-For { (Get-Process -Id $writer.Id).PriorityClass -eq $before } 30
  Test-Row ($off -and $back) "record: when it stops writing, recording.active is false and the priority is undone (back to $before)"

  # alone: the hub ends, the adapters follow, the engine runs on
  Stop-Process -Id $apid -Force
  $gone = Wait-For { @(Get-Own | Where-Object { $_.Name -in 'paceline-fans.exe', 'paceline-recbox.exe' }).Count -eq 0 } 20
  Test-Row $gone "alone: with the hub gone the adapters end on their own"
  $eng = @(Get-Own | Where-Object { $_.Name -eq 'paceline-engine.exe' -and $_.CommandLine -notmatch ' run\s*$' })
  $view = try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 "http://127.0.0.1:$Port/api/status").StatusCode -eq 200 } catch { $false }
  Test-Row ($eng.Count -eq 1 -and $view) "alone: the engine keeps running and answers without the hub"
} finally {
  if ($writer) { try { Stop-Process -Id $writer.Id -Force -ErrorAction Stop } catch {} }
  if (Test-Path "$root\paceline.exe") { & "$root\paceline.exe" stop | Out-Null }
  [void](Wait-For { @(Get-Own | Where-Object { $_.Name -like 'paceline*' }).Count -eq 0 } 25)
  foreach ($p in Get-Own) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction Stop } catch {} }
  Remove-Item "HKCU:\Software\PacelineProbeS8-$tag" -Recurse -Force -ErrorAction SilentlyContinue
  [void][S8]::CloseDesktop($hdesk)
  Start-Sleep 1
  Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S8 FAIL: $($fail.Count)"; exit 1 }
"S8 PASS"; exit 0