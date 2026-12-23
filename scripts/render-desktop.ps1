# Design receipt render (DESIGN.md "render:" line): every view of the desktop app drawn
# offscreen by PacelineApp.exe --render (never shown), plus the served web view by scripts/render-view.mjs.
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/render-desktop.ps1 <out folder>
# Desktop: ui/fixtures/status.json (every page light and dark at 1040 and 420 px, the Overview also at 150%; Settings >
# Updates in its 7 states with the tray icon and menu; the CPU list with python.exe opened; the range pills in their
# hover, focus, selected and plain looks with their box sizes; Memory before its admin setup; the Games view empty
# (ui/fixtures/games-empty.json), not read yet and with a refused choice (ui/fixtures/games-refused.json); the
# Overview with every attention card dismissed) and
# ui/fixtures/status-day.json (the CPU list with a program's day-grouped timeline, all actions and Changes only, the
# Off state and every load range). Each PNG gets a text dump (.txt); a text cut off by its box fails the render.
param([Parameter(Mandatory = $true)][string]$Out)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $repo 'ui\bin\Release\net11.0-windows\PacelineApp.exe'
$src = Get-ChildItem (Join-Path $repo 'ui') -Filter *.cs | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not (Test-Path $exe) -or (Get-Item $exe).LastWriteTime -lt $src.LastWriteTime) {
  & dotnet build (Join-Path $repo 'ui') -c Release -v q -nologo | Out-Null
  if ($LASTEXITCODE -ne 0) { "render-desktop: dotnet build failed"; exit 1 }
}
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$env:PACELINE_RENDER_TEXT = '1'
foreach ($f in 'status', 'status-day') {
  $fx = Join-Path $repo "ui\fixtures\$f.json"
  $p = Start-Process $exe -ArgumentList '--render', "`"$Out`"", '--fixture', "`"$fx`"" -WindowStyle Hidden -Wait -PassThru
  if ($p.ExitCode -ne 0) { "render-desktop: PacelineApp --render $f exit $($p.ExitCode)"; exit 1 }
}
$png = @(Get-ChildItem $Out -Filter *.png)
$cut = @(Get-ChildItem $Out -Filter *.txt | Select-String -Pattern '^CUT ' -SimpleMatch:$false)
# a share bar whose empty track vanishes into what it is drawn on (contrast under 1.15)
$lost = @(Get-ChildItem $Out -Filter *.txt | Select-String -Pattern '^BAR LOST ' -SimpleMatch:$false)
"render-desktop: $($png.Count) desktop PNGs, $($cut.Count) cut texts, $($lost.Count) lost bar tracks"
if ($png.Count -eq 0) { exit 1 }
if ($cut.Count -gt 0) { $cut | Select-Object -First 10 | ForEach-Object { "  $($_.Filename): $($_.Line)" }; exit 1 }
if ($lost.Count -gt 0) { $lost | Select-Object -First 10 | ForEach-Object { "  $($_.Filename): $($_.Line)" }; exit 1 }
# the served web view (one headless Edge with its own profile, closed by the script)
& node (Join-Path $repo 'scripts\render-view.mjs') (Join-Path $Out 'web')
if ($LASTEXITCODE -ne 0) { "render-desktop: render-view.mjs exit $LASTEXITCODE"; exit 1 }
exit 0