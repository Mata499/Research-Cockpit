[CmdletBinding()]
param(
    [Parameter(Mandatory = $false)]
    [string]$ProjectRoot = "D:\Research-Cockpit",

    [Parameter(Mandatory = $false)]
    [string]$OutputDirectory = "",

    [Parameter(Mandatory = $false)]
    [switch]$IncludeDocs
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Utf8Bom = New-Object System.Text.UTF8Encoding($true)
[Console]::InputEncoding = $Utf8Bom
[Console]::OutputEncoding = $Utf8Bom
$OutputEncoding = $Utf8Bom

function Write-Utf8File {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Content
    )
    [System.IO.File]::WriteAllText($Path, $Content, $Utf8Bom)
}

function Get-RelativePathSafe {
    param(
        [Parameter(Mandatory = $true)][string]$BasePath,
        [Parameter(Mandatory = $true)][string]$FullPath
    )
    $baseUri = New-Object System.Uri(($BasePath.TrimEnd('\') + '\'))
    $fileUri = New-Object System.Uri($FullPath)
    return [System.Uri]::UnescapeDataString(
        $baseUri.MakeRelativeUri($fileUri).ToString()
    ).Replace('/', '\')
}

$ProjectRoot = [System.IO.Path]::GetFullPath($ProjectRoot)
if (-not (Test-Path -LiteralPath $ProjectRoot -PathType Container)) {
    throw "项目目录不存在：$ProjectRoot"
}

$RequiredFiles = @(
    "package.json",
    "package-lock.json",
    "src-tauri\Cargo.toml",
    "src-tauri\Cargo.lock",
    "src-tauri\tauri.conf.json"
)
$Missing = @(
    $RequiredFiles | Where-Object {
        -not (Test-Path -LiteralPath (Join-Path $ProjectRoot $_) -PathType Leaf)
    }
)
if ($Missing.Count -gt 0) {
    throw "当前目录不像完整项目，缺少：$($Missing -join ', ')"
}

if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    $OutputDirectory = Join-Path $ProjectRoot "artifacts\source-snapshots"
}
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

$Stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$SnapshotName = "G_Research_Cockpit_Current_Source_E2_$Stamp"
$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) $SnapshotName
$ZipPath = Join-Path $OutputDirectory ($SnapshotName + ".zip")

if (Test-Path -LiteralPath $TempRoot) {
    Remove-Item -LiteralPath $TempRoot -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $TempRoot | Out-Null

$ExcludedDirectoryNames = @(
    ".git",
    ".idea",
    ".vscode",
    "node_modules",
    "dist",
    "target",
    "artifacts",
    "coverage",
    ".turbo",
    ".cache",
    "__pycache__"
)
$ExcludedExtensions = @(
    ".zip", ".7z", ".rar", ".msi", ".exe", ".pdb", ".dmp", ".log", ".bak"
)
$ExcludedFilePatterns = @(
    "*.before-*.bak",
    "*.encoding-error.bak",
    "*.count-error.bak",
    "*.summary-error.bak",
    "*.tmp",
    "*.partial"
)

$TopLevelFiles = @(
    ".gitignore",
    "README.md",
    "package.json",
    "package-lock.json",
    "index.html",
    "tsconfig.json",
    "tsconfig.app.json",
    "tsconfig.node.json",
    "vite.config.ts",
    "vitest.config.ts"
)
$TopLevelDirectories = @("src", "src-tauri", "scripts")
if ($IncludeDocs) {
    $TopLevelDirectories += "docs"
}

$FilesToCopy = New-Object System.Collections.Generic.List[System.IO.FileInfo]
foreach ($RelativeFile in $TopLevelFiles) {
    $FullPath = Join-Path $ProjectRoot $RelativeFile
    if (Test-Path -LiteralPath $FullPath -PathType Leaf) {
        $FilesToCopy.Add((Get-Item -LiteralPath $FullPath)) | Out-Null
    }
}

foreach ($RelativeDirectory in $TopLevelDirectories) {
    $DirectoryPath = Join-Path $ProjectRoot $RelativeDirectory
    if (-not (Test-Path -LiteralPath $DirectoryPath -PathType Container)) {
        continue
    }

    Get-ChildItem -LiteralPath $DirectoryPath -Recurse -File -Force | ForEach-Object {
        $Relative = Get-RelativePathSafe -BasePath $ProjectRoot -FullPath $_.FullName
        $Segments = @($Relative -split '[\\/]')
        $HasExcludedDirectory = $false
        foreach ($Segment in $Segments) {
            if ($ExcludedDirectoryNames -contains $Segment) {
                $HasExcludedDirectory = $true
                break
            }
        }
        if ($HasExcludedDirectory) { return }
        if ($ExcludedExtensions -contains $_.Extension.ToLowerInvariant()) { return }
        foreach ($Pattern in $ExcludedFilePatterns) {
            if ($_.Name -like $Pattern) { return }
        }
        $FilesToCopy.Add($_) | Out-Null
    }
}

$UniqueFiles = @(
    $FilesToCopy |
        Sort-Object FullName -Unique
)
if ($UniqueFiles.Count -eq 0) {
    throw "没有找到可打包的源码文件"
}

$Copied = 0
$TotalBytes = [int64]0
foreach ($File in $UniqueFiles) {
    $Relative = Get-RelativePathSafe -BasePath $ProjectRoot -FullPath $File.FullName
    $Target = Join-Path $TempRoot $Relative
    $TargetDirectory = Split-Path -Parent $Target
    New-Item -ItemType Directory -Force -Path $TargetDirectory | Out-Null
    Copy-Item -LiteralPath $File.FullName -Destination $Target -Force
    $Copied++
    $TotalBytes += $File.Length
}

$GitStatus = "Git unavailable or repository not initialized."
$GitCommit = ""
$GitCommand = Get-Command git -ErrorAction SilentlyContinue
if ($null -ne $GitCommand -and (Test-Path -LiteralPath (Join-Path $ProjectRoot ".git"))) {
    try {
        $GitCommit = (& git -C $ProjectRoot rev-parse HEAD 2>$null | Out-String).Trim()
        $GitStatus = (& git -C $ProjectRoot status --short 2>$null | Out-String).Trim()
        if ([string]::IsNullOrWhiteSpace($GitStatus)) {
            $GitStatus = "Working tree clean."
        }
    }
    catch {
        $GitStatus = "Git status collection failed: $($_.Exception.Message)"
    }
}

$ToolLines = New-Object System.Collections.Generic.List[string]
foreach ($Tool in @("node", "npm", "cargo", "rustc", "python")) {
    $Command = Get-Command $Tool -ErrorAction SilentlyContinue
    if ($null -eq $Command) {
        $ToolLines.Add(("{0}: not found" -f $Tool)) | Out-Null
        continue
    }
    try {
        $Version = (& $Command.Source --version 2>&1 | Select-Object -First 1 | Out-String).Trim()
        $ToolLines.Add(("{0}: {1}" -f $Tool, $Version)) | Out-Null
    }
    catch {
        $ToolLines.Add(("{0}: version check failed" -f $Tool)) | Out-Null
    }
}

$Manifest = @"
G Research Cockpit E2 source snapshot
Created: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss zzz")
Project root: $ProjectRoot
File count: $Copied
Uncompressed bytes: $TotalBytes
Docs included: $([bool]$IncludeDocs)
Git commit: $GitCommit

Toolchain:
$($ToolLines -join "`r`n")

Git status:
$GitStatus

Security exclusions:
- Application data directory and user PDFs are not included.
- node_modules, dist, target, artifacts and build logs are not included.
- installers, executables, archives, backups and temporary files are not included.
- Passwords, OAuth tokens and Windows Credential Manager contents are not collected.
"@
Write-Utf8File -Path (Join-Path $TempRoot "SOURCE_SNAPSHOT_MANIFEST.txt") -Content $Manifest

Add-Type -AssemblyName System.IO.Compression.FileSystem
if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $TempRoot,
    $ZipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)

$Hash = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$HashPath = $ZipPath + ".sha256"
Write-Utf8File -Path $HashPath -Content ("$Hash  " + [System.IO.Path]::GetFileName($ZipPath) + "`r`n")

Remove-Item -LiteralPath $TempRoot -Recurse -Force

Write-Host ""
Write-Host "E2 当前源码快照已生成" -ForegroundColor Green
Write-Host "源码包：$ZipPath"
Write-Host "校验值：$HashPath"
Write-Host "文件数：$Copied"
Write-Host "SHA-256：$Hash"
Write-Host ""
Write-Host "请上传生成的 ZIP。不要上传 dataRoot、PDF、邮箱密码或 OAuth 令牌。" -ForegroundColor Yellow
