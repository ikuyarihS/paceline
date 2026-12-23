# Probe: the Overview at the widths between the shipped render sizes, the
# memory line's purges, and the live chart's left edge and gaps. Renders ui/fixtures/ram-close with PACELINE_RENDER_TEXT=1
# (every text with its box, CUT when clipped; the chart's end labels and gap labels) and reads the dumps and pixels.
# row 1: 640 to 940 px wide: no text is cut (program names), the columns stack where they are too narrow for the names.
# row 2: the purge count lost (memsvc.json gone, the released amounts kept): no "No purges yet." beside the released total,
#        and the Memory card says neither "0 so far" nor "None yet".
# row 3: an older helper whose last try failed 2 minutes ago: that time is not told as the last purge's.
# row 4: the standby size once in the memory block.
# row 5: live samples older than the 6 minutes shown: neither line has a pixel left of the plot.
# row 6: a gap says why on the chart and in the line under it: PC asleep (its awake time stood still), PC too busy (it did
#        not), plain "no reading" when the engine did not report its awake time; every label inside its own gap, and its
#        number where the words do not fit. The stored ranges (ui/fixtures/status-day.json): the same, and one reason under them.
# The helper's side of rows 2 and 3 is in the unit tests memory::tests::release_history_survives_an_older_helper and
# a_failed_purge_keeps_the_last_purge_time, and helper_install_does_not_swallow_a_failed_count_copy.
# Exit 0 = pass, 1 = fail, 2 = unmeasured (the app did not build or render).
# -Exe: a built PacelineApp.exe; else the app in -Src (default: this repo's ui) is built under -Out.
param([string]$Exe = '', [string]$Src = '', [string]$Out = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Src) { $Src = Join-Path $repo 'ui' }
if (-not $Exe) {
    if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: dotnet missing"; exit 2 }
    $art = Join-Path $Out 's35-app'
    & dotnet build $Src -c Release -v q -nologo --artifacts-path $art | Out-Null
    if ($LASTEXITCODE -ne 0) { "unmeasured: the app did not build"; exit 2 }
    $Exe = Join-Path $art 'bin\PacelineApp\release\PacelineApp.exe'
}
if (-not (Test-Path $Exe)) { "unmeasured: no $Exe"; exit 2 }
Add-Type -AssemblyName System.Drawing
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
# a copy of the fixture folder, its history replaced when given, rendered; the folder of the renders
function New-Render([string]$name, $history) {
    $d = Join-Path $Out "s35-$name"; $r = Join-Path $d 'render'
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    New-Item -ItemType Directory -Force $r | Out-Null
    Copy-Item (Join-Path $repo 'ui\fixtures\ram-close\*') $d
    $f = Join-Path $d 'status-ram-close.json'
    if ($history) {
        $j = Get-Content $f -Raw | ConvertFrom-Json; $j.history = @(& $history ([double]$j.status.ts))
        [IO.File]::WriteAllText($f, ($j | ConvertTo-Json -Depth 50 -Compress), (New-Object Text.UTF8Encoding $false))
    }
    $env:PACELINE_RENDER_TEXT = '1'
    $p = Start-Process $Exe -ArgumentList '--render', "`"$r`"", '--fixture', "`"$f`"" -WindowStyle Hidden -Wait -PassThru
    Remove-Item Env:\PACELINE_RENDER_TEXT
    if ($p.ExitCode -ne 0) { return '' }
    $r
}
function Get-Dump([string]$dir, [string]$name) { $f = Join-Path $dir "status-ram-close-$name.png.txt"; if (Test-Path $f) { Get-Content $f } }
function Get-Text($L) { $L | ForEach-Object { $_ -replace '^(CUT )?(\S+ )?\d+,\d+ w\d+( h\d+)? \| ', '' } }

$dir = New-Render 'states' $null
if (-not $dir) { "unmeasured: --render failed"; exit 2 }
foreach ($w in 640, 700, 760, 820, 860, 900, 940) {
    $L = @(Get-Dump $dir "widths-light-$w"); $cut = @($L | Where-Object { $_ -like 'CUT*' })
    Test-Row ($L.Count -gt 0 -and $cut.Count -eq 0) "row 1 ${w}: no text cut ($($L.Count) lines, $($cut.Count) CUT$(if ($cut.Count) { ': ' + $cut[0] }))"
}
foreach ($w in 1040, 420) {
    $o = @(Get-Text (Get-Dump $dir "memory-lost-overview-light-$w")); $c = @(Get-Text (Get-Dump $dir "memory-lost-plugins-light-$w"))
    Test-Row (@($o | Where-Object { $_ -match '^Released .* since ' }).Count -eq 1 -and @($o + $c | Where-Object { $_ -match 'No purges yet|^0 so far|None yet' }).Count -eq 0) "row 2 ${w}: count lost, the released total stands without 'No purges yet', '0 so far' or 'None yet'"
    $o = @(Get-Text (Get-Dump $dir "memory-failed-overview-light-$w")); $c = @(Get-Text (Get-Dump $dir "memory-failed-plugins-light-$w"))
    $li = [array]::IndexOf($c, 'Last purge')
    Test-Row (@($o | Where-Object { $_ -match '^49 purges\.' }).Count -eq 1 -and @($o | Where-Object { $_ -match 'purges, the last' }).Count -eq 0 -and $li -ge 0 -and $c[$li + 1] -eq 'Not known' -and ($c -contains 'Failed: refused')) "row 3 ${w}: a failed try's time is not the last purge's"
    $o = @(Get-Text (Get-Dump $dir "memory-measuring-overview-light-$w"))
    Test-Row (@($o | Where-Object { $_ -match 'standby \d|Standby list now' }).Count -eq 1) "row 4 ${w}: the standby size once in the block"
}
# 7 minutes of samples for the 6 shown, CPU 67% and RAM 30% (between the grid's labels); gaps of 40 s (awake), 60 s (asleep)
# and 40 s (no awake time reported on its far side)
$dir = New-Render 'live' {
    param($now)
    $awake = 5000.0
    for ($t = $now - 420; $t -le $now; $t += 2) {
        $ago = $now - $t
        if (-not ($ago -gt 200 -and $ago -lt 260)) { $awake += 2 }
        if (($ago -gt 300 -and $ago -lt 340) -or ($ago -gt 200 -and $ago -lt 260) -or ($ago -gt 60 -and $ago -lt 100)) { continue }
        $h = [ordered]@{ ts = $t; cpu = 67.0; self = 0.1; ram = 30.0; mem = 30.0; game = $false }
        if ($ago -ge 100) { $h.awake = $awake }
        [pscustomobject]$h
    }
}
if (-not $dir) { "unmeasured: --render of the live fixture failed"; exit 2 }
foreach ($v in 'light-1040', 'light-420') {
    $L = @(Get-Dump $dir "overview-live6m-$v")
    $left = 0; if (($L -match '^BOX cpu-list ')[0] -match 'cpu-list (\d+),') { $left = [int]$Matches[1] }
    $bmp = [Drawing.Bitmap]::FromFile((Join-Path $dir "status-ram-close-overview-live6m-$v.png"))
    foreach ($n in 'CPU 67', 'RAM 30') {
        # the end label is level with its line; the plot starts 34 px (Tokens.ChartPadL) into the chart, left of it is only the card
        $y = 0; if ((@($L -match "^CHART-LABEL.*\| $n% now$") + '')[0] -match ' \d+,(\d+) w\d+ h(\d+)') { $y = [int]$Matches[1] + [int][math]::Floor([int]$Matches[2] / 2) }
        $bg = $bmp.GetPixel($left - 8, $y).ToArgb(); $hit = 0
        if ($y -gt 0) { foreach ($x in $left..($left + 30)) { foreach ($yy in ($y - 2)..($y + 2)) { if ($bmp.GetPixel($x, $yy).ToArgb() -ne $bg) { $hit++ } } } }
        Test-Row ($left -gt 0 -and $y -gt 0 -and $hit -eq 0) "row 5 ${v}: the $($n.Substring(0, 3)) line ends at the plot's left edge ($hit pixels past it)"
    }
    $bmp.Dispose()
    $gaps = @($L -match '^CHART-GAP '); $words = @(Get-Text $gaps)
    $read = @(Get-Text $L | Where-Object { $_ -match 'Paceline: \d+ change' })[0]
    Test-Row ($read -match 'Gap 1: no reading, PC too busy\.' -and $read -match 'Gap 2: no reading, PC asleep\.' -and $read -match 'Gap 3: no reading\.') "row 6 ${v}: the line under the chart names all three gaps ($read)"
    $xr = if ($v -like '*1040') { $left + 960 - 96 } else { $left + 340 - 96 }
    $inside = @($gaps | Where-Object { $_ -match ' (\d+),\d+ w(\d+)' -and [int]$Matches[1] -ge $left + 34 -and [int]$Matches[1] + [int]$Matches[2] -le $xr + 1 })
    $want = if ($v -like '*1040') { @('1: no reading, PC too busy', '2: no reading, PC asleep', '3: no reading') } else { @('1', '2', '3') }
    Test-Row ($gaps.Count -eq 3 -and @($gaps -like 'CHART-GAP OUTSIDE*').Count -eq 0 -and $inside.Count -eq $gaps.Count -and @($want | Where-Object { $words -notcontains $_ }).Count -eq 0) "row 6 ${v}: each gap has its own label, inside that gap ($($words -join ' | '))"
}
$day = Join-Path $Out 's35-day'; if (Test-Path $day) { Remove-Item -Recurse -Force $day }; New-Item -ItemType Directory -Force $day | Out-Null
$env:PACELINE_RENDER_TEXT = '1'
$p = Start-Process $Exe -ArgumentList '--render', "`"$day`"", '--fixture', "`"$(Join-Path $repo 'ui\fixtures\status-day.json')`"" -WindowStyle Hidden -Wait -PassThru
Remove-Item Env:\PACELINE_RENDER_TEXT
if ($p.ExitCode -ne 0) { "unmeasured: --render of status-day failed"; exit 2 }
foreach ($v in '24h-light-1040', '7d-light-1040', '24h-light-420', '7d-light-420') {
    $L = @(Get-Content (Join-Path $day "status-day-overview-$v.png.txt")); $gaps = @($L -match '^CHART-GAP')
    Test-Row (@($gaps -like 'CHART-GAP OUTSIDE*').Count -eq 0 -and @($L -match '2 gaps \(shaded\): no reading, Paceline was off').Count -eq 1) "row 6 stored ${v}: no gap label outside its gap ($($gaps.Count) labels), the reason under the chart"
}
if ($fail.Count) { "FAIL: $($fail.Count) row(s)"; exit 1 }
"PASS"; exit 0
