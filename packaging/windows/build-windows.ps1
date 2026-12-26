$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$DistDir = Join-Path $RootDir "dist"
$Version = if ($env:RUNE_VERSION) { $env:RUNE_VERSION } else { "0.1.11" }
$Arch = "x86_64"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

if ($env:SKIP_WEB_BUILD -ne "1") {
  Write-Host "==> [1/3] Building production web UI..."
  npm --prefix (Join-Path $RootDir "apps\web") run build
}

Write-Host "==> [2/3] Compiling Windows release binaries (rune.exe, rune-daemon.exe, rune-node.exe)..."
cargo build --release -p rune-desktop -p rune-daemon -p rune-node --manifest-path (Join-Path $RootDir "Cargo.toml")

$StageDir = Join-Path $DistDir "Rune-$Version-windows-$Arch"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "web") | Out-Null

Copy-Item (Join-Path $RootDir "target\release\rune.exe") (Join-Path $StageDir "rune.exe")
Copy-Item (Join-Path $RootDir "target\release\rune-daemon.exe") (Join-Path $StageDir "rune-daemon.exe")
Copy-Item (Join-Path $RootDir "target\release\rune-node.exe") (Join-Path $StageDir "rune-node.exe")
Copy-Item (Join-Path $RootDir "packaging\windows\rune.ico") (Join-Path $StageDir "rune.ico")
Copy-Item -Recurse (Join-Path $RootDir "apps\web\dist\*") (Join-Path $StageDir "web\")

@"
Rune v$Version for Windows ($Arch)
==================================

Quick Start:
1. Extract this entire archive to any folder (e.g. C:\Rune).
2. Double-click rune.exe to launch the native Rune Desktop app.
   (Requires Microsoft Edge WebView2 Runtime, preinstalled on Windows 10/11.)

Headless CLI binaries included:
- rune-daemon.exe  -- standalone local E2EE/P2P daemon
- rune-node.exe    -- standalone self-hosted relay & encrypted storage node

Data location: %APPDATA%\Rune
"@ | Set-Content -Encoding UTF8 (Join-Path $StageDir "README.txt")

Write-Host "==> [3/3] Creating Rune-$Version-windows-$Arch.zip..."
$ZipOut = Join-Path $DistDir "Rune-$Version-windows-$Arch.zip"
if (Test-Path $ZipOut) { Remove-Item -Force $ZipOut }
Compress-Archive -Path $StageDir -DestinationPath $ZipOut -CompressionLevel Optimal
Remove-Item -Recurse -Force $StageDir

Get-Item $ZipOut | Format-List Name, Length
