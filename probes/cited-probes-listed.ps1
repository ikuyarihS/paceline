# Probe: Every probe a tracked doc or Cargo.toml cites by path (probes/<name>)
# exists and is part of the change git will commit (tracked, or staged: `git add`), so the commit
# carries what DECISIONS.md, README.md and Cargo.toml point at.
# Exit 0 = pass, 1 = fail, 2 = unmeasured (not a git work tree).
param([string]$Repo = (Split-Path -Parent $PSScriptRoot))
$fail = New-Object System.Collections.Generic.List[string]
Push-Location $Repo
try {
  git rev-parse --is-inside-work-tree 2>$null | Out-Null
  if ($LASTEXITCODE -ne 0) { "unmeasured: $Repo is not a git work tree"; exit 2 }
  $known = @(git ls-files --cached -- probes)
  $cited = @(Select-String -Path DECISIONS.md, README.md, DESIGN.md, Cargo.toml -Pattern 'probes/[A-Za-z0-9_.-]+\.(ps1|mjs|py)' -AllMatches | ForEach-Object { $_.Matches } | ForEach-Object { $_.Value } | Sort-Object -Unique)
  if (-not $cited.Count) { 'unmeasured: no probe cited'; exit 2 }
  foreach ($c in $cited) {
    $ok = (Test-Path $c) -and ($known -contains $c)
    if ($ok) { "ok   $c (exists, in the index)" } else { "FAIL $c (exists=$(Test-Path $c), in the index=$($known -contains $c))"; $fail.Add($c) }
  }
} finally { Pop-Location }
if ($fail.Count) { "LISTED FAIL: $($fail.Count) cited probe(s) missing from the commit"; exit 1 } else { "LISTED PASS: $($cited.Count) cited probe(s)"; exit 0 }