# Probe: ui/Rules.cs Run() leaves no pipe handle open. The Games and Rules pages call it every 5 s while the window is on
# screen; each call left the two readers of its redirected output open until a full collection. The real Rules.cs is
# compiled in unmodified with probes/s36-rules-run-handles.cs as its driver: 200 calls, then 2 that run into the 20 s
# limit (about 45 s in all), the process's own handle count before and after.
#   -Rules <file>   another copy of Rules.cs (an older version: FAIL)
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Rules = '', [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { 'unmeasured: no dotnet'; exit 2 }
if (-not $Rules) { $Rules = Join-Path (Split-Path -Parent $PSScriptRoot) 'ui\Rules.cs' }
$cs = Join-Path $Scratch 's36-rules-run'
New-Item -ItemType Directory -Force $cs | Out-Null
$proj = '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net11.0-windows</TargetFramework><Nullable>disable</Nullable><ImplicitUsings>disable</ImplicitUsings></PropertyGroup><ItemGroup><Compile Include="' + (Resolve-Path $Rules).Path + '" Link="Rules.cs" /></ItemGroup></Project>'
[IO.File]::WriteAllText((Join-Path $cs 's36.csproj'), $proj)
Copy-Item (Join-Path $PSScriptRoot 's36-rules-run-handles.cs') (Join-Path $cs 'Program.cs') -Force
& dotnet build $cs -c Release -o (Join-Path $cs 'out') -v q -nologo | Out-Null
if ($LASTEXITCODE -ne 0) { 'unmeasured: the C# driver did not build'; exit 2 }
& (Join-Path $cs 'out\s36.exe')
$code = $LASTEXITCODE
if ($code -eq 0) { 'PASS' } elseif ($code -eq 1) { 'FAIL' }
exit $code
