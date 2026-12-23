# Probe: in an opened CPU row the share bar's empty track must stay visible on the row's fill.
# Renders the desktop app offscreen (PacelineApp.exe --render, the status fixture, python.exe's row opened) with the
# text dump on; every share bar is dumped as "BAR [LOST] x,y wN track=#.. on=#.. contrast=K" (ui/MainWindow.Tray.cs
# TextDump: the track colour against the nearest filled ancestor, LOST under 1.15). Pass: the opened-row renders
# (*-overview-cpu-python-*) have bars and none is LOST. Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: dotnet missing"; exit 2 }
& dotnet build (Join-Path $repo 'ui') -c Release -v q -nologo | Out-Null
if ($LASTEXITCODE -ne 0) { "unmeasured: the app did not build"; exit 2 }
$exe = Join-Path $repo 'ui\bin\Release\net11.0-windows\PacelineApp.exe'
$out = Join-Path $Scratch 's27-render'
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$env:PACELINE_RENDER_TEXT = '1'
$p = Start-Process $exe -ArgumentList '--render', "`"$out`"", '--fixture', "`"$(Join-Path $repo 'ui\fixtures\status.json')`"" -WindowStyle Hidden -Wait -PassThru
if ($p.ExitCode -ne 0) { "unmeasured: render exit $($p.ExitCode)"; exit 2 }
$bars = @(Get-ChildItem $out -Filter '*-overview-cpu-python-*.png.txt' | Select-String -Pattern '^BAR')
if ($bars.Count -eq 0) { "unmeasured: no share bar in the opened-row renders"; exit 2 }
$lost = @($bars | Where-Object { $_.Line -match '^BAR LOST' })
$bars | Group-Object Filename | ForEach-Object { $l = @($_.Group | Where-Object { $_.Line -match '^BAR LOST' }); "{0}: {1} bars, {2} lost{3}" -f $_.Name, $_.Count, $l.Count, $(if ($l.Count) { " (" + ($l[0].Line -replace '^BAR LOST \S+ \S+ ', '') + ")" } else { '' }) }
if ($lost.Count -gt 0) { "FAIL"; exit 1 }
"PASS"; exit 0