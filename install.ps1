# Antigravity Discord RPC Installer for Windows (PowerShell)
# Usage: irm https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.ps1 | iex

& {
    param(
        [Parameter(ValueFromRemainingArguments = $true)]
        [string[]]$ForwardArgs = @()
    )

    $ErrorActionPreference = "Stop"

    # Ensure TLS 1.2 is enabled on Windows PowerShell 5.1 (GitHub requires TLS 1.2+)
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {}

    $Repo = "zeroo011/antigravity-discord-rpc"
    $BinName = "antigravity-rpc.exe"
    $LocalAppData = if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $env:LOCALAPPDATA
    } else {
        [Environment]::GetFolderPath("LocalApplicationData")
    }
    $InstallDir = if (-not [string]::IsNullOrWhiteSpace($env:ANTIGRAVITY_RPC_INSTALL_DIR)) {
        $env:ANTIGRAVITY_RPC_INSTALL_DIR
    } else {
        Join-Path $LocalAppData "antigravity-rpc"
    }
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
        Get-Process -Name "antigravity-rpc" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 150
    }

    # 1. Try downloading prebuilt binary from GitHub Releases
    $TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("ag-rpc-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
    try {
        $ZipPath = Join-Path $TmpDir $Asset
        $Downloaded = $false
        Write-Host "Downloading $Asset from GitHub Releases..."
        try {
            Invoke-WebRequest -Uri $DownloadUrl -OutFile $ZipPath -UseBasicParsing
            $Downloaded = $true
        } catch {
            Write-Host "Prebuilt release download unavailable ($($_.Exception.Message)); checking Cargo fallback..." -ForegroundColor Yellow
        }

        if ($Downloaded) {
            Expand-Archive -Path $ZipPath -DestinationPath $TmpDir -Force
            $Extracted = Join-Path $TmpDir $BinName
            if (-not (Test-Path $Extracted)) {
                throw "Archive $Asset did not contain $BinName"
            }
            Copy-Item -Path $Extracted -Destination $TargetExe -Force
            $Installed = $true
            Write-Host "Installed prebuilt binary to $TargetExe" -ForegroundColor Green
        }
    } finally {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
    }

    # 2. Fallback: Cargo build
    if (-not $Installed) {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            throw "Could not download release binary and Cargo is not installed. Visit https://github.com/$Repo/releases"
        }

        $LocalCargo = if ($PSScriptRoot) { Join-Path $PSScriptRoot "Cargo.toml" } else { $null }
        $IsLocalRepo = $LocalCargo -and (Test-Path $LocalCargo) -and (Select-String -Path $LocalCargo -Pattern 'name\s*=\s*"antigravity-rpc"' -Quiet)

        if ($IsLocalRepo) {
            Write-Host "Building from local checkout ($PSScriptRoot)..."
            Push-Location $PSScriptRoot
            try {
                cargo build --release --locked
                if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
                $BuiltBin = Join-Path $PSScriptRoot "target\release\$BinName"
                if (-not (Test-Path $BuiltBin)) { throw "Expected binary not found at $BuiltBin" }
                Copy-Item -Path $BuiltBin -Destination $TargetExe -Force
                $Installed = $true
            } finally {
                Pop-Location
            }
        } else {
            Write-Host "Building from GitHub via cargo..."
            $CargoTmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("ag-rpc-cargo-" + [System.Guid]::NewGuid().ToString("N"))
            try {
                cargo install --git "https://github.com/$Repo.git" --locked --force --root $CargoTmpRoot
                if ($LASTEXITCODE -ne 0) { throw "cargo install failed with exit code $LASTEXITCODE" }
                $CargoBin = Join-Path $CargoTmpRoot "bin\$BinName"
                if (-not (Test-Path $CargoBin)) { throw "Expected binary not found at $CargoBin" }
                Copy-Item -Path $CargoBin -Destination $TargetExe -Force
                $Installed = $true
            } finally {
                Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $CargoTmpRoot
            }
        }
    }

    if (-not $Installed) {
        throw "Installation failed: $TargetExe was not created."
    }

    # Add InstallDir to User PATH while preserving REG_EXPAND_SZ and deduplicating exact entries
    $EnvKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
    try {
        $RawPath = $EnvKey.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $NormTarget = $InstallDir.Trim().TrimEnd('\').ToLowerInvariant()
        $Entries = @($RawPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
        $AlreadyPresent = $false
        foreach ($e in $Entries) {
            if ($e.Trim().TrimEnd('\').ToLowerInvariant() -eq $NormTarget) {
                $AlreadyPresent = $true
                break
            }
        }
        if (-not $AlreadyPresent) {
            $NewPath = if ($Entries.Count -eq 0) { $InstallDir } else { ($Entries + $InstallDir) -join ';' }
            $EnvKey.SetValue("Path", $NewPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
            $env:Path = "$env:Path;$InstallDir"
            Write-Host "Added $InstallDir to User PATH." -ForegroundColor Green
        }
    } finally {
        if ($EnvKey) { $EnvKey.Dispose() }
    }

    Write-Host ""
    Write-Host "Running 'antigravity-rpc install'..." -ForegroundColor Cyan
    if ($ForwardArgs.Count -gt 0) {
        & $TargetExe install @ForwardArgs
    } else {
        & $TargetExe install
    }
    if ($LASTEXITCODE -ne 0) {
        throw "'antigravity-rpc install' exited with code $LASTEXITCODE"
    }
} @args
