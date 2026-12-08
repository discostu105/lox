<#
.SYNOPSIS
    Install loxli (Loxone Miniserver CLI) on Windows.
.DESCRIPTION
    Downloads the latest loxli release from GitHub and installs it to
    %LOCALAPPDATA%\loxli. Adds the directory to the user PATH if needed.
.EXAMPLE
    irm https://raw.githubusercontent.com/discostu105/loxli/main/install.ps1 | iex
#>

$ErrorActionPreference = 'Stop'

# Determine architecture
$arch = if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') {
    'aarch64'
} else {
    'x86_64'
}

$repoOwner = 'discostu105'
$repoName = 'loxli'
$artifactName = "loxli-windows-$arch"

# Get latest release tag
Write-Host "Fetching latest release..." -ForegroundColor Cyan
$release = Invoke-RestMethod "https://api.github.com/repos/$repoOwner/$repoName/releases/latest"
$tag = $release.tag_name
Write-Host "Latest release: $tag" -ForegroundColor Green

# Find download URL
$asset = $release.assets | Where-Object { $_.name -eq "$artifactName.exe" }
if (-not $asset) {
    Write-Error "Could not find $artifactName.exe in release $tag. Available assets: $($release.assets.name -join ', ')"
    exit 1
}

$downloadUrl = $asset.browser_download_url

$sumAsset = $release.assets | Where-Object { $_.name -eq "$artifactName.exe.sha256" }
if (-not $sumAsset) {
    Write-Error "Release $tag has no checksum file for $artifactName.exe."
    exit 1
}

# Install directory
$installDir = Join-Path $env:LOCALAPPDATA 'loxli'
if (-not (Test-Path $installDir)) {
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
}

$exePath = Join-Path $installDir 'loxli.exe'

# Download next to the target, so a failed download leaves an installed loxli.exe alone
$tmpPath = "$exePath.download"
Write-Host "Downloading $artifactName.exe..." -ForegroundColor Cyan
Invoke-WebRequest -Uri $downloadUrl -OutFile $tmpPath -UseBasicParsing

# Check the download against the release's SHA256 file
$sumPath = "$tmpPath.sha256"
Invoke-WebRequest -Uri $sumAsset.browser_download_url -OutFile $sumPath -UseBasicParsing
$expected = ((Get-Content $sumPath -Raw).Trim() -split '\s+')[0].ToLower()
Remove-Item $sumPath -Force
$actual = (Get-FileHash $tmpPath -Algorithm SHA256).Hash.ToLower()
if ($actual -ne $expected) {
    Remove-Item $tmpPath -Force
    Write-Error "Checksum mismatch for $artifactName.exe (expected $expected, got $actual). Nothing was installed."
    exit 1
}

Move-Item -Path $tmpPath -Destination $exePath -Force
Write-Host "Checksum OK. Installed to $exePath" -ForegroundColor Green

# loxli was called lox: update an installed lox.exe too, so the old command runs the new version
$oldExe = Join-Path $env:LOCALAPPDATA 'lox\lox.exe'
if (Test-Path $oldExe) {
    Copy-Item -Path $exePath -Destination $oldExe -Force
    Write-Host "Updated $oldExe (the old name) as well." -ForegroundColor Green
}

# Add to PATH if not already present
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($userPath -notlike "*$installDir*") {
    [Environment]::SetEnvironmentVariable('Path', "$userPath;$installDir", 'User')
    $env:Path = "$env:Path;$installDir"
    Write-Host "Added $installDir to user PATH." -ForegroundColor Green
    Write-Host "Restart your terminal for PATH changes to take effect." -ForegroundColor Yellow
} else {
    Write-Host "$installDir is already in PATH." -ForegroundColor Green
}

# Verify
Write-Host ""
Write-Host "Installation complete! Run 'loxli --help' to get started." -ForegroundColor Green
Write-Host ""
Write-Host "Quick setup:" -ForegroundColor Cyan
Write-Host "  loxli setup set --host https://YOUR_MINISERVER_IP --user USER --pass PASS" -ForegroundColor White
