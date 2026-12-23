# Differential harness (SAME SITE AGAIN): builds a scratch crate from probes/h1-handover-harness.rs, with the
# base tree's governor2_log_state taken by `git show ec69bde2c40d6ab9655085d3f7f331abdc7a8287:src/collectors.rs`, and
# runs it against this tree. Prints "HARNESS probes/h1-handover-harness.ps1 trials=<n> divergences=<unordered>".
# Exit 0 = no unordered divergence, 1 = some, 2 = unmeasured.
param([string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }), [string]$Target = (Join-Path $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }) 'target-h1'), [string]$Seed = '11400714819323198485')
$repo = Split-Path -Parent $PSScriptRoot
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { "unmeasured: cargo missing"; exit 2 }
$crate = Join-Path $Scratch 'h1-crate'
New-Item -ItemType Directory -Force (Join-Path $crate 'src') | Out-Null
$toml = "[package]`nname = `"h1harness`"`nversion = `"0.1.0`"`nedition = `"2021`"`n`n[dependencies]`npaceline = { path = `"$($repo.Replace('\','/'))`" }`nserde_json = `"1`"`n`n[workspace]`n"
[IO.File]::WriteAllText((Join-Path $crate 'Cargo.toml'), $toml)
Copy-Item (Join-Path $PSScriptRoot 'h1-handover-harness.rs') (Join-Path $crate 'src\main.rs') -Force
$baseSrc = @(git -C $repo show 'ec69bde2c40d6ab9655085d3f7f331abdc7a8287:src/collectors.rs')
if ($LASTEXITCODE -ne 0 -or $baseSrc.Count -eq 0) { "unmeasured: git show of the base failed"; exit 2 }
$i = [Array]::FindIndex([string[]]$baseSrc, [Predicate[string]] { param($l) $l.StartsWith('pub fn governor2_log_state(') })
if ($i -lt 0) { "unmeasured: base governor2_log_state not found"; exit 2 }
$j = $i; while ($j -lt $baseSrc.Count -and $baseSrc[$j] -ne '}') { $j++ }
$fn = ($baseSrc[$i..$j] -join "`n")
[IO.File]::WriteAllText((Join-Path $crate 'src\base.rs'), "// ec69bde src/collectors.rs, verbatim`n$fn`n")
$env:CARGO_TARGET_DIR = $Target
& cargo build --release --quiet --manifest-path (Join-Path $crate 'Cargo.toml') 2>&1 | ForEach-Object { "$_" } | Where-Object { $_ -match '^error' } | Select-Object -First 5
if ($LASTEXITCODE -ne 0) { "unmeasured: the harness did not build"; exit 2 }
& (Join-Path $Target 'release\h1harness.exe') (Join-Path $Scratch 'h1-prune') $Seed
exit $LASTEXITCODE