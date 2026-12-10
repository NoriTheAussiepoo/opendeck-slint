# Build a release of OpenDeck for Windows and pack it into dist/OpenDeck-<version>-windows-<arch>.zip.
# Layout: opendeck.exe, opendeck-webview.exe, plugins/ (builtin plugins), fonts/ (bundled title fonts).
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$crate = Join-Path $root "src-tauri"

Push-Location $crate
try {
	cargo build --release --locked
	if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
	Pop-Location
}

$version = (Select-String -Path (Join-Path $crate "Cargo.toml") -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $crate "target" }
$release = Join-Path $targetDir "release"

$dist = Join-Path $root "dist"
$stage = Join-Path $dist "OpenDeck"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item (Join-Path $release "opendeck.exe") $stage
Copy-Item (Join-Path $release "opendeck-webview.exe") $stage
Copy-Item -Recurse (Join-Path $crate "target\plugins") (Join-Path $stage "plugins")
Copy-Item -Recurse (Join-Path $root "static\fonts") (Join-Path $stage "fonts")
Copy-Item (Join-Path $root "LICENSE.md") $stage

$zip = Join-Path $dist "OpenDeck-$version-windows-$arch.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip
Write-Host "Packed $zip"
