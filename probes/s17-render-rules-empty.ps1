# s17: the "no rules yet" renders agree with their own data.
# The empty Your rules page and Overview card render from ui/fixtures/rules-empty.json (no rules). The same views must not
# show a change "by Your app rules" under What's impacted now, nor count rule actions in the Your app rules tile; the
# filled renders (ui/fixtures/rules.json) still show them, so the check is not empty.
# Renders headless (the app's --render mode never shows a window). Exit 0 pass, 1 fail, 2 unmeasured (no app build).
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$app = Join-Path $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }) 'PacelineApp.exe'
if (-not (Test-Path $app)) { "unmeasured: build the app first (cargo build --release)"; exit 2 }
$work = if ($env:PROBE_WORK) { $env:PROBE_WORK } else { [IO.Path]::GetTempPath() }
$out = Join-Path $work ("s17-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $out | Out-Null
$fail = 0
function Test-Row($ok, $what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $script:fail++ } }
try {
  $si = New-Object Diagnostics.ProcessStartInfo $app, ('--render "{0}" --fixture "{1}"' -f $out, (Join-Path $repo 'ui\fixtures\status.json'))
  $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.EnvironmentVariables['PACELINE_RENDER_TEXT'] = '1'
  $p = [Diagnostics.Process]::Start($si); if (-not $p.WaitForExit(300000)) { $p.Kill(); "unmeasured: render did not finish"; exit 2 }
  $empty = @(Get-ChildItem $out -Filter '*-rules-empty-*.png.txt')
  # What's impacted now is behind the tile "Changed now", the Your app rules tile behind "Rules and parts"
  $full = @(Get-ChildItem $out -Filter 'status-overview-changed-dark-1040.png.txt')
  $parts = @(Get-ChildItem $out -Filter 'status-overview-parts-dark-1040.png.txt')
  if ($empty.Count -eq 0 -or $full.Count -eq 0 -or $parts.Count -eq 0) { "unmeasured: no text dumps (render exit $($p.ExitCode))"; exit 2 }
  $tile = {
    param($f)
    # the Your app rules tile: its name, its state word, its description, then its one-line count
    $l = @(Get-Content $f.FullName | ForEach-Object { ($_ -split ' \| ', 2)[1] })
    $i = [Array]::IndexOf($l, 'Your app rules'); if ($i -lt 0) { return $null }
    @($l[($i + 1)..($i + 4)] | Where-Object { $_ -match 'in the last hour' })[0]
  }
  $word = { param($f) $l = @(Get-Content $f.FullName | ForEach-Object { ($_ -split ' \| ', 2)[1] }); $i = [Array]::IndexOf($l, 'Your app rules'); if ($i -ge 0) { $l[$i + 1] } }
  foreach ($f in $empty) {
    $by = @(Select-String -Path $f.FullName -Pattern 'by Your app rules')
    Test-Row ($by.Count -eq 0) "$($f.Name): no change by Your app rules in What's impacted now ($($by.Count) found$(if ($by.Count) { ': ' + ($by[0].Line -split ' \| ', 2)[1] }))"
    if ($f.Name -like '*overview-changed*') {
      Test-Row (@(Select-String -Path $f.FullName -Pattern "What's impacted now").Count -gt 0) "$($f.Name): the card is in the picture"
    } elseif ($f.Name -like '*overview*') {
      $t = & $tile $f
      Test-Row ($t -eq 'No actions in the last hour') "$($f.Name): Your app rules tile says no actions (says: $t)"
      $w = & $word $f
      Test-Row ($w -eq 'No rules yet') "$($f.Name): Your app rules tile state is No rules yet, not Acting (says: $w)"
    }
  }
  Test-Row (@($empty | Where-Object { $_.Name -like '*overview-changed*' }).Count -eq 4 -and @($empty | Where-Object { $_.Name -like '*overview-rules-empty*' }).Count -eq 4) "both cards are drawn without rules"
  $byFull = @(Select-String -Path $full[0].FullName -Pattern 'by Your app rules')
  Test-Row ($byFull.Count -gt 0) "$($full[0].Name): the filled render still shows the rule's change ($($byFull.Count) lines)"
  $w = & $word $parts[0]
  Test-Row ($w -eq 'Acting') "$($parts[0].Name): with rules the tile state is Acting (says: $w)"
} finally {
  # the render's files can stay held a moment after it exits
  if ([IO.Path]::GetFullPath($out).StartsWith([IO.Path]::GetFullPath($work))) { foreach ($i in 1..20) { try { Remove-Item $out -Recurse -Force -ErrorAction Stop; break } catch { Start-Sleep -Milliseconds 250 } } }
}
if ($fail) { "S17 FAIL ($fail)"; exit 1 }
"S17 PASS"; exit 0