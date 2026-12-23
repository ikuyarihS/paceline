# Probe: an import never overrides Never touch.
# Scratch root: `rules never game.exe` (the rule form) and an import that puts obs64.exe on the Never
# touch list (the list form). Then an ini with DefaultPriorities=game.exe,high,obs64.exe,idle,
# dup.exe,high,dup.exe,idle,new.exe,above normal:
#   preview: game.exe and obs64.exe under skipped_never_touch (the app shows "Skipped: you set Never
#            touch"), dup.exe under listed_twice ("listed twice, last one used"), new.exe a new rule
#   after --apply: game.exe still Never touch, obs64.exe still on the list with no rule, dup.exe idle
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
function Get-Rule($root, [string]$name) { ((Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json).rules | Where-Object { $_.name -eq $name } }$root = New-Root 's22'
$r = Invoke-Pl $root @('rules', 'never', 'game.exe'); Test-Row ($r.Code -eq 0) "rules never game.exe (exit $($r.Code)) $($r.Err.Trim())"
$a = Join-Path $root 'a.ini'; Write-Ini $a "[OutOfControlProcessRestraint]`r`nOocExclusions=obs64.exe`r`n" 'utf16le'
$r = Invoke-Pl $root @('import', $a, '--json', '--apply'); Test-Row ($r.Code -eq 0) "obs64.exe on the Never touch list (exit $($r.Code))"
$b = Join-Path $root 'b.ini'; Write-Ini $b "[ProcessDefaults]`r`nDefaultPriorities=game.exe,high,obs64.exe,idle,dup.exe,high,dup.exe,idle,new.exe,above normal`r`n" 'utf16le'
$r = Invoke-Pl $root @('import', $b, '--json'); $j = $r.Out | ConvertFrom-Json
$sk = @($j.skipped_never_touch)
Test-Row ($sk -contains 'game.exe' -and $sk -contains 'obs64.exe') "preview: skipped, you set Never touch: $($sk -join ', ')"
Test-Row (@($j.rules | Where-Object { $_.name -in 'game.exe', 'obs64.exe' }).Count -eq 0) 'preview: no rule for a Never touch app'
Test-Row ((@($j.listed_twice) -join ',') -match 'dup\.exe') "preview: listed twice, last one used: $(@($j.listed_twice) -join ', ')"
Test-Row (@($j.rules | Where-Object { $_.name -eq 'new.exe' }).Count -eq 1) 'preview: new.exe is a new rule'
$r = Invoke-Pl $root @('import', $b, '--json', '--apply'); Test-Row ($r.Code -eq 0) "apply (exit $($r.Code)) $($r.Err.Trim())"
$all = ((Invoke-Pl $root @('rules', '--json')).Out | ConvertFrom-Json).rules
$g = @($all | Where-Object { $_.name -eq 'game.exe' })
Test-Row ($g.Count -eq 1 -and $g[0].kind -eq 'never' -and $null -eq $g[0].priority) "after: game.exe still Never touch ($($g[0].kind), priority $($g[0].priority))"
$o = @($all | Where-Object { $_.name -eq 'obs64.exe' })
Test-Row ($o.Count -eq 1 -and $o[0].kind -eq 'never' -and $null -eq $o[0].priority) "after: obs64.exe still Never touch ($($o[0].kind), priority $($o[0].priority))"
Test-Row ((Get-Rule $root 'dup.exe').priority -eq 'idle') "after: dup.exe takes the last value ($((Get-Rule $root 'dup.exe').priority))"
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
if ($fail.Count) { "S22 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S22 PASS'; exit 0 }