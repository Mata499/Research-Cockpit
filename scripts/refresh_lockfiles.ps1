$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$ProjectRoot = Split-Path $PSScriptRoot -Parent
Set-Location $ProjectRoot

function Assert-Command {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name
    )

    if ($null -eq (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "Required command was not found: $Name"
    }
}

function Assert-LastExitCode {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Step
    )

    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed with exit code $LASTEXITCODE."
    }
}

function Get-JsonPropertyValue {
    param(
        [Parameter(Mandatory = $true)]
        [object]$Object,

        [Parameter(Mandatory = $true)]
        [string]$Name
    )

    if ($null -eq $Object) {
        return $null
    }

    $property = $Object.PSObject.Properties[$Name]
    if ($null -eq $property) {
        return $null
    }

    return $property.Value
}

Write-Host "[1/5] Checking Node.js, npm, and Cargo..." -ForegroundColor Cyan
Assert-Command -Name "node"
Assert-Command -Name "npm"
Assert-Command -Name "cargo"

$nodeVersion = (node --version).Trim()
Assert-LastExitCode -Step "node --version"

$npmVersion = (npm --version).Trim()
Assert-LastExitCode -Step "npm --version"

$cargoVersion = (cargo --version).Trim()
Assert-LastExitCode -Step "cargo --version"

Write-Host "Node.js: $nodeVersion"
Write-Host "npm: $npmVersion"
Write-Host "Cargo: $cargoVersion"

$nodeVersionText = $nodeVersion -replace '^v', ''
$nodeMajorText = $nodeVersionText.Split('.')[0]
$nodeMajor = 0
if (-not [int]::TryParse($nodeMajorText, [ref]$nodeMajor)) {
    throw "Unable to parse the Node.js version: $nodeVersion"
}

if ($nodeMajor -lt 22) {
    throw "Node.js 22 or later is required. Current version: $nodeVersion"
}

Write-Host "[2/5] Verifying package.json router configuration..." -ForegroundColor Cyan
$packageJsonPath = Join-Path $ProjectRoot "package.json"
if (-not (Test-Path $packageJsonPath -PathType Leaf)) {
    throw "package.json was not found: $packageJsonPath"
}

$packageJson = Get-Content $packageJsonPath -Raw | ConvertFrom-Json
$dependencies = Get-JsonPropertyValue -Object $packageJson -Name "dependencies"
if ($null -eq $dependencies) {
    throw "package.json does not contain a dependencies object."
}

$reactRouterVersion = Get-JsonPropertyValue -Object $dependencies -Name "react-router"
$reactRouterDomVersion = Get-JsonPropertyValue -Object $dependencies -Name "react-router-dom"

if ([string]::IsNullOrWhiteSpace([string]$reactRouterVersion)) {
    throw "package.json does not contain the react-router dependency."
}

if ($reactRouterVersion -ne "8.3.0") {
    throw "react-router must be pinned to 8.3.0. Current value: $reactRouterVersion"
}

if (-not [string]::IsNullOrWhiteSpace([string]$reactRouterDomVersion)) {
    throw "package.json still contains react-router-dom. Remove it before continuing."
}

Write-Host "react-router: $reactRouterVersion"
Write-Host "react-router-dom: not present"

Write-Host "[3/5] Installing npm dependencies and generating package-lock.json..." -ForegroundColor Cyan
npm install
Assert-LastExitCode -Step "npm install"

$packageLockPath = Join-Path $ProjectRoot "package-lock.json"
if (-not (Test-Path $packageLockPath -PathType Leaf)) {
    throw "npm install completed, but package-lock.json was not created."
}

Write-Host "[4/5] Generating src-tauri/Cargo.lock..." -ForegroundColor Cyan
$cargoManifestPath = Join-Path $ProjectRoot "src-tauri\Cargo.toml"
if (-not (Test-Path $cargoManifestPath -PathType Leaf)) {
    throw "Cargo.toml was not found: $cargoManifestPath"
}

cargo generate-lockfile --manifest-path $cargoManifestPath
Assert-LastExitCode -Step "cargo generate-lockfile"

$cargoLockPath = Join-Path $ProjectRoot "src-tauri\Cargo.lock"
if (-not (Test-Path $cargoLockPath -PathType Leaf)) {
    throw "cargo generate-lockfile completed, but src-tauri/Cargo.lock was not created."
}

Write-Host "[5/5] Checking the dependency tree and npm audit..." -ForegroundColor Cyan
npm ls react-router --depth=0
Assert-LastExitCode -Step "npm ls react-router --depth=0"

npm audit
Assert-LastExitCode -Step "npm audit"

Write-Host "Lock files were generated successfully:" -ForegroundColor Green
Write-Host "- $packageLockPath"
Write-Host "- $cargoLockPath"
