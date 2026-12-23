# Probe: a writer of data\app.json killed between its temp write and the rename leaves
# app.json.<pid>.<...>.tmp behind. The next write by either writer (src/startup.rs save_choice, ui/AppJson.cs
# Update) removes temp files older than 30 s (a killed writer's) and keeps a fresh one (a writer at work), and
# every key stays. Both writers are the real code: the Rust one through its test, the C# one compiled from
# ui/AppJson.cs unmodified with probes/s26-appjson-temp-sweep.cs as its driver.
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$repo = Split-Path -Parent $PSScriptRoot
$fail = 0
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -or -not (Get-Command dotnet -ErrorAction SilentlyContinue)) { "unmeasured: cargo or dotnet missing"; exit 2 }
$env:CARGO_TARGET_DIR = $Target
$out = & cargo test --release --quiet --manifest-path (Join-Path $repo 'Cargo.toml') --lib -- startup::tests::a_killed_writers_temp_files_are_swept --exact --nocapture --test-threads 1 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
if ($out -match 'error\[E\d+\]|could not compile') { "unmeasured: build failed"; exit 2 }
$out | Where-Object { $_ -match '^rust ' }
if ($code -ne 0 -or -not ($out -match '^rust ')) { $fail++ }
$cs = Join-Path $Scratch 's26-appjson-cs'
New-Item -ItemType Directory -Force $cs | Out-Null
$appjson = (Join-Path $repo 'ui\AppJson.cs').Replace('\', '/')
$proj = '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net11.0-windows</TargetFramework><Nullable>disable</Nullable><ImplicitUsings>disable</ImplicitUsings></PropertyGroup><ItemGroup><Compile Include="' + $appjson + '" Link="AppJson.cs" /></ItemGroup></Project>'
[IO.File]::WriteAllText((Join-Path $cs 's26.csproj'), $proj)
Copy-Item (Join-Path $PSScriptRoot 's26-appjson-temp-sweep.cs') (Join-Path $cs 'Program.cs') -Force
& dotnet build $cs -c Release -o (Join-Path $cs 'out') -v q -nologo | Out-Null
if ($LASTEXITCODE -ne 0) { "unmeasured: the C# driver did not build"; exit 2 }
$root = Join-Path $cs 'root'; if (Test-Path $root) { Remove-Item -Recurse -Force $root }
& (Join-Path $cs 'out\s26.exe') $root
if ($LASTEXITCODE -ne 0) { $fail++ }
if ($fail) { "FAIL"; exit 1 } else { "PASS"; exit 0 }