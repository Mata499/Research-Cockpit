[CmdletBinding()]
param(
    [Parameter()]
    [string]$ProjectRoot = (Join-Path $PSScriptRoot ".."),

    [Parameter()]
    [ValidateSet("Preview", "Archive", "Delete")]
    [string]$Mode = "Preview",

    [switch]$Force
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

# Windows PowerShell 5.1 treats UTF-8 scripts without a BOM as an ANSI file.
# Keep this file encoded as UTF-8 with BOM and explicitly use UTF-8 for output.
try {
    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [Console]::OutputEncoding = $Utf8NoBom
    $OutputEncoding = $Utf8NoBom
} catch {
    # Encoding setup is best-effort and must never block document cleanup.
}

function Get-ResolvedProjectRoot {
    param([string]$Path)

    $Resolved = Resolve-Path -LiteralPath $Path -ErrorAction Stop
    return $Resolved.ProviderPath.TrimEnd([char[]]@('\', '/'))
}

function Get-ProjectRelativePath {
    param(
        [string]$Root,
        [string]$FullPath
    )

    $Prefix = $Root.TrimEnd([char[]]@('\', '/')) + [System.IO.Path]::DirectorySeparatorChar
    if ($FullPath.StartsWith($Prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $FullPath.Substring($Prefix.Length)
    }

    return $FullPath
}

function Test-LegacyMarkdownName {
    param(
        [string]$Name,
        [string[]]$Patterns
    )

    foreach ($Pattern in $Patterns) {
        if ($Name -like $Pattern) {
            return $true
        }
    }

    return $false
}

function Move-ItemSafely {
    param(
        [System.IO.FileInfo]$Item,
        [string]$DestinationDirectory
    )

    New-Item -ItemType Directory -Force -Path $DestinationDirectory | Out-Null

    $Destination = Join-Path $DestinationDirectory $Item.Name
    if (Test-Path -LiteralPath $Destination) {
        $BaseName = [System.IO.Path]::GetFileNameWithoutExtension($Item.Name)
        $Extension = [System.IO.Path]::GetExtension($Item.Name)
        $Suffix = Get-Date -Format "yyyyMMdd-HHmmss-fff"
        $Destination = Join-Path $DestinationDirectory ("{0}-{1}{2}" -f $BaseName, $Suffix, $Extension)
    }

    Move-Item -LiteralPath $Item.FullName -Destination $Destination -Force
    return $Destination
}

$ProjectRoot = Get-ResolvedProjectRoot -Path $ProjectRoot
$DocsRoot = Join-Path $ProjectRoot "docs"
$Timestamp = Get-Date -Format "yyyyMMdd-HHmmss-fff"
$ArchiveRoot = Join-Path $DocsRoot ("archive\legacy-{0}" -f $Timestamp)

$ProtectedRootMarkdown = @(
    "README.md"
)

$LegacyNamePatterns = @(
    "STAGE2_*.md",
    "STAGE3_*.md",
    "STAGE_B*.md",
    "*_CHANGELOG.md",
    "*_APPLY_AND_VERIFY.md",
    "*_VALIDATION_REPORT.md",
    "*_FIX_README.md",
    "PDF_DRAGDROP_APPLY_AND_VERIFY.md",
    "BUILD_REPORT.md",
    "TEST_REPORT.md",
    "IMPLEMENTATION_STATUS.md",
    "ARCHITECTURE.md",
    "BUILD_WINDOWS.md",
    "PERFORMANCE_REPORT.md"
)

$HistoricalRequirementFiles = @(
    "docs\G_Research_Cockpit_PRD_V2.md",
    "docs\G_Research_Cockpit_UI_Spec.md",
    "docs\PATH_STRUCTURE.md"
)

$GeneratedRootFiles = @(
    "benchmark-results.json"
)

$RootCandidates = @(
    Get-ChildItem -LiteralPath $ProjectRoot -File -Filter "*.md" -ErrorAction Stop |
        Where-Object {
            $_.Name -notin $ProtectedRootMarkdown -and
            (Test-LegacyMarkdownName -Name $_.Name -Patterns $LegacyNamePatterns)
        } |
        Sort-Object Name
)

$RequirementCandidates = @()
foreach ($RelativePath in $HistoricalRequirementFiles) {
    $CandidatePath = Join-Path $ProjectRoot $RelativePath
    if (Test-Path -LiteralPath $CandidatePath -PathType Leaf) {
        $RequirementCandidates += Get-Item -LiteralPath $CandidatePath
    }
}

$GeneratedCandidates = @()
foreach ($RelativePath in $GeneratedRootFiles) {
    $CandidatePath = Join-Path $ProjectRoot $RelativePath
    if (Test-Path -LiteralPath $CandidatePath -PathType Leaf) {
        $GeneratedCandidates += Get-Item -LiteralPath $CandidatePath
    }
}

Write-Host "G Research Cockpit 文档清理" -ForegroundColor Cyan
Write-Host ("项目：{0}" -f $ProjectRoot)
Write-Host ("模式：{0}" -f $Mode)
Write-Host ""

Write-Host ("可归档或删除的根目录遗留 Markdown：{0}" -f $RootCandidates.Count) -ForegroundColor Yellow
foreach ($Item in $RootCandidates) {
    Write-Host ("  - {0}" -f $Item.Name)
}

Write-Host ""
Write-Host ("仅归档、不自动删除的历史需求文档：{0}" -f $RequirementCandidates.Count) -ForegroundColor Yellow
foreach ($Item in $RequirementCandidates) {
    $Relative = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Item.FullName
    Write-Host ("  - {0}" -f $Relative)
}

Write-Host ""
Write-Host ("可移动的根目录生成报告：{0}" -f $GeneratedCandidates.Count) -ForegroundColor Yellow
foreach ($Item in $GeneratedCandidates) {
    Write-Host ("  - {0}" -f $Item.Name)
}

$TotalCandidateCount = $RootCandidates.Count + $RequirementCandidates.Count + $GeneratedCandidates.Count

if ($Mode -eq "Preview") {
    Write-Host ""
    if ($TotalCandidateCount -eq 0) {
        Write-Host "没有发现需要处理的遗留文档。" -ForegroundColor Green
    } else {
        Write-Host "仅预览，未修改任何文件。" -ForegroundColor Green
    }
    exit 0
}

if ($Mode -eq "Delete" -and -not $Force.IsPresent) {
    throw "Delete 模式会永久删除安全范围内的根目录遗留文档。请确认后增加 -Force。历史 PRD、UI 和路径规范仍只会归档。"
}

if ($TotalCandidateCount -eq 0) {
    Write-Host ""
    Write-Host "没有发现需要处理的遗留文档。" -ForegroundColor Green
    exit 0
}

$RootArchive = Join-Path $ArchiveRoot "root-stage-history"
$RequirementArchive = Join-Path $ArchiveRoot "requirements-v2"
$ReportArchive = Join-Path $ArchiveRoot "generated-reports"

New-Item -ItemType Directory -Force -Path $ArchiveRoot | Out-Null

$Manifest = [ordered]@{
    mode = $Mode
    createdAt = (Get-Date).ToUniversalTime().ToString("o")
    projectRoot = $ProjectRoot
    archived = @()
    deleted = @()
}

foreach ($Item in $RootCandidates) {
    $Relative = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Item.FullName

    if ($Mode -eq "Delete") {
        Remove-Item -LiteralPath $Item.FullName -Force
        $Manifest.deleted += $Relative
    } else {
        $Destination = Move-ItemSafely -Item $Item -DestinationDirectory $RootArchive
        $Manifest.archived += [ordered]@{
            source = $Relative
            destination = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Destination
        }
    }
}

foreach ($Item in $RequirementCandidates) {
    $Relative = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Item.FullName
    $Destination = Move-ItemSafely -Item $Item -DestinationDirectory $RequirementArchive
    $Manifest.archived += [ordered]@{
        source = $Relative
        destination = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Destination
    }
}

foreach ($Item in $GeneratedCandidates) {
    $Relative = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Item.FullName
    $Destination = Move-ItemSafely -Item $Item -DestinationDirectory $ReportArchive
    $Manifest.archived += [ordered]@{
        source = $Relative
        destination = Get-ProjectRelativePath -Root $ProjectRoot -FullPath $Destination
    }
}

$ManifestPath = Join-Path $ArchiveRoot "cleanup-manifest.json"
$ManifestJson = $Manifest | ConvertTo-Json -Depth 8
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ManifestPath, $ManifestJson, $Utf8NoBom)

Write-Host ""
Write-Host "文档清理完成。" -ForegroundColor Green
Write-Host ("归档目录：{0}" -f $ArchiveRoot)
Write-Host ("清单：{0}" -f $ManifestPath)
Write-Host "项目根目录应只保留 README.md。"
