# Probe: an unreadable goals.json keeps the last good goals and
# shows a warning; it never silently turns the goals on. Scratch root: `goal cores off`, then
#   corrupt  goals.json holds "{not json": `rules --json` still says cores off, goals_warning set;
#            `goal prioritize off` is refused and goals.json is left as it is
#   held     goals.json valid again but held open by another program (no sharing): cores still off,
#            warning set
#   good     released: cores off, no warning
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline.exe")) { "unmeasured: no paceline.exe at $Bin (cargo build --release)"; exit 2 }
function Invoke-Pl([string]$root, [string[]]$a) {
  $si = New-Object Diagnostics.ProcessStartInfo "$Bin\paceline.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
  $si.Arguments = ($a | ForEach-Object { '"' + $_ + '"' }) -join ' '
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root
  $p = [Diagnostics.Process]::Start($si); $o = $p.StandardOutput.ReadToEnd(); $e = $p.StandardError.ReadToEnd(); $p.WaitForExit()
  [pscustomobject]@{ Out = $o; Err = $e; Code = $p.ExitCode }
}
function New-Root([string]$name) { $r = Join-Path $Scratch ("$name-" + [guid]::NewGuid().ToString('N').Substring(0, 8)); New-Item -ItemType Directory -Force "$r\data" | Out-Null; $r }
function Write-Ini([string]$path, [string]$text, [string]$enc) {
  $b = switch ($enc) {
    'utf16le' { [byte[]](0xFF, 0xFE) + [Text.Encoding]::Unicode.GetBytes($text) }
    'utf16be' { [byte[]](0xFE, 0xFF) + [Text.Encoding]::BigEndianUnicode.GetBytes($text) }
    'utf8bom' { [byte[]](0xEF, 0xBB, 0xBF) + [Text.UTF8Encoding]::new($false).GetBytes($text) }
    default { [Text.UTF8Encoding]::new($false).GetBytes($text) }
  }
  [IO.File]::WriteAllBytes($path, $b)
}
function Get-Rule($root, [string]$name) { ((Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json).rules | Where-Object { $_.name -eq $name } }$root = New-Root 's23'
$gp = "$root\data\goals.json"
function Get-Goals { $j = (Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json; [pscustomobject]@{ Cores = (@($j.goals | Where-Object { $_.key -eq 'cores' }))[0].on; Warn = $j.goals_warning } }
$r = Invoke-Pl $root @('goal', 'cores', 'off'); Test-Row ($r.Code -eq 0) "goal cores off (exit $($r.Code)) $($r.Err.Trim())"
$g = Get-Goals; Test-Row ($g.Cores -eq $false -and $null -eq $g.Warn) "set: cores off, no warning ($($g.Cores), $($g.Warn))"
$good = [IO.File]::ReadAllText($gp)
[IO.File]::WriteAllText($gp, '{not json')
$g = Get-Goals; Test-Row ($g.Cores -eq $false -and $g.Warn) "corrupt: cores stay off, warning: $($g.Warn)"
$r = Invoke-Pl $root @('goal', 'prioritize', 'off')
Test-Row ($r.Code -ne 0 -and [IO.File]::ReadAllText($gp) -eq '{not json') "corrupt: a goal edit is refused and writes nothing (exit $($r.Code)) $($r.Err.Trim())"
[IO.File]::WriteAllText($gp, $good)
$h = [IO.File]::Open($gp, 'Open', 'ReadWrite', 'None')
try { $g = Get-Goals; Test-Row ($g.Cores -eq $false -and $g.Warn) "held: cores stay off, warning: $($g.Warn)" } finally { $h.Dispose() }
$g = Get-Goals; Test-Row ($g.Cores -eq $false -and $null -eq $g.Warn) "released: cores off, no warning ($($g.Cores), $($g.Warn))"
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
if ($fail.Count) { "S23 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S23 PASS'; exit 0 }