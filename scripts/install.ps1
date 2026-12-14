# Copy the build staged in dist/OpenDeck by package.ps1 into the current user's programs folder.
# If the installed copy is open, it is stopped first and started again (in the tray) afterwards.
param([string]$Destination = (Join-Path $env:LOCALAPPDATA "Programs\OpenDeck Slint"))
$ErrorActionPreference = "Stop"
$stage = Join-Path (Split-Path -Parent $PSScriptRoot) "dist\OpenDeck"
$exe = Join-Path $Destination "opendeck.exe"
if (-not (Test-Path (Join-Path $stage "opendeck.exe"))) { throw "Nothing to install: run 'just package' first" }

# Match on the path, so other copies (a debug build, say) are left alone.
function Get-Installed {
	Get-Process opendeck, opendeck-webview -ErrorAction SilentlyContinue |
		Where-Object { $_.Path -and (Split-Path -Parent $_.Path) -eq $Destination }
}

$running = @(Get-Installed | Where-Object ProcessName -eq "opendeck")
foreach ($process in $running) {
	Write-Host "Stopping OpenDeck ($($process.Id))"
	# Take the plugins down with it. Children may exit on their own meanwhile, so errors here are expected.
	$ErrorActionPreference = "Continue"
	taskkill /T /F /PID $process.Id 2>&1 | Out-Null
	$ErrorActionPreference = "Stop"
}
Get-Installed | Stop-Process -Force -ErrorAction SilentlyContinue
for ($i = 0; Get-Installed; $i++) {
	if ($i -ge 50) { throw "OpenDeck is still running; nothing was installed" }
	Start-Sleep -Milliseconds 100
}

New-Item -ItemType Directory -Force $Destination | Out-Null
Copy-Item -Path (Join-Path $stage "*") -Destination $Destination -Recurse -Force
Write-Host "Installed to $Destination"

if ($running) {
	Start-Process $exe -ArgumentList "--hide" -WorkingDirectory $Destination
	Write-Host "Restarted OpenDeck"
}
