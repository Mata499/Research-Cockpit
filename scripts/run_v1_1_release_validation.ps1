[CmdletBinding()]
param(
    [string]$ProjectRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path,
    [switch]$BuildInstaller,
    [switch]$RequirePdfRegression,
    [switch]$SkipPdfRegression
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

    $PowerShellCommand = Get-Command powershell.exe -ErrorAction SilentlyContinue
    if ($null -eq $PowerShellCommand) {
        $PowerShellCommand = Get-Command powershell -ErrorAction Stop
    }

    $PythonCommand = Get-Command python.exe -ErrorAction SilentlyContinue
    if ($null -eq $PythonCommand) {
        $PythonCommand = Get-Command python -ErrorAction Stop
    }

    Write-Host "G Research Cockpit v1.1 Release Candidate validation" -ForegroundColor White
    Write-Host ("Project: {0}" -f $ResolvedRoot)
    Write-Host ("Build installer: {0}" -f [bool]$BuildInstaller)
    Write-Host ("Skip real-PDF regression: {0}" -f [bool]$SkipPdfRegression)

    if ($RequirePdfRegression -and $SkipPdfRegression) {
        throw "-RequirePdfRegression and -SkipPdfRegression cannot be used together."
    }

    $E1Args = @(
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        (Join-Path $ResolvedRoot "scripts\run_e1_validation.ps1"),
        "-ProjectRoot",
        $ResolvedRoot
    )

    if ($BuildInstaller) {
        $E1Args += "-BuildInstaller"
    }

    Invoke-CheckedCommand -Name "Base engineering validation" -FilePath $PowerShellCommand.Source -Arguments $E1Args

    $QueryPlanArgs = @(
        (Join-Path $ResolvedRoot "scripts\audit_query_plans.py")
    )
    Invoke-CheckedCommand -Name "SQLite query-plan and migration audit" -FilePath $PythonCommand.Source -Arguments $QueryPlanArgs

    $ProjectValidationArgs = @(
        (Join-Path $ResolvedRoot "scripts\validate_project.py")
    )
    Invoke-CheckedCommand -Name "Project static validation" -FilePath $PythonCommand.Source -Arguments $ProjectValidationArgs

    $CargoCommand = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($null -eq $CargoCommand) {
        $CargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
    }
    $PdfRegressionDir = [Environment]::GetEnvironmentVariable("GRC_PDF_REGRESSION_DIR")
    if ($SkipPdfRegression) {
        Write-Host "Real PDF regression corpus: SKIPPED by explicit -SkipPdfRegression request." -ForegroundColor Yellow
    }
    elseif ($PdfRegressionDir) {
        if ($null -eq $CargoCommand) {
            throw "GRC_PDF_REGRESSION_DIR is set but cargo was not found; the real PDF regression gate cannot run."
        }
        if (-not (Test-Path -LiteralPath $PdfRegressionDir -PathType Container)) {
            throw "GRC_PDF_REGRESSION_DIR does not exist: $PdfRegressionDir"
        }
        Invoke-CheckedCommand -Name "Real PDF metadata regression corpus" -FilePath $CargoCommand.Source -Arguments @(
            "test",
            "--manifest-path",
            (Join-Path $ResolvedRoot "src-tauri\Cargo.toml"),
            "real_pdf_regression_corpus",
            "--",
            "--ignored"
        )
    }
    elseif ($RequirePdfRegression -or $BuildInstaller) {
        throw "Final release validation requires GRC_PDF_REGRESSION_DIR to point to the private real-PDF regression corpus."
    }
    else {
        Write-Host "Real PDF regression corpus: SKIPPED (set GRC_PDF_REGRESSION_DIR, or pass -RequirePdfRegression, to enable the gate)." -ForegroundColor Yellow
    }

    $ReleaseCheckArgs = @(
        (Join-Path $ResolvedRoot "scripts\release_check.py")
    )
    Invoke-CheckedCommand -Name "v1.1 release consistency check" -FilePath $PythonCommand.Source -Arguments $ReleaseCheckArgs

    Write-Section "v1.1 Release Candidate validation completed"
    Write-Host "Application version, lockfiles, all registered migrations, engineering gates, privacy safeguards, and configured real-PDF regression checks were checked." -ForegroundColor Green

    if (-not $BuildInstaller) {
        Write-Host "Installer build was skipped. Add -BuildInstaller for the final release build." -ForegroundColor Yellow
    }

    exit 0
}
catch {
    Write-Host ""
    Write-Host ("v1.1 Release Candidate validation failed: {0}" -f $_.Exception.Message) -ForegroundColor Red
    exit 1
}
