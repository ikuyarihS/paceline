# Probe: your rules in the app.
# PacelineApp.exe --rule always|never|remove <exe> runs the same Rules calls as the row buttons (ui/Rules.cs), which
# write through paceline.exe's validated config apply path (src/rules.rs -> ConfigStore::apply: validate, backup, write).
# A scratch install (its own root, view and bus ports, mutex names via PACELINE_INSTANCE): every acting part is off
# (restraint, power, hold, learner), so the engine changes nothing but the probe's own copy of ping.exe. No HKCU edit.
#   add      --rule always <scratch exe> exits 0; config.json holds the rule (High, never slowed, a cpu set role), a
#            config backup was written (the apply path), and `paceline rules --json` lists it as always, added here
#   apply    the running engine picks the rule up on reload: a journal live row and the scratch process at High
#   remove   --rule remove exits 0; the rule leaves config.json; the engine undoes every live row of the rule and the
#            scratch process is back to its class from before
#   never    --rule never puts a first rule with no action and never slowed on the name (so no rule, a wildcard's
#            included, changes it); --rule always lsass.exe is refused (exit 1, config unchanged)
#   ini      `paceline import probes/fixtures/rules.ini --json` (the app's dry-run preview) lists the 4 rules and the
#            exclusion it would add, notes the refused Realtime one, and writes nothing
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = '',
  [string]$App = '',
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [int]$Port = 47662
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
if (-not $Bin) { $t = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }; $Bin = Join-Path $t 'release' }
if (-not $App) { $App = Join-Path $repo 'ui\bin\Release\net11.0-windows' }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin (cargo build --release)"; exit 2 }
if (-not (Test-Path "$App\PacelineApp.exe")) { "unmeasured: no built app at $App (dotnet build ui -c Release)"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s13-$id"; $P = Join-Path $Scratch "s13-$id-proc"
New-Item -ItemType Directory -Force "$R\data\store", $P | Out-Null
Copy-Item "$App\*" $R -Recurse
Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $R
$exe = 'plrules13probe.exe'
Copy-Item "$env:SystemRoot\System32\PING.EXE" "$P\$exe"
"{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$R\data\config.json"
'{"startWithWindows": false}' | Set-Content -Encoding ascii "$R\data\app.json"
$env:PACELINE_ROOT = $R
$env:PACELINE_INSTANCE = "s13-$id"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbe-s13-$id\Run"
Remove-Item Env:PACELINE_CLI -ErrorAction SilentlyContinue
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and ($_.ExecutablePath.StartsWith($R + '\', 'OrdinalIgnoreCase') -or $_.ExecutablePath.StartsWith($P + '\', 'OrdinalIgnoreCase')) }) }
function Test-View { try { Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/status" -TimeoutSec 2 | Out-Null; $true } catch { $false } }
function Read-Journal { @(Get-ChildItem "$R\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json }) }
function Read-Config { Get-Content "$R\data\config.json" -Raw | ConvertFrom-Json }
function Get-Rule { @((Read-Config).rules | Where-Object { $_.name -ieq $exe }) }
function Invoke-Exe([string]$file, [string]$argline) { $si = New-Object Diagnostics.ProcessStartInfo $file, $argline; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true; $q = [Diagnostics.Process]::Start($si); $o = $q.StandardOutput.ReadToEnd(); $e = $q.StandardError.ReadToEnd(); $done = $q.WaitForExit(60000); [pscustomobject]@{ Code = $(if ($done) { $q.ExitCode } else { -1 }); Out = $o; Err = $e } }
function Invoke-Rule([string]$verb, [string]$name) { Invoke-Exe "$R\PacelineApp.exe" "--rule $verb $name" }
function Wait-For([scriptblock]$c, [int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 500 }; [bool](& $c) }
function Get-Live { @(Read-Journal | Where-Object { $_.kind -eq 'live' -and $_.exe -ieq $exe -and $_.reason -eq "rule $exe" }) }
$ping = Start-Process "$P\$exe" -ArgumentList '-n', '900', '127.0.0.1' -WindowStyle Hidden -PassThru
$engine = $null
try {
  Start-Sleep 1
  $pr0 = (Get-Process -Id $ping.Id).PriorityClass
  "scratch process starts at $pr0"
  # another engine with a rule for this name (a probe run cut short) would make the High row below vacuous
  if ("$pr0" -eq 'High') { "unmeasured: the scratch process already runs at High before the rule exists"; exit 2 }
  # the owner's job governor (governor2) may lower any process to Idle at any time: with it running, Idle counts as back
  $gov = @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'governor2\.(ps1|vbs)' }).Count -gt 0
  function Test-Back($pr) { "$pr" -eq "$pr0" -or ($gov -and "$pr" -eq 'Idle') }
  $engine = Start-Process "$R\paceline.exe" -ArgumentList 'engine' -WindowStyle Hidden -PassThru
  Test-Row (Wait-For { Test-View } 40) 'engine: the scratch engine answers on its view port'
  # add
  $backups0 = @(Get-ChildItem "$R\data\config-backups\owner" -Filter 'config-*.json' -ErrorAction SilentlyContinue).Count
  $res = Invoke-Rule 'always' $exe
  Test-Row ($res.Code -eq 0) "add: --rule always exits 0 ($($res.Out.Trim()) $($res.Err.Trim()))"
  $rule = @(Get-Rule)
  Test-Row ($rule.Count -eq 1 -and $rule[0].priority -eq 'high' -and $rule[0].exclude_restraint -eq $true -and $rule[0].cpu_set -in @('PCORE', 'CACHE_CCD', 'ALL')) "add: config.json holds the rule ($($rule | ConvertTo-Json -Compress))"
  $backups1 = @(Get-ChildItem "$R\data\config-backups\owner" -Filter 'config-*.json' -ErrorAction SilentlyContinue).Count
  $probation = @(Get-ChildItem "$R\data\config-backups" -Filter 'config-*.json' -File -ErrorAction SilentlyContinue).Count
  Test-Row ($backups1 -eq $backups0 + 1 -and $probation -eq 0) "add: written through the apply path, its backup kept apart from the probation ones (owner backups $backups0 -> $backups1, probation backups $probation)"
  $l = Invoke-Exe "$R\paceline.exe" 'rules --json'
  $row = @(($l.Out | ConvertFrom-Json).rules | Where-Object { $_.name -ieq $exe })
  Test-Row ($row.Count -eq 1 -and $row[0].kind -eq 'always' -and $row[0].from -eq 'app' -and ($row[0].gets -contains 'High priority') -and ($row[0].gets -contains 'never slowed') -and $row[0].running -eq $true) "add: Your rules lists it at once (kind $($row.kind), from $($row.from), gets $($row.gets -join ', '), running $($row.running))"
  # apply
  # 100 s: past the 60 s grace a new process gets while a kernel anti-cheat is installed (safety.rs AC_GRACE_SECS)
  $acted = Wait-For { @(Get-Live | Where-Object { $_.action.priority -eq 'high' }).Count -ge 1 } 100
  $live = @(Get-Live)
  Test-Row $acted "apply: the engine journaled the rule's live rows ($($live.Count))"
  $pr1 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row ("$pr1" -eq 'High') "apply: the scratch process runs at High ($pr1)"
  # remove
  $res = Invoke-Rule 'remove' $exe
  Test-Row ($res.Code -eq 0) "remove: --rule remove exits 0 ($($res.Out.Trim()) $($res.Err.Trim()))"
  Test-Row (@(Get-Rule).Count -eq 0) 'remove: the rule left config.json'
  $undone = Wait-For { $j = Read-Journal; $u = @($j | Where-Object { $_.kind -eq 'undo' -and $live.id -contains $_.undo_of }); $u.Count -ge $live.Count } 40
  $u = @(Read-Journal | Where-Object { $_.kind -eq 'undo' -and $live.id -contains $_.undo_of })
  Test-Row ($live.Count -ge 1 -and $undone) "remove: the engine undid every live row of the rule ($($u.Count) of $($live.Count), reason: $(if ($u.Count) { $u[0].reason }))"
  $pr2 = (Get-Process -Id $ping.Id).PriorityClass
  Test-Row (Test-Back $pr2) "remove: the scratch process is back to its class from before ($pr0 -> $pr1 -> $pr2)"
  Start-Sleep 4
  $again = @(Get-Live | Where-Object { $live.id -notcontains $_.id })
  Test-Row ($again.Count -eq 0) "remove: the removed rule does not act again ($($again.Count) new live rows)"
  # never touch, and a refused name
  $res = Invoke-Rule 'never' $exe
  $first = @((Read-Config).rules)[0]
  $acts = @('priority', 'io_priority', 'cpu_set', 'power_plan', 'action' | Where-Object { $first.$_ })
  Test-Row ($res.Code -eq 0 -and $first.name -eq $exe -and $first.exclude_restraint -eq $true -and $acts.Count -eq 0) "never: --rule never puts a first rule with no action on $exe ($($first.name), never slowed $($first.exclude_restraint), actions $($acts -join ','))"
  $before = Get-Content "$R\data\config.json" -Raw
  $res = Invoke-Rule 'always' 'lsass.exe'
  Test-Row ($res.Code -eq 1 -and $res.Out -match 'protected' -and (Get-Content "$R\data\config.json" -Raw) -eq $before) "never: --rule always lsass.exe is refused with the reason, config unchanged ($($res.Out.Trim()))"
  $res = Invoke-Rule 'remove' $exe
  Test-Row ($res.Code -eq 0 -and -not ((Read-Config).exclusions -contains $exe) -and -not (@((Read-Config).rules) | Where-Object { $_.name -eq $exe })) 'never: --rule remove takes it off the Never touch list'
  # rules ini dry run
  $before = Get-Content "$R\data\config.json" -Raw
  $ini = Join-Path $repo 'probes\fixtures\rules.ini'
  $res = Invoke-Exe "$R\paceline.exe" "import `"$ini`" --json"
  $pv = $res.Out | ConvertFrom-Json
  $names = @($pv.rules | ForEach-Object { $_.name }) | Sort-Object
  Test-Row ($res.Code -eq 0 -and ($names -join ',') -eq 'backup.exe,cs2.exe,obs64.exe,steamwebhelper.exe' -and ($pv.never_touch -contains 'discord.exe')) "ini: the dry run lists the rules it would add ($($names -join ', '); never touch $($pv.never_touch -join ', '))"
  Test-Row ($pv.applied -eq $false -and ($pv.notes -join ' ') -match 'bad.exe.*Realtime' -and (Get-Content "$R\data\config.json" -Raw) -eq $before) 'ini: nothing written, the refused Realtime rule is named'
} catch {
  "unmeasured: $_ $($_.InvocationInfo.PositionMessage)"; exit 2
} finally {
  if ($engine -and -not $engine.HasExited) { Invoke-Exe "$R\paceline.exe" 'stop' | Out-Null; $null = Wait-For { $engine.HasExited } 20 }
  foreach ($q in Get-Own) { taskkill /PID $q.ProcessId /F 2>$null | Out-Null }
  if (Test-Path "HKCU:\Software\PacelineProbe-s13-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s13-$id" -Recurse -Force }
  foreach ($v in 'PACELINE_ROOT', 'PACELINE_INSTANCE', 'PACELINE_RUN_KEY') { Remove-Item "Env:$v" -ErrorAction SilentlyContinue }
}
if ($fail.Count) { "S13 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S13 PASS'; exit 0 }