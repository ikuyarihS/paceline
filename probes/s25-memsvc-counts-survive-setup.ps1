# Probe: running Set up again (a second install) keeps the helper's purge counts
# (memsvc.json, shown in Plugins > Memory): the old helper counted 37 purges, the new one starts at 37.
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }))
$repo = Split-Path -Parent $PSScriptRoot
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) { "unmeasured: no cargo on PATH"; exit 2 }
$env:CARGO_TARGET_DIR = $Target
$out = & cargo test --release --quiet --manifest-path (Join-Path $repo 'Cargo.toml') --lib -- helper_install::tests::helper_install_keeps_the_purge_counts --exact --nocapture --test-threads 1 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$out | Where-Object { $_ -notmatch '^(running|test result|\s*$|warning|\s+Finished|\s+Compiling)' }
if ($code -eq 0) { "PASS" ; exit 0 }
if ($out -match 'error\[E\d+\]|could not compile') { "unmeasured: build failed"; exit 2 }
"FAIL"; exit 1