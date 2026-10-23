[CmdletBinding()]
param(
    [string]$ProjectRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path,
    [switch]$InstallDependencies,
    [switch]$SkipPdfRegression
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Resolve-Application {
    param([Parameter(Mandatory = $true)][string[]]$Candidates)

    foreach ($Candidate in $Candidates) {
        $Command = Get-Command $Candidate -ErrorAction SilentlyContinue
        if ($null -ne $Command) {
            if ($Command.Source) { return $Command.Source }
            if ($Command.Path) { return $Command.Path }
        }
    }
    throw ("Executable not found: {0}" -f ($Candidates -join ", "))
}

function Assert-ChildPath {
    param(
        [Parameter(Mandatory = $true)][string]$Parent,
        [Parameter(Mandatory = $true)][string]$Child
    )

    $ParentFull = [System.IO.Path]::GetFullPath($Parent).TrimEnd([char[]]"\\/")
    $ChildFull = [System.IO.Path]::GetFullPath($Child).TrimEnd([char[]]"\\/")
    $Prefix = $ParentFull + [System.IO.Path]::DirectorySeparatorChar
    if (-not $ChildFull.StartsWith($Prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw ("Refusing to modify path outside the project root: {0}" -f $ChildFull)
    }
    $Current = $ChildFull
    while ($Current -ne $ParentFull) {
        if (Test-Path -LiteralPath $Current) {
            if ((Get-Item -LiteralPath $Current -Force).Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
                throw ("Refusing to modify a linked path: {0}" -f $Current)
            }
        }
        $Current = [System.IO.Path]::GetDirectoryName($Current)
    }
}

try {
    $ResolvedRoot = (Resolve-Path -LiteralPath $ProjectRoot).Path
    Set-Location -LiteralPath $ResolvedRoot

    $PowerShell = Resolve-Application @("powershell.exe", "powershell")
    $Python = Resolve-Application @("python.exe", "python")
    $SchemaOutput = & $Python (Join-Path $ResolvedRoot "scripts\project_schema.py") --project-root $ResolvedRoot
    $SchemaVersion = 0
    if ($LASTEXITCODE -ne 0 -or -not [int]::TryParse(($SchemaOutput -join "").Trim(), [ref]$SchemaVersion)) {
        throw "Cannot determine the current database schema version."
    }

    $RunningApp = @(Get-Process -Name "g-research-cockpit" -ErrorAction SilentlyContinue)
    if ($RunningApp.Count -gt 0) {
        $ProcessIds = ($RunningApp | ForEach-Object { $_.Id }) -join ", "
        throw ("g-research-cockpit.exe is still running (PID: {0}). Close the application before the final release build." -f $ProcessIds)
    }

    $Package = Get-Content -LiteralPath (Join-Path $ResolvedRoot "package.json") -Raw | ConvertFrom-Json
    $Tauri = Get-Content -LiteralPath (Join-Path $ResolvedRoot "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
    $Version = [string]$Package.version
    if ([string]::IsNullOrWhiteSpace($Version)) {
        throw "package.json does not contain a version."
    }
    if ([string]$Tauri.version -ne $Version) {
        throw ("package.json and tauri.conf.json versions do not match: {0} vs {1}" -f $Version, $Tauri.version)
    }

    $BundleRoot = Join-Path $ResolvedRoot "src-tauri\target\release\bundle"
    $ReleaseBase = Join-Path $ResolvedRoot "dist\release"
    $ReleaseRoot = Join-Path $ReleaseBase ("v{0}" -f $Version)
    $PreviousOutputs = Join-Path $ResolvedRoot ("artifacts\release-staging\{0}-{1}" -f (Get-Date -Format "yyyyMMdd-HHmmss"), [guid]::NewGuid().ToString("N"))
    Assert-ChildPath -Parent $ResolvedRoot -Child $BundleRoot
    Assert-ChildPath -Parent $ResolvedRoot -Child $ReleaseRoot
    Assert-ChildPath -Parent $ResolvedRoot -Child $PreviousOutputs

    Write-Host "G Research Cockpit final Windows release build" -ForegroundColor Cyan
    Write-Host ("Project: {0}" -f $ResolvedRoot)
    Write-Host ("Version: {0}" -f $Version)
    Write-Host ("Release directory: {0}" -f $ReleaseRoot)

    Write-Host ""
    Write-Host "==> Windows environment preflight" -ForegroundColor Cyan
    & $PowerShell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $ResolvedRoot "scripts\check_windows.ps1")
    if ($LASTEXITCODE -ne 0) {
        throw ("Windows environment preflight failed with exit code {0}" -f $LASTEXITCODE)
    }

    if ($InstallDependencies) {
        $Npm = Resolve-Application @("npm.cmd", "npm.exe", "npm")
        Write-Host ""
        Write-Host "==> Install locked frontend dependencies" -ForegroundColor Cyan
        & $Npm ci
        if ($LASTEXITCODE -ne 0) {
            throw ("npm ci failed with exit code {0}" -f $LASTEXITCODE)
        }
    }

    Write-Host ""
    Write-Host "==> Preserve previous installers before building" -ForegroundColor Cyan
    # Vite empties dist during the build. Keep previous releases outside dist
    # until the new installers have passed independent verification.
    New-Item -ItemType Directory -Force -Path $PreviousOutputs | Out-Null
    if (Test-Path -LiteralPath $BundleRoot) {
        Move-Item -LiteralPath $BundleRoot -Destination (Join-Path $PreviousOutputs "bundle")
    }
    if (Test-Path -LiteralPath $ReleaseBase) {
        Assert-ChildPath -Parent $ResolvedRoot -Child $ReleaseBase
        Move-Item -LiteralPath $ReleaseBase -Destination (Join-Path $PreviousOutputs "releases")
    }
    Write-Host ("Previous outputs (retained): {0}" -f $PreviousOutputs)

    Write-Host ""
    Write-Host "==> Run complete v1.1 validation and build installers" -ForegroundColor Cyan
    $ValidationArgs = @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", (Join-Path $ResolvedRoot "scripts\run_v1_1_release_validation.ps1"),
        "-ProjectRoot", $ResolvedRoot,
        "-BuildInstaller"
    )
    if ($SkipPdfRegression) {
        $ValidationArgs += "-SkipPdfRegression"
    }
    & $PowerShell @ValidationArgs
    if ($LASTEXITCODE -ne 0) {
        throw ("v1.1 release validation failed with exit code {0}" -f $LASTEXITCODE)
    }

    if (-not (Test-Path -LiteralPath $BundleRoot -PathType Container)) {
        throw ("Tauri build completed but bundle directory was not found: {0}" -f $BundleRoot)
    }

    $Artifacts = @(
        Get-ChildItem -LiteralPath $BundleRoot -Recurse -File |
            Where-Object { $_.Extension.ToLowerInvariant() -in @(".exe", ".msi", ".zip") } |
            Sort-Object FullName
    )
    if ($Artifacts.Count -eq 0) {
        throw ("No EXE, MSI, or ZIP release artifacts were found under: {0}" -f $BundleRoot)
    }

    New-Item -ItemType Directory -Force -Path $ReleaseRoot | Out-Null

    $SeenNames = @{}
    $ManifestItems = @()
    $SumLines = @()
    foreach ($Artifact in $Artifacts) {
        if ($SeenNames.ContainsKey($Artifact.Name)) {
            throw ("Duplicate release artifact file name from different bundle folders: {0}" -f $Artifact.Name)
        }
        $SeenNames[$Artifact.Name] = $true

        $Destination = Join-Path $ReleaseRoot $Artifact.Name
        Copy-Item -LiteralPath $Artifact.FullName -Destination $Destination -Force
        $Copied = Get-Item -LiteralPath $Destination
        $Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Destination).Hash.ToLowerInvariant()
        $RelativeSource = $Artifact.FullName.Substring($BundleRoot.Length).TrimStart([char[]]"\\/") -replace "\\", "/"
        $ManifestItems += [ordered]@{
            file = $Artifact.Name
            sourceRelativePath = $RelativeSource
            sizeBytes = [int64]$Copied.Length
            sha256 = $Hash
        }
        $SumLines += ("{0}  {1}" -f $Hash, $Artifact.Name)
    }

    $Manifest = [ordered]@{
        formatVersion = 1
        product = "G Research Cockpit"
        version = $Version
        schemaVersion = $SchemaVersion
        bundleIdentifier = [string]$Tauri.identifier
        channel = "stable"
        builtAt = (Get-Date).ToUniversalTime().ToString("o")
        artifacts = @($ManifestItems)
    }

    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $ManifestJson = ConvertTo-Json -InputObject $Manifest -Depth 8
    [System.IO.File]::WriteAllText((Join-Path $ReleaseRoot "release-manifest.json"), $ManifestJson, $Utf8NoBom)
    [System.IO.File]::WriteAllLines((Join-Path $ReleaseRoot "SHA256SUMS.txt"), [string[]]$SumLines, $Utf8NoBom)

    Write-Host ""
    Write-Host "==> Verify packaged release artifacts" -ForegroundColor Cyan
    & $Python `
        (Join-Path $ResolvedRoot "scripts\verify_release_artifacts.py") `
        --project-root $ResolvedRoot `
        --release-dir $ReleaseRoot
    if ($LASTEXITCODE -ne 0) {
        throw ("Release artifact verification failed with exit code {0}" -f $LASTEXITCODE)
    }

    Write-Host ""
    Write-Host "FINAL WINDOWS RELEASE BUILD PASSED" -ForegroundColor Green
    Write-Host ("Release directory: {0}" -f $ReleaseRoot)
    Write-Host ("Manifest: {0}" -f (Join-Path $ReleaseRoot "release-manifest.json"))
    Write-Host ("SHA-256 list: {0}" -f (Join-Path $ReleaseRoot "SHA256SUMS.txt"))
    Write-Host ("Previous outputs may now be reviewed and removed: {0}" -f $PreviousOutputs)
    exit 0
}
catch {
    Write-Host ""
    Write-Host ("FINAL WINDOWS RELEASE BUILD FAILED: {0}" -f $_.Exception.Message) -ForegroundColor Red
    exit 1
}
