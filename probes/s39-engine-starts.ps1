# Probe: the four limits of 0.2.0 at starting and stopping the engine, against the real ui/Engine.cs and ui/PacelineSwitch.cs with
# stand-in engines in scratch folders (probes/s39-engine-starts.cs):
#   limit 1  state\stop-asked locked when the app starts, `paceline.exe stop` typed as it frees: stays stopped
#   limit 2  another folder's engine on the same port: On and Off say whose engine runs, and never stop it
#   limit 3  Exit's stop is done when the app goes, so it cannot end the session of an app opened again at once
#   limit 4  the newest of several starts throws: every one gives that reason
# and the same with the real app (-App, a built PacelineApp.exe folder; skipped without it): opened again while it still exits.
# Also: scripts\release.ps1 run with -File and no -Key names the default key place (Windows PowerShell 5.1).
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid; no window.
param(
  [string]$App = '',
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47691
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { 'unmeasured: no dotnet'; exit 2 }
$D = Join-Path $Scratch ('s39-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$A = "$D\ours"; $B = "$D\theirs"
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith("$D\", 'OrdinalIgnoreCase') }) }
function Start-Hidden([string]$exe, [string]$arg, [string]$root) {
  $si = New-Object Diagnostics.ProcessStartInfo $exe, $arg; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root; $si.EnvironmentVariables['PACELINE_INSTANCE'] = 's39'; $si.EnvironmentVariables['PACELINE_RUN_KEY'] = "HKCU\Software\PacelineProbe-s39\Run"
  [Diagnostics.Process]::Start($si)
}
try {
  New-Item -ItemType Directory -Force "$D\src", "$A\data", "$B\data", "$B\state" | Out-Null
  $files = 'Engine.cs', 'PacelineSwitch.cs' | ForEach-Object { '<Compile Include="' + (Join-Path $repo "ui\$_") + '" Link="' + $_ + '" />' }
  '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net11.0-windows</TargetFramework><AssemblyName>s39</AssemblyName><Nullable>disable</Nullable><ImplicitUsings>disable</ImplicitUsings></PropertyGroup><ItemGroup>' + ($files -join '') + '</ItemGroup></Project>' | Set-Content -Encoding utf8 "$D\src\s39.csproj"
  Copy-Item "$PSScriptRoot\s39-engine-starts.cs" "$D\src\Main.cs"
  $log = & dotnet build "$D\src" -c Release -o "$D\out" -v q -nologo 2>&1 | Out-String
  if ($LASTEXITCODE -ne 0) { $log; 'unmeasured: the driver did not build'; exit 2 }
  foreach ($r in $A, $B) { Copy-Item "$D\out\*" $r -Recurse; Copy-Item "$D\out\s39.exe" "$r\paceline-engine.exe"; "{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)}}" | Set-Content -Encoding ascii "$r\data\config.json" }
  $env:PACELINE_ROOT = $A
  $p = Start-Process "$A\s39.exe" -ArgumentList 'drive', "`"$B`"" -NoNewWindow -PassThru -RedirectStandardOutput "$D\drive.txt"
  $null = $p.Handle
  if (-not $p.WaitForExit(480000)) { Test-Row $false 'the driver did not end in 8 minutes' }
  Get-Content "$D\drive.txt" | Where-Object { $_ -notlike '*(stopped)' -or $_ -like 'FAIL*' }
  Test-Row ($p.ExitCode -eq 0) "driver exit $($p.ExitCode)"
  Remove-Item Env:PACELINE_ROOT

  # the real app: Exit is a click, so its state is made here by name: the first copy is held at its exit mark
  if ($App -and (Test-Path "$App\PacelineApp.exe")) {
    $C = "$D\app"; New-Item -ItemType Directory -Force "$C\data", "$C\state" | Out-Null
    Copy-Item "$App\PacelineApp*" $C; Copy-Item "$D\out\*" $C -Recurse -Force; Copy-Item "$D\out\s39.exe" "$C\paceline-engine.exe"
    "{`"view`":{`"port`":$($Port + 1)},`"bus`":{`"port`":$($Port + 51)}}" | Set-Content -Encoding ascii "$C\data\config.json"
    '{"startWithWindows": false}' | Set-Content -Encoding ascii "$C\data\app.json"
    $h = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($C.ToLowerInvariant()))
    $name = 'Local\PacelineApp-' + (($h[0..5] | ForEach-Object { $_.ToString('X2') }) -join '')
    function Test-View { try { $null = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$($Port + 1)/api/status" -TimeoutSec 2; $true } catch { $false } }
    # this probe is the copy that is exiting: it owns the app's mutex and has set its exit mark
    $m = New-Object Threading.Mutex $true, $name; $ex = New-Object Threading.EventWaitHandle $true, 'ManualReset', "$name.Exiting"
    $q = Start-Hidden "$C\PacelineApp.exe" '--tray' $C
    Start-Sleep 7
    Test-Row (-not $q.HasExited -and -not (Test-View)) 'limit 3, real app: opened while the old copy still exits (7 s), it waits'
    $m.ReleaseMutex(); $m.Dispose(); $ex.Dispose()
    $up = $false; foreach ($i in 1..40) { if (Test-View) { $up = $true; break }; Start-Sleep -Milliseconds 500 }
    Test-Row ($up -and -not $q.HasExited) 'limit 3, real app: the old copy gone, it goes on and the engine runs'
    # without an exiting copy a second launch still only shows the first one's window (here: --tray, so nothing) and ends
    $q2 = Start-Hidden "$C\PacelineApp.exe" '--tray' $C
    Test-Row ($q2.WaitForExit(8000) -and $q2.ExitCode -eq 0 -and -not $q.HasExited) 'a second launch beside a running copy ends at once'
  } else { 'skipped: the real app rows (no -App)' }

  # release.ps1 with no -Key
  $old = $env:PACELINE_RELEASE_KEY; $env:PACELINE_RELEASE_KEY = $null
  $fake = "$D\work\repo"; New-Item -ItemType Directory -Force "$fake\scripts" | Out-Null; Copy-Item "$repo\scripts\release.ps1" "$fake\scripts"
  $o = cmd /c "powershell -NoProfile -ExecutionPolicy Bypass -File `"$fake\scripts\release.ps1`" -Version 99.0.0 -Test 2>&1" | Out-String
  $env:PACELINE_RELEASE_KEY = $old
  Test-Row (($o -replace '\s', '') -match [regex]::Escape(("no release key at $D\work\paceline-release.key" -replace '\s', ''))) 'release.ps1 without -Key looks next to the repo folder, by its own message'
} catch {
  Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
} finally {
  foreach ($x in Get-Own) { Stop-Process -Id $x.ProcessId -Force -ErrorAction SilentlyContinue }
  Remove-Item Env:PACELINE_ROOT -ErrorAction SilentlyContinue
  if (Test-Path 'HKCU:\Software\PacelineProbe-s39') { Remove-Item 'HKCU:\Software\PacelineProbe-s39' -Recurse -Force }
  Start-Sleep 1; Remove-Item $D -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S39 FAIL: $($fail.Count) row(s)"; exit 1 }
'S39 PASS'; exit 0
