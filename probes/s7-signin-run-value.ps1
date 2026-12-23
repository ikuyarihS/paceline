# Probe: Start with Windows, the sign-in path, end to end on real binaries (the case: no start at sign-in after a reboot, because the Run key had no Paceline value).
# A scratch install (built app + release exes, every acting feature off) on a scratch Run key
# (PACELINE_RUN_KEY) and its own mutex names (PACELINE_INSTANCE), so the owner's Run key and running Paceline
# are never touched. Every GUI start goes to an invisible desktop (CreateDesktop + lpDesktop).
#   foreign  the Run value starts another folder: the app start leaves it as it is
#   heal     no Run value (the 2026-12-20 state): the app start writes "<root>\PacelineApp.exe" --tray
#   twin     off from the CLI/view (src/startup.rs) is stored for the app: its next start keeps it off
#   foreign-on  `paceline startup on` leaves another folder's value as it is
#   signin   the Run value is read back and its command run EXACTLY as explorer does at sign-in (explorer.exe as
#            the parent, System32 as the working folder): the app runs, starts one engine chain
#            (starter -> launcher -> one engine), and the engine's view answers
# rows, on the scratch approval key "<scratch Run key>Approved" (never the owner's StartupApproved):
#   approval  the app start with no approval entry writes "Paceline" = 02 + 11 zero bytes (as Task Manager does);
#             off removes it; `startup on` turns an owner's 03 (disabled in Task Manager) back to 02; an app start
#             leaves a 03 as it is and says so in app.log; a refused `startup on` (another folder's value) and
#             `startup off` there leave its approval and the other values as they are
#   check     the sign-in check writes one app.log line for a start that is not the Run value's own (parent not
#             explorer.exe) and none for the signin row's start (--tray, explorer.exe, sign-in 1 min ago via
#             PACELINE_SIGNIN_AT)
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$App = $(if ($env:PACELINE_APP) { $env:PACELINE_APP } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-app' }),
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47691,
  [int]$BusPort = 47692
)
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
foreach ($f in "$Bin\paceline.exe", "$Bin\paceline-engine.exe", "$App\PacelineApp.exe") { if (-not (Test-Path $f)) { "unmeasured: missing $f"; exit 2 } }
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class S7 {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct SI { public int cb; public string r; public string desk; public string title; public int x, y, w, h, cx, cy, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] public struct SIX { public SI si; public IntPtr attrs; }
  [StructLayout(LayoutKind.Sequential)] public struct PI { public IntPtr hp, ht; public int pid, tid; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktop(string name, IntPtr d, IntPtr m, int f, uint access, IntPtr sa);
  [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern IntPtr OpenProcess(uint a, bool i, int pid);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern bool InitializeProcThreadAttributeList(IntPtr l, int n, int f, ref IntPtr size);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern bool UpdateProcThreadAttribute(IntPtr l, int f, IntPtr attr, IntPtr val, IntPtr size, IntPtr prev, IntPtr ret);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcess(string app, string cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref SIX si, out PI pi);
  // runs cmd as a child of parentPid on the given desktop; returns the new pid
  public static int Run(string cmd, string cwd, int parentPid, string desktop) {
    IntPtr size = IntPtr.Zero; InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
    IntPtr list = Marshal.AllocHGlobal(size);
    if (!InitializeProcThreadAttributeList(list, 1, 0, ref size)) throw new Exception("attr list " + Marshal.GetLastWin32Error());
    IntPtr hp = OpenProcess(0x0080, false, parentPid); // PROCESS_CREATE_PROCESS
    if (hp == IntPtr.Zero) throw new Exception("open parent " + Marshal.GetLastWin32Error());
    IntPtr pv = Marshal.AllocHGlobal(IntPtr.Size); Marshal.WriteIntPtr(pv, hp);
    if (!UpdateProcThreadAttribute(list, 0, (IntPtr)0x00020000, pv, (IntPtr)IntPtr.Size, IntPtr.Zero, IntPtr.Zero)) throw new Exception("parent attr " + Marshal.GetLastWin32Error());
    SIX si = new SIX(); si.si.cb = Marshal.SizeOf(typeof(SIX)); si.si.desk = desktop; si.attrs = list;
    PI pi;
    if (!CreateProcess(null, cmd, IntPtr.Zero, IntPtr.Zero, false, 0x00080000 | 0x00000400, IntPtr.Zero, cwd, ref si, out pi)) throw new Exception("CreateProcess " + Marshal.GetLastWin32Error());
    CloseHandle(pi.ht); CloseHandle(pi.hp); CloseHandle(hp);
    return pi.pid;
  }
}
"@
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = Join-Path $Scratch "s7-$tag"
$keyRel = "Software\PacelineProbeS7-$tag\Run"
$env:PACELINE_RUN_KEY = "HKCU\$keyRel"
$env:PACELINE_INSTANCE = "s7-$tag"
$desk = "paceline-s7-$tag"
$hdesk = [S7]::CreateDesktop($desk, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x10000000, [IntPtr]::Zero)
if ($hdesk -eq [IntPtr]::Zero) { "unmeasured: CreateDesktop failed"; exit 2 }
$explorer = @(Get-CimInstance Win32_Process -Filter "Name='explorer.exe'" | Sort-Object CreationDate)[0]
if (-not $explorer) { "unmeasured: no explorer.exe in this session"; exit 2 }
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root + '\', 'OrdinalIgnoreCase') }) }
function Get-Value { $k = Get-Item "HKCU:\$keyRel" -ErrorAction SilentlyContinue; if ($k) { $k.GetValue('Paceline') } }
$apRel = $keyRel + 'Approved'
function Get-Approval([string]$name = 'Paceline') { $k = Get-Item "HKCU:\$apRel" -ErrorAction SilentlyContinue; if ($k) { $b = $k.GetValue($name); if ($b) { ([BitConverter]::ToString([byte[]]$b)) -replace '-', '' } } }
function Set-Approval([string]$hex, [string]$name = 'Paceline') { if (-not (Test-Path "HKCU:\$apRel")) { New-Item "HKCU:\$apRel" | Out-Null }; $b = [byte[]]($hex -split '(..)' -ne '' | ForEach-Object { [Convert]::ToByte($_, 16) }); New-ItemProperty "HKCU:\$apRel" -Name $name -PropertyType Binary -Value $b -Force | Out-Null }
function Get-CheckLines { @(Get-Content "$root\data\app.log" -ErrorAction SilentlyContinue | Select-String 'sign-in check:').Count }
$on = '020000000000000000000000'; $off3 = '03000000AABBCCDDEEFF0011'
function Wait-For([scriptblock]$cond, [int]$sec) { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.Elapsed.TotalSeconds -lt $sec) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 400 }; return [bool](& $cond) }
function Stop-Chain {
  & "$root\paceline.exe" stop | Out-Null
  [void](Wait-For { @(Get-Own | Where-Object { $_.Name -ne 'PacelineApp.exe' }).Count -eq 0 } 25)
  foreach ($p in Get-Own) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction Stop } catch {} }
  [void](Wait-For { (Get-Own).Count -eq 0 } 10)
}
function Start-App([int]$parent, [string]$cmd, [string]$cwd) { [S7]::Run($cmd, $cwd, $parent, "WinSta0\$desk") }
try {
  New-Item -ItemType Directory -Force "$root\data", "$root\state" | Out-Null
  Copy-Item "$App\*" $root -Recurse
  Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $root
  $cfg = '{"view":{"port":' + $Port + '},"bus":{"port":' + $BusPort + '},"update":{"auto":false},"collective":{"download_packs":false},"restraint":{"enabled":false},"power":{"enabled":false},"hold":{"enabled":false},"learner":{"enabled":false}}'
  [IO.File]::WriteAllText("$root\data\config.json", $cfg)
  New-Item -Force "HKCU:\$keyRel" | Out-Null
  $appCmd = '"' + "$root\PacelineApp.exe" + '" --tray'

  # foreign: a value naming another folder stays as it is
  $foreign = '"D:\Apps\PacelineApp.exe" --tray'
  Set-ItemProperty "HKCU:\$keyRel" -Name Paceline -Value $foreign
  $pid0 = Start-App $PID $appCmd $root
  [void](Wait-For { @(Get-Own | Where-Object { $_.Name -eq 'paceline-engine.exe' }).Count -ge 1 } 20)
  Start-Sleep 2
  Test-Row ((Get-Value) -eq $foreign) "foreign: a Run value that starts another folder is left as it is"
  Stop-Chain

  # heal: no value (the state the 2026-12-20 sign-in found)
  Remove-ItemProperty "HKCU:\$keyRel" -Name Paceline
  $pid1 = Start-App $PID $appCmd $root
  $healed = Wait-For { (Get-Value) -eq $appCmd } 20
  "heal: value now = $(Get-Value)"
  Test-Row $healed "heal: the app start writes the missing Run value ($appCmd)"
  Test-Row ((Get-Content "$root\data\app.log" -ErrorAction SilentlyContinue | Select-String 'written \(it was missing\)').Count -ge 1) "heal: data\app.log says it was written"
  $apOk = Wait-For { (Get-Approval) -eq $on } 10
  "approval: after the heal start = $(Get-Approval)"
  Test-Row $apOk "approval: the app start with no approval entry writes StartupApproved Paceline = $on"
  Test-Row ((Get-Content "$root\data\app.log" -ErrorAction SilentlyContinue | Select-String 'startup approval written').Count -ge 1) "approval: data\app.log says the approval was written"
  $checks = Get-CheckLines
  "check: sign-in check lines after the foreign and heal starts (parent powershell) = $checks"
  Test-Row ($checks -eq 2) "check: each start that is not the Run value's own writes one sign-in check line"
  Stop-Chain
  Test-Row ((Get-Own).Count -eq 0) "heal: the chain and the app ended"

  # signin: read the value and run exactly that command the way explorer does
  $cmd = Get-Value
  $sys = [Environment]::GetFolderPath('System')
  $checksBefore = Get-CheckLines
  $env:PACELINE_SIGNIN_AT = (Get-Date).AddMinutes(-1).ToString('yyyy-MM-ddTHH:mm:ss')
  $apid = Start-App $explorer.ProcessId $cmd $sys
  Remove-Item Env:PACELINE_SIGNIN_AT
  $up = Wait-For { @(Get-Own | Where-Object { $_.Name -eq 'paceline-engine.exe' -and $_.CommandLine -notmatch ' run\s*$' }).Count -ge 1 } 30
  $answers = Wait-For { try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 "http://127.0.0.1:$Port/api/status").StatusCode -eq 200 } catch { $false } } 30
  Start-Sleep 3
  $own = Get-Own
  $appProc = @($own | Where-Object { $_.Name -eq 'PacelineApp.exe' })
  $starter = @($own | Where-Object { $_.Name -eq 'paceline-engine.exe' -and $_.CommandLine -match ' run\s*$' })
  $launcher = @($own | Where-Object { $_.Name -eq 'paceline.exe' -and $_.CommandLine -match ' run\s*$' })
  $engine = @($own | Where-Object { $_.Name -eq 'paceline-engine.exe' -and $_.CommandLine -notmatch ' run\s*$' })
  "signin: cmd=[$cmd] app=$($appProc.Count) parent=$($appProc[0].ParentProcessId) (explorer $($explorer.ProcessId)) starter=$($starter.Count) launcher=$($launcher.Count) engine=$($engine.Count) view=$answers"
  Test-Row ($appProc.Count -eq 1 -and $appProc[0].ProcessId -eq $apid -and $appProc[0].ParentProcessId -eq $explorer.ProcessId) "signin: the Run command runs the app under explorer.exe and it stays up"
  Test-Row ($up -and $engine.Count -eq 1) "signin: exactly one engine runs"
  Test-Row ($starter.Count -eq 1 -and $starter[0].ParentProcessId -eq $apid -and $launcher.Count -eq 1 -and $launcher[0].ParentProcessId -eq $starter[0].ProcessId -and $engine[0].ParentProcessId -eq $launcher[0].ProcessId) "signin: the chain is app -> starter -> launcher (watchdog) -> engine"
  Test-Row $answers "signin: the engine's view answers on 127.0.0.1:$Port"
  "check: sign-in check lines before the signin start $checksBefore, after $(Get-CheckLines)"
  Test-Row ((Get-CheckLines) -eq $checksBefore) "check: the Run value's own start at sign-in (--tray, explorer.exe, 1 min after sign-in) writes no line"
  Stop-Chain

  # twin: off from the CLI (the same src/startup.rs set the view's Off button calls) is the
  # app's choice too, so the next app start does not write the value back
  $offOut = & "$root\paceline.exe" startup off
  $choice = try { (Get-Content "$root\data\app.json" -Raw | ConvertFrom-Json).startWithWindows } catch { $null }
  "twin: startup off -> [$offOut] value=[$(Get-Value)] app.json startWithWindows=$choice"
  Test-Row ($null -eq (Get-Value) -and $choice -eq $false) "twin: off from the view or CLI removes the value and stores the choice in data\app.json"
  Test-Row ($null -eq (Get-Approval)) "approval: off removes the StartupApproved entry with the value"
  $pid2 = Start-App $PID $appCmd $root
  [void](Wait-For { @(Get-Own | Where-Object { $_.Name -eq 'paceline-engine.exe' }).Count -ge 1 } 20)
  Start-Sleep 3
  "twin: after the next app start value=[$(Get-Value)]"
  Test-Row ($null -eq (Get-Value)) "twin: the next app start leaves Start with Windows off"
  Test-Row ($null -eq (Get-Approval)) "approval: an app start with Start with Windows off writes no approval"
  Stop-Chain

  # approval: the owner disabled Paceline in Task Manager (03), then turns it on in Paceline: back to 02
  Set-Approval $off3
  Set-Approval '0300000011223344556677FF' 'OtherApp'
  $onOut = & "$root\paceline.exe" startup on
  "approval: startup on with 03 -> [$onOut] value=[$(Get-Value)] approval=$(Get-Approval) other=$(Get-Approval 'OtherApp')"
  Test-Row ((Get-Value) -eq $appCmd -and (Get-Approval) -eq $on) "approval: startup on turns an owner's 03 back to 02 and writes the Run value"
  # an app start leaves a 03 as it is (only the owner's switch in Paceline changes it) and logs it
  Set-Approval $off3
  $pid3 = Start-App $PID $appCmd $root
  $said = Wait-For { (Get-Content "$root\data\app.log" -ErrorAction SilentlyContinue | Select-String 'disabled in Task Manager').Count -ge 1 } 20
  Test-Row ($said -and (Get-Approval) -eq $off3) "approval: an app start leaves a Task Manager 03 as it is and says so in app.log"
  Stop-Chain
  Test-Row ((Get-Approval 'OtherApp') -eq '0300000011223344556677FF') "approval: another value in the approval key is never touched"

  # foreign on: `startup on` never overwrites a value that starts another folder, like the app
  Set-ItemProperty "HKCU:\$keyRel" -Name Paceline -Value $foreign
  $onOut = (cmd /c "`"$root\paceline.exe`" startup on 2>&1" | Out-String).Trim()  # refused: it prints the reason on stderr
  "foreign-on: startup on -> [$onOut] value=[$(Get-Value)]"
  Test-Row ((Get-Value) -eq $foreign) "foreign-on: startup on leaves another folder's Run value as it is"
  Test-Row ((Get-Approval) -eq $off3) "foreign-on: a refused startup on leaves the approval as it is"
  $offOut = & "$root\paceline.exe" startup off
  Test-Row ((Get-Value) -eq $foreign -and (Get-Approval) -eq $off3) "foreign-off: startup off leaves another folder's value and its approval as they are"
} finally {
  Stop-Chain
  Remove-Item "HKCU:\Software\PacelineProbeS7-$tag" -Recurse -Force -ErrorAction SilentlyContinue
  [void][S7]::CloseDesktop($hdesk)
  Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S7 FAIL: $($fail.Count)"; exit 1 }
"S7 PASS"; exit 0