# Probe: samples keep flowing during a game, at a lighter rate; the chart shows the game session and the RAM in use.
# Runs the store's flush rule (samples reach the disk
# every 120 s while a game runs, every 60 s otherwise; before: none for the whole game) and the RAM reading the
# Overview shows (used / total, standby, free; the chart's share in use). Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }), [string]$Scratch = '')
$repo = Split-Path -Parent $PSScriptRoot
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { "unmeasured: cargo missing"; exit 2 }
$env:CARGO_TARGET_DIR = $Target
$fail = 0
foreach ($t in 'storage::tests::batched_flush_lighter_while_gaming_and_ram_cap', 'memory::tests::ram_reading_for_the_overview') {
  $out = & cargo test --release --quiet --manifest-path (Join-Path $repo 'Cargo.toml') --lib -- $t --exact --test-threads 1 2>&1 | ForEach-Object { "$_" }
  if ($out -match 'error\[E\d+\]|could not compile') { "unmeasured: build failed"; exit 2 }
  $ok = $LASTEXITCODE -eq 0 -and ($out -match '1 passed')
  "$t : $(if ($ok) { 'ok' } else { 'FAILED' })"
  if (-not $ok) { $fail++ }
}
if ($fail) { "FAIL"; exit 1 } else { "PASS"; exit 0 }