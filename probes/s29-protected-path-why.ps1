# Probe: a protected process's missing path is told as what it is. Defender's MsMpEng.exe runs as a
# Protected Process Light; Windows denies every outside look at it (error 5), and the CPU list used to say "the
# program runs as administrator or as another user". Runs PacelineApp.exe --sample-procs (the CPU list's own sampler,
# ui/ProcSampler.cs) on this PC and reads MsMpEng.exe's row. Pass: its path_why says "a protected Windows process" and
# not "administrator"; a plain elevated or other-user process (svchost.exe, when Windows denies it) keeps the old words.
# Exit 0 = pass, 1 = fail, 2 = unmeasured (no MsMpEng.exe running, or the app did not build).
# -Exe: a built PacelineApp.exe; else the app is built with its output under -Out (keep it off E: and D:).
param([string]$Exe = '', [string]$Out = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) {
    if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: dotnet missing"; exit 2 }
    $art = Join-Path $Out 's29-app'
    & dotnet build (Join-Path $repo 'ui') -c Release -v q -nologo --artifacts-path $art | Out-Null
    if ($LASTEXITCODE -ne 0) { "unmeasured: the app did not build"; exit 2 }
    $Exe = Join-Path $art 'bin\PacelineApp\release\PacelineApp.exe'
}
if (-not (Test-Path $Exe)) { "unmeasured: no $Exe"; exit 2 }
if (-not (Get-Process MsMpEng -ErrorAction SilentlyContinue)) { "unmeasured: MsMpEng.exe is not running on this PC"; exit 2 }
New-Item -ItemType Directory -Force $Out | Out-Null
$json = Join-Path $Out 's29-procs.json'
if (Test-Path $json) { Remove-Item -Force $json }
$p = Start-Process $Exe -ArgumentList '--sample-procs', "`"$json`"", '--secs', '1' -WindowStyle Hidden -Wait -PassThru
if ($p.ExitCode -ne 0 -or -not (Test-Path $json)) { "unmeasured: --sample-procs exit $($p.ExitCode)"; exit 2 }
$groups = @((Get-Content $json -Raw | ConvertFrom-Json).groups)
$mp = @($groups | Where-Object { $_.name -eq 'MsMpEng.exe' })
if ($mp.Count -eq 0) { "unmeasured: MsMpEng.exe is not in the sample"; exit 2 }
$why = [string]$mp[0].path_why
"MsMpEng.exe: $why"
$fail = $false
if ($mp[0].path) { "unmeasured: Windows gave MsMpEng.exe's path (Paceline elevated?)"; exit 2 }
if ($why -notmatch 'a protected Windows process') { "FAIL: MsMpEng.exe is not told as a protected Windows process"; $fail = $true }
if ($why -match 'administrator') { "FAIL: MsMpEng.exe is still told it runs as administrator"; $fail = $true }
$sv = @($groups | Where-Object { $_.name -eq 'svchost.exe' -and -not $_.path })
if ($sv.Count -gt 0) {
    "svchost.exe: $($sv[0].path_why)"
    if ($sv[0].path_why -match 'protected') { "FAIL: svchost.exe (not protected) is told as protected"; $fail = $true }
}
if ($fail) { exit 1 }
"PASS"; exit 0
