[CmdletBinding()]
param(
    [string]$ProjectRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")),
    [switch]$InstallDependencies,
    [switch]$BuildInstaller
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$script:Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[Console]::OutputEncoding = $script:Utf8NoBom
$OutputEncoding = $script:Utf8NoBom
$env:PYTHONUTF8 = "1"
$env:PYTHONIOENCODING = "utf-8"

function Resolve-Executable {
    param([string[]]$Candidates)

    foreach ($Candidate in $Candidates) {
        $Command = Get-Command $Candidate -ErrorAction SilentlyContinue
        if ($null -ne $Command) {
            if ($Command.CommandType -eq "Application") {
                return $Command.Source
            }
            if ($Command.Path) {
                return $Command.Path
            }
        }
    }

    throw "找不到可执行程序：$($Candidates -join ', ')"
}

function Write-Section {
    param([string]$Text)
    Write-Host ""
    Write-Host ("=" * 78) -ForegroundColor DarkGray
    Write-Host $Text -ForegroundColor Cyan
    Write-Host ("=" * 78) -ForegroundColor DarkGray
}


function Write-Utf8TextFile {
    param(
        [string]$Path,
        [string]$Content
    )

    [System.IO.File]::WriteAllText($Path, $Content, $script:Utf8NoBom)
}

function Write-Utf8LinesFile {
    param(
        [string]$Path,
        [string[]]$Lines
    )

    [System.IO.File]::WriteAllLines($Path, $Lines, $script:Utf8NoBom)
}

function Get-SerializableResults {
    return @(
        $script:Results |
            Sort-Object order |
            ForEach-Object {
                [pscustomobject]@{
                    order = [int]$_.order
                    name = [string]$_.name
                    required = [bool]$_.required
                    status = [string]$_.status
                    exitCode = [int]$_.exitCode
                    durationSeconds = [double]$_.durationSeconds
                    stdout = [string]$_.stdout
                    stderr = [string]$_.stderr
                    message = [string]$_.message
                }
            }
    )
}

function Write-DiagnosticJson {
    param(
        [string]$Path,
        [object]$Value,
        [int]$Depth = 8
    )

    $Json = ConvertTo-Json -InputObject $Value -Depth $Depth
    Write-Utf8TextFile -Path $Path -Content $Json
}

function Invoke-ExternalStep {
    param(
        [string]$Name,
        [string]$Executable,
        [string[]]$Arguments,
        [bool]$Required = $true
    )

    Write-Section $Name

    $SafeName = ($Name -replace '[^0-9A-Za-z\u4e00-\u9fff_-]', '_')
    $StdoutPath = Join-Path $ReportRoot ("{0:D2}_{1}.stdout.log" -f $script:StepNumber, $SafeName)
    $StderrPath = Join-Path $ReportRoot ("{0:D2}_{1}.stderr.log" -f $script:StepNumber, $SafeName)
    $StartedAt = Get-Date
    $ExitCode = -1
    $Status = "ERROR"
    $Message = ""

    try {
        Write-Host ("命令：{0} {1}" -f $Executable, ($Arguments -join " ")) -ForegroundColor DarkGray
        # Invoke in the current console so PowerShell 5.1 reports the native
        # exit code reliably and does not wait on an already-finished process tree.
        # Windows PowerShell 5.1 exposes native stderr as ErrorRecord objects.
        # With the script-wide Stop preference, harmless compiler progress on
        # stderr would otherwise throw before we can inspect the real exit code.
        $PreviousErrorActionPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = "Continue"
            & $Executable @Arguments 1> $StdoutPath 2> $StderrPath
            $ExitCode = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $PreviousErrorActionPreference
        }
        if ($null -eq $ExitCode) {
            $ExitCode = 0
        }
        $Status = if ($ExitCode -eq 0) { "PASS" } else { "FAIL" }
    }
    catch {
        $Message = $_.Exception.Message
        $Message | Set-Content -Path $StderrPath -Encoding UTF8
        $Status = "ERROR"
    }

    if (Test-Path $StdoutPath) {
        Get-Content -LiteralPath $StdoutPath -Encoding UTF8 | ForEach-Object { Write-Host $_ }
    }
    if (Test-Path $StderrPath) {
        Get-Content -LiteralPath $StderrPath -Encoding UTF8 | ForEach-Object { Write-Host $_ -ForegroundColor DarkYellow }
    }

    $FinishedAt = Get-Date
    $Duration = [math]::Round(($FinishedAt - $StartedAt).TotalSeconds, 2)

    switch ($Status) {
        "PASS" { Write-Host ("通过（{0}s）" -f $Duration) -ForegroundColor Green }
        "FAIL" { Write-Host ("失败，退出码 {0}（{1}s）" -f $ExitCode, $Duration) -ForegroundColor Red }
        default { Write-Host ("执行异常：{0}" -f $Message) -ForegroundColor Red }
    }

    $script:Results += [pscustomobject]@{
        order = [int]$script:StepNumber
        name = [string]$Name
        required = [bool]$Required
        status = [string]$Status
        exitCode = [int]$ExitCode
        durationSeconds = [double]$Duration
        stdout = [string]$StdoutPath
        stderr = [string]$StderrPath
        message = [string]$Message
    }

    $script:StepNumber += 1
    return ($Status -eq "PASS")
}

function Add-InternalResult {
    param(
        [string]$Name,
        [bool]$Passed,
        [string]$Message,
        [bool]$Required = $true
    )

    Write-Section $Name
    $Status = if ($Passed) { "PASS" } else { "FAIL" }
    if ($Passed) {
        Write-Host $Message -ForegroundColor Green
    }
    else {
        Write-Host $Message -ForegroundColor Red
    }

    $InternalExitCode = if ($Passed) { 0 } else { 1 }
    $script:Results += [pscustomobject]@{
        order = [int]$script:StepNumber
        name = [string]$Name
        required = [bool]$Required
        status = [string]$Status
        exitCode = [int]$InternalExitCode
        durationSeconds = [double]0
        stdout = ""
        stderr = ""
        message = [string]$Message
    }
    $script:StepNumber += 1
    return $Passed
}

$ProjectRoot = (Resolve-Path $ProjectRoot).Path
Set-Location $ProjectRoot

$Timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$ReportRoot = Join-Path $ProjectRoot ("artifacts\build-diagnostics\{0}" -f $Timestamp)
New-Item -ItemType Directory -Force -Path $ReportRoot | Out-Null

$script:Results = @()
$script:StepNumber = 1

Write-Host "G Research Cockpit 全链路构建诊断" -ForegroundColor Cyan
Write-Host ("项目：{0}" -f $ProjectRoot)
Write-Host ("报告：{0}" -f $ReportRoot)
Write-Host ("安装依赖：{0}" -f $InstallDependencies.IsPresent)
Write-Host ("构建安装包：{0}" -f $BuildInstaller.IsPresent)

$RequiredFiles = @(
    "package.json",
    "package-lock.json",
    "src-tauri\Cargo.toml",
    "src-tauri\Cargo.lock",
    "src-tauri\tauri.conf.json",
    "scripts\validate_project.py",
    "scripts\release_check.py"
)
$MissingFiles = @($RequiredFiles | Where-Object { -not (Test-Path (Join-Path $ProjectRoot $_)) })
$EmptyLockfiles = @(
    @(
        "package-lock.json",
        "src-tauri\Cargo.lock"
    ) | Where-Object {
        $Path = Join-Path $ProjectRoot $_
        (Test-Path $Path) -and ((Get-Item $Path).Length -eq 0)
    }
)

$PreflightMessage = if ($MissingFiles.Count -gt 0 -or $EmptyLockfiles.Count -gt 0) {
    $Parts = @()
    if ($MissingFiles.Count -gt 0) {
        $Parts += "缺少文件：$($MissingFiles -join ', ')"
    }
    if ($EmptyLockfiles.Count -gt 0) {
        $Parts += "空锁文件：$($EmptyLockfiles -join ', ')"
    }
    $Parts -join "；"
}
else {
    "必需文件和锁文件均存在且非空。"
}

$PreflightPassed = Add-InternalResult `
    -Name "项目与锁文件预检" `
    -Passed ($MissingFiles.Count -eq 0 -and $EmptyLockfiles.Count -eq 0) `
    -Message $PreflightMessage

try {
    $Python = Resolve-Executable @("python.exe", "python")
    $Node = Resolve-Executable @("node.exe", "node")
    $Npm = Resolve-Executable @("npm.cmd", "npm.exe", "npm")
    $Cargo = Resolve-Executable @("cargo.exe", "cargo")
    $Rustc = Resolve-Executable @("rustc.exe", "rustc")
}
catch {
    Add-InternalResult -Name "工具链发现" -Passed $false -Message $_.Exception.Message | Out-Null
    $SummaryJsonPath = Join-Path $ReportRoot "summary.json"
    $SerializableResults = Get-SerializableResults
    Write-DiagnosticJson -Path $SummaryJsonPath -Value $SerializableResults -Depth 8
    Write-Host "无法继续。诊断报告：$ReportRoot" -ForegroundColor Red
    exit 1
}

$ToolVersions = [ordered]@{}
foreach ($Tool in @(
    @{ Name = "Python"; File = $Python; Args = @("--version") },
    @{ Name = "Node"; File = $Node; Args = @("--version") },
    @{ Name = "npm"; File = $Npm; Args = @("--version") },
    @{ Name = "rustc"; File = $Rustc; Args = @("--version") },
    @{ Name = "cargo"; File = $Cargo; Args = @("--version") }
)) {
    $Output = & $Tool.File @($Tool.Args) 2>&1
    $ToolVersions[$Tool.Name] = ($Output | Out-String).Trim()
}
$ToolMessage = ($ToolVersions.GetEnumerator() | ForEach-Object { "{0}: {1}" -f $_.Key, $_.Value }) -join "`n"
Add-InternalResult -Name "工具链版本" -Passed $true -Message $ToolMessage -Required $false | Out-Null

if ($InstallDependencies -and $PreflightPassed) {
    Invoke-ExternalStep -Name "安装锁定的前端依赖" -Executable $Npm -Arguments @("ci") | Out-Null
}

$ReleaseCheckPassed = Invoke-ExternalStep `
    -Name "发布结构检查" `
    -Executable $Python `
    -Arguments @(".\scripts\release_check.py")

$StaticValidationPassed = Invoke-ExternalStep `
    -Name "项目静态验证" `
    -Executable $Python `
    -Arguments @(".\scripts\validate_project.py")

$TypecheckPassed = Invoke-ExternalStep `
    -Name "前端类型检查" `
    -Executable $Npm `
    -Arguments @("run", "typecheck")

$FrontendTestsPassed = Invoke-ExternalStep `
    -Name "前端测试" `
    -Executable $Npm `
    -Arguments @("test")

$FrontendBuildPassed = Invoke-ExternalStep `
    -Name "前端生产构建" `
    -Executable $Npm `
    -Arguments @("run", "build")

$RustFmtPassed = Invoke-ExternalStep `
    -Name "Rust 格式检查" `
    -Executable $Cargo `
    -Arguments @("fmt", "--manifest-path", ".\src-tauri\Cargo.toml", "--", "--check")

$RustClippyPassed = Invoke-ExternalStep `
    -Name "Rust Clippy 严格检查" `
    -Executable $Cargo `
    -Arguments @(
        "clippy",
        "--manifest-path", ".\src-tauri\Cargo.toml",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D", "warnings"
    )

$RustTestsPassed = Invoke-ExternalStep `
    -Name "Rust 完整测试" `
    -Executable $Cargo `
    -Arguments @(
        "test",
        "--manifest-path", ".\src-tauri\Cargo.toml",
        "--all-features",
        "--locked"
    )

$CorePassed = (
    $PreflightPassed -and
    $ReleaseCheckPassed -and
    $StaticValidationPassed -and
    $TypecheckPassed -and
    $FrontendTestsPassed -and
    $FrontendBuildPassed -and
    $RustFmtPassed -and
    $RustClippyPassed -and
    $RustTestsPassed
)

if ($BuildInstaller) {
    if ($CorePassed) {
        Invoke-ExternalStep `
            -Name "Tauri Windows 安装包构建" `
            -Executable $Npm `
            -Arguments @("run", "tauri:build") | Out-Null
    }
    else {
        Add-InternalResult `
            -Name "Tauri Windows 安装包构建" `
            -Passed $false `
            -Message "前置检查存在失败，为避免产生不可用安装包，本步骤已跳过。" | Out-Null
    }
}

$SummaryJsonPath = Join-Path $ReportRoot "summary.json"
$SummaryTextPath = Join-Path $ReportRoot "SUMMARY.txt"
$EnvironmentPath = Join-Path $ReportRoot "environment.json"

$SerializableResults = Get-SerializableResults
Write-DiagnosticJson -Path $SummaryJsonPath -Value $SerializableResults -Depth 8

$EnvironmentObject = [pscustomobject]@{
    Python = [string]$ToolVersions["Python"]
    Node = [string]$ToolVersions["Node"]
    npm = [string]$ToolVersions["npm"]
    rustc = [string]$ToolVersions["rustc"]
    cargo = [string]$ToolVersions["cargo"]
}
Write-DiagnosticJson -Path $EnvironmentPath -Value $EnvironmentObject -Depth 4

$SummaryLines = @(
    "G Research Cockpit 构建诊断结果"
    "项目：$ProjectRoot"
    "时间：$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
    ""
)
foreach ($Result in $SerializableResults) {
    $SummaryLines += ("[{0}] {1}" -f $Result.status, $Result.name)
}
$SummaryLines += ""
$SummaryLines += "完整日志目录：$ReportRoot"
Write-Utf8LinesFile -Path $SummaryTextPath -Lines ([string[]]$SummaryLines)

Write-Section "构建诊断汇总"
Get-Content -LiteralPath $SummaryTextPath -Encoding UTF8 | ForEach-Object { Write-Host $_ }

$FailedRequired = @($script:Results | Where-Object { $_.required -and $_.status -ne "PASS" })
if ($FailedRequired.Count -gt 0) {
    Write-Host ""
    Write-Host "构建基线尚未通过。请发送 SUMMARY.txt，以及第一个 FAIL 步骤对应的 stderr/stdout 日志。" -ForegroundColor Yellow
    exit 1
}

Write-Host ""
Write-Host "全部必需检查通过。当前源码可以进入下一阶段功能构建。" -ForegroundColor Green
exit 0
