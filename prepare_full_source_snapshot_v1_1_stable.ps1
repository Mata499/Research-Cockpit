[CmdletBinding()]
param(
    [string]$ProjectRoot = "D:\Research-Cockpit",
    [string]$OutputDir = "D:\Research-Cockpit-Snapshots"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Normalize-FullPath {
    param([Parameter(Mandatory = $true)][string]$Path)
    return [System.IO.Path]::GetFullPath($Path).TrimEnd('\', '/')
}

function Test-ExcludedDirectory {
    param([Parameter(Mandatory = $true)][string]$RelativePath)

    $relative = $RelativePath.Replace('/', '\').Trim('\')
    $lower = $relative.ToLowerInvariant()
    $segments = $lower -split '\\'

    $rootDirectories = @(
        "node_modules",
        "dist",
        ".git",
        ".idea",
        ".vs",
        ".cache",
        "coverage",
        "data",
        "backup",
        "backups",
        "logs",
        "cache",
        "temp",
        "tmp",
        "exports",
        "snapshots",
        "_snapshots",
        "artifacts",
        "archive"
    )

    if ($rootDirectories -contains $lower) {
        return $true
    }

    if (
        $segments -contains "node_modules" -or
        $segments -contains ".git" -or
        $segments -contains "target"
    ) {
        return $true
    }

    if (
        $lower -eq "src-tauri\gen" -or
        $lower.StartsWith("src-tauri\gen\")
    ) {
        return $true
    }

    $leaf = if ($segments.Count -gt 0) { $segments[-1] } else { $lower }
    if (
        $leaf -eq "source-snapshots" -or
        $leaf -eq "source_snapshots" -or
        $leaf -eq "full-source-snapshots" -or
        $leaf -eq "full_source_snapshots"
    ) {
        return $true
    }

    return $false
}

function Test-ExcludedFile {
    param([Parameter(Mandatory = $true)][string]$RelativePath)

    $relative = $RelativePath.Replace('/', '\')
    $lowerName = [System.IO.Path]::GetFileName($relative).ToLowerInvariant()

    if (
        $lowerName.EndsWith(".log") -or
        $lowerName.EndsWith(".tmp") -or
        $lowerName.EndsWith(".temp") -or
        $lowerName.EndsWith(".bak") -or
        $lowerName.EndsWith("~") -or
        $lowerName.EndsWith(".tsbuildinfo")
    ) {
        return $true
    }

    if (
        $lowerName.EndsWith(".db") -or
        $lowerName.EndsWith(".sqlite") -or
        $lowerName.EndsWith(".sqlite3") -or
        $lowerName.EndsWith(".db-wal") -or
        $lowerName.EndsWith(".db-shm") -or
        $lowerName.EndsWith(".sqlite-wal") -or
        $lowerName.EndsWith(".sqlite-shm")
    ) {
        return $true
    }

    if (
        $lowerName.EndsWith(".zip") -or
        $lowerName.EndsWith(".7z") -or
        $lowerName.EndsWith(".rar") -or
        $lowerName.EndsWith(".tar") -or
        $lowerName.EndsWith(".gz")
    ) {
        return $true
    }

    if ($lowerName -eq ".env") {
        return $true
    }

    if (
        $lowerName.StartsWith(".env.") -and
        $lowerName -ne ".env.example" -and
        $lowerName -ne ".env.template" -and
        $lowerName -ne ".env.sample"
    ) {
        return $true
    }

    $privateExtensions = @(
        ".pem", ".key", ".pfx", ".p12", ".jks", ".keystore", ".kdbx"
    )
    $extension = [System.IO.Path]::GetExtension($lowerName)
    if ($privateExtensions -contains $extension) {
        return $true
    }

    $sensitiveNames = @(
        "credentials.json",
        "credential.json",
        "secrets.json",
        "secret.json",
        "token.json",
        "tokens.json"
    )

    if ($sensitiveNames -contains $lowerName) {
        return $true
    }

    if ($lowerName.StartsWith("client_secret") -and $lowerName.EndsWith(".json")) {
        return $true
    }

    if ($lowerName.StartsWith("service-account") -and $lowerName.EndsWith(".json")) {
        return $true
    }

    return $false
}

$projectRootFull = Normalize-FullPath -Path $ProjectRoot
$outputDirFull = Normalize-FullPath -Path $OutputDir

if (-not (Test-Path -LiteralPath $projectRootFull -PathType Container)) {
    throw "ProjectRoot does not exist: $projectRootFull"
}

$requiredFiles = @(
    "package.json",
    "package-lock.json",
    "src-tauri\Cargo.toml",
    "src-tauri\Cargo.lock",
    "src-tauri\tauri.conf.json",
    "scripts\run_v1_1_release_validation.ps1"
)

foreach ($required in $requiredFiles) {
    $requiredPath = Join-Path $projectRootFull $required
    if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf)) {
        throw "Required v1.1.0 source file is missing: $required"
    }
}

New-Item -ItemType Directory -Path $outputDirFull -Force | Out-Null

$migrationFiles = @(Get-ChildItem -LiteralPath (Join-Path $projectRootFull "src-tauri\migrations") -File -Filter "*.sql" | Sort-Object Name)
if ($migrationFiles.Count -eq 0) {
    throw "No SQLite migration files were found."
}
$migrationVersions = @($migrationFiles | ForEach-Object {
    if ($_.BaseName -notmatch '^(\d{3})_') { throw "Invalid migration filename: $($_.Name)" }
    [int]$Matches[1]
})
for ($index = 0; $index -lt $migrationVersions.Count; $index++) {
    $expected = $index + 1
    if ($migrationVersions[$index] -ne $expected) {
        throw "SQLite migrations are not contiguous at version $expected."
    }
}
$latestMigrationNumber = $migrationVersions[-1]
$latestMigration = "{0:D3}" -f $latestMigrationNumber

$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$zipName = "G_Research_Cockpit_Full_Source_v1_1_0_Stable_$timestamp.zip"
$zipPath = Join-Path $outputDirFull $zipName
$shaPath = "$zipPath.sha256.txt"

$driveRoot = [System.IO.Path]::GetPathRoot($projectRootFull)
$stageDir = Join-Path $driveRoot ("GRC_SNAP_TMP_" + $timestamp)

$included = New-Object System.Collections.Generic.List[string]
$excluded = New-Object System.Collections.Generic.List[string]
$errors = New-Object System.Collections.Generic.List[string]

try {
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

    $rootPrefix = $projectRootFull + [System.IO.Path]::DirectorySeparatorChar

    Write-Host ""
    Write-Host "G Research Cockpit v1.1.0 Stable - Full Source Snapshot" -ForegroundColor Cyan
    Write-Host "Project : $projectRootFull"
    Write-Host "Output  : $zipPath"
    Write-Host "Stage   : $stageDir"
    Write-Host ""

    $pending = New-Object System.Collections.Generic.Stack[System.IO.DirectoryInfo]
    $pending.Push((Get-Item -LiteralPath $projectRootFull))

    while ($pending.Count -gt 0) {
        $directory = $pending.Pop()

        $entries = @()
        try {
            $entries = @(Get-ChildItem -LiteralPath $directory.FullName -Force -ErrorAction Stop)
        }
        catch {
            $errors.Add("$($directory.FullName)`t$($_.Exception.Message)") | Out-Null
            continue
        }

        foreach ($entry in $entries) {
            try {
                $entryFull = Normalize-FullPath -Path $entry.FullName

                if (
                    $entryFull.Equals($outputDirFull, [System.StringComparison]::OrdinalIgnoreCase) -or
                    $entryFull.StartsWith(
                        $outputDirFull + [System.IO.Path]::DirectorySeparatorChar,
                        [System.StringComparison]::OrdinalIgnoreCase
                    )
                ) {
                    $excluded.Add("$($entry.FullName) [snapshot output]") | Out-Null
                    continue
                }

                if (-not $entry.FullName.StartsWith(
                    $rootPrefix,
                    [System.StringComparison]::OrdinalIgnoreCase
                )) {
                    continue
                }

                $relative = $entry.FullName.Substring($rootPrefix.Length)

                if ($entry.PSIsContainer) {
                    if (($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                        $excluded.Add("$relative\ [reparse directory]") | Out-Null
                        continue
                    }

                    if (Test-ExcludedDirectory -RelativePath $relative) {
                        $excluded.Add("$relative\ [excluded directory]") | Out-Null
                        continue
                    }

                    $pending.Push([System.IO.DirectoryInfo]$entry)
                    continue
                }

                if (($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                    $excluded.Add("$relative [reparse file]") | Out-Null
                    continue
                }

                if (Test-ExcludedFile -RelativePath $relative) {
                    $excluded.Add($relative) | Out-Null
                    continue
                }

                $target = Join-Path $stageDir $relative
                $targetParent = Split-Path -Parent $target

                if (-not (Test-Path -LiteralPath $targetParent)) {
                    New-Item -ItemType Directory -Path $targetParent -Force | Out-Null
                }

                Copy-Item -LiteralPath $entry.FullName -Destination $target -Force -ErrorAction Stop
                $included.Add($relative) | Out-Null
            }
            catch {
                $errors.Add("$($entry.FullName)`t$($_.Exception.Message)") | Out-Null
            }
        }
    }

    $infoPath = Join-Path $stageDir "SNAPSHOT_INFO.md"
    $info = @"
# G Research Cockpit Full Source Snapshot

- Generated: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss")
- Source baseline: v1.1.0 Stable
- Expected SQLite schema: $latestMigrationNumber
- Latest migration: $latestMigration
- Project root on source machine: `$projectRootFull`
- Included project files: $($included.Count)
- Excluded items: $($excluded.Count)
- Traversal/copy errors: $($errors.Count)

## Included

- React / TypeScript source
- Rust source
- SQLite migrations 001-$latestMigration
- tests
- validation/release scripts
- documentation
- package.json / package-lock.json
- Cargo.toml / Cargo.lock
- Tauri configuration and source assets

## Excluded

- node_modules
- src-tauri/target
- src-tauri/gen
- dist
- .git
- artifacts and generated release output
- runtime SQLite databases
- user data
- backup/archive packages
- logs, temporary files and TypeScript build-info caches
- local .env files
- private keys / signing material
- exported credential/token JSON files
- reparse-point directories/files

## Important

This archive is a source-only snapshot. Runtime user data, credentials,
mail tokens, build output and installers are intentionally excluded.
"@
    Set-Content -LiteralPath $infoPath -Value $info -Encoding UTF8

    $excludedPath = Join-Path $stageDir "SNAPSHOT_EXCLUDED_PATHS.txt"
    $excluded | Sort-Object | Set-Content -LiteralPath $excludedPath -Encoding UTF8

    $errorPath = Join-Path $stageDir "SNAPSHOT_TRAVERSAL_ERRORS.txt"
    if ($errors.Count -eq 0) {
        "No traversal or copy errors." | Set-Content -LiteralPath $errorPath -Encoding UTF8
    }
    else {
        $errors | Set-Content -LiteralPath $errorPath -Encoding UTF8
    }

    $manifestPath = Join-Path $stageDir "SNAPSHOT_FILE_MANIFEST.sha256"
    $manifestLines = New-Object System.Collections.Generic.List[string]

    $stagePrefix = (Normalize-FullPath -Path $stageDir) +
        [System.IO.Path]::DirectorySeparatorChar

    $stageFiles = Get-ChildItem -LiteralPath $stageDir -File -Recurse -Force |
        Where-Object { $_.FullName -ne $manifestPath } |
        Sort-Object FullName

    foreach ($stageFile in $stageFiles) {
        $relative = $stageFile.FullName.Substring($stagePrefix.Length).Replace('\', '/')
        $hash = (Get-FileHash -LiteralPath $stageFile.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $manifestLines.Add("$hash  $relative") | Out-Null
    }

    $manifestLines | Set-Content -LiteralPath $manifestPath -Encoding ASCII

    Add-Type -AssemblyName System.IO.Compression.FileSystem

    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -LiteralPath $zipPath -Force
    }

    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $stageDir,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )

    $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    "$zipHash  $zipName" | Set-Content -LiteralPath $shaPath -Encoding ASCII

    $zipInfo = Get-Item -LiteralPath $zipPath

    Write-Host ""
    if ($errors.Count -eq 0) {
        Write-Host "Snapshot completed successfully." -ForegroundColor Green
    }
    else {
        Write-Host "Snapshot completed WITH ERRORS. Do not mark this snapshot Stable." -ForegroundColor Red
    }
    Write-Host "Included : $($included.Count) project files"
    Write-Host "Excluded : $($excluded.Count) items"
    Write-Host "Errors   : $($errors.Count)"
    Write-Host "ZIP      : $zipPath"
    Write-Host "Size     : $([Math]::Round($zipInfo.Length / 1MB, 2)) MB"
    Write-Host "SHA-256  : $zipHash"
    Write-Host "SHA file : $shaPath"
    Write-Host ""

    if ($errors.Count -gt 0) {
        throw "Source snapshot contains $($errors.Count) traversal/copy error(s). See SNAPSHOT_TRAVERSAL_ERRORS.txt inside the ZIP."
    }
}
finally {
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
