# Cited files exist: every file path a document cites in backticks (a name ending in .ps1, .py, .mjs,
# .json, .jsonl, .md, .rs or .cs) must resolve, relative to one of -Base, so a reader can re-run or
# open what it names. Prints "CITED <doc> paths=<n> missing=<m>" and one line per missing path.
# Exit 0 = every cited path exists, 1 = some missing, 2 = unmeasured (the document is missing).
# -Ssh <host>: an absolute path missing here is looked up on that host (read only: Test-Path over ssh).
param([Parameter(Mandatory = $true)][string]$Doc, [string[]]$Base = @(), [string]$Ssh = '')
if (-not (Test-Path -LiteralPath $Doc)) { "unmeasured: $Doc missing"; exit 2 }
$bases = @((Split-Path -Parent (Resolve-Path -LiteralPath $Doc))) + $Base
$text = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Doc))
# fenced blocks are code the reader runs, not citations
$text = [regex]::Replace($text, '(?s)```.*?```', '')
$paths = [regex]::Matches($text, '`([^`\s]+\.(ps1|py|mjs|json|jsonl|md|rs|cs))`') | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
# a bare file name with no folder is a name, not a path (e.g. `config.json` as a concept)
$paths = @($paths | Where-Object { $_ -match '[\\/]' })
$missing = @()
foreach ($p in $paths) {
    if ([IO.Path]::IsPathRooted($p)) {
        $ok = Test-Path -LiteralPath $p
        if (-not $ok -and $Ssh) {
            $q = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes("Test-Path -LiteralPath '$($p.Replace("'", "''"))'"))
            $ok = ((& ssh -o ConnectTimeout=10 $Ssh powershell -NoProfile -EncodedCommand $q 2>$null) -join '').Trim() -eq 'True'
            if ($ok) { "on ${Ssh}: $p" }
        }
    }
    else { $ok = $false; foreach ($b in $bases) { if (Test-Path -LiteralPath (Join-Path $b $p)) { $ok = $true; break } } }
    if (-not $ok) { $missing += $p }
}
"CITED $(Split-Path -Leaf $Doc) paths=$($paths.Count) missing=$($missing.Count)"
$missing | ForEach-Object { "missing: $_" }
if ($missing.Count) { exit 1 } else { exit 0 }