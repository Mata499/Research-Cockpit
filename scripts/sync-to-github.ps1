<#
.SYNOPSIS
    Commit tracked working-tree changes and push them to origin.

.DESCRIPTION
    Verifies the current branch matches TargetBranch (default: main), stages tracked
    changes (or all changes only when -IncludeUntracked is passed), commits them,
    and pushes without force-pushing or rewriting history.

    This file is intentionally ASCII-only: Windows PowerShell 5.1 reads
    BOM-less .ps1 files as ANSI, so non-ASCII text would break parsing.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-to-github.ps1 "fix: restore compose body"

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-to-github.ps1 -Message "feat: add helper" -IncludeUntracked
#>
param(
    [Parameter(Position = 0)]
    [string] $Message = "",
    [string] $TargetBranch = "main",
    [switch] $IncludeUntracked
)

# Native commands must not raise terminating errors on stderr output,
# otherwise PowerShell 5.1 turns `git push` progress into a hard failure.
$ErrorActionPreference = 'Continue'

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

$null = git rev-parse --is-inside-work-tree 2>$null
if ($LASTEXITCODE -ne 0) {
    Write-Host "Not a git repository: $repoRoot" -ForegroundColor Red
    exit 1
}

$currentBranch = (git rev-parse --abbrev-ref HEAD 2>$null).Trim()
if ($LASTEXITCODE -ne 0 -or $currentBranch -ne $TargetBranch) {
    Write-Host "Current branch is '$currentBranch', expected '$TargetBranch'. Aborting push." -ForegroundColor Red
    exit 1
}

$untracked = git ls-files --others --exclude-standard
if ($untracked -and -not $IncludeUntracked) {
    Write-Host "Untracked files detected (not staged automatically):" -ForegroundColor Yellow
    $untracked | ForEach-Object { Write-Host "  ?? $_" -ForegroundColor Yellow }
    Write-Host "Pass -IncludeUntracked if you intentionally want to commit new files." -ForegroundColor Yellow
}

if ($IncludeUntracked) {
    git add -A 2>&1 | Out-Null
} else {
    git add -u 2>&1 | Out-Null
}

$staged = git diff --cached --name-only
if (-not $staged) {
    Write-Host "No staged changes to commit." -ForegroundColor Green
    exit 0
}

Write-Host "Staged changes:" -ForegroundColor Cyan
git status --short

if (-not $Message.Trim()) {
    $Message = "chore: sync $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
}

git commit -m $Message
if ($LASTEXITCODE -ne 0) {
    Write-Host "Commit failed; push aborted." -ForegroundColor Red
    exit 1
}

$remoteUrl = (git remote get-url origin 2>$null).Trim()
if (-not $remoteUrl) {
    $remoteUrl = "origin"
}

$pushOutput = git push origin $TargetBranch 2>&1
if ($LASTEXITCODE -ne 0) {
    $pushOutput | ForEach-Object { Write-Host "  $_" }
    Write-Host ""
    Write-Host "Push rejected. If the remote has newer commits, run:" -ForegroundColor Yellow
    Write-Host "  git pull --rebase origin $TargetBranch" -ForegroundColor Yellow
    Write-Host "then retry this script." -ForegroundColor Yellow
    exit 1
}

Write-Host "Pushed '$TargetBranch' to $remoteUrl" -ForegroundColor Green
