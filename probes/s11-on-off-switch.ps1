# Probe: the Paceline on/off switch. PacelineApp.exe --switch
# on|off runs the same code as the header switch and the tray item (PacelineSwitch.cs).
# A scratch install (the release engine and the built app in their own root, own view and bus ports, own mutex names via
# PACELINE_INSTANCE): every acting part is off except one app rule, on the probe's own copy of ping.exe (lower priority).
# No real HKCU edit (Start with Windows off in app.json, PACELINE_RUN_KEY points at a scratch key), no suspend.
#   on    --switch on starts the engine: the view answers, app.json pacelineOn = true, the rule acts (journal live row,
#         the probe process runs below normal)
#   off   --switch off: no engine process of the root is left, the view does not answer, the journal has an undo row
#         closing the live row, the probe process is back to its class from before, app.json pacelineOn = false
#   boot  PacelineApp.exe --tray (the Start with Windows entry) with Off saved starts no engine within 10 s
#   on2   --switch on again: the engine answers again and the rule acts again (a new live row)
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }),
  [string]$App = '',
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47652
)
$ErrorActionPreference = 'Stop'
if (-not $App) { $App = Join-Path (Split-Path $PSScriptRoot -Parent) 'ui\bin\Release\net11.0-windows' }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin"; exit 2 }
if (-not (Test-Path "$App\PacelineApp.exe")) { "unmeasured: no built app at $App (dotnet build ui -c Release)"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s11-$id"; $P = Join-Path $Scratch "s11-$id-proc"
New-Item -ItemType Directory -Force "$R\data\store", $P | Out-Null
Copy-Item "$App\*" $R -Recurse
Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $R
Copy-Item "$env:SystemRoot\System32\PING.EXE" "$P\plswprobe.exe"
"{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"rules`":[{`"name`":`"plswprobe.exe`",`"priority`":`"below_normal`"}],`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$R\data\config.json"
'{"startWithWindows": false}' | Set-Content -Encoding ascii "$R\data\app.json"
$env:PACELINE_ROOT = $R
$env:PACELINE_INSTANCE = "s11-$id"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbe-s11-$id\Run"
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and ($_.ExecutablePath.StartsWith($R + '\', 'OrdinalIgnoreCase') -or $_.ExecutablePath.StartsWith($P + '\', 'OrdinalIgnoreCase')) }) }
function Get-Engines { @(Get-Own | Where-Object { $_.Name -eq 'paceline-engine.exe' }) }
function Test-View { try { Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/status" -TimeoutSec 2 | Out-Null; $true } catch { $false } }
function Read-Journal { @(Get-ChildItem "$R\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json }) }
function Get-Choice { (Get-Content "$R\data\app.json" -Raw | ConvertFrom-Json).pacelineOn }
function Invoke-Switch([string]$v) { $si = New-Object Diagnostics.ProcessStartInfo "$R\PacelineApp.exe", "--switch $v"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $q = [Diagnostics.Process]::Start($si); $done = $q.WaitForExit(90000); $c = if ($done) { $q.ExitCode } else { -1 }; "switch $v exit $c"; $c } # no -Wait: Start-Process -Wait also waits for the engine it starts
function Wait-For([scriptblock]$c, [int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 500 }; [bool](& $c) }
function Get-Live { @(Read-Journal | Where-Object { $_.kind -eq 'live' -and $_.exe -ieq 'plswprobe.exe' }) }
$ping = Start-Process "$P\plswprobe.exe" -ArgumentList '-n', '900', '127.0.0.1' -WindowStyle Hidden -PassThru
try {
  Start-Sleep 1
  # the class before Paceline: a job governor (governor2) may have set it to Idle; the undo restores this one
  $pr0 = (Get-Process -Id $ping.Id).PriorityClass
  "probe process starts at $pr0"
  # the owner's job governor (governor2) can lower the probe's own process to Idle at any time, also after the undo:
  # with it running, Idle counts as back (never the rule's BelowNormal)
  $gov = @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'governor2\.(ps1|vbs)' }).Count -gt 0
  function Test-Back($pr) { "$pr" -eq "$pr0" -or ($gov -and "$pr" -eq 'Idle') }
  # on
  $out = Invoke-Switch 'on'; $out[0]
  Test-Row ($out[-1] -eq 0) 'on: --switch on exits 0'
  Test-Row (Wait-For { Test-View } 40) 'on: the engine answers on its view port'
  Test-Row ((Get-Choice) -eq $true) 'on: app.json pacelineOn = true'
  $acted = Wait-For { @(Get-Live).Count -ge 1 } 100 # a fresh engine acts at about 65 s (the 60 s anti-cheat wait for new processes)
  $live1 = @(Get-Live)
  Test-Row $acted "on: the rule acted (journal live rows for the probe process: $($live1.Count))"
  $pr1 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row ("$pr1" -eq 'BelowNormal') "on: the probe process runs below normal ($pr1)"
  # off
  $out = Invoke-Switch 'off'; $out[0]
  Test-Row ($out[-1] -eq 0) 'off: --switch off exits 0'
  Test-Row ((Get-Engines).Count -eq 0) "off: no engine process of the root left ($((Get-Engines).Count))"
  Test-Row (-not (Test-View)) 'off: the view does not answer'
  Test-Row ((Get-Choice) -eq $false) 'off: app.json pacelineOn = false'
  $j = Read-Journal
  $undo = @($j | Where-Object { $_.kind -eq 'undo' -and $live1.id -contains $_.undo_of })
  $closed = @($j | Where-Object { $null -ne $_.undo_of } | ForEach-Object { $_.undo_of })
  $open = @($j | Where-Object { $_.kind -eq 'live' -and $closed -notcontains $_.id })
  Test-Row ($live1.Count -ge 1 -and $undo.Count -eq $live1.Count) "off: the journal undoes every live row of the probe process ($($undo.Count) of $($live1.Count), reason: $(if ($undo.Count) { $undo[0].reason }))"
  Test-Row ($open.Count -eq 0) "off: no change left open in the journal ($($open.Count))"
  $pr2 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row (Test-Back $pr2) "off: the probe process is back to its class from before ($pr0 -> $pr1 -> $pr2$(if ("$pr2" -ne "$pr0") { ', set by governor2 after the undo' }))"
  # boot: the tray start (Start with Windows) with Off saved
  $tray = Start-Process "$R\PacelineApp.exe" -ArgumentList '--tray' -PassThru -WindowStyle Hidden
  $started = Wait-For { (Get-Engines).Count -gt 0 -or (Test-View) } 10
  Test-Row (-not $started -and -not $tray.HasExited) 'boot: the tray app runs with Off saved and starts no engine in 10 s'
  if (-not $tray.HasExited) { Stop-Process -Id $tray.Id -Force; Start-Sleep 1 }
  Test-Row ((Get-Choice) -eq $false) 'boot: the Off choice is kept'
  # on again
  $out = Invoke-Switch 'on'; $out[0]
  Test-Row ($out[-1] -eq 0 -and (Wait-For { Test-View } 40)) 'on2: --switch on starts the engine again'
  $acted2 = Wait-For { @(@(Get-Live) | Where-Object { $live1.id -notcontains $_.id }).Count -ge 1 } 100
  Test-Row $acted2 'on2: the rule acts again (a new live row)'
  $out = Invoke-Switch 'off'; $out[0]
  $pr3 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row ((Get-Engines).Count -eq 0 -and (Test-Back $pr3)) "on2: off again undoes it and stops the engine (class $pr3)"
} catch {
  "unmeasured: $_"; exit 2
} finally {
  foreach ($q in Get-Own) { taskkill /PID $q.ProcessId /F 2>$null | Out-Null }
  if (Test-Path "HKCU:\Software\PacelineProbe-s11-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s11-$id" -Recurse -Force }
  foreach ($v in 'PACELINE_ROOT', 'PACELINE_INSTANCE', 'PACELINE_RUN_KEY') { Remove-Item "Env:$v" -ErrorAction SilentlyContinue }
}
if ($fail.Count) { "S11 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S11 PASS'; exit 0 }