$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$ProjectRoot = Split-Path $PSScriptRoot -Parent
Set-Location $ProjectRoot

function Assert-LastExitCode {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Step
    )

    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed with exit code $LASTEXITCODE."
    }
}

Write-Host "[1/10] Checking the Windows build environment..." -ForegroundColor Cyan
& "$PSScriptRoot\check_windows.ps1"

$packageLockPath = Join-Path $ProjectRoot "package-lock.json"
$cargoLockPath = Join-Path $ProjectRoot "src-tauri\Cargo.lock"

if (-not (Test-Path $packageLockPath -PathType Leaf)) {
    throw "package-lock.json is missing. Run scripts/refresh_lockfiles.ps1 first."
}

if (-not (Test-Path $cargoLockPath -PathType Leaf)) {
    throw "src-tauri/Cargo.lock is missing. Run scripts/refresh_lockfiles.ps1 first."
}

Write-Host "[2/10] Installing exact npm dependencies from package-lock.json..." -ForegroundColor Cyan
npm ci
Assert-LastExitCode -Step "npm ci"

Write-Host "[3/10] Validating the project structure..." -ForegroundColor Cyan
npm run validate
Assert-LastExitCode -Step "npm run validate"

Write-Host "[4/10] Running TypeScript type checking..." -ForegroundColor Cyan
npm run typecheck
Assert-LastExitCode -Step "npm run typecheck"

Write-Host "[5/10] Running frontend tests..." -ForegroundColor Cyan
npm test
Assert-LastExitCode -Step "npm test"

Write-Host "[6/10] Checking Rust formatting..." -ForegroundColor Cyan
cargo fmt --manifest-path .\src-tauri\Cargo.toml -- --check
Assert-LastExitCode -Step "cargo fmt"

Write-Host "[7/10] Running Rust Clippy..." -ForegroundColor Cyan
cargo clippy --manifest-path .\src-tauri\Cargo.toml --all-targets --all-features --locked -- -D warnings
Assert-LastExitCode -Step "cargo clippy"

Write-Host "[8/10] Running Rust tests..." -ForegroundColor Cyan
cargo test --manifest-path .\src-tauri\Cargo.toml --locked
Assert-LastExitCode -Step "cargo test"

Write-Host "[9/10] Running the SQLite benchmark..." -ForegroundColor Cyan
python .\scripts\benchmark_sqlite.py
Assert-LastExitCode -Step "SQLite benchmark"

Write-Host "[10/10] Building the Tauri Windows bundles..." -ForegroundColor Cyan
npm run tauri:build
Assert-LastExitCode -Step "npm run tauri:build"

Write-Host "Build completed successfully." -ForegroundColor Green
Write-Host "Check: $ProjectRoot\src-tauri\target\release\bundle"
