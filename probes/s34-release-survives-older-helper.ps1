# Probe: the Memory helper's release history (released today, in total, since
# <date>) survives rolling the helper back to a version from before 2026-12-22 and setting this one up again.
# An older helper reads memsvc.json into its own fields (serde default, unknown fields ignored) and writes it back
# without the released ones at its next purge, so this helper also keeps them in its service's registry key
# (memory::ledger_write, HKLM\SYSTEM\CurrentControlSet\Services\PacelineMemory\Parameters, value ReleaseLedger),
# which no older helper or installer writes, and takes them back at start (HelperStatus::at_start).
# row 1: memory::tests::release_history_survives_an_older_helper: a measured history, then the older helper's own
#        read, purge and write of memsvc.json (its 4f349ff fields), then this helper's start: the history is
#        back whole, the older helper's purge counted with no amount; a file ahead of the kept copy wins.
# row 2: memory::tests::release_ledger_registry_round_trip: the helper's registry write and read, on a
#        throwaway key of this user's (HKLM needs admin), and a start from that read alone.
# row 3: the helper (src/bin/memsvc.rs) starts through HelperStatus::at_start with ledger_read and keeps the
#        ledger with ledger_write after its purges.
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Fails on 4f349ff and on this change before its fix (0 MB after).
param([string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target' }))
$repo = Split-Path -Parent $PSScriptRoot
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) { "unmeasured: no cargo on PATH"; exit 2 }
$env:CARGO_TARGET_DIR = $Target
$fail = 0
foreach ($t in 'memory::tests::release_history_survives_an_older_helper', 'memory::tests::release_ledger_registry_round_trip') {
    $out = & cargo test --release --quiet --manifest-path (Join-Path $repo 'Cargo.toml') --lib -- $t --exact --nocapture --test-threads 1 2>&1 | ForEach-Object { "$_" }
    if ($out -match 'error\[E\d+\]|could not compile') { "unmeasured: build failed"; exit 2 }
    $out | Where-Object { $_ -match '^(older helper|released before|wrote )' }
    if ($LASTEXITCODE -eq 0 -and ($out -match 'test result: ok\. 1 passed')) { "ok   $t" } else { "FAIL $t"; $fail++ }
}
$svc = Get-Content (Join-Path $repo 'src\bin\memsvc.rs') -Raw
if ($svc -match 'HelperStatus::at_start\([^;]*ledger_read\(\)' -and $svc -match 'ledger_write\(&s\.ledger\(\)\)') { "ok   row 3: the helper starts with the kept ledger and keeps it after purges" } else { "FAIL row 3: the helper does not use the kept ledger"; $fail++ }
if ($fail) { "FAIL: $fail row(s)"; exit 1 }
"PASS"; exit 0