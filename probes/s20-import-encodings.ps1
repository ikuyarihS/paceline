# Probe: the rules import reads the ini in every encoding the
# process control tool or an editor writes: UTF-16LE and UTF-16BE with a BOM (the laptop's real file is
# UTF-16LE), UTF-8 with and without a BOM. Each encoding of the same text must give the same preview
# (rules, Never touch entries, notes) as the UTF-8 file, with its 4 rules; the real laptop line
# DefaultAffinitiesEx=helldivers2.exe,0,2;4;6;8;10 included. Runs the real `paceline import --json`
# on scratch roots. Exit 0 = pass, 1 = fail, 2 = unmeasured.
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
function Get-Rule($root, [string]$name) { ((Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json).rules | Where-Object { $_.name -eq $name } }$text = (Get-Content (Join-Path $PSScriptRoot 'fixtures\rules.ini') -Raw)
$text = $text -replace '(?m)^DefaultAffinitiesEx=.*$', 'DefaultAffinitiesEx=render.exe,0-3,8,helldivers2.exe,0,2;4;6;8;10'
if ($text -notmatch 'helldivers2') { $text = $text -replace '(?m)^\[ProcessDefaults\]\s*$', "[ProcessDefaults]`r`nDefaultAffinitiesEx=helldivers2.exe,0,2;4;6;8;10" }
$root = New-Root 's20'
$want = $null
foreach ($enc in 'utf8', 'utf8bom', 'utf16le', 'utf16be') {
  $ini = Join-Path $root "rules-$enc.ini"; Write-Ini $ini $text $enc
  $r = Invoke-Pl $root @('import', $ini, '--json')
  $j = $null; try { $j = $r.Out | ConvertFrom-Json } catch {}
  $shape = if ($j) { (@($j.rules | ForEach-Object { "$($_.name)=$(@($_.gets) -join '+')" }) -join '|') + ' / ' + (@($j.never_touch) -join ',') } else { "exit $($r.Code): $($r.Err.Trim())" }
  if ($enc -eq 'utf8') { $want = $shape; Test-Row ($r.Code -eq 0 -and @($j.rules).Count -ge 4) "utf8: preview read ($(@($j.rules).Count) rules)" }
  else { Test-Row ($r.Code -eq 0 -and $shape -eq $want) "${enc}: the same preview as UTF-8 ($shape)" }
  if ($j) { $hd = @($j.rules | Where-Object { $_.name -eq 'helldivers2.exe' }); Test-Row ($hd.Count -eq 1) "${enc}: helldivers2.exe imported ($(@($hd.gets) -join ', '))" }
}
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
if ($fail.Count) { "S20 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S20 PASS'; exit 0 }