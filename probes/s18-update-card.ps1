# Probe: Paceline auto update, hub side.
# The app renders Settings > Updates offscreen from each fixture in ui/fixtures/update/ (a saved
# state\update-status.json + state\update.json pair, read through the same code the window uses), plus the
# tray in that state (its menu items and icon). Each state must say its own words, show its own buttons, and cut no text:
#   checking, up to date, downloading 42% (bar + percent), ready (Restart to update, What's new; tray dot and
#   "Update ready: restart"), waiting until your game closes (tray item disabled), could not reach the update server,
#   not checked since a go back, a newer beta given up (beta.10 is above beta.9),
#   long notes (the first lines and Show all; pressed: every line, readable, no mark), also in the smallest window,
#   not checked yet, no release key (a test build: a grey dot, no Check now, nothing about trying again). The states themselves (what the updater writes from a fake feed) are the Rust test
#   updater::tests::fake_feed_drives_every_state and no_release_key_is_its_own_state.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own process (the offscreen render).
param([string]$App = '', [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
if (-not $App) { $App = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }) }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$App\PacelineApp.exe")) { "unmeasured: no built app at $App (cargo build --release)"; exit 2 }
$D = Join-Path $Scratch ("s18-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
try {
  New-Item -ItemType Directory -Force $D | Out-Null
  $si = New-Object Diagnostics.ProcessStartInfo "$App\PacelineApp.exe", "--render `"$D`" --fixture `"$repo\ui\fixtures\status.json`""
  $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true
  $si.EnvironmentVariables['PACELINE_RENDER_TEXT'] = '1'
  $p = [Diagnostics.Process]::Start($si); $null = $p.StandardOutput.ReadToEnd(); $p.WaitForExit()
  Test-Row ($p.ExitCode -eq 0) "render exit $($p.ExitCode)"
  function Read-Card([string]$name, [string]$v) {
    $f = Join-Path $D "status-update-$name-$v.png.txt"
    if (-not (Test-Path $f)) { return $null }
    $t = Get-Content $f
    $i = [array]::FindIndex([string[]]$t, [Predicate[string]] { param($l) $l -match '\| Updates$' })
    if ($i -lt 0) { return $null }
    ($t[$i..($t.Length - 1)]) -join "`n"
  }
  $want = [ordered]@{
    '1-checking'     = @{ has = @('Checking for updates', 'Checking'); not = @('Restart to update'); tray = @(); notray = @('Update ready: restart') }
    '2-up-to-date'   = @{ has = @('Up to date', 'Version 0.2.0 is the newest on the stable channel', 'Check now', 'Last checked 5m00s ago', 'Go back to version 0.1.0'); not = @('Restart to update'); tray = @(); notray = @('Update ready: restart') }
    '3-downloading'  = @{ has = @('Downloading version 0.3.0: 42%', '| 42%', "What's new in version 0.3.0"); not = @('Restart to update'); tray = @(); notray = @('Update ready: restart') }
    '4-ready'        = @{ has = @('Update ready: version 0.3.0', 'Restart to update', "What's new in version 0.3.0", 'The CPU list fits twice as many programs', 'Check for updates when Paceline starts'); not = @('Downloading'); tray = @('icon: with the update dot', 'Update ready: restart'); notray = @('(disabled)Update') }
    '5-waiting-game' = @{ has = @('Waiting until your game closes', 'never switches versions while you play'); not = @(); tray = @('icon: with the update dot', 'Update waits until your game closes (disabled)'); notray = @() }
    '13-game-closed' = @{ has = @('Your game is closed, the update follows', 'lets your paused programs run again first', 'Waiting for paused programs'); not = @('until your game closes', 'while you play'); tray = @('icon: with the update dot', 'Update follows when your paused programs run again (disabled)'); notray = @('until your game closes') }
    '6-error'        = @{ has = @('Could not reach the update server', 'Check now'); not = @('Restart to update'); tray = @('icon: plain'); notray = @('Update ready: restart') }
    '7-not-checked'  = @{ has = @('Not checked yet', 'Automatic checks are off: use Check now.', 'Never checked'); not = @('Go back to version'); tray = @('icon: plain'); notray = @() }
    '9-gone-back'    = @{ has = @('Not checked since the last change', 'Last checked'); not = @('Not checked yet', 'is the newest'); tray = @('icon: plain'); notray = @('Update ready: restart') }
    '10-beta-given-up' = @{ has = @('No update to install', '0.3.0-beta.10'); not = @('is the newest'); tray = @('icon: plain'); notray = @('Update ready: restart') }
    '11-long-notes' = @{ has = @("What's new in version 0.4.0", 'signed manifest first', 'Show all'); not = @('Known limits', 'Run paceline.exe install', '| ...'); tray = @('icon: plain'); notray = @('Update ready: restart') }
    '8-no-key'       = @{ has = @('Updates start with the first signed release.', 'This is a test build.', 'Version 0.1.0', 'Channel'); not = @('Check now', 'Last checked', 'Never checked', 'tries', 'every 6 hours', 'Check for updates', 'release key', 'Restart to update'); tray = @('icon: plain'); notray = @('Update ready: restart') }
  }
  foreach ($k in $want.Keys) {
    foreach ($v in 'light-1040', 'dark-420', 'light-366') {
      $c = Read-Card $k $v
      if ($null -eq $c) { Test-Row $false "$k ${v}: no Updates card in the render"; continue }
      $miss = @($want[$k].has | Where-Object { -not $c.Contains($_) })
      $extra = @($want[$k].not | Where-Object { $c.Contains($_) })
      $cut = @($c -split "`n" | Where-Object { $_ -like 'CUT *' })
      Test-Row ($miss.Count -eq 0 -and $extra.Count -eq 0 -and $cut.Count -eq 0) ("$k ${v}: " + $(if ($miss.Count + $extra.Count + $cut.Count) { "missing [$($miss -join '; ')] unexpected [$($extra -join '; ')] cut [$($cut -join '; ')]" } else { 'says its state, no text cut' }))
    }
    if ($k -eq '8-no-key') {
      # the state dot (8 px wide, 8 px left of the state line) is not the red of an error
      Add-Type -AssemblyName System.Drawing
      foreach ($v in 'light-1040', 'dark-1040') {
        $png = Join-Path $D "status-update-$k-$v.png"
        $at = Get-Content "$png.txt" | Where-Object { $_ -like '* | Updates start with*' } | Select-Object -First 1
        if (-not $at) { Test-Row $false "$k $v dot: no state line"; continue }
        $xy = $at.Trim().Split(' ')[0].Split(','); $x = [int]$xy[0] - 12; $y0 = [int]$xy[1]
        $b = New-Object Drawing.Bitmap $png
        try { $c = 4..16 | ForEach-Object { $b.GetPixel($x, $y0 + $_) }; $bg = $b.GetPixel($x - 8, $y0 + 10) } finally { $b.Dispose() }
        function Get-Far($q) { [Math]::Abs($q.R - $bg.R) + [Math]::Abs($q.G - $bg.G) + [Math]::Abs($q.B - $bg.B) }
        $ink = @($c | Sort-Object { -(Get-Far $_) })[0]
        Test-Row ((Get-Far $ink) -gt 60 -and ($ink.R - [Math]::Max($ink.G, $ink.B)) -lt 30) "$k $v dot: rgb $($ink.R),$($ink.G),$($ink.B), not red"
      }
    }
    $tf = Join-Path $D "status-update-$k-tray.txt"
    $tray = if (Test-Path $tf) { (Get-Content $tf) -join "`n" } else { '' }
    $tm = @($want[$k].tray | Where-Object { -not $tray.Contains($_) }); $tx = @($want[$k].notray | Where-Object { $tray.Contains($_) })
    Test-Row ((Test-Path $tf) -and (Test-Path (Join-Path $D "status-update-$k-tray.png")) -and $tm.Count -eq 0 -and $tx.Count -eq 0) "$k tray: $($tray -replace "`n", ' | ')"
  }
  foreach ($v in 'all-light-1040', 'all-dark-366') {
    $c = Read-Card '11-long-notes' $v
    $miss = @('signed manifest first', 'Install', 'Run paceline.exe install', 'Known limits', 'kernel anti-cheat is left untouched', 'Show less' | Where-Object { -not "$c".Contains($_) })
    Test-Row ($c -and $miss.Count -eq 0 -and $c -notmatch '(?m)^CUT ') "11-long-notes ${v}: Show all shows every line, none cut $($miss -join '; ')"
  }
} catch {
  Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
} finally {
  Remove-Item $D -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S18 FAIL: $($fail.Count) row(s)"; exit 1 }
'S18 PASS'; exit 0