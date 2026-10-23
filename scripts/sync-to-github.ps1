<#
.SYNOPSIS
    把当前工作区的改动提交并推送到 GitHub 上的 Research-Cockpit 仓库。

.DESCRIPTION
    按顺序做三件事：展示改动 -> 提交 -> 推送。
    不强制推送、不修改历史；推送被拒时会提示先 rebase 再重试。

.EXAMPLE
    pwsh scripts/sync-to-github.ps1 "fix: 修复邮件撰写正文回填"

.EXAMPLE
    # 不写说明时用时间戳作为提交信息
    pwsh scripts/sync-to-github.ps1
#>
param(
    [Parameter(Position = 0)]
    [string] $Message = ""
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

git rev-parse --is-inside-work-tree 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "当前目录不是 git 仓库：$repoRoot"
}

$changes = git status --porcelain
if (-not $changes) {
    Write-Host "工作区没有改动，无需提交。" -ForegroundColor Green
    exit 0
}

Write-Host "将要提交的改动：" -ForegroundColor Cyan
git status --short

if (-not $Message.Trim()) {
    $Message = "chore: 同步 $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
}

git add -A
git commit -m $Message
if ($LASTEXITCODE -ne 0) {
    throw "提交失败，已终止推送。"
}

git push origin main
if ($LASTEXITCODE -ne 0) {
    Write-Host "推送失败。若远端有新提交，请先执行：git pull --rebase origin main，再重试本脚本。" -ForegroundColor Yellow
    exit 1
}

Write-Host "已推送到 https://github.com/Mata499/Research-Cockpit" -ForegroundColor Green
