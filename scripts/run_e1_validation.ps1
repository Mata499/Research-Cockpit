[CmdletBinding()]
param(
    [string]$ProjectRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path,
    [switch]$BuildInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Section {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Title
    )

    Write-Host ""
    Write-Host ("=" * 78) -ForegroundColor DarkGray
    Write-Host $Title -ForegroundColor Cyan
    Write-Host ("=" * 78) -ForegroundColor DarkGray
}

function Invoke-CheckedCommand {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name,

        [Parameter(Mandatory = $true)]
        [string]$FilePath,

        [Parameter(Mandatory = $true)]
        [string[]]$Arguments
    )

    Write-Section $Name
    Write-Host ("Command: {0} {1}" -f $FilePath, ($Arguments -join " ")) -ForegroundColor DarkGray

    & $FilePath @Arguments
    $exitCode = $LASTEXITCODE

    if ($exitCode -ne 0) {
        throw ("{0} failed with exit code {1}" -f $Name, $exitCode)
    }

    Write-Host ("{0}: PASSED" -f $Name) -ForegroundColor Green
}

try {
    $ResolvedRoot = (Resolve-Path -LiteralPath $ProjectRoot).Path
    Set-Location -LiteralPath $ResolvedRoot

    $CargoManifest = Join-Path $ResolvedRoot "src-tauri\Cargo.toml"
    $DiagnosticScript = Join-Path $ResolvedRoot "scripts\build_and_diagnose.ps1"

    if (-not (Test-Path -LiteralPath $CargoManifest -PathType Leaf)) {
        throw ("Cargo.toml not found: {0}" -f $CargoManifest)
    }

    if (-not (Test-Path -LiteralPath $DiagnosticScript -PathType Leaf)) {
        throw ("Build diagnostic script not found: {0}" -f $DiagnosticScript)
    }

    $CargoCommand = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($null -eq $CargoCommand) {
        $CargoCommand = Get-Command cargo -ErrorAction Stop
    }

    $PowerShellCommand = Get-Command powershell.exe -ErrorAction SilentlyContinue
    if ($null -eq $PowerShellCommand) {
        $PowerShellCommand = Get-Command powershell -ErrorAction Stop
    }

    $RunningApp = @(Get-Process -Name "g-research-cockpit" -ErrorAction SilentlyContinue)
    if ($RunningApp.Count -gt 0) {
        $ProcessIds = ($RunningApp | ForEach-Object { $_.Id }) -join ", "
        throw (
            "g-research-cockpit.exe is still running (PID: {0}). Close the application before Rust tests or installer builds to avoid Windows file-lock error 5." -f $ProcessIds
        )
    }

    Write-Host "G Research Cockpit E1 validation" -ForegroundColor White
    Write-Host ("Project: {0}" -f $ResolvedRoot)
    Write-Host ("Build installer: {0}" -f [bool]$BuildInstaller)

    Invoke-CheckedCommand `
        -Name "Rust format gate" `
        -FilePath $CargoCommand.Source `
        -Arguments @(
            "fmt",
            "--manifest-path",
            $CargoManifest,
            "--",
            "--check"
        )

    $DiagnosticArguments = @(
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        $DiagnosticScript,
        "-ProjectRoot",
        $ResolvedRoot
    )

    if ($BuildInstaller) {
        $DiagnosticArguments += "-BuildInstaller"
    }

    Invoke-CheckedCommand `
        -Name "Full build and diagnostics" `
        -FilePath $PowerShellCommand.Source `
        -Arguments $DiagnosticArguments

    $DiagnosticsRoot = Join-Path $ResolvedRoot "artifacts\build-diagnostics"
    $LatestReport = $null

    if (Test-Path -LiteralPath $DiagnosticsRoot -PathType Container) {
        $LatestReport = Get-ChildItem -LiteralPath $DiagnosticsRoot -Directory |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 1
    }

    Write-Section "E1 validation completed"
    Write-Host "Rust format, frontend checks, Rust checks, tests, and project validation were executed." -ForegroundColor Green

    if ($null -ne $LatestReport) {
        $SummaryPath = Join-Path $LatestReport.FullName "SUMMARY.txt"
        Write-Host ("Diagnostics directory: {0}" -f $LatestReport.FullName)
        if (Test-Path -LiteralPath $SummaryPath -PathType Leaf) {
            Write-Host ("Summary file: {0}" -f $SummaryPath)
        }
    }

    if ($BuildInstaller) {
        $BundleRoot = Join-Path $ResolvedRoot "src-tauri\target\release\bundle"
        if (Test-Path -LiteralPath $BundleRoot -PathType Container) {
            Write-Host ""
            Write-Host "Generated installer artifacts:" -ForegroundColor Cyan
            Get-ChildItem -LiteralPath $BundleRoot -Recurse -File |
                Where-Object { $_.Extension -in @(".msi", ".exe") } |
                Select-Object FullName, Length, LastWriteTime |
                Format-Table -AutoSize
        }
    }

    exit 0
}
catch {
    Write-Host ""
    Write-Host ("E1 validation failed: {0}" -f $_.Exception.Message) -ForegroundColor Red
    Write-Host "Check the latest artifacts\build-diagnostics directory, SUMMARY.txt, and the first failing step log." -ForegroundColor Yellow
    exit 1
}
