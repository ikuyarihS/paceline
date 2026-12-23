# Probe: Paceline auto update, release side (a signed test release built by the script is accepted by the updater; a tampered one is refused).
# scripts/release.ps1 -Test builds a release from the built exes with a scratch
# key (made here by `paceline keygen`, passphrase from PACELINE_KEY_PASS) and its local feed (feed.json, GitHub's format,
# file:// links). Then the real updater (`paceline update check` with PACELINE_UPDATE_FEED, scratch roots):
#   good      the release is downloaded, verified and waits as ready (state\update.json ready, update-status.json
#             "ready"), every exe byte-equal, nothing applied; `paceline update apply` makes it current, N-1 kept
#   tampered  one exe changed after signing: refused ("did not pass its signature check"), nothing kept
#   forged    release.json edited (a hash swapped): refused, nothing kept
#   wrong key an install trusting another key: refused
#   no server a feed that is not there: "Could not reach the update server"
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes; no HKCU write.
param([string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$ErrorActionPreference = 'Stop'
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
foreach ($n in 'paceline.exe', 'paceline-engine.exe', 'paceline-fans.exe', 'paceline-recbox.exe', 'paceline-memsvc.exe') { if (-not (Test-Path "$Bin\$n")) { "unmeasured: no $n at $Bin (cargo build --release)"; exit 2 } }
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { 'unmeasured: no dotnet'; exit 2 }
$repo = Split-Path -Parent $PSScriptRoot
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$S = Join-Path $Scratch "s19-$tag"
$ver = '99.0.0'
function Invoke-Pl([string]$root, [string]$feed, [string[]]$a) {
  $si = New-Object Diagnostics.ProcessStartInfo "$Bin\paceline.exe"; $si.UseShellExecute = $false; $si.CreateNoWindow = $true
  $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
  $si.Arguments = ($a | ForEach-Object { '"' + $_ + '"' }) -join ' '
  $si.EnvironmentVariables['PACELINE_ROOT'] = $root; $si.EnvironmentVariables['PACELINE_UPDATE_FEED'] = $feed
  $p = [Diagnostics.Process]::Start($si); $o = $p.StandardOutput.ReadToEnd() + $p.StandardError.ReadToEnd(); $p.WaitForExit()
  [pscustomobject]@{ Code = $p.ExitCode; Out = $o.Trim() }
}
function New-Root([string]$name, [string]$pub) {
  $r = Join-Path $S $name
  New-Item -ItemType Directory -Force "$r\data", "$r\state" | Out-Null
  "{`"update`":{`"auto`":false,`"public_key`":`"$pub`"},`"view`":{`"enabled`":false}}" | Set-Content -Encoding ascii "$r\data\config.json"
  '{"current":"0.1.0"}' | Set-Content -Encoding ascii "$r\state\update.json"
  $r
}
function Read-Status([string]$root) { try { Get-Content "$root\state\update-status.json" -Raw | ConvertFrom-Json } catch { $null } }
function Read-State([string]$root) { try { Get-Content "$root\state\update.json" -Raw | ConvertFrom-Json } catch { $null } }
function Url([string]$p) { 'file:///' + ($p -replace '\\', '/') }
try {
  New-Item -ItemType Directory -Force $S | Out-Null
  $env:PACELINE_KEY_PASS = "probe passphrase $tag"
  $k = Invoke-Pl $S '' @('keygen', "$S\test.key")
  $pub = (Get-Content "$S\test.key" -Raw | ConvertFrom-Json).public_key
  $k2 = Invoke-Pl $S '' @('keygen', "$S\other.key")
  $other = (Get-Content "$S\other.key" -Raw | ConvertFrom-Json).public_key
  Test-Row ($k.Code -eq 0 -and $pub -match '^[0-9a-f]{64}$' -and $k2.Code -eq 0) 'keygen: a scratch release key, sealed with the passphrase'
  $rel = "$S\rel"
  $log = & powershell -NoProfile -ExecutionPolicy Bypass -File "$repo\scripts\release.ps1" -Version $ver -Test -Key "$S\test.key" -Bin $Bin -Out $rel 2>&1 | Out-String
  $okRel = (Test-Path "$rel\release.json") -and (Test-Path "$rel\feed.json") -and (Test-Path "$rel\PacelineApp.exe")
  if (-not $okRel) { $log }
  Test-Row $okRel 'release.ps1 -Test: release.json signed, 6 exes and a local feed written'
  $m = Get-Content "$rel\release.json" -Raw | ConvertFrom-Json
  Test-Row (@($m.files).Count -eq 6 -and $m.sig.Length -gt 0 -and $m.version -eq $ver) "manifest: $ver, 6 files, signed"
  Test-Row ((Get-Content "$rel\release.json" -Raw) -notmatch [regex]::Escape($env:PACELINE_KEY_PASS)) 'manifest: no passphrase in it'

  # good: accepted, downloaded, waits as ready (not applied); apply makes it current
  $g = New-Root 'good' $pub
  $r = Invoke-Pl $g (Url "$rel\feed.json") @('update', 'check')
  $st = Read-State $g; $ss = Read-Status $g
  "good: exit $($r.Code) [$($r.Out)] status=$($ss.state) ready=$($st.ready)"
  Test-Row ($r.Code -eq 0 -and $ss.state -eq 'ready' -and $ss.version -eq $ver) 'good: the signed release is accepted (status ready)'
  Test-Row ($st.ready -eq $ver -and $st.current -eq '0.1.0') 'good: downloaded and waiting, not applied (current unchanged)'
  $same = $true
  foreach ($f in $m.files) { $a = "$g\app\$ver\$($f.name)"; if (-not (Test-Path $a) -or (Get-FileHash $a).Hash -ne (Get-FileHash "$rel\$($f.name)").Hash) { $same = $false } }
  Test-Row $same 'good: every exe in app\<version>\ byte-equal to the release'
  Test-Row ($ss.notes -match "Paceline $ver") "good: What's new comes from the release notes"
  $a = Invoke-Pl $g '' @('update', 'apply'); $st = Read-State $g
  Test-Row ($a.Code -eq 0 -and $st.current -eq $ver -and $st.previous -eq '0.1.0' -and $st.pending -eq $ver) 'apply: current, on probation, N-1 kept'

  # tampered exe: refused
  $tr = "$S\tampered"; Copy-Item -Recurse $rel $tr
  [IO.File]::AppendAllText("$tr\paceline-engine.exe", 'x')
  (Get-Content "$tr\feed.json" -Raw).Replace((Url $rel), (Url $tr)) | Set-Content -Encoding ascii "$tr\feed.json"
  $m2 = Get-Content "$tr\release.json" -Raw; $m2.Replace((Url $rel), (Url $tr)) | Set-Content -Encoding ascii "$tr\release.json"
  $t = New-Root 'root-tampered' $pub
  $r = Invoke-Pl $t (Url "$tr\feed.json") @('update', 'check'); $ss = Read-Status $t; $st = Read-State $t
  "tampered: exit $($r.Code) [$($r.Out)] status=$($ss.state) error=$($ss.error)"
  Test-Row ($r.Code -ne 0 -and $ss.state -eq 'error' -and $ss.error -match 'signature check' -and -not $st.ready -and -not (Test-Path "$t\app\$ver")) 'tampered exe: refused, nothing kept'

  # forged manifest: a hash swapped, signature no longer matches
  $fg = "$S\forged"; Copy-Item -Recurse $rel $fg
  $j = Get-Content "$fg\release.json" -Raw | ConvertFrom-Json
  $evil = "$fg\paceline-engine.exe"; [IO.File]::AppendAllText($evil, 'y')
  ($j.files | Where-Object name -eq 'paceline-engine.exe').sha256 = (Get-FileHash $evil -Algorithm SHA256).Hash.ToLower()
  foreach ($f in $j.files) { $f.url = $f.url.Replace((Url $rel), (Url $fg)) }
  [IO.File]::WriteAllText("$fg\release.json", ($j | ConvertTo-Json -Depth 5))
  (Get-Content "$fg\feed.json" -Raw).Replace((Url $rel), (Url $fg)) | Set-Content -Encoding ascii "$fg\feed.json"
  $f2 = New-Root 'root-forged' $pub
  $r = Invoke-Pl $f2 (Url "$fg\feed.json") @('update', 'check'); $ss = Read-Status $f2
  "forged: exit $($r.Code) [$($r.Out)] status=$($ss.state)"
  Test-Row ($r.Code -ne 0 -and $ss.state -eq 'error' -and -not (Test-Path "$f2\app\$ver")) 'forged manifest (hash swapped): refused, nothing kept'

  # an install trusting another key
  $w = New-Root 'root-otherkey' $other
  $r = Invoke-Pl $w (Url "$rel\feed.json") @('update', 'check'); $ss = Read-Status $w
  Test-Row ($r.Code -ne 0 -and $ss.state -eq 'error' -and -not (Test-Path "$w\app\$ver")) 'another key: refused'

  # no server
  $n = New-Root 'root-noserver' $pub
  $r = Invoke-Pl $n (Url "$S\nothing\feed.json") @('update', 'check'); $ss = Read-Status $n
  Test-Row ($r.Code -ne 0 -and $ss.error -eq 'Could not reach the update server') 'no server: "Could not reach the update server"'
} catch {
  # a probe that throws half way never passes
  Test-Row $false "probe error: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
} finally {
  $env:PACELINE_KEY_PASS = $null
  Remove-Item $S -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S19 FAIL: $($fail.Count) row(s)"; exit 1 }
'S19 PASS'; exit 0