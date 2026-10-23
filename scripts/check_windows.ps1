$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

function Test-RequiredCommand {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name,

        [Parameter(Mandatory = $true)]
        [string]$InstallHint
    )

    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($null -eq $command) {
        Write-Host "[MISSING] $Name" -ForegroundColor Red
        Write-Host "          $InstallHint" -ForegroundColor Yellow
        return $false
    }

    Write-Host "[OK] $Name -> $($command.Source)" -ForegroundColor Green
    return $true
}

Write-Host "G Research Cockpit Windows build environment check" -ForegroundColor Cyan

$allChecksPassed = $true
$allChecksPassed = (Test-RequiredCommand -Name "node" -InstallHint "Install Node.js 22 or later.") -and $allChecksPassed
$allChecksPassed = (Test-RequiredCommand -Name "npm" -InstallHint "npm is included with Node.js.") -and $allChecksPassed
$allChecksPassed = (Test-RequiredCommand -Name "rustc" -InstallHint "Install Rust stable-msvc with rustup.") -and $allChecksPassed
$allChecksPassed = (Test-RequiredCommand -Name "cargo" -InstallHint "Cargo is included with Rust.") -and $allChecksPassed
$allChecksPassed = (Test-RequiredCommand -Name "python" -InstallHint "Install Python 3.11 or later and add it to PATH.") -and $allChecksPassed

if (Get-Command node -ErrorAction SilentlyContinue) {
    $nodeVersion = (node --version).Trim()
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[FAILED] node --version" -ForegroundColor Red
        $allChecksPassed = $false
    }
    else {
        $nodeMajorText = (($nodeVersion -replace '^v', '').Split('.')[0])
        $nodeMajor = 0
        if ((-not [int]::TryParse($nodeMajorText, [ref]$nodeMajor)) -or $nodeMajor -lt 22) {
            Write-Host "[FAILED] Node.js 22 or later is required. Current: $nodeVersion" -ForegroundColor Red
            $allChecksPassed = $false
        }
        else {
            Write-Host "[OK] Node.js version -> $nodeVersion" -ForegroundColor Green
        }
    }
}

if (Get-Command rustc -ErrorAction SilentlyContinue) {
    $rustHostLine = rustc -vV | Select-String '^host:'
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[FAILED] rustc -vV" -ForegroundColor Red
        $allChecksPassed = $false
    }
    elseif ($null -eq $rustHostLine -or $rustHostLine.ToString() -notmatch 'x86_64-pc-windows-msvc') {
        Write-Host "[FAILED] Rust host must be x86_64-pc-windows-msvc." -ForegroundColor Red
        $allChecksPassed = $false
    }
    else {
        Write-Host "[OK] Rust host -> x86_64-pc-windows-msvc" -ForegroundColor Green
    }
}

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere -PathType Leaf) {
    $visualStudioPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($visualStudioPath) {
        Write-Host "[OK] Visual C++ Build Tools -> $visualStudioPath" -ForegroundColor Green
    }
    else {
        Write-Host "[MISSING] Visual C++ x64/x86 Build Tools" -ForegroundColor Red
        $allChecksPassed = $false
    }
}
else {
    Write-Host "[MISSING] Visual Studio Installer or Build Tools" -ForegroundColor Red
    $allChecksPassed = $false
}

$webViewRegistryPaths = @(
    "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\*",
    "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\*"
)

$webView2 = $null
foreach ($registryPath in $webViewRegistryPaths) {
    $candidate = Get-ItemProperty $registryPath -ErrorAction SilentlyContinue |
        Where-Object { $_.name -like "*WebView2*" } |
        Select-Object -First 1

    if ($null -ne $candidate) {
        $webView2 = $candidate
        break
    }
}

if ($null -ne $webView2) {
    Write-Host "[OK] WebView2 Runtime -> $($webView2.pv)" -ForegroundColor Green
}
else {
    Write-Host "[WARNING] WebView2 Runtime was not found in the usual registry locations." -ForegroundColor Yellow
}

if (-not $allChecksPassed) {
    throw "One or more required Windows build environment checks failed."
}

Write-Host "Environment check completed successfully." -ForegroundColor Cyan
