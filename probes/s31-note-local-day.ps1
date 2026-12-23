# Probe: the notes Paceline writes on the owner's rules carry the LOCAL day. Was: the UTC day
# ("on 2026-12-21" for an import at local 03:xx on 12-22). Runs the real `paceline import <ini> --apply` and
# `paceline rules always <exe>` on a scratch root, then reads the notes back (`rules --json`).
# Row 1 pins the time zone with PACELINE_UTC_OFFSET_SECS (util::local_offset_secs) to +12 h or -12 h, whichever puts
# the local day on another day than UTC right now, so it tells local from UTC at any hour on any machine.
# Row 2 uses this PC's own zone: the note's day is (Get-Date)'s day.
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline.exe")) { "unmeasured: no paceline.exe at $Bin (cargo build --release)"; exit 2 }
function Invoke-Pl([string]$root, [string[]]$a, [string]$offset) {
  $si = New-Object Diagnostics.ProcessStartInfo "$Bin\paceline.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
  $si.Arguments = ($a | ForEach-Object { '"' + $_ + '"' }) -join ' '
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root
  if ($offset) { $si.EnvironmentVariables['PACELINE_UTC_OFFSET_SECS'] = $offset } else { [void]$si.EnvironmentVariables.Remove('PACELINE_UTC_OFFSET_SECS') }
  $p = [Diagnostics.Process]::Start($si); $o = $p.StandardOutput.ReadToEnd(); $e = $p.StandardError.ReadToEnd(); $p.WaitForExit()
  [pscustomobject]@{ Out = $o; Err = $e; Code = $p.ExitCode }
}
function Get-Notes([string]$root, [string]$offset) {
  $s = $null; $null = $s
  $r = Invoke-Pl $root @('import', (Join-Path $PSScriptRoot 'fixtures\rules.ini'), '--apply') $offset
  if ($r.Code -ne 0) { "unmeasured: import exit $($r.Code): $($r.Err)"; exit 2 }
  $r = Invoke-Pl $root @('rules', 'always', 'probe-s31.exe') $offset
  if ($r.Code -ne 0) { "unmeasured: rules always exit $($r.Code): $($r.Err)"; exit 2 }
  # the notes as saved (data\config.json) and the day the app shows from them (`rules --json` "added")
  $c = Get-Content (Join-Path $root 'data\config.json') -Raw | ConvertFrom-Json
  $j = (Invoke-Pl $root @('rules', '--json') $offset).Out | ConvertFrom-Json
  $note = { param($name) [string](@($c.rules | Where-Object { $_.name -eq $name })[0].note) + ' | added ' + [string](@($j.rules | Where-Object { $_.name -eq $name })[0].added) }
  [pscustomobject]@{ Import = (& $note 'cs2.exe'); App = (& $note 'probe-s31.exe') }
}
function New-Root([string]$name) { $r = Join-Path $Scratch ("$name-" + [guid]::NewGuid().ToString('N').Substring(0, 8)); New-Item -ItemType Directory -Force "$r\data" | Out-Null; $r }
# row 1: a pinned zone 12 h off UTC, on the other side of midnight
$utc = [DateTime]::UtcNow
$off = if ($utc.Hour -ge 12) { 12 * 3600 } else { -12 * 3600 }
$want = $utc.AddSeconds($off).ToString('yyyy-MM-dd')
$utcDay = $utc.ToString('yyyy-MM-dd')
if ($want -eq $utcDay) { "unmeasured: the pinned zone did not move the day"; exit 2 }
$n = Get-Notes (New-Root 's31-pinned') "$off"
"pinned UTC{0:+0;-0}h: import note '{1}', app note '{2}' (local day {3}, UTC day {4})" -f ($off / 3600), $n.Import, $n.App, $want, $utcDay
Test-Row ($n.Import -match "on $want" -and $n.Import -match "added $want" -and $n.Import -notmatch $utcDay) 'imported rule note carries the local day'
Test-Row ($n.App -match "on $want" -and $n.App -match "added $want" -and $n.App -notmatch $utcDay) 'app rule note carries the local day'
# row 2: this PC's own zone
$local = (Get-Date).ToString('yyyy-MM-dd')
$n = Get-Notes (New-Root 's31-own') ''
"this PC: import note '{0}', app note '{1}' (local day {2})" -f $n.Import, $n.App, $local
Test-Row ($n.Import -match "on $local" -and $n.App -match "on $local") "notes carry this PC's local day"
if ($fail.Count) { exit 1 }
"PASS"; exit 0
