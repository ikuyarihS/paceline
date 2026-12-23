# Paceline release (the maintainer runs it). Builds every exe (engine, CLI, plugins, and the app as one PacelineApp.exe),
# signs the update manifest release.json with the release key (you type its passphrase; the key file never goes in the
# repo), makes the zip a new user downloads, writes the release notes and a local feed (feed.json, the GitHub release list
# format with file:// links) to try the release before publishing. The signed tag goes on the public commit that
# scripts/publish-public.sh made, never on this branch: it holds the shipped files only. -Publish then pushes that tag and
# creates the GitHub release with gh.
#   scripts\release.ps1 -Version 0.2.0 [-Channel beta] [-Notes notes.md] [-Publish]
#   scripts\release.ps1 -Version 99.0.0 -Test -Key <test key> [-Bin <built exes>] -Out <dir>   (probes/s19: any key, no tests, tag or publish)
param(
  [Parameter(Mandatory = $true)][string]$Version,
  [ValidateSet('stable', 'beta')][string]$Channel = 'stable',
  [string]$Key = '',
  [string]$Repo = 'ikuyarihS/paceline',
  [string]$Out = '',
  [string]$Notes = '',
  [string]$Bin = '',
  [switch]$Test,
  [switch]$Publish
)
$ErrorActionPreference = 'Stop'
# the default key: next to the repo folder. Not in param(): Windows PowerShell 5.1 has no $PSScriptRoot there with -File
if (-not $Key) { $Key = if ($env:PACELINE_RELEASE_KEY) { $env:PACELINE_RELEASE_KEY } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'paceline-release.key' } }
# the release key's public half: every copy built here trusts it, and no other key signs a release
$releasePub = '258789664b1874bc5e3022ff75400b690d4038aa2dcd4500ee38fb35dd397bf5'
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot
if ($Publish -and $Test) { throw '-Test never publishes' }
if ($Bin -and -not $Test) { throw '-Bin is for -Test: a release is built here, with the release key in it' }
# the key first, before anything is built (paceline keygen <file> makes one)
if (-not (Test-Path $Key)) { throw "no release key at $Key" }
$pub = [string](Get-Content $Key -Raw | ConvertFrom-Json).public_key
if ($pub -notmatch '^[0-9a-f]{64}$') { throw "${Key} has no public key" }
if (-not $Test -and $pub -ne $releasePub) { throw "$Key is not the release key: its public half is $pub, not $releasePub. Nothing was built." }
$env:PACELINE_RELEASE_PUBKEY = $pub

# scripts/publish-public.sh owns the public tree, its guard and the tag
$sh = (Get-Command sh -ErrorAction SilentlyContinue).Source
if (-not $sh) { $sh = Join-Path (Split-Path -Parent (Split-Path -Parent (Split-Path -Parent (git --exec-path)))) 'bin\sh.exe' }
function Invoke-Public([string[]]$a) {
  & $sh scripts/publish-public.sh @a
  if ($LASTEXITCODE -ne 0) { throw "publish-public.sh $a refused: nothing was tagged or pushed" }
}
# cargo: the one on PATH, else a <drive>:\Tools\rust folder (cargo and rustup in it)
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
  $rust = Get-PSDrive -PSProvider FileSystem | ForEach-Object { Join-Path $_.Root 'Tools\rust' } | Where-Object { Test-Path (Join-Path $_ 'cargo\bin\cargo.exe') } | Select-Object -First 1
  if ($rust) {
    $env:RUSTUP_HOME = Join-Path $rust 'rustup'
    $env:CARGO_HOME = Join-Path $rust 'cargo'
    $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
  }
}
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
# the default output: next to the build output
if (-not $Out) { $Out = Join-Path $target "paceline-release\$Version" }
if (-not $Test) {
  $cargoVersion = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
  if ($cargoVersion -ne $Version) { throw "Cargo.toml version $cargoVersion is not $Version" }
  if (git status --porcelain --untracked-files=no) { throw 'uncommitted changes: the exes would not be what the tag holds' }
  Invoke-Public '--release-check'
  if ($Notes) { Invoke-Public '--check-text', ((Resolve-Path $Notes).Path -replace '\\', '/') }
}

# folders of this PC that a build would write into the exes (panic messages, debug paths): remapped in the Rust exes
# (PathMap in ui/PacelineApp.csproj for the app), and looked for in every built exe
$folders = [ordered]@{
  user   = $env:USERPROFILE
  rustup = $(if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' })
  cargo  = $(if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' })
  target = $target
  src    = $repoRoot
}
function Find-PcText([string]$exe) {
  $raw = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
  $flat = $raw.Replace("`0", '')   # UTF-16 text
  foreach ($w in @($folders.Values) + $env:USERNAME + $env:COMPUTERNAME) {
    foreach ($s in $w, $w.Replace('\', '/'), $w.Replace('/', '\')) {
      if ($raw.IndexOf($s, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or $flat.IndexOf($s, [StringComparison]::OrdinalIgnoreCase) -ge 0) { $w; break }
    }
  }
}

# build: the Rust exes (trusting $pub) and the app as one file
if ($Bin) { $t = (Resolve-Path $Bin).Path }
else {
  $env:CARGO_ENCODED_RUSTFLAGS = ($folders.GetEnumerator() | ForEach-Object { "--remap-path-prefix=$($_.Value)=/$($_.Key)" }) -join [char]0x1f
  if (-not $Test) { cargo test; if ($LASTEXITCODE -ne 0) { throw 'tests failed' } }
  cargo build --release
  if ($LASTEXITCODE -ne 0) { throw 'build failed' }
  $t = $target + '\release'
}
if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$hub = Join-Path $Out 'hub-build'
dotnet publish ui -c Release -r win-x64 --self-contained false -p:PublishSingleFile=true -p:Version=$Version -o $hub | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'app build failed' }
$names = 'paceline.exe', 'paceline-engine.exe', 'paceline-fans.exe', 'paceline-recbox.exe', 'paceline-memsvc.exe'
foreach ($n in $names) { Copy-Item (Join-Path $t $n) $Out }
Copy-Item (Join-Path $hub 'PacelineApp.exe') $Out
Remove-Item -Recurse -Force $hub
$files = @($names + 'PacelineApp.exe' | ForEach-Object { Join-Path $Out $_ })
if (-not $Bin) {
  $found = @($files | ForEach-Object { $f = $_; Find-PcText $f | ForEach-Object { "$(Split-Path -Leaf $f): $_" } })
  if ($found.Count) { throw "a folder or name of this PC is in the built exes: $($found -join '; ')" }
}
# what a new user downloads and unzips (README, Install); an update takes the single exes, checked against release.json
$zip = Join-Path $Out "Paceline-$Version.zip"
Compress-Archive -Path $files -DestinationPath $zip

# notes: the GitHub release text, shown in the app as What's new
$notesFile = Join-Path $Out 'notes.md'
if ($Notes) { Copy-Item $Notes $notesFile } else { "Paceline $Version" | Set-Content -Encoding ascii $notesFile }

# the signed manifest: published releases point at GitHub, a test release at its own folder
$base = if ($Test) { 'file:///' + ($Out -replace '\\', '/') } else { "https://github.com/$Repo/releases/download/v$Version" }
$typed = $false
if (-not $env:PACELINE_KEY_PASS) {
  $sec = Read-Host -AsSecureString 'Release key passphrase'
  $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)
  $env:PACELINE_KEY_PASS = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
  $typed = $true
}
try {
  & (Join-Path $t 'paceline.exe') sign-release $Key $Version $Channel $base $Out @files
  if ($LASTEXITCODE -ne 0) { throw 'signing failed (wrong passphrase?)' }
} finally {
  if ($typed) { $env:PACELINE_KEY_PASS = $null; [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr) }
}

# a local feed in GitHub's format, to try the release: $env:PACELINE_UPDATE_FEED = 'file:///<Out>/feed.json'
$assets = @(@('release.json') + $names + 'PacelineApp.exe' | ForEach-Object {
  $p = Join-Path $Out $_
  @{ name = $_; size = (Get-Item $p).Length; browser_download_url = 'file:///' + ($p -replace '\\', '/') }
})
$feed = @(@{ tag_name = "v$Version"; prerelease = ($Channel -eq 'beta'); draft = $false; body = [IO.File]::ReadAllText($notesFile); assets = $assets })
[IO.File]::WriteAllText((Join-Path $Out 'feed.json'), (ConvertTo-Json -InputObject $feed -Depth 5), (New-Object Text.UTF8Encoding $false))
Write-Host "release $Version ($Channel) in $Out"
if ($Test) { return }

Invoke-Public '--tag', "v$Version"
$up = @($zip, (Join-Path $Out 'release.json')) + $files
$pre = if ($Channel -eq 'beta') { @('--prerelease') } else { @() }
if ($Publish) {
  Invoke-Public '--push-tag', "v$Version"
  gh release create "v$Version" @up --repo $Repo --verify-tag --title "Paceline $Version" --notes-file $notesFile @pre
  if ($LASTEXITCODE -ne 0) { throw 'gh release create failed' }
  Write-Host "published v$Version to ${Repo}: installs on the $Channel channel take it at their next check"
} else {
  Write-Host 'Not published. To publish, run this script again with -Publish, or:'
  Write-Host "  sh scripts/publish-public.sh --push-tag v$Version"
  Write-Host "  gh release create v$Version $($up -join ' ') --repo $Repo --verify-tag --title `"Paceline $Version`" --notes-file $notesFile $($pre -join ' ')"
}
