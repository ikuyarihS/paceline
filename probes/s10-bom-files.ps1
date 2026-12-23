# Probe: A UTF-8 BOM at the start of a file a person or another program writes must not make Paceline
# drop its content. Real binaries, scratch root (PACELINE_ROOT), scratch Run key (PACELINE_RUN_KEY):
#   choice   data\app.json with a BOM and another key ({"startWithWindows": true, "keep": "me"}, as Notepad or
#            PowerShell 5.1 Set-Content -Encoding utf8 writes it): `paceline startup off` keeps "keep"
#   config   data\config.json with a BOM (a hand edit in Notepad): `paceline validate` accepts it
# Each file is read back by node's JSON.parse (independent of Paceline's reader).
# Exit 0 = pass, 1 = fail, 2 = unmeasured. Starts only its own processes.
param([string]$Bin = $(if ($env:PACELINE_BIN) { $env:PACELINE_BIN } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-target\release' }), [string]$Scratch = $(if ($env:PACELINE_PROBE_DIR) { $env:PACELINE_PROBE_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'paceline-probes' }))
$fail = New-Object System.Collections.Generic.List[string]
function Test-Row([bool]$ok, [string]$what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $fail.Add($what) } }
if (-not (Test-Path "$Bin\paceline.exe")) { "unmeasured: no paceline.exe at $Bin"; exit 2 }
$node = (Get-Command node -ErrorAction SilentlyContinue).Source
if (-not $node) { "unmeasured: no node.exe"; exit 2 }
$tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = Join-Path $Scratch "s10-$tag"
$keyRel = "Software\PacelineProbeS10-$tag\Run"
$env:PACELINE_RUN_KEY = "HKCU\$keyRel"
$env:PACELINE_ROOT = $root
$bom = New-Object Text.UTF8Encoding($true)
try {
  New-Item -ItemType Directory -Force "$root\data" | Out-Null
  New-Item -Force "HKCU:\$keyRel" | Out-Null
  Copy-Item "$Bin\paceline.exe" $root
  [IO.File]::WriteAllText("$root\data\app.json", '{"startWithWindows": true, "keep": "me"}', $bom)
  $out = (cmd /c "`"$root\paceline.exe`" startup off 2>&1" | Out-String).Trim()
  $read = & $node -e "const d=JSON.parse(require('fs').readFileSync(process.argv[1],'utf8').replace(/^\uFEFF/,'')); console.log(JSON.stringify(d))" "$root\data\app.json" 2>&1
  "choice: startup off -> [$out] app.json now $read"
  Test-Row ($read -match '"keep":"me"') "choice: the other key of a BOM app.json is kept"
  Test-Row ($read -match '"startWithWindows":false') "choice: the off choice is stored"
  [IO.File]::WriteAllText("$root\data\config.json", '{"view":{"port":47613},"update":{"auto":false}}', $bom)
  $v = (cmd /c "`"$root\paceline.exe`" validate `"$root\data\config.json`" 2>&1" | Out-String).Trim()
  $code = $LASTEXITCODE
  "config: validate (BOM) -> exit $code [$v]"
  Test-Row ($code -eq 0) "config: a BOM config.json (a Notepad hand edit) is valid"
} finally {
  Remove-Item "HKCU:\Software\PacelineProbeS10-$tag" -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($fail.Count) { "S10 FAIL: $($fail.Count) row(s)"; exit 1 }
'S10 PASS'; exit 0