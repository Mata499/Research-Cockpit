[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$BundleId
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Get-NormalizedPath {
    param([Parameter(Mandatory = $true)][string]$Path)

    return [System.IO.Path]::GetFullPath($Path).TrimEnd([char[]]"\/")
}

try {
    $configCandidates = @()
    if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) {
        $configCandidates += Join-Path (Join-Path $env:APPDATA $BundleId) "bootstrap.json"
        $configCandidates += Join-Path (Join-Path $env:APPDATA $BundleId) "bootstrap.json.backup"
    }
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $configCandidates += Join-Path (Join-Path $env:LOCALAPPDATA $BundleId) "bootstrap.json"
        $configCandidates += Join-Path (Join-Path $env:LOCALAPPDATA $BundleId) "bootstrap.json.backup"
    }

    $bootstrapPath = $configCandidates |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1

    if ([string]::IsNullOrWhiteSpace([string]$bootstrapPath)) {
        Write-Output "No bootstrap configuration was found. There is no external data root to remove."
        exit 0
    }

    $bootstrap = Get-Content -LiteralPath $bootstrapPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $dataRootValue = [string]$bootstrap.dataRoot
    if ([string]::IsNullOrWhiteSpace($dataRootValue)) {
        Write-Output "The bootstrap configuration does not contain a data root."
        exit 0
    }

    $dataRoot = Get-NormalizedPath -Path $dataRootValue
    $driveRoot = Get-NormalizedPath -Path ([System.IO.Path]::GetPathRoot($dataRoot))
    if ($dataRoot -eq $driveRoot) {
        throw "Refusing to delete a drive root: $dataRoot"
    }

    $protectedPaths = @(
        [Environment]::GetFolderPath("UserProfile"),
        [Environment]::GetFolderPath("MyDocuments"),
        [Environment]::GetFolderPath("Desktop"),
        $env:APPDATA,
        $env:LOCALAPPDATA
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }

    foreach ($protectedPath in $protectedPaths) {
        if ($dataRoot -eq (Get-NormalizedPath -Path $protectedPath)) {
            throw "Refusing to delete a protected user directory: $dataRoot"
        }
    }

    if (-not (Test-Path -LiteralPath $dataRoot -PathType Container)) {
        Write-Output "The configured data root no longer exists: $dataRoot"
        exit 0
    }

    $databasePath = Join-Path $dataRoot "database\g_research_cockpit.db"
    $knownDirectories = @(
        "projects",
        "knowledge",
        "mail",
        "backups",
        "exports",
        "trash",
        "cache"
    ) | Where-Object { Test-Path -LiteralPath (Join-Path $dataRoot $_) -PathType Container }

    if (-not (Test-Path -LiteralPath $databasePath -PathType Leaf) -and @($knownDirectories).Count -lt 3) {
        throw "The configured directory does not look like a G Research Cockpit data root: $dataRoot"
    }

    Remove-Item -LiteralPath $dataRoot -Recurse -Force
    if (Test-Path -LiteralPath $dataRoot) {
        throw "The data root still exists after deletion: $dataRoot"
    }

    Write-Output "Removed the external G Research Cockpit data root: $dataRoot"
    exit 0
}
catch {
    Write-Error $_
    exit 1
}
