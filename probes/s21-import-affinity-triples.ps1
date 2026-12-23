# Probe: DefaultAffinitiesEx is triples exe,mask,cpulist. The
# mask "0" means no legacy mask (the list is used); the list is ";"-separated CPU numbers or ranges like
# 4-7; the mask is never read as CPU 0. Imports with --apply on a scratch root and reads the stored
# rules back (`paceline rules --json`, cpu_set):
#   helldivers2.exe,0,2;4;6;8;10  -> LIST:2,4,6,8,10 (the laptop's real line)
#   val.exe,0,4-7                 -> LIST:4,5,6,7
#   mix.exe,0,1;4-6               -> LIST:1,4,5,6
#   mask.exe,15  (mask, no list)  -> LIST:0,1,2,3 (the mask's bits)
#   zero.exe,0   (mask 0, no list)-> skipped with a note, no rule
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
function Get-Rule($root, [string]$name) { ((Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json).rules | Where-Object { $_.name -eq $name } }$root = New-Root 's21'
$ini = Join-Path $root 'aff.ini'
Write-Ini $ini "[ProcessDefaults]`r`nDefaultAffinitiesEx=helldivers2.exe,0,2;4;6;8;10,val.exe,0,4-7,mix.exe,0,1;4-6,mask.exe,15,zero.exe,0`r`n" 'utf16le'
$r = Invoke-Pl $root @('import', $ini, '--json', '--apply')
$j = $null; try { $j = $r.Out | ConvertFrom-Json } catch {}
Test-Row ($r.Code -eq 0 -and $j.applied) "import --apply: exit $($r.Code), applied $($j.applied) $($r.Err.Trim())"
foreach ($c in @(@('helldivers2.exe', 'LIST:2,4,6,8,10'), @('val.exe', 'LIST:4,5,6,7'), @('mix.exe', 'LIST:1,4,5,6'), @('mask.exe', 'LIST:0,1,2,3'))) {
  $got = (Get-Rule $root $c[0]).cpu_set
  Test-Row ($got -eq $c[1]) "$($c[0]): cores $got (want $($c[1]))"
}
Test-Row ($null -eq (Get-Rule $root 'zero.exe')) 'zero.exe: mask 0 and no list makes no rule (never CPU 0)'
Test-Row (@($j.notes | Where-Object { $_ -match 'zero\.exe' -and $_ -match 'skipped' }).Count -eq 1) "zero.exe: named in the preview ($(@($j.notes) -join ' | '))"
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
if ($fail.Count) { "S21 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S21 PASS'; exit 0 }