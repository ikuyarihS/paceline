# Probe (the busy card): RAM now on the CPU chart, the memory block under Cores, and the two
# defects in the same screenshot. Renders ui/fixtures/ram-close/status-ram-close.json (CPU and RAM 2 points apart at the
# end, the first 40 samples with no RAM reading; its procs.json has programs under 0.1 cores) with PACELINE_RENDER_TEXT=1
# (every text with its box, CUT when clipped; the chart's end labels; the two columns' boxes) and reads the dumps.
# row 1: the Live chart names both values now, "CPU <n>% now" and "RAM <n>% now" at the fixture's last values, and
#        the two labels neither touch (OVERLAP) nor leave the chart (CUT), light and dark, wide and narrow.
# row 2: the memory block: "What uses the memory now" once, the RAM reading once on the page (moved, not shown twice),
#        the bar's rest of what is in use as its own part ("Other in use") and "Free and standby".
# row 3: wide, the Cores column ends level with the program list (within 40 px, never below it); narrow, the two
#        columns stack (same left edge).
# row 4: the Cores column shows "under 0.1 of 16" in full, and the rest row says "each under 0.1 cores", never
#        "under under".
# row 5: nothing clipped anywhere on these renders (no CUT line).
# row 6: memory released (its memory.json: a helper that measures): "What uses the memory now"
#        says released today and since the first measured day, "(cached file data dropped)",
#        the purges and the last one, at the fixture's numbers (the standby size only in the RAM reading: s35); the Memory card has "Released today" and
#        "Released in total" with the same numbers. Wide and narrow.
# row 7: a helper from before (no amounts in its status): both places say it is not measured by this helper version
#        and to set it up again; no released amount is shown (never 0, never estimated).
# row 8: plugin not set up, or off: one plain line in the block, no released row, no zero amount on either place.
# row 9: "Set up. The Memory plugin starts within a few seconds." is gone once the helper answers, and stays while
#        it does not.
# row 10: no "memory saved" wording on any render.
# row 11: the end labels at the far ends (CPU 1% with RAM 99%, and CPU 99% with RAM 1%, from a copy of the fixture)
#        stay inside the chart and do not touch.
# row 12: set up, but the engine silent for 15 minutes (memory.json 900 s old): the block says when the engine last
#        reported, and neither place says to set up (no "set up" line the fresh render lacks, no Set up button).# Exit 0 = pass, 1 = fail, 2 = unmeasured (the app did not build or render). Fails on 4f349ff, passes after.
# -Exe: a built PacelineApp.exe; else the app in -Src (default: this repo's ui) is built under -Out (keep it off E: and D:).
param([string]$Exe = '', [string]$Src = '', [string]$Out = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Src) { $Src = Join-Path $repo 'ui' }
if (-not $Exe) {
    if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: dotnet missing"; exit 2 }
    $art = Join-Path $Out 's33-app'
    & dotnet build $Src -c Release -v q -nologo --artifacts-path $art | Out-Null
    if ($LASTEXITCODE -ne 0) { "unmeasured: the app did not build"; exit 2 }
    $Exe = Join-Path $art 'bin\PacelineApp\release\PacelineApp.exe'
}
if (-not (Test-Path $Exe)) { "unmeasured: no $Exe"; exit 2 }
$fix = Join-Path $repo 'ui\fixtures\ram-close\status-ram-close.json'
if (-not (Test-Path $fix)) { "unmeasured: no $fix"; exit 2 }
$dir = Join-Path $Out 's33-render'
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory -Force $dir | Out-Null
$env:PACELINE_RENDER_TEXT = '1'
$p = Start-Process $Exe -ArgumentList '--render', "`"$dir`"", '--fixture', "`"$fix`"" -WindowStyle Hidden -Wait -PassThru
Remove-Item Env:\PACELINE_RENDER_TEXT
$dumps = @(Get-ChildItem $dir -Filter '*.png.txt' | Where-Object { $_.Name -notmatch '@150' })
if ($p.ExitCode -ne 0 -or $dumps.Count -eq 0) { "unmeasured: --render exit $($p.ExitCode), $($dumps.Count) text dumps"; exit 2 }
$j = Get-Content $fix -Raw | ConvertFrom-Json
$lastH = $j.history[-1]
$wantCpu = [math]::Round([double]$lastH.cpu); $wantRam = [math]::Round([double]$lastH.mem)
if ([math]::Abs([double]$lastH.cpu - [double]$lastH.mem) -gt 5) { "unmeasured: the fixture's last CPU and RAM are not close"; exit 2 }
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }

# row 1: the Live renders of the chart
foreach ($v in 'light-1040', 'dark-1040', 'light-420', 'dark-420') {
    $f = Join-Path $dir "status-ram-close-overview-live6m-$v.png.txt"
    if (-not (Test-Path $f)) { Test-Row $false "row 1 ${v}: no Live render of the close-values fixture"; continue }
    $labs = @(Get-Content $f | Where-Object { $_ -like 'CHART-LABEL*' })
    $cpu = @($labs | Where-Object { $_ -match "\| CPU $wantCpu% now$" }); $ram = @($labs | Where-Object { $_ -match "\| RAM $wantRam% now$" })
    Test-Row ($cpu.Count -eq 1 -and $ram.Count -eq 1) "row 1 ${v}: labels 'CPU $wantCpu% now' and 'RAM $wantRam% now' ($($labs.Count) end labels)"
    Test-Row (@($labs | Where-Object { $_ -match 'OVERLAP|CUT' }).Count -eq 0 -and $labs.Count -gt 0) "row 1 ${v}: the end labels do not touch and stay inside the chart"
}
# rows 2 to 5: every Overview render of the fixture (all ranges)
$over = @($dumps | Where-Object { $_.Name -like 'status-ram-close-overview-*' })
foreach ($d in $over) {
    $L = @(Get-Content $d.FullName); $n = $d.Name -replace '^status-ram-close-overview-', '' -replace '\.png\.txt$', ''
    Test-Row (@($L | Where-Object { $_ -match '\| What uses the memory now$' }).Count -eq 1) "row 2 ${n}: one 'What uses the memory now' block"
    Test-Row (@($L | Where-Object { $_ -match '\| RAM: .* in use \(\d+%\)' }).Count -eq 1) "row 2 ${n}: the RAM reading once on the page"
    Test-Row ((@($L | Where-Object { $_ -match '\| Other in use: ' }).Count -eq 1) -and (@($L | Where-Object { $_ -match '\| Free and standby: ' }).Count -eq 1)) "row 2 ${n}: the rest of what is in use and free plus standby are their own parts"
    $bl = $L | Where-Object { $_ -match '^BOX cpu-list (\d+),(\d+) w\d+ h(\d+)' } | Select-Object -First 1
    $br = $L | Where-Object { $_ -match '^BOX cores-column (\d+),(\d+) w\d+ h(\d+)' } | Select-Object -First 1
    if ($bl -and $br) {
        $null = $bl -match 'BOX cpu-list (\d+),(\d+) w\d+ h(\d+)'; $lx = [int]$Matches[1]; $ly = [int]$Matches[2]; $lh = [int]$Matches[3]
        $null = $br -match 'BOX cores-column (\d+),(\d+) w\d+ h(\d+)'; $rx = [int]$Matches[1]; $ry = [int]$Matches[2]; $rh = [int]$Matches[3]
        if ($n -match '-1040$') { Test-Row ($ry -eq $ly -and $rh -le $lh + 1 -and $rh -ge $lh - 40) "row 3 ${n}: the Cores column ends level with the program list (list $lh px, column $rh px)" }
        else { Test-Row ($rx -eq $lx -and $ry -gt $ly) "row 3 ${n}: narrow, the columns stack" }
    } else { Test-Row $false "row 3 ${n}: the two columns are not in the dump" }
    Test-Row (@($L | Where-Object { $_ -match '\| under 0\.1 of 16$' -and $_ -notmatch '^CUT' }).Count -ge 1) "row 4 ${n}: 'under 0.1 of 16' shown in full"
    Test-Row ((@($L | Where-Object { $_ -match 'under under' }).Count -eq 0) -and (@($L | Where-Object { $_ -match 'each under 0\.1 cores' }).Count -eq 1)) "row 4 ${n}: 'each under 0.1 cores', no doubled word"
    $cut = @($L | Where-Object { $_ -match '^CUT' })
    Test-Row ($cut.Count -eq 0) "row 5 ${n}: nothing clipped ($($cut.Count) CUT$(if ($cut.Count) { ': ' + ($cut[0] -replace '^CUT \S+ w\d+ \| ', '') }))"
}
if ($over.Count -lt 4) { Test-Row $false "rows 2 to 5: only $($over.Count) Overview renders" }
# rows 6 to 10: the memory states (status-ram-close-memory-<state>-...)
$mj = Get-Content (Join-Path $repo 'ui\fixtures\ram-close\memory.json') -Raw | ConvertFrom-Json
$hs = $mj.helper_status
function Format-Mb([double]$mb) { if ($mb -ge 1024) { ($mb / 1024).ToString('0.0', [Globalization.CultureInfo]::InvariantCulture) + ' GB' } else { "$([math]::Round($mb)) MB" } }
$today = [DateTimeOffset]::FromUnixTimeSeconds([long]$mj.ts).LocalDateTime.ToString('yyyy-MM-dd')
$todayMb = 0.0; if ($hs.released_days.PSObject.Properties[$today]) { $todayMb = [double]$hs.released_days.$today }
$since = [DateTimeOffset]::FromUnixTimeSeconds([long]$hs.released_since).LocalDateTime.ToString('MMM d', [Globalization.CultureInfo]::CurrentCulture)
$wantLine = "Released $(Format-Mb $todayMb) today, $(Format-Mb ([double]$hs.released_mb)) since $since (cached file data dropped). $($hs.purges) purges, the last "
function Get-Dump([string]$name) { $f = Join-Path $dir "status-ram-close-memory-$name.png.txt"; if (Test-Path $f) { , @(Get-Content $f) } else { $null } }
function Get-Text($L) { @($L | ForEach-Object { $_ -replace '^(CUT )?(\S+ )?\d+,\d+ w\d+( h\d+)? \| ', '' }) }
foreach ($w in 1040, 420) {
    $o = Get-Dump "measuring-overview-light-$w"; $g = Get-Dump "measuring-plugins-light-$w"
    if (-not $o -or -not $g) { Test-Row $false "row 6 ${w}: no render of the memory states"; continue }
    $t = Get-Text $o; $u = Get-Text $g
    Test-Row (@($t | Where-Object { $_.StartsWith($wantLine) -and $_.EndsWith(' ago.') }).Count -eq 1) "row 6 ${w}: block says '$wantLine... ago.'"
    $ri = [array]::IndexOf($u, 'Released today'); $ti = [array]::IndexOf($u, 'Released in total')
    Test-Row ($ri -ge 0 -and $u[$ri + 1] -eq "$(Format-Mb $todayMb) of cached file data" -and $ti -ge 0 -and $u[$ti + 1] -eq "$(Format-Mb ([double]$hs.released_mb)) since $since") "row 6 ${w}: Memory card 'Released today' and 'Released in total' at the same numbers"
    $o = Get-Dump "older-helper-overview-light-$w"; $g = Get-Dump "older-helper-plugins-light-$w"
    if (-not $o -or -not $g) { Test-Row $false "row 7 ${w}: no render with an older helper"; continue }
    $t = Get-Text $o; $u = Get-Text $g
    Test-Row (@($t | Where-Object { $_ -match '^\d+ purges, the last .* not measured by this helper version: Set up again' -and $_ -cnotmatch 'Released' }).Count -eq 1) "row 7 ${w}: block says not measured by this helper version, set up again, no amount"
    Test-Row (($u -contains 'Not measured by this helper version. Set up again to measure it.') -and ($u -contains 'Set up again (admin, once)') -and -not ($u -contains 'Released today')) "row 7 ${w}: Memory card says not measured and offers Set up again"
    foreach ($st in @(@('setup', 'Memory plugin needs its one-time admin setup (Plugins > Memory): it drops nothing until then.'), @('off', 'Memory plugin is off: it drops no cached file data.'))) {
        $o = Get-Dump "$($st[0])-overview-light-$w"; $g = Get-Dump "$($st[0])-plugins-light-$w"
        if (-not $o -or -not $g) { Test-Row $false "row 8 $($st[0]) ${w}: no render"; continue }
        $t = Get-Text $o; $u = Get-Text $g
        Test-Row (($t -contains $st[1]) -and @($t + $u | Where-Object { $_ -match 'Released|Standby list now|of cached file data|\b0 purges' }).Count -eq 0) "row 8 $($st[0]) ${w}: one plain line, no released row and no zero amount"
    }
}
$a = Get-Dump "measuring-after-setup-plugins-light-1040"; $b = Get-Dump "setup-after-setup-plugins-light-1040"
Test-Row ($a -and $b -and -not ((Get-Text $a) -contains 'Set up. The Memory plugin starts within a few seconds.') -and ((Get-Text $b) -contains 'Set up. The Memory plugin starts within a few seconds.')) "row 9: the setup message clears once the helper answers, stays while it does not"
$saved = @($dumps + @(Get-ChildItem $dir -Filter 'status-ram-close-memory-*.png.txt') | Select-String -Pattern 'memory saved|saved memory|saves memory' -SimpleMatch:$false)
Test-Row ($saved.Count -eq 0) "row 10: no 'memory saved' wording ($($saved.Count))"
# row 12: the engine silent, the helper set up
foreach ($w in 1040, 420) {
    $o = Get-Dump "stale-overview-light-$w"; $g = Get-Dump "stale-plugins-light-$w"; $fo = Get-Dump "measuring-overview-light-$w"; $fg = Get-Dump "measuring-plugins-light-$w"
    if (-not $o -or -not $g -or -not $fo -or -not $fg) { Test-Row $false "row 12 ${w}: no render with the engine silent"; continue }
    $t = Get-Text $o; $u = Get-Text $g; $fresh = @(Get-Text $fo) + @(Get-Text $fg)
    $setupNew = @($t + $u | Where-Object { $_ -match '\bset\s?up\b' -and $fresh -notcontains $_ })
    Test-Row (($t -contains "Memory plugin: Paceline's engine last reported 15m00s ago: nothing is purged until it runs again.") -and $setupNew.Count -eq 0 -and ($u -contains 'Not responding')) "row 12 ${w}: engine silent 15 min says so, never set up ($($setupNew.Count) set-up lines$(if ($setupNew.Count) { ': ' + $setupNew[0] }))"
}# row 11: copies of the fixture with the two values at the far ends
foreach ($ends in @(@(1, 99), @(99, 1))) {
    $xd = Join-Path $Out "s33-ends-$($ends[0])-$($ends[1])"; $xr = Join-Path $xd 'render'
    if (Test-Path $xd) { Remove-Item -Recurse -Force $xd }
    New-Item -ItemType Directory -Force $xr | Out-Null
    Copy-Item (Join-Path $repo 'ui\fixtures\ram-close\*') $xd
    $xf = Join-Path $xd 'status-ram-close.json'
    $xj = Get-Content $xf -Raw | ConvertFrom-Json; $xj.history[-1].cpu = $ends[0]; $xj.history[-1].mem = $ends[1]
    [IO.File]::WriteAllText($xf, ($xj | ConvertTo-Json -Depth 50 -Compress), (New-Object Text.UTF8Encoding $false))
    $env:PACELINE_RENDER_TEXT = '1'
    $xp = Start-Process $Exe -ArgumentList '--render', "`"$xr`"", '--fixture', "`"$xf`"" -WindowStyle Hidden -Wait -PassThru
    Remove-Item Env:\PACELINE_RENDER_TEXT
    foreach ($v in 'light-1040', 'light-420') {
        $f = Join-Path $xr "status-ram-close-overview-live6m-$v.png.txt"
        if ($xp.ExitCode -ne 0 -or -not (Test-Path $f)) { Test-Row $false "row 11 CPU $($ends[0]) RAM $($ends[1]) ${v}: no render"; continue }
        $labs = @(Get-Content $f | Where-Object { $_ -like 'CHART-LABEL*' })
        Test-Row ($labs.Count -eq 2 -and @($labs | Where-Object { $_ -match 'OVERLAP|CUT' }).Count -eq 0 -and @($labs | Where-Object { $_ -match "\| CPU $($ends[0])% now$" }).Count -eq 1 -and @($labs | Where-Object { $_ -match "\| RAM $($ends[1])% now$" }).Count -eq 1) "row 11 CPU $($ends[0]) RAM $($ends[1]) ${v}: both end labels inside the chart, not touching"
    }
}if ($fail.Count) { "FAIL: $($fail.Count) row(s)"; exit 1 }
"PASS"; exit 0