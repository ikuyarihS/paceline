# Probe: an owner edit from the app and a later rollback of an MCP apply. Real CLI processes on
# scratch roots (never the owner's data), no engine, nothing acts on a process.
#   S2 killed  `paceline rules always <app>` is killed at many points while it brings its edit into the 100 probation
#              backups. An edit the app reports as failed (killed, so no "saved") must never come back with a later
#              rollback: through every `rollback_config` down to the oldest backup the app has no rule. An edit that
#              finished stays through every rollback.
#              Unmeasured (exit 2) when no kill lands inside the edit.
#   S4 mcp     an MCP apply creates tool.exe; the owner edits that rule in the app (priority high); the MCP apply is
#              rolled back: the owner's edit stays (tool.exe at High), as every other owner edit does.
# Exit 0 = pass, 1 = fail, 2 = unmeasured.
param([string]$Bin = '', [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
# the child's stdin writer takes the console input encoding; UTF-8 with a BOM would put one before the JSON line
try { [Console]::InputEncoding = New-Object Text.UTF8Encoding $false } catch {}
if (-not $Bin) { $t = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path (Split-Path $PSScriptRoot -Parent) 'target' }; $Bin = Join-Path $t 'release\paceline.exe' }
if (-not (Test-Path $Bin)) { "unmeasured: no paceline.exe at $Bin (cargo build --release)"; exit 2 }
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$S = Join-Path $Scratch "s16-$id"
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
function Invoke-Pl([string]$root, [string]$argline, [string]$stdin = $null) {
  $si = New-Object Diagnostics.ProcessStartInfo $Bin, $argline; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true; $si.RedirectStandardInput = $true
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root; $si.EnvironmentVariables['PACELINE_INSTANCE'] = "s16-$id"
  $q = [Diagnostics.Process]::Start($si); if ($stdin) { $q.StandardInput.WriteLine($stdin) }; $q.StandardInput.Close()
  $o = $q.StandardOutput.ReadToEnd(); $e = $q.StandardError.ReadToEnd(); $null = $q.WaitForExit(60000)
  [pscustomobject]@{ Code = $q.ExitCode; Out = $o; Err = $e }
}
function Invoke-Mcp([string]$root, [string]$tool, $arguments) {
  $msg = @{ jsonrpc = '2.0'; id = 1; method = 'tools/call'; params = @{ name = $tool; arguments = $arguments } } | ConvertTo-Json -Depth 30 -Compress
  $r = Invoke-Pl $root 'mcp' $msg
  $line = @($r.Out -split "`n" | Where-Object { $_.Trim().StartsWith('{') })
  if (-not $line.Count) { return [pscustomobject]@{ isError = $true; content = @(@{ text = "no reply: exit $($r.Code) out [$($r.Out.Trim())] err [$($r.Err.Trim())]" }) } }
  $j = $line[0] | ConvertFrom-Json
  if ($j.error) { return [pscustomobject]@{ isError = $true; content = @(@{ text = "json-rpc error: $($j.error.message)" }) } }
  $j.result
}
function Read-Rules([string]$root) { @((Get-Content "$root\data\config.json" -Raw | ConvertFrom-Json).rules) }
function Find-Rule([string]$root, [string]$name) { @(Read-Rules $root | Where-Object { $_.name -eq $name }) }
try {
  # ---------- S2: a big config and 100 probation backups, so bringing an edit into them takes a while ----------
  $P = "$S\prep"; New-Item -ItemType Directory -Force "$P\data\store", "$P\data\config-backups" | Out-Null
  $rules = 0..1499 | ForEach-Object { @{ name = "llm$_.exe"; priority = 'below_normal'; note = "set by the assistant, rule $_ of a long list" } }
  $cfg = @{ rules = $rules } | ConvertTo-Json -Depth 5
  [IO.File]::WriteAllText("$P\data\config.json", $cfg)
  1..100 | ForEach-Object { [IO.File]::WriteAllText(("$P\data\config-backups\config-{0:D6}.json" -f $_), $cfg) }
  $landed = 0; $done = 0; $back = 0; $kept = 0
  foreach ($ms in @(60, 100, 160, 250, 400, 650, 1000, 60000)) {
    $R = "$S\k$ms"; Copy-Item $P $R -Recurse
    # no redirect: its diff of a 1500-rule config would fill a pipe nobody reads and stall it
    $si = New-Object Diagnostics.ProcessStartInfo $Bin, 'rules always killme.exe'; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
    $si.EnvironmentVariables['PACELINE_ROOT'] = $R; $si.EnvironmentVariables['PACELINE_INSTANCE'] = "s16-$id"
    $q = [Diagnostics.Process]::Start($si); $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.ElapsedMilliseconds -lt $ms -and -not $q.HasExited) { Start-Sleep -Milliseconds 2 }
    $killed = $false; if (-not $q.HasExited) { try { $q.Kill(); $killed = $true } catch {} }; $null = $q.WaitForExit(20000)
    $saved = -not $killed -and $q.ExitCode -eq 0
    $inBackups = @(Get-ChildItem "$R\data\config-backups" -File | Where-Object { (Get-Content $_.FullName -Raw).Contains('"killme.exe"') }).Count
    $inConfig = @(Find-Rule $R 'killme.exe').Count -gt 0
    if ($killed -and ($inBackups -gt 0 -or $inConfig)) { $landed++ }
    # roll back every probation backup, newest first; count the rollbacks after which the app has a rule
    $seen = 0; $steps = 0
    while ($true) { $rb = Invoke-Mcp $R 'rollback_config' @{}; if (-not $rb -or $rb.isError) { break }; $steps++; if (@(Find-Rule $R 'killme.exe').Count -gt 0) { $seen++ } }
    # killed after its config.json write: the app shows the edit, so every rollback must keep it too
    if ($saved -or $inConfig) { $done++; if ($seen -eq $steps) { $kept++ } }
    elseif (-not $inConfig) { if ($seen -gt 0) { $back++ } }
    if ($rb.isError) { "  last rollback: $($rb.content[0].text)" }
    "  kill at ${ms}ms: killed=$killed saved=$saved in_config=$inConfig files_with_edit=$inBackups rollbacks=$steps with_the_edit=$seen"
    Remove-Item $R -Recurse -Force
  }
  if ($landed -eq 0) { "unmeasured: no kill landed inside the edit"; exit 2 }
  Test-Row ($back -eq 0) "S2 killed: an edit reported as failed never comes back with a rollback ($back came back; $landed kills landed inside the edit)"
  Test-Row ($kept -eq $done) "S2 killed: an edit that finished (or reached config.json) stays after the rollback ($kept of $done)"
  # ---------- S4: the owner edits a rule an MCP apply created, then the MCP apply is rolled back ----------
  $R = "$S\s4"; New-Item -ItemType Directory -Force "$R\data\store" | Out-Null
  $a = Invoke-Mcp $R 'apply_config' @{ config = @{ rules = @(@{ name = 'tool.exe'; priority = 'below_normal' }) }; dry_run = $false }
  if (-not (Test-Path "$R\data\config.json")) { "unmeasured: the MCP apply wrote no config ($($a | ConvertTo-Json -Depth 5 -Compress))"; exit 2 }
  $e = Invoke-Pl $R 'rules edit tool.exe --priority high'
  $mid = @(Find-Rule $R 'tool.exe')
  $rb = Invoke-Mcp $R 'rollback_config' @{}
  $end = @(Find-Rule $R 'tool.exe')
  "  mcp apply: $(-not $a.isError); owner edit exit $($e.Code): $(($e.Out + $e.Err).Trim() -replace "`r?`n", ' / '); rollback: $($rb.content[0].text -replace "`r?`n", ' / ')"
  Test-Row ($e.Code -eq 0 -and $mid.Count -eq 1 -and $mid[0].priority -eq 'high') "S4 mcp: the owner's edit of the MCP's rule is saved (priority $($mid.priority))"
  Test-Row ($end.Count -eq 1 -and $end[0].priority -eq 'high') "S4 mcp: after the MCP rollback the owner's edit stays (tool.exe $(if ($end.Count) { $end[0].priority } else { 'gone' }))"
} catch {
  "unmeasured: $_ $($_.InvocationInfo.PositionMessage)"; exit 2
} finally {
  Remove-Item $S -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S16 FAIL: $($fail.Count) row(s)"; exit 1 } else { 'S16 PASS'; exit 0 }