# Probe: a protected process is told as protected because Windows says so, not because its name is on a
# list. Was: a name list only (ui/ProcSampler.cs ProtectedNames), so lsass.exe running as a protected process (LSA
# protection: RunAsPPL=2, Wininit event 12 "started as a protected process with level: 4") and SecurityHealthService.exe
# (a protected service) were told "the program runs as administrator or as another user".
# Runs PacelineApp.exe --sample-procs (the CPU list's own sampler) on this PC and checks each row Windows denied a look at
# against instruments of its own, never the app's code:
# row 1: lsass.exe says "a protected Windows process" when the System log holds Wininit event 12 of this boot.
# row 2: every exe running once whose service is launch protected (`sc.exe qprotection <service>` is not NONE) says it.
#        At least one of them must be off the app's fallback name list, so the row shows the generic answer.
# row 3: every exe running once that hosts only services `sc.exe qprotection` calls NONE (and is not lsass.exe or on the
#        fallback list) keeps "administrator or as another user": the generic answer adds no false protected row.
# Exit 0 = pass, 1 = fail, 2 = unmeasured (the app did not build or run, or this PC gives no case for a row).
# -Exe: a built PacelineApp.exe; else the app in -Src (default: this repo's ui) is built with its output under -Out
# (keep it off E: and D:). Fails on 4f349ff (rows 1 and 2), passes after.
param([string]$Exe = '', [string]$Src = '', [string]$Out = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Src) { $Src = Join-Path $repo 'ui' }
if (-not $Exe) {
    if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: dotnet missing"; exit 2 }
    $art = Join-Path $Out 's32-app'
    & dotnet build $Src -c Release -v q -nologo --artifacts-path $art | Out-Null
    if ($LASTEXITCODE -ne 0) { "unmeasured: the app did not build"; exit 2 }
    $Exe = Join-Path $art 'bin\PacelineApp\release\PacelineApp.exe'
}
if (-not (Test-Path $Exe)) { "unmeasured: no $Exe"; exit 2 }
New-Item -ItemType Directory -Force $Out | Out-Null
$json = Join-Path $Out 's32-procs.json'
if (Test-Path $json) { Remove-Item -Force $json }
$p = Start-Process $Exe -ArgumentList '--sample-procs', "`"$json`"", '--secs', '1' -WindowStyle Hidden -Wait -PassThru
if ($p.ExitCode -ne 0 -or -not (Test-Path $json)) { "unmeasured: --sample-procs exit $($p.ExitCode)"; exit 2 }
$groups = @((Get-Content $json -Raw | ConvertFrom-Json).groups)
$prot = 'a protected Windows process'; $admin = 'administrator or as another user'
# the fallback name list as the app source has it (row 2 needs a case off it, row 3 skips it)
$srcText = Get-Content (Join-Path $Src 'ProcSampler.cs') -Raw
$m = [regex]::Match($srcText, 'ProtectedNames\s*=\s*new\([^)]*\)\s*\{([^}]*)\}')
$listed = @([regex]::Matches($m.Groups[1].Value, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
$measured = 0

# row 1: lsass.exe, against the System log's own word for this boot
$boot = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime
$ev = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-Wininit'; Id = 12; StartTime = $boot.AddMinutes(-1) } -MaxEvents 1 -ErrorAction SilentlyContinue)
$ls = @($groups | Where-Object { $_.name -eq 'lsass.exe' -and -not $_.path })
if ($ev.Count -and $ls.Count) {
    "lsass.exe (Wininit event 12 at $($ev[0].TimeCreated)): $($ls[0].path_why)"
    Test-Row ($ls[0].path_why -match [regex]::Escape($prot) -and $ls[0].path_why -notmatch 'administrator') 'row 1: lsass.exe, protected this boot, is told as a protected Windows process'
    $measured++
} else { "row 1 unmeasured: Wininit event 12 this boot=$($ev.Count), lsass.exe row without path=$($ls.Count)" }

# rows 2 and 3: services, against sc.exe's word on each one's launch protection
$byPid = @{}
foreach ($s in @(Get-CimInstance Win32_Service -Filter "State='Running'" | Where-Object { $_.ProcessId -gt 0 })) {
    $q = (& sc.exe qprotection $s.Name) -join ' '
    $lvl = if ($q -match 'PROTECTION LEVEL:\s*([A-Z ]+?)\.') { $Matches[1].Trim() } else { $null }
    if (-not $byPid.ContainsKey([int]$s.ProcessId)) { $byPid[[int]$s.ProcessId] = New-Object System.Collections.Generic.List[string] }
    $byPid[[int]$s.ProcessId].Add($(if ($lvl) { $lvl } else { '?' }))
}
$offList = 0; $row2 = 0; $row3 = 0
foreach ($pidKey in $byPid.Keys) {
    $levels = $byPid[$pidKey]
    $pr = Get-Process -Id $pidKey -ErrorAction SilentlyContinue
    if (-not $pr) { continue }
    $name = $pr.ProcessName + '.exe'
    $g = @($groups | Where-Object { $_.name -eq $name -and -not $_.path -and $_.count -eq 1 })
    if (-not $g.Count) { continue }
    $why = [string]$g[0].path_why
    if (@($levels | Where-Object { $_ -ne 'NONE' -and $_ -ne '?' }).Count) {
        $on = $listed -contains $name; if (-not $on) { $offList++ }
        Test-Row ($why -match [regex]::Escape($prot)) "row 2: $name (service launch protection $($levels -join ', ')$(if ($on) { ', on the fallback list' } else { ', off the fallback list' })) is told as protected: $why"
        $row2++
    } elseif (@($levels | Where-Object { $_ -ne 'NONE' }).Count -eq 0 -and $name -ne 'lsass.exe' -and -not ($listed -contains $name) -and $why -match 'denied') {
        Test-Row ($why -match [regex]::Escape($admin) -and $why -notmatch 'protected') "row 3: $name (services all NONE) keeps the administrator words"
        $row3++
    }
}
if ($row2) { $measured++; Test-Row ($offList -gt 0) "row 2: at least one protected service exe is off the fallback name list ($offList)" } else { "row 2 unmeasured: no protected service exe running once without a path" }
if ($row3) { $measured++ } else { "row 3 unmeasured: no plain service exe denied" }
if ($fail.Count) { "FAIL: $($fail.Count) row(s)"; exit 1 }
if ($measured -lt 3) { "unmeasured: $measured of 3 rows had a case on this PC"; exit 2 }
"PASS"; exit 0