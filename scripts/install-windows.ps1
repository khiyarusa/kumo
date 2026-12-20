# KUMO Studio installer for Windows
# Usage (PowerShell):
#   irm https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-windows.ps1 | iex
# Optional flags when running the file directly:
#   .\install-windows.ps1 -NoShortcut -NoLaunch
# Optional environment overrides:
#   $env:KUMO_REPO = "owner/repo"    (default: khiyarusa/kumo)
#   $env:KUMO_INSTALL_DIR = "C:\..." (default: %LOCALAPPDATA%\KUMO)
param([switch]$NoShortcut, [switch]$NoLaunch)
$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = if ($env:KUMO_REPO) { $env:KUMO_REPO } else { "khiyarusa/kumo" }
$installDir = if ($env:KUMO_INSTALL_DIR) { $env:KUMO_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "KUMO" }
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$exe = Join-Path $installDir "kumo.exe"
$icon = Join-Path $installDir "kumo.ico"

function Write-Step($text) { Write-Host "  $text" -ForegroundColor Cyan }
Write-Host ""
Write-Host "  KUMO Studio — installer" -ForegroundColor White
Write-Host "  AI manga / manhwa / novel translation studio" -ForegroundColor DarkGray
Write-Host ""

Write-Step "Fetching the latest release from $repo ..."
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ "User-Agent" = "kumo-installer" }
$asset = $release.assets | Where-Object { $_.name -eq "kumo-windows-x86_64.exe" } | Select-Object -First 1
if (-not $asset) { throw "kumo-windows-x86_64.exe was not found in the latest GitHub release." }

Write-Step "Downloading $($asset.name) ($([math]::Round($asset.size / 1MB, 1)) MB) ..."
$tmp = "$exe.download"
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $tmp -UseBasicParsing
Unblock-File -Path $tmp -ErrorAction SilentlyContinue
Move-Item -Force -Path $tmp -Destination $exe

$iconAsset = $release.assets | Where-Object { $_.name -eq "kumo.ico" } | Select-Object -First 1
if ($iconAsset) {
  try {
    Invoke-WebRequest -Uri $iconAsset.browser_download_url -OutFile $icon -UseBasicParsing
    Unblock-File -Path $icon -ErrorAction SilentlyContinue
  } catch { Write-Host "  (icon download skipped)" -ForegroundColor DarkGray }
}

# Add the install folder to the user PATH once.
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not (($userPath -split ';') | Where-Object { $_ -ieq $installDir })) {
  [Environment]::SetEnvironmentVariable("Path", (($userPath.TrimEnd(';') + ";" + $installDir).TrimStart(';')), "User")
  Write-Step "Added $installDir to your user PATH (open a new terminal to run 'kumo')."
}

if (-not $NoShortcut) {
  $ws = New-Object -ComObject WScript.Shell
  $targets = @((Join-Path ([Environment]::GetFolderPath("Programs")) "KUMO Studio.lnk"))
  $desktop = [Environment]::GetFolderPath("Desktop")
  if ($desktop) { $targets += (Join-Path $desktop "KUMO Studio.lnk") }
  foreach ($path in $targets) {
    $lnk = $ws.CreateShortcut($path)
    $lnk.TargetPath = $exe
    $lnk.Arguments = "studio"
    $lnk.WorkingDirectory = $env:USERPROFILE
    $lnk.Description = "KUMO Studio — AI manga, manhwa & novel translation"
    if (Test-Path $icon) { $lnk.IconLocation = "$icon,0" }
    $lnk.Save()
  }
  Write-Step "Created Start Menu and Desktop shortcuts."
}

$ver = (& $exe --version 2>$null | Select-Object -First 1)
Write-Host ""
Write-Host "  Installed: $exe" -ForegroundColor Green
if ($ver) { Write-Host "  $ver" -ForegroundColor DarkGray }
Write-Host ""

if (-not $NoLaunch) {
  Start-Process -FilePath $exe -ArgumentList "studio"
} else {
  Write-Host "  Launch it from the KUMO Studio shortcut, or run: kumo studio" -ForegroundColor Cyan
}
