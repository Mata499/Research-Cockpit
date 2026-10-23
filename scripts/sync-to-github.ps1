<#
.SYNOPSIS
    Commit all working-tree changes and push them to GitHub.

.DESCRIPTION
    Shows the pending changes, commits them, and pushes to origin/main.
    Never force-pushes and never rewrites history.
    If the push is rejected it prints the command to run instead.

    This file is intentionally ASCII-only: Windows PowerShell 5.1 reads
    BOM-less .ps1 files as ANSI, so non-ASCII text would break parsing.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-to-github.ps1 "fix: restore compose body"

.EXAMPLE
    # Without a message a timestamp is used.
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-to-github.ps1
#>
param(
    [Parameter(Position = 0)]
    [string] $Message = ""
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

$changes = git status --porcelain
if (-not $changes) {
    Write-Host "Working tree is clean. Nothing to commit." -ForegroundColor Green
    exit 0
}

Write-Host "Pending changes:" -ForegroundColor Cyan
git status --short

if (-not $Message.Trim()) {
    $Message = "chore: sync $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
}

git add -A 2>&1 | Out-Null
git commit -m $Message
if ($LASTEXITCODE -ne 0) {
    Write-Host "Commit failed; push aborted." -ForegroundColor Red
    exit 1
}

# Capture stderr so PowerShell 5.1 does not wrap git's progress output in
# scary-looking NativeCommandError records on every successful push.
$pushOutput = git push origin main 2>&1
if ($LASTEXITCODE -ne 0) {
    $pushOutput | ForEach-Object { Write-Host "  $_" }
    Write-Host ""
    Write-Host "Push rejected. If the remote has newer commits, run:" -ForegroundColor Yellow
    Write-Host "  git pull --rebase origin main" -ForegroundColor Yellow
    Write-Host "then retry this script." -ForegroundColor Yellow
    exit 1
}

Write-Host "Pushed to https://github.com/Mata499/Research-Cockpit" -ForegroundColor Green
