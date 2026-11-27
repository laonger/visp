[CmdletBinding()]
param(
    [ValidateSet("dev", "build", "clean")]
    [string]$Command = "dev"
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$crateDir = (Resolve-Path (Join-Path $scriptDir ".."))
$workspaceRoot = (Resolve-Path (Join-Path $crateDir "..\.."))
$frontendDir = Join-Path $workspaceRoot "visp-web"

# Rustup installs the cargo proxies per-user, but Visual Studio's developer
# command prompt does not add that directory to PATH.
if (-not $env:RUSTUP_HOME) {
    $env:RUSTUP_HOME = Join-Path $env:USERPROFILE ".rustup"
}
if (-not $env:CARGO_HOME) {
    $env:CARGO_HOME = Join-Path $env:USERPROFILE ".cargo"
}
$cargoBin = Join-Path $env:CARGO_HOME "bin"
if ((Test-Path $cargoBin) -and (($env:Path -split ';') -notcontains $cargoBin)) {
    $env:Path = "$cargoBin;$env:Path"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo was not found. Install Rust with rustup or add '$cargoBin' to PATH."
}

function Get-TargetDirectory {
    $metadata = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    return [string]$metadata.target_directory
}

function Ensure-FrontendDependencies {
    if (-not (Test-Path (Join-Path $frontendDir "node_modules"))) {
        Push-Location $frontendDir
        try {
            npm ci
        }
        finally {
            Pop-Location
        }
    }
}

function Invoke-FrontendBuild {
    Ensure-FrontendDependencies
    Push-Location $frontendDir
    try {
        npm run build
    }
    finally {
        Pop-Location
    }
}

function Wait-ForVite {
    param([int]$TimeoutSeconds = 30)

    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        try {
            $response = Invoke-WebRequest -Uri "http://localhost:5173" -UseBasicParsing -TimeoutSec 2
            if ($response.StatusCode -ge 200 -and $response.StatusCode -lt 500) {
                return
            }
        }
        catch {
            Start-Sleep -Milliseconds 500
        }
    }
    throw "Vite did not become ready within $TimeoutSeconds seconds."
}

switch ($Command) {
    "dev" {
        Ensure-FrontendDependencies
        Push-Location $workspaceRoot
        try {
            cargo build -p visp-daemon
        }
        finally {
            Pop-Location
        }

        $vite = Start-Process -FilePath "npm.cmd" `
            -ArgumentList @("run", "dev") `
            -WorkingDirectory $frontendDir `
            -WindowStyle Hidden `
            -PassThru
        try {
            Wait-ForVite
            Push-Location $crateDir
            try {
                cargo tauri dev
            }
            finally {
                Pop-Location
            }
        }
        finally {
            if ($vite -and -not $vite.HasExited) {
                & taskkill.exe /PID $vite.Id /T /F 2>$null | Out-Null
            }
        }
    }
    "build" {
        Ensure-FrontendDependencies
        Push-Location $workspaceRoot
        try {
            cargo build -p visp-daemon --release
        }
        finally {
            Pop-Location
        }
        Invoke-FrontendBuild
        Push-Location $crateDir
        try {
            cargo tauri build --bundles nsis
        }
        finally {
            Pop-Location
        }
    }
    "clean" {
        $targetDir = Get-TargetDirectory
        Remove-Item -LiteralPath (Join-Path $crateDir "binaries") -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath (Join-Path $frontendDir "dist") -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath (Join-Path $targetDir "monty-install") -Recurse -Force -ErrorAction SilentlyContinue
    }
}
