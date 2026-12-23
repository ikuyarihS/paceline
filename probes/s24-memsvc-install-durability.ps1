# Probe: the memory helper's install and uninstall steps (src/helper_install.rs, the
# code src/bin/memsvc.rs runs) against a service manager that dies after each step (a killed installer)
# or refuses the service change (marked for deletion) or the delete: after every case the service has
# no exe or points at one that is there.
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }))
$repo = Split-Path -Parent $PSScriptRoot
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) { "unmeasured: no cargo on PATH"; exit 2 }
$env:CARGO_TARGET_DIR = $Target
$out = & cargo test --release --quiet --manifest-path (Join-Path $repo 'Cargo.toml') --lib -- helper_install::tests::helper_install_the_service_always_points_at_an_exe_that_is_there --exact --nocapture --test-threads 1 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$out | Where-Object { $_ -notmatch '^(running|test result|\s*$|warning|\s+Finished|\s+Compiling)' }
if ($code -eq 0) { "PASS" ; exit 0 }
if ($out -match 'error\[E\d+\]|could not compile') { "unmeasured: build failed"; exit 2 }
"FAIL"; exit 1