[CmdletBinding()]
param(
    [string]$ProjectRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path,
    [switch]$Fast
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = $Utf8NoBom
[Console]::InputEncoding = $Utf8NoBom
[Console]::OutputEncoding = $Utf8NoBom

function Write-Section {
    param([Parameter(Mandatory = $true)][string]$Title)
    Write-Host ""
    Write-Host ("=" * 78) -ForegroundColor DarkGray
    Write-Host $Title -ForegroundColor Cyan
    Write-Host ("=" * 78) -ForegroundColor DarkGray
}

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )
    Write-Section $Name
    Write-Host ("命令：{0} {1}" -f $FilePath, ($Arguments -join " ")) -ForegroundColor DarkGray
    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw ("{0} 失败，退出代码：{1}" -f $Name, $LASTEXITCODE)
    }
    Write-Host ("{0}：通过" -f $Name) -ForegroundColor Green
}

try {
    $ResolvedRoot = (Resolve-Path -LiteralPath $ProjectRoot).Path
    Set-Location -LiteralPath $ResolvedRoot

    $CargoManifest = Join-Path $ResolvedRoot "src-tauri\Cargo.toml"
    $ValidationScript = Join-Path $ResolvedRoot "scripts\validate_project.py"
    $DiagnosticScript = Join-Path $ResolvedRoot "scripts\build_and_diagnose.ps1"

    foreach ($RequiredPath in @($CargoManifest, $ValidationScript, $DiagnosticScript)) {
        if (-not (Test-Path -LiteralPath $RequiredPath -PathType Leaf)) {
            throw ("缺少验证文件：{0}" -f $RequiredPath)
        }
    }

    $Cargo = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($null -eq $Cargo) { $Cargo = Get-Command cargo -ErrorAction Stop }
    $Python = Get-Command python.exe -ErrorAction SilentlyContinue
    if ($null -eq $Python) { $Python = Get-Command python -ErrorAction Stop }
    $Npm = Get-Command npm.cmd -ErrorAction SilentlyContinue
    if ($null -eq $Npm) { $Npm = Get-Command npm -ErrorAction Stop }
    $PowerShell = Get-Command powershell.exe -ErrorAction SilentlyContinue
    if ($null -eq $PowerShell) { $PowerShell = Get-Command powershell -ErrorAction Stop }

    Write-Host "G Research Cockpit E 阶段自动验证" -ForegroundColor White
    Write-Host ("项目：{0}" -f $ResolvedRoot)
    Write-Host ("模式：{0}" -f $(if ($Fast) { "快速定向验证" } else { "完整阶段验证" }))

    Invoke-Checked -Name "Rust 自动格式化" -FilePath $Cargo.Source -Arguments @(
        "fmt", "--manifest-path", $CargoManifest
    )

    if (-not $Fast) {
        Invoke-Checked -Name "完整代码构建与诊断" -FilePath $PowerShell.Source -Arguments @(
            "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $DiagnosticScript,
            "-ProjectRoot", $ResolvedRoot
        )
    }
    else {
        Invoke-Checked -Name "项目静态验证" -FilePath $Python.Source -Arguments @($ValidationScript)
        Invoke-Checked -Name "前端类型检查" -FilePath $Npm.Source -Arguments @("run", "typecheck")
        Invoke-Checked -Name "Rust Clippy 库检查" -FilePath $Cargo.Source -Arguments @(
            "clippy", "--manifest-path", $CargoManifest, "--lib", "--all-features", "--locked", "--", "-D", "warnings"
        )
        Invoke-Checked -Name "Rust 库测试" -FilePath $Cargo.Source -Arguments @(
            "test", "--manifest-path", $CargoManifest, "--lib", "--all-features", "--locked"
        )
    }

    Write-Section "E 阶段验证完成"
    if ($Fast) {
        Write-Host "快速验证已通过；阶段封版前仍需再运行一次不带 -Fast 的完整验证。" -ForegroundColor Green
    }
    else {
        Write-Host "前端构建、严格 Clippy、Rust 全量测试和静态验证均已执行。" -ForegroundColor Green
    }
    exit 0
}
catch {
    Write-Host ""
    Write-Host ("E 阶段验证失败：{0}" -f $_.Exception.Message) -ForegroundColor Red
    Write-Host "完整模式日志位于 artifacts\build-diagnostics 的最新目录。" -ForegroundColor Yellow
    exit 1
}
