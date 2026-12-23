# Probe: an older install's job patterns are not lost by an edit made while governor2 is not found. The hold's patterns
# were built in once; the first start or config write after that update writes this PC's own (governor2.ps1's $root line)
# into config.json (src/engine.rs keep_job_roots). The real paceline.exe edits scratch configs; PACELINE_GOV2_LOG points at
# a scratch folder, so this PC's governor2 is never read. No engine is started, no process is touched.
#   lost    an older install (state.json without job_roots_settled), no governor2: an edit leaves hold.job_roots unnamed;
#           governor2 back: the next edit writes its patterns, and into the backups a rollback restores
#   none    the same install with "job_roots": [] (its owner wants none): it stays [] through both edits
#   fresh   a new install (no state.json): never gets patterns
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
if (-not (Test-Path "$Bin\paceline.exe")) { "unmeasured: no paceline.exe at $Bin (cargo build --release)"; exit 2 }
$S = Join-Path $Scratch ('s37-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$fail = 0
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $script:fail++ } }
function Edit([string]$root, [string]$gov, [string]$exe) {
  $si = New-Object Diagnostics.ProcessStartInfo "$Bin\paceline.exe", "rules never $exe"
  $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root; $si.EnvironmentVariables['PACELINE_GOV2_LOG'] = "$gov\governor.log"
  $p = [Diagnostics.Process]::Start($si); $o = $p.StandardOutput.ReadToEnd() + $p.StandardError.ReadToEnd(); $p.WaitForExit()
  if ($p.ExitCode -ne 0) { throw "edit of $root failed: $o" }
}
# hold.job_roots as config.json has it: 'unnamed', '[]' or the patterns
function Read-Roots([string]$file) {
  $h = (Get-Content $file -Raw | ConvertFrom-Json).hold
  if (-not $h -or $h.PSObject.Properties.Name -notcontains 'job_roots') { return 'unnamed' }
  if (@($h.job_roots).Count) { @($h.job_roots) -join ' ; ' } else { '[]' }
}
try {
  $want = 'build[0-9]*\.sh|D:[\/]Apps[\/]run2'
  $old = '{"first_seen":5}'
  foreach ($c in @(
      @{ Name = 'lost'; State = $old; Cfg = '{"hold":{"enabled":false}}'; First = 'unnamed'; Then = $want },
      @{ Name = 'none'; State = $old; Cfg = '{"hold":{"enabled":false,"job_roots":[]}}'; First = '[]'; Then = '[]' },
      @{ Name = 'fresh'; State = $null; Cfg = '{"hold":{"enabled":false}}'; First = 'unnamed'; Then = 'unnamed' })) {
    $r = "$S\$($c.Name)"; $g = "$S\$($c.Name)-gov"; $bk = "$r\data\config-backups"
    New-Item -ItemType Directory -Force "$r\data", $g, $bk | Out-Null
    [IO.File]::WriteAllText("$r\data\config.json", $c.Cfg)
    [IO.File]::WriteAllText("$bk\config-000001.json", $c.Cfg)   # what an MCP apply left: a rollback restores it
    if ($c.State) { [IO.File]::WriteAllText("$r\data\state.json", $c.State) }
    Edit $r $g 'one.exe'
    $got = Read-Roots "$r\data\config.json"
    Test-Row ($got -eq $c.First) "$($c.Name): an edit with no governor2 leaves the patterns: $got"
    New-Item -ItemType Directory -Force "$g\tools" | Out-Null
    [IO.File]::WriteAllText("$g\tools\governor2.ps1", "`$root = '$want'`r`n")
    Edit $r $g 'two.exe'
    $got = Read-Roots "$r\data\config.json"; $b = Read-Roots "$bk\config-000001.json"
    Test-Row ($got -eq $c.Then) "$($c.Name): governor2 is back, the next edit: $got"
    Test-Row ($b -eq $c.Then) "$($c.Name): the config a rollback restores: $b"
  }
} catch { Test-Row $false "probe error: $($_.Exception.Message)" } finally { Remove-Item $S -Recurse -Force -ErrorAction SilentlyContinue }
if ($fail) { "S37 FAIL: $fail row(s)"; exit 1 }
'S37 PASS'; exit 0