# Antigravity Discord RPC Installer for Windows (PowerShell)
# Usage: irm https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.ps1 | iex

$ErrorActionPreference = "Stop"

# Ensure TLS 1.2 is enabled on Windows PowerShell 5.1 (GitHub requires TLS 1.2+)
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {}

$Repo = "zeroo011/antigravity-discord-rpc"
$BinName = "antigravity-rpc.exe"
$InstallDir = if ($env:ANTIGRAVITY_RPC_INSTALL_DIR) { $env:ANTIGRAVITY_RPC_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "antigravity-rpc" }
$Asset = "antigravity-rpc-windows-x86_64.zip"
$DownloadUrl = "https://github.com/$Repo/releases/latest/download/$Asset"

Write-Host "=== Antigravity Discord RPC Installer (Windows) ===" -ForegroundColor Cyan

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$TargetExe = Join-Path $InstallDir $BinName
$Installed = $false

# Stop any running daemon before replacing the binary (Windows locks running .exe files)
if (Test-Path $TargetExe) {
    try {
        & $TargetExe stop 2>$null | Out-Null
        Start-Sleep -Milliseconds 350
    } catch {}
    # Force-stop fallback if an older/frozen instance is still holding the .exe lock
    Get-Process -Name "antigravity-rpc" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 150
}

# 1. Try downloading prebuilt binary from GitHub Releases
$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("ag-rpc-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
try {
    $ZipPath = Join-Path $TmpDir $Asset
    Write-Host "Downloading $Asset from GitHub Releases..."
    Invoke-WebRequest -Uri $DownloadUrl -OutFile $ZipPath -UseBasicParsing
    Expand-Archive -Path $ZipPath -DestinationPath $TmpDir -Force
    $Extracted = Join-Path $TmpDir $BinName
    if (Test-Path $Extracted) {
        Copy-Item -Path $Extracted -Destination $TargetExe -Force
        $Installed = $true
        Write-Host "Installed prebuilt binary to $TargetExe" -ForegroundColor Green
    }
} catch {
    Write-Host "Prebuilt release not found yet; checking Cargo fallback..." -ForegroundColor Yellow
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
}

# 2. Fallback: Cargo build
if (-not $Installed) {
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        if (Test-Path ".\Cargo.toml") {
            Write-Host "Building from local checkout..."
            cargo build --release
            Copy-Item -Path ".\target\release\$BinName" -Destination $TargetExe -Force
            $Installed = $true
        } else {
            Write-Host "Building from GitHub via cargo..."
            $CargoTmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("ag-rpc-cargo-" + [System.Guid]::NewGuid().ToString("N"))
            try {
                cargo install --git "https://github.com/$Repo.git" --locked --force --root $CargoTmpRoot
                $CargoBin = Join-Path $CargoTmpRoot "bin\$BinName"
                if (Test-Path $CargoBin) {
                    Copy-Item -Path $CargoBin -Destination $TargetExe -Force
                    $Installed = $true
                }
            } finally {
                Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $CargoTmpRoot
            }
        }
    } else {
        Write-Error "Could not download release binary and Cargo is not installed. Visit https://github.com/$Repo/releases"
        exit 1
    }
}

# Add InstallDir to User PATH if missing
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ([string]::IsNullOrWhiteSpace($UserPath)) {
    [Environment]::SetEnvironmentVariable("Path", $InstallDir, "User")
    $env:Path = "$env:Path;$InstallDir"
    Write-Host "Added $InstallDir to User PATH." -ForegroundColor Green
} elseif ($UserPath -notlike "*$InstallDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$UserPath;$InstallDir", "User")
    $env:Path = "$env:Path;$InstallDir"
    Write-Host "Added $InstallDir to User PATH." -ForegroundColor Green
}

Write-Host ""
Write-Host "Running 'antigravity-rpc install'..." -ForegroundColor Cyan
& $TargetExe install @args
