use crate::services::{external_process, timezone};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Instant,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ImapProbeConfig {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub password: String,
    pub auth_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapProbeResult {
    pub success: bool,
    pub greeting: String,
    pub capabilities: Vec<String>,
    pub elapsed_ms: u128,
    pub checked_at: String,
}

const POWERSHELL_PROBE: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = [Console]::OutputEncoding

function Quote-Imap([string] $Value) {
  return '"' + ($Value.Replace('\', '\\').Replace('"', '\"')) + '"'
}

function Read-TaggedResponse($Reader, [string] $Tag) {
  $Lines = New-Object System.Collections.Generic.List[string]
  while ($true) {
    $Line = $Reader.ReadLine()
    if ($null -eq $Line) { throw '服务器在响应完成前关闭了连接' }
    $Lines.Add($Line) | Out-Null
    if ($Line.StartsWith($Tag + ' ', [System.StringComparison]::OrdinalIgnoreCase)) {
      return ,$Lines.ToArray()
    }
  }
}

function New-MailReaderWriter($Stream) {
  $Utf8 = New-Object System.Text.UTF8Encoding($false)
  $Reader = New-Object System.IO.StreamReader($Stream, $Utf8, $false, 4096, $true)
  $Writer = New-Object System.IO.StreamWriter($Stream, $Utf8, 4096, $true)
  $Writer.NewLine = "`r`n"
  $Writer.AutoFlush = $true
  return @($Reader, $Writer)
}

function Test-NetEaseImapHost([string] $Value) {
  $Lower = $Value.Trim().ToLowerInvariant()
  return $Lower -eq 'imap.163.com' -or $Lower -eq 'imap.126.com' -or $Lower -eq 'imap.yeah.net'
}

$HostName = $env:GRC_IMAP_HOST
$Port = [int]$env:GRC_IMAP_PORT
$Security = $env:GRC_IMAP_SECURITY
$Username = $env:GRC_IMAP_USERNAME
$Password = $env:GRC_IMAP_PASSWORD
$AuthType = $env:GRC_IMAP_AUTH_TYPE
$TimeoutMs = 12000
$Client = New-Object System.Net.Sockets.TcpClient
$Client.ReceiveTimeout = $TimeoutMs
$Client.SendTimeout = $TimeoutMs
$Async = $Client.BeginConnect($HostName, $Port, $null, $null)
if (-not $Async.AsyncWaitHandle.WaitOne($TimeoutMs)) {
  $Client.Close()
  throw '连接 IMAP 服务器超时'
}
$Client.EndConnect($Async)
$Network = $Client.GetStream()
$Network.ReadTimeout = $TimeoutMs
$Network.WriteTimeout = $TimeoutMs
$Capabilities = New-Object System.Collections.Generic.List[string]

try {
  if ($Security -eq 'tls') {
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = $TimeoutMs
    $Ssl.WriteTimeout = $TimeoutMs
    $Ssl.AuthenticateAsClient($HostName)
    $Stream = $Ssl
  } elseif ($Security -eq 'starttls') {
    $Pair = New-MailReaderWriter $Network
    $Reader = $Pair[0]
    $Writer = $Pair[1]
    $Greeting = $Reader.ReadLine()
    if ($null -eq $Greeting -or ($Greeting -notmatch '^\*\s+(OK|PREAUTH)')) {
      throw ('IMAP 服务器问候无效：' + $Greeting)
    }
    $Writer.WriteLine('A001 CAPABILITY')
    $CapabilityResponse = Read-TaggedResponse $Reader 'A001'
    foreach ($Line in $CapabilityResponse) {
      if ($Line -match '^\*\s+CAPABILITY\s+(.+)$') {
        foreach ($Item in $Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)) {
          $Capabilities.Add($Item) | Out-Null
        }
      }
    }
    if (-not ($Capabilities | Where-Object { $_ -ieq 'STARTTLS' })) {
      throw '服务器未声明 STARTTLS 能力'
    }
    $Writer.WriteLine('A002 STARTTLS')
    $StartTlsResponse = Read-TaggedResponse $Reader 'A002'
    if (-not $StartTlsResponse[-1].StartsWith('A002 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('服务器拒绝 STARTTLS：' + $StartTlsResponse[-1])
    }
    $Reader.Dispose()
    $Writer.Dispose()
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = $TimeoutMs
    $Ssl.WriteTimeout = $TimeoutMs
    $Ssl.AuthenticateAsClient($HostName)
    $Stream = $Ssl
    $Capabilities.Clear()
  } else {
    throw '仅允许 TLS 或 STARTTLS 加密连接'
  }

  $Pair = New-MailReaderWriter $Stream
  $Reader = $Pair[0]
  $Writer = $Pair[1]
  if ($Security -eq 'tls') {
    $Greeting = $Reader.ReadLine()
    if ($null -eq $Greeting -or ($Greeting -notmatch '^\*\s+(OK|PREAUTH)')) {
      throw ('IMAP 服务器问候无效：' + $Greeting)
    }
  }

  $Writer.WriteLine('A010 CAPABILITY')
  $CapabilityResponse = Read-TaggedResponse $Reader 'A010'
  foreach ($Line in $CapabilityResponse) {
    if ($Line -match '^\*\s+CAPABILITY\s+(.+)$') {
      foreach ($Item in $Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)) {
        if (-not $Capabilities.Contains($Item)) { $Capabilities.Add($Item) | Out-Null }
      }
    }
  }
  if ($AuthType -ne 'oauth2' -and ($Capabilities | Where-Object { $_ -ieq 'LOGINDISABLED' })) {
    throw '服务器禁止密码 LOGIN，请使用 OAuth2 或客户端授权码'
  }

  if ($AuthType -eq 'oauth2') {
    $AuthText = 'user=' + $Username + [char]1 + 'auth=Bearer ' + $Password + [char]1 + [char]1
    $Auth = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($AuthText))
    $Writer.WriteLine(('A011 AUTHENTICATE XOAUTH2 {0}' -f $Auth))
    $LoginResponse = New-Object System.Collections.Generic.List[string]
    while ($true) {
      $Line = $Reader.ReadLine()
      if ($null -eq $Line) { throw 'IMAP 服务器提前关闭连接' }
      $LoginResponse.Add($Line) | Out-Null
      if ($Line.StartsWith('+')) { $Writer.WriteLine(''); continue }
      if ($Line.StartsWith('A011 ', [System.StringComparison]::OrdinalIgnoreCase)) { break }
    }
    $LoginResponse = $LoginResponse.ToArray()
  } else {
    $Writer.WriteLine(('A011 LOGIN {0} {1}' -f (Quote-Imap $Username), (Quote-Imap $Password)))
    $LoginResponse = Read-TaggedResponse $Reader 'A011'
  }
  if (-not $LoginResponse[-1].StartsWith('A011 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw ('IMAP 身份验证失败：' + $LoginResponse[-1])
  }

  if (Test-NetEaseImapHost $HostName) {
    $Writer.WriteLine('A012 ID ("name" "G Research Cockpit" "version" "1.1.0" "vendor" "GRC")')
    $IdResponse = Read-TaggedResponse $Reader 'A012'
    if (-not $IdResponse[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('网易邮箱客户端身份声明失败：' + $IdResponse[-1])
    }
  }

  $Writer.WriteLine('A013 SELECT INBOX')
  $SelectResponse = Read-TaggedResponse $Reader 'A013'
  if (-not $SelectResponse[-1].StartsWith('A013 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw ('IMAP 收件箱访问失败：' + $SelectResponse[-1])
  }

  $Writer.WriteLine('A014 LOGOUT')
  try { [void](Read-TaggedResponse $Reader 'A014') } catch { }

  [pscustomobject]@{
    success = $true
    greeting = $Greeting
    capabilities = @($Capabilities | Sort-Object -Unique)
  } | ConvertTo-Json -Compress -Depth 4
} finally {
  if ($null -ne $Reader) { $Reader.Dispose() }
  if ($null -ne $Writer) { $Writer.Dispose() }
  if ($null -ne $Ssl) { $Ssl.Dispose() }
  if ($null -ne $Network) { $Network.Dispose() }
  $Client.Close()
}
"#;

fn temporary_script_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "g-research-cockpit-imap-probe-{}.ps1",
        Uuid::new_v4()
    ))
}

fn write_probe_script(path: &Path) -> Result<(), String> {
    let mut file = fs::File::create(path).map_err(|error| error.to_string())?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| error.to_string())?;
    file.write_all(POWERSHELL_PROBE.as_bytes())
        .map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())
}

fn friendly_probe_error(detail: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("please input email address") {
        return "IMAP 身份验证失败：该邮箱要求使用完整邮箱地址作为登录用户名。请确认邮箱地址无误后重试。".into();
    }
    if lower.contains("unsafe login") {
        return format!(
            "IMAP 邮箱访问被服务器判定为不安全登录。应用已发送网易邮箱要求的客户端 ID；如果仍失败，请确认已启用 IMAP 并使用客户端授权码。服务器返回：{detail}"
        );
    }
    if lower.contains("login fail") || lower.contains("authenticationfailed") {
        return format!(
            "IMAP 身份验证失败：请确认已启用 IMAP，并使用客户端授权码而不是网页登录密码。服务器返回：{detail}"
        );
    }
    detail.to_string()
}

pub fn probe(config: ImapProbeConfig) -> Result<ImapProbeResult, String> {
    if config.security != "tls" && config.security != "starttls" {
        return Err("仅允许 TLS 或 STARTTLS 加密连接".into());
    }
    let script_path = temporary_script_path();
    write_probe_script(&script_path)?;
    let started = Instant::now();
    let mut command = external_process::hidden_powershell();
    command
        .arg("-File")
        .arg(&script_path)
        .env("GRC_IMAP_HOST", &config.host)
        .env("GRC_IMAP_PORT", config.port.to_string())
        .env("GRC_IMAP_SECURITY", &config.security)
        .env("GRC_IMAP_USERNAME", &config.username)
        .env("GRC_IMAP_PASSWORD", &config.password)
        .env("GRC_IMAP_AUTH_TYPE", &config.auth_type)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(45),
        "IMAP 连接测试",
    );
    let _ = fs::remove_file(&script_path);
    let output = output?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("连接测试失败")
            .trim();
        let sanitized = if config.password.is_empty() {
            detail.to_string()
        } else {
            detail.replace(&config.password, "***")
        };
        return Err(friendly_probe_error(&sanitized));
    }
    let value: serde_json::Value =
        serde_json::from_str(&stdout).map_err(|_| format!("无法解析 IMAP 测试结果：{stdout}"))?;
    let greeting = value
        .get("greeting")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let capabilities = value
        .get("capabilities")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(ImapProbeResult {
        success: true,
        greeting,
        capabilities,
        elapsed_ms: started.elapsed().as_millis(),
        checked_at: timezone::rfc3339(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_probe_never_contains_runtime_secret() {
        assert!(!POWERSHELL_PROBE.contains("GRC_IMAP_PASSWORD="));
        assert!(POWERSHELL_PROBE.contains("$env:GRC_IMAP_PASSWORD"));
    }

    #[test]
    fn translates_full_email_login_requirement() {
        let message = friendly_probe_error("A011 NO Login fail. Please input email address");
        assert!(message.contains("完整邮箱地址"));
        assert!(!message.contains("Please input email address"));
    }

    #[test]
    fn probe_sends_netease_client_id_before_select() {
        let id = POWERSHELL_PROBE
            .find("A012 ID (\"name\" \"G Research Cockpit\"")
            .expect("NetEase ID command");
        let select = POWERSHELL_PROBE
            .find("A013 SELECT INBOX")
            .expect("INBOX select");
        assert!(id < select);
        assert!(POWERSHELL_PROBE.contains("imap.163.com"));
        assert!(POWERSHELL_PROBE.contains("imap.126.com"));
        assert!(POWERSHELL_PROBE.contains("imap.yeah.net"));
    }

    #[test]
    fn unsafe_login_error_explains_netease_client_id_support() {
        let message = friendly_probe_error(
            "A013 NO SELECT Unsafe Login. Please contact kefu@188.com for help",
        );
        assert!(message.contains("客户端 ID"));
        assert!(message.contains("授权码"));
    }
}
