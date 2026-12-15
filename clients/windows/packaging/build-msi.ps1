<#
.SYNOPSIS
  Build the Freefall MSI for Windows x64: the client, the bundled brain and
  the `freefall` command.

.DESCRIPTION
  1. cargo build --locked --release of freefall-windows.
  2. A standalone CPython (python-build-standalone "install_only" archive for
     x86_64-pc-windows-msvc), pinned and checked against its SHA-256.
  3. The brain installed into it from this checkout with its exactly pinned
     dependencies and the voice extra, wheels only.
  4. WiX Toolset 5 (pinned) builds out\Freefall-<version>-x64.msi.

  Installed layout (Program Files\Freefall):
    bin\freefall.cmd, bin\freefall-brain.cmd, bin\freefall-windows.exe  (on PATH)
    brain\python\ (the brain), brain\launch.py, freefall.ico, LICENSE.txt
  plus a Start Menu entry that runs `freefall` in a terminal.

  It builds a file. It does not sign, upload or publish anything.

.EXAMPLE
  pwsh clients/windows/packaging/build-msi.ps1
#>
param(
  # python-build-standalone 20261124, CPython 3.12.16; the SHA-256 matches the
  # release's SHA256SUMS. Same release as the Linux AppImage and Arch package.
  [string] $PythonUrl = "https://github.com/astral-sh/python-build-standalone/releases/download/20261124/cpython-3.12.16%2B20261124-x86_64-pc-windows-msvc-install_only.tar.gz",
  [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $PythonSha256 = "8152ff5b6c6c044ddbbaa3531dda59cb9ce5bd6cb670d4c9ac2e3ab91afa8778",
  # MSI versions are major.minor.build; the build number is the commit count,
  # so each build upgrades the one before. Needs full history (fetch-depth 0).
  [string] $Version = "",
  [string] $WixVersion = "5.0.2"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Here = $PSScriptRoot
$Root = (Resolve-Path (Join-Path $Here "..\..\..")).Path
$Out = Join-Path $Here "out"
$Stage = Join-Path $Out "stage"

if (-not $Version) {
  $Count = (git -C $Root rev-list --count HEAD)
  if ($LASTEXITCODE -ne 0 -or -not $Count) { throw "cannot count commits for the version; pass -Version" }
  $Version = "0.1.$($Count.Trim())"
}
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Version $Version is not major.minor.build" }

if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "bin"), (Join-Path $Stage "brain") | Out-Null

Write-Host "1/4 client (release)"
# No build-machine paths in the binary: panic locations name the checkout
# and the cargo registry (which holds the user name); map both to neutral names.
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
$env:RUSTFLAGS = "--remap-path-prefix=$Root=freefall --remap-path-prefix=$CargoHome=cargo"
cargo build --locked --release --manifest-path (Join-Path $Root "clients\Cargo.toml") -p freefall-windows --bin freefall-windows
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
Remove-Item Env:RUSTFLAGS
Copy-Item (Join-Path $Root "clients\target\release\freefall-windows.exe") (Join-Path $Stage "bin")

Write-Host "2/4 standalone Python, checked"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Archive = Join-Path $Out "python.tar.gz"
Invoke-WebRequest -Uri $PythonUrl -OutFile $Archive -UseBasicParsing
$Actual = (Get-FileHash -Algorithm SHA256 $Archive).Hash
if ($Actual -ne $PythonSha256.ToUpperInvariant()) { throw "Python archive SHA-256 is $Actual, expected $PythonSha256" }
tar -xzf $Archive -C (Join-Path $Stage "brain")
if ($LASTEXITCODE -ne 0) { throw "cannot extract the Python archive" }
$Python = Join-Path $Stage "brain\python\python.exe"
if (-not (Test-Path $Python)) { throw "the archive has no python\python.exe (use an install_only build)" }

Write-Host "3/4 brain, voice extra and pinned dependencies (wheels only)"
$PyDir = Join-Path $Stage "brain\python"
# -B: no byte-code written while installing (it would name the stage); compiled once below.
& $Python -I -B -m pip install --disable-pip-version-check --no-cache-dir --no-compile --no-warn-script-location `
  --only-binary=:all: --no-binary freefall "$Root[voice]"
if ($LASTEXITCODE -ne 0) { throw "pip install of the brain failed" }
# Strip this machine's paths, as the macOS DMG build does:
# - direct_url.json records the checkout this was installed from (file:///...);
# - console-script launchers in Scripts\ embed the build-time python.exe path
#   (the brain runs as `python.exe -m freefall.cli`, pip as `python -m pip`);
# - byte-code is compiled once here with the stage folder stripped (-s) and a
#   neutral prefix (-p), and unchecked-hash so it stays valid wherever it lands.
#   Test suites are skipped: some hold invalid syntax on purpose.
Get-ChildItem -Path (Join-Path $PyDir "Lib\site-packages") -Recurse -Filter "direct_url.json" | Remove-Item -Force
$Scripts = Join-Path $PyDir "Scripts"
if (Test-Path $Scripts) { Remove-Item -Recurse -Force $Scripts }
Get-ChildItem -Path $PyDir -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force
& $Python -I -B -m compileall -q -j 0 --invalidation-mode unchecked-hash -s $PyDir -p "brain\python" `
  -x '[\\/](test|tests|idle_test)[\\/]' (Join-Path $PyDir "Lib")
if ($LASTEXITCODE -ne 0) { throw "compileall failed" }
& $Python -I -B -c "import freefall, sounddevice, sys; print('brain', freefall.__name__, sys.version)"
if ($LASTEXITCODE -ne 0) { throw "the bundled brain or its voice extra does not import" }

Copy-Item (Join-Path $Here "launch.py") (Join-Path $Stage "brain")
Copy-Item (Join-Path $Here "freefall.cmd"), (Join-Path $Here "freefall-brain.cmd") (Join-Path $Stage "bin")
Copy-Item (Join-Path $Here "freefall.ico") $Stage
Copy-Item (Join-Path $Root "LICENSE") (Join-Path $Stage "LICENSE.txt")

# Nothing in the package may name the checkout, the stage folder or the cargo
# home (the build user's profile): fail the build if any file does.
$Needles = @($Root, $Stage, $CargoHome) | ForEach-Object { $_; $_.Replace('\', '/') } | Select-Object -Unique
$SitePackages = Join-Path $PyDir "Lib\site-packages"
# Third-party wheels can carry their own maintainers' build paths (Rust
# extensions built on GitHub's Windows runners name C:\Users\runneradmin\.cargo,
# which is also this runner's cargo home). A file byte-for-byte as its wheel
# recorded it (RECORD sha256) is upstream's, not ours: report it, allow it.
# Freefall's own files are never exempt.
$Upstream = @{}
Get-ChildItem -Path $SitePackages -Directory -Filter "*.dist-info" | Where-Object { $_.Name -notlike "freefall-*" } | ForEach-Object {
  foreach ($Line in Get-Content (Join-Path $_.FullName "RECORD")) {
    $Parts = $Line.Split(',')
    if ($Parts.Count -ge 2 -and $Parts[1].StartsWith('sha256=')) {
      $Upstream[[IO.Path]::GetFullPath((Join-Path $SitePackages $Parts[0]))] = $Parts[1].Substring(7)
    }
  }
}
function Test-AsShipped([string] $Path) {
  $Want = $Upstream[[IO.Path]::GetFullPath($Path)]
  if (-not $Want) { return $false }
  $Got = [Convert]::ToBase64String([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($Path)))
  return $Got.TrimEnd('=').Replace('+', '-').Replace('/', '_') -eq $Want
}
$Hits = @(Get-ChildItem -Path $Stage -Recurse -File | Select-String -SimpleMatch -Pattern $Needles -List)
$Ours = @($Hits | Where-Object { -not (Test-AsShipped $_.Path) })
$Hits | Where-Object { Test-AsShipped $_.Path } | ForEach-Object { Write-Host "upstream wheel, unchanged: $($_.Path)" }
if ($Ours.Count -gt 0) {
  $Ours | ForEach-Object { Write-Host "build path in: $($_.Path)" }
  throw "build-machine paths left in the package (see above)"
}

Write-Host "4/4 MSI $Version (WiX $WixVersion)"
$Tools = Join-Path $Out "tools"
if (-not (Test-Path (Join-Path $Tools "wix.exe"))) {
  dotnet tool install --tool-path $Tools wix --version $WixVersion
  if ($LASTEXITCODE -ne 0) { throw "cannot install WiX $WixVersion" }
}
$Msi = Join-Path $Out "Freefall-$Version-x64.msi"
& (Join-Path $Tools "wix.exe") build (Join-Path $Here "Freefall.wxs") -arch x64 -d "Version=$Version" -d "StageDir=$Stage" -o $Msi
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }

$Hash = (Get-FileHash -Algorithm SHA256 $Msi).Hash
Write-Host "built $Msi"
Write-Host "sha256 $Hash"
Write-Host "Not signed and not published. Install for a test with: msiexec /i `"$Msi`""
if ($env:GITHUB_OUTPUT) {
  "msi=$Msi" | Out-File -Append -Encoding utf8 $env:GITHUB_OUTPUT
  "version=$Version" | Out-File -Append -Encoding utf8 $env:GITHUB_OUTPUT
}
