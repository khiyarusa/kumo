# KUMO Studio installer for Windows
# Usage (PowerShell):
#   irm https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-windows.ps1 | iex
# Optional flags when running the file directly:
#   .\install-windows.ps1 -NoShortcut -NoLaunch
param([switch]$NoShortcut, [switch]$NoLaunch)
$ErrorActionPreference = "Stop"
$repo = "khiyarusa/kumo"
$installDir = Join-Path $env:LOCALAPPDATA "KUMO"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$exe = Join-Path $installDir "kumo.exe"
$api = "https://api.github.com/repos/$repo/releases/latest"
Write-Host "Fetching the latest KUMO release..." -ForegroundColor Cyan
$release = Invoke-RestMethod -Uri $api -Headers @{ "User-Agent" = "kumo-installer" }
$asset = $release.assets | Where-Object { $_.name -eq "kumo-windows-x86_64.exe" } | Select-Object -First 1
if (-not $asset) { throw "kumo-windows-x86_64.exe was not found in the latest GitHub release." }
Write-Host "Downloading $($asset.name) ($([math]::Round($asset.size / 1MB, 1)) MB)..." -ForegroundColor Cyan
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $exe -UseBasicParsing
Unblock-File -Path $exe -ErrorAction SilentlyContinue
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not (($userPath -split ';') | Where-Object { $_ -ieq $installDir })) {
  [Environment]::SetEnvironmentVariable("Path", ($userPath.TrimEnd(';') + ";" + $installDir), "User")
  Write-Host "Added $installDir to your user PATH (open a new terminal to run 'kumo')." -ForegroundColor Green
}
if (-not $NoShortcut) {
  $ws = New-Object -ComObject WScript.Shell
  $startDir = [Environment]::GetFolderPath("Programs")
  $lnk = $ws.CreateShortcut((Join-Path $startDir "KUMO Studio.lnk"))
  $lnk.TargetPath = $exe
  $lnk.Arguments = "studio"
  $lnk.WorkingDirectory = $env:USERPROFILE
  $lnk.Description = "KUMO Studio — AI manga, manhwa & novel translation"
  $lnk.Save()
  $desktop = [Environment]::GetFolderPath("Desktop")
  $lnk2 = $ws.CreateShortcut((Join-Path $desktop "KUMO Studio.lnk"))
  $lnk2.TargetPath = $exe
  $lnk2.Arguments = "studio"
  $lnk2.WorkingDirectory = $env:USERPROFILE
  $lnk2.Save()
  Write-Host "Created Start Menu and Desktop shortcuts (KUMO Studio)." -ForegroundColor Green
}
Write-Host "Installed KUMO to $exe" -ForegroundColor Green
if (-not $NoLaunch) {
  Start-Process -FilePath $exe -ArgumentList "studio"
} else {
  Write-Host "Launch it from the KUMO Studio shortcut, or double-click kumo.exe for the menu." -ForegroundColor Cyan
}
