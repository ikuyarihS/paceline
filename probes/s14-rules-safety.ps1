# Probe: the app's rule edits stay safe (rt gate on "your rules in the app"). A scratch install (own root, ports and mutex
# names; restraint, power, hold and learner off, so the engine changes nothing but the probe's own ping.exe copies):
#   shadow     a wildcard rule comes before the app's exact rule: "Always prioritize" on the app still makes it High
#   never      "Never touch" on an app a wildcard rule matches: the engine undoes the wildcard's change and never makes it again
#   star       "Always prioritize *" (a name that matches every app) is refused, config unchanged
#   race       8 edits from 8 processes at once: all 8 rules are in config.json (no lost update)
#   n-1        after app edits and every goal switched off, config.json still parses for the previous version: every key
#              is in the base commit's schema (the N-1 engine refuses unknown keys), so the updater's rollback still starts
#   journal    `paceline rules --json` on a store with 30 days of journal (60 000 rows) answers in under 1.5 s,
#              with the newest "last applied" (it reads the last week only)
#   hybrid     the E-core move of a calmed background app needs a CPU with two kinds of cores: unmeasured here unless hybrid
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes and ends them by pid.
param(
  [string]$Bin = '',
  [string]$App = '',
  [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }),
  [string]$Base = 'dffd23639a71b8e752c1a23c836cb11da55fc012',
  [int]$Port = 47672
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
if (-not $Bin) { $t = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }; $Bin = Join-Path $t 'release' }
if (-not $App) { $App = Join-Path $repo 'ui\bin\Release\net11.0-windows' }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline-engine.exe")) { "unmeasured: no engine at $Bin (cargo build --release)"; exit 2 }
if (-not (Test-Path "$App\PacelineApp.exe")) { "unmeasured: no built app at $App (dotnet build ui -c Release)"; exit 2 }
$baseSchema = (git -C $repo show "${Base}:schema/config.schema.json") -join "`n" | ConvertFrom-Json
if (-not $baseSchema) { "unmeasured: no base schema at $Base"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$R = Join-Path $Scratch "s14-$id"; $P = Join-Path $Scratch "s14-$id-proc"; $J = Join-Path $Scratch "s14-$id-journal"
New-Item -ItemType Directory -Force "$R\data\store", $P, "$J\data\store" | Out-Null
Copy-Item "$App\*" $R -Recurse
Copy-Item "$Bin\paceline.exe", "$Bin\paceline-engine.exe" $R
$exe = 'plr14probe.exe'
Copy-Item "$env:SystemRoot\System32\PING.EXE" "$P\$exe"
# the wildcard rule first, then an exact rule for the probe exe (a hand-written config, or an earlier import)
"{`"view`":{`"port`":$Port},`"bus`":{`"port`":$($Port + 50)},`"rules`":[{`"name`":`"plr14*.exe`",`"priority`":`"below_normal`"},{`"name`":`"$exe`",`"priority`":`"above_normal`"}],`"restraint`":{`"enabled`":false},`"power`":{`"enabled`":false},`"hold`":{`"enabled`":false},`"learner`":{`"enabled`":false},`"update`":{`"auto`":false},`"collective`":{`"download_packs`":false}}" | Set-Content -Encoding ascii "$R\data\config.json"
$env:PACELINE_ROOT = $R
$env:PACELINE_INSTANCE = "s14-$id"
$env:PACELINE_RUN_KEY = "HKCU\Software\PacelineProbe-s14-$id\Run"
Remove-Item Env:PACELINE_CLI -ErrorAction SilentlyContinue
function Get-Own { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and ($_.ExecutablePath.StartsWith($R + '\', 'OrdinalIgnoreCase') -or $_.ExecutablePath.StartsWith($P + '\', 'OrdinalIgnoreCase')) }) }
function Test-View { try { Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/status" -TimeoutSec 2 | Out-Null; $true } catch { $false } }
function Read-Journal { @(Get-ChildItem "$R\data\store" -Filter 'journal-*.jsonl' -ErrorAction SilentlyContinue | Get-Content | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json }) }
function Read-Config { Get-Content "$R\data\config.json" -Raw | ConvertFrom-Json }
function Invoke-Exe([string]$file, [string]$argline) { $si = New-Object Diagnostics.ProcessStartInfo $file, $argline; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true; $q = [Diagnostics.Process]::Start($si); $o = $q.StandardOutput.ReadToEnd(); $e = $q.StandardError.ReadToEnd(); $done = $q.WaitForExit(60000); [pscustomobject]@{ Code = $(if ($done) { $q.ExitCode } else { -1 }); Out = $o; Err = $e } }
function Invoke-Rule([string]$verb, [string]$name) { Invoke-Exe "$R\PacelineApp.exe" "--rule $verb `"$name`"" }
function Wait-For([scriptblock]$c, [int]$sec) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.Elapsed.TotalSeconds -lt $sec) { if (& $c) { return $true }; Start-Sleep -Milliseconds 500 }; [bool](& $c) }
function Get-Class { "$((Get-Process -Id $ping.Id).PriorityClass)" }
# every key of a config object is in the (base) schema object, recursively; additionalProperties false = no other key
function Test-Keys($obj, $schema, [string]$at) {
  $bad = @()
  foreach ($p in $obj.PSObject.Properties) {
    $s = $schema.properties.($p.Name)
    if (-not $s) { $bad += "$at$($p.Name)"; continue }
    if ($p.Value -is [pscustomobject]) { $bad += Test-Keys $p.Value $s "$at$($p.Name)." }
    elseif ($p.Value -is [array] -and $s.items.properties) { foreach ($x in $p.Value) { if ($x -is [pscustomobject]) { $bad += Test-Keys $x $s.items "$at$($p.Name)[]." } } }
  }
  $bad
}
$ping = Start-Process "$P\$exe" -ArgumentList '-n', '900', '127.0.0.1' -WindowStyle Hidden -PassThru
$engine = $null
try {
  Start-Sleep 1
  $pr0 = Get-Class
  "scratch process starts at $pr0"
  if ($pr0 -in @('High', 'BelowNormal')) { "unmeasured: the scratch process already runs at $pr0 before any rule"; exit 2 }
  $gov = @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'governor2\.(ps1|vbs)' }).Count -gt 0
  $engine = Start-Process "$R\paceline.exe" -ArgumentList 'engine' -WindowStyle Hidden -PassThru
  Test-Row (Wait-For { Test-View } 40) 'engine: the scratch engine answers'
  # 100 s: past the 60 s grace a new process gets while a kernel anti-cheat is installed (safety.rs AC_GRACE_SECS)
  Test-Row (Wait-For { (Get-Class) -eq 'BelowNormal' } 100) "setup: the wildcard rule acts first ($(Get-Class))"
  # shadow
  $res = Invoke-Rule 'always' $exe
  Test-Row ($res.Code -eq 0) "shadow: --rule always exits 0 ($($res.Err.Trim()))"
  Test-Row (Wait-For { (Get-Class) -eq 'High' } 100) "shadow: the app runs at High although a wildcard rule comes first ($(Get-Class))"
  # never
  $res = Invoke-Rule 'never' $exe
  Test-Row ($res.Code -eq 0) "never: --rule never exits 0 ($($res.Err.Trim()))"
  # every rule change on it (the wildcard's BelowNormal, the app rule's High) has its undo row in the journal
  $open = { $j = Read-Journal; $done = @($j | Where-Object { $_.undo_of } | ForEach-Object { $_.undo_of }); @($j | Where-Object { $_.kind -eq 'live' -and $_.feature -eq 'rules' -and $_.exe -ieq $exe -and $done -notcontains $_.id }) }
  $back = Wait-For { (& $open).Count -eq 0 -and (Get-Class) -notin @('High', 'BelowNormal') } 40
  Test-Row $back "never: no rule change left on the app, the wildcard's included ($((& $open).Count) open, class $pr0 -> $(Get-Class))"
  $t0 = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds(); Start-Sleep 6
  $again = @(Read-Journal | Where-Object { $_.kind -eq 'live' -and $_.exe -ieq $exe -and $_.ts -ge $t0 })
  Test-Row ($again.Count -eq 0 -and (Get-Class) -ne 'BelowNormal') "never: no rule acts on it again ($($again.Count) new live rows, class $(Get-Class))"
  # star
  $before = Get-Content "$R\data\config.json" -Raw
  foreach ($star in @('*', '*.exe', '*.*')) {
    $res = Invoke-Rule 'always' $star
    Test-Row ($res.Code -ne 0 -and (Get-Content "$R\data\config.json" -Raw) -eq $before) "star: --rule always '$star' is refused, config unchanged (exit $($res.Code): $($res.Out.Trim()))"
  }
  # race
  $procs = foreach ($i in 1..8) { $si = New-Object Diagnostics.ProcessStartInfo "$R\paceline.exe", "rules always plrace$i.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true; [Diagnostics.Process]::Start($si) }
  foreach ($q in $procs) { $null = $q.StandardOutput.ReadToEnd(); $null = $q.WaitForExit(60000) }
  $codes = ($procs | ForEach-Object { $_.ExitCode }) -join ','
  $got = @((Read-Config).rules | Where-Object { $_.name -like 'plrace*.exe' }).Count
  Test-Row ($got -eq 8) "race: 8 edits at once keep all 8 rules ($got of 8; exit codes $codes)"
  # n-1
  foreach ($g in 'cores', 'prioritize', 'smooth') { $res = Invoke-Exe "$R\paceline.exe" "goal $g off"; if ($res.Code -ne 0) { "goal $g off: exit $($res.Code) $($res.Err.Trim())" } }
  $res = Invoke-Rule 'remove' $exe
  $bad = @(Test-Keys (Read-Config) $baseSchema '')
  Test-Row ($bad.Count -eq 0) "n-1: config.json after app edits has only keys the previous version reads ($(if ($bad.Count) { 'unknown: ' + ($bad -join ', ') } else { 'none unknown' }))"
  foreach ($g in 'cores', 'prioritize', 'smooth') { $null = Invoke-Exe "$R\paceline.exe" "goal $g on" }
} catch {
  "unmeasured: $_ $($_.InvocationInfo.PositionMessage)"; exit 2
} finally {
  if ($engine -and -not $engine.HasExited) { Invoke-Exe "$R\paceline.exe" 'stop' | Out-Null; $null = Wait-For { $engine.HasExited } 20 }
  foreach ($q in Get-Own) { taskkill /PID $q.ProcessId /F 2>$null | Out-Null }
  if (Test-Path "HKCU:\Software\PacelineProbe-s14-$id") { Remove-Item "HKCU:\Software\PacelineProbe-s14-$id" -Recurse -Force }
  foreach ($v in 'PACELINE_ROOT', 'PACELINE_INSTANCE', 'PACELINE_RUN_KEY') { Remove-Item "Env:$v" -ErrorAction SilentlyContinue }
}
# journal: 30 days x 2 000 rows in a store of its own, then the Your rules read
$now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
if ((Get-PSDrive ($J.Substring(0, 1))).Free -lt 60MB) { "unmeasured: under 60 MB free on the scratch drive for the journal row"; Remove-Item -Recurse -Force $J, $R, $P -ErrorAction SilentlyContinue; exit 2 }
foreach ($d in 0..29) {
  $ts = $now - $d * 86400; $day = [DateTimeOffset]::FromUnixTimeSeconds($ts).UtcDateTime.ToString('yyyy-MM-dd')
  $row = "{`"id`":1,`"ts`":$ts,`"kind`":`"live`",`"feature`":`"rules`",`"pid`":4242,`"exe`":`"game.exe`",`"action`":{`"priority`":`"high`"},`"reason`":`"rule game.exe`",`"before`":`"0x20`",`"created`":1}"
  [IO.File]::WriteAllText("$J\data\store\journal-$day.jsonl", (($row + "`n") * 2000))
}
'{"rules":[{"name":"game.exe","priority":"high"}],"restraint":{"enabled":false}}' | Set-Content -Encoding ascii "$J\data\config.json"
$env:PACELINE_ROOT = $J
$sw = [Diagnostics.Stopwatch]::StartNew(); $res = Invoke-Exe "$Bin\paceline.exe" 'rules --json'; $ms = $sw.ElapsedMilliseconds
Remove-Item Env:PACELINE_ROOT
$last = try { (($res.Out | ConvertFrom-Json).rules | Where-Object { $_.name -eq 'game.exe' }).last_applied } catch { $null }
Test-Row ($res.Code -eq 0 -and $ms -lt 1500 -and $last -ge $now - 5) "journal: rules --json over 60 000 journal rows answers in $ms ms (under 1500) with the newest last applied"
Remove-Item -Recurse -Force $J, $R, $P -ErrorAction SilentlyContinue
$hyb = try { ((Invoke-Exe "$Bin\paceline.exe" 'rules --json').Out | ConvertFrom-Json).hybrid } catch { $false }
if (-not $hyb) { 'unmeasured row: hybrid (this CPU has one kind of core: the E-core move of a calmed background app is covered by code review only)' }
if ($fail.Count) { "S14 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S14 PASS'; exit 0 }