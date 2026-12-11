use crate::services::external_process;
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};
use uuid::Uuid;

/// Overwrite temp files (they contain IMAP credentials) before deletion so a
/// failed delete does not leave readable secrets in the temp directory.
fn scrub_and_remove(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.is_file() {
            if let Ok(mut file) = fs::OpenOptions::new().write(true).open(path) {
                let _ = file.write_all(&vec![0u8; metadata.len().min(1_048_576) as usize]);
            }
        }
    }
    let _ = fs::remove_file(path);
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapFlagBatchAction {
    pub folder: String,
    pub uid: i64,
    pub flag: String,
    pub value: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapFlagBatchConfig {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth_type: String,
    pub secret: String,
    pub actions: Vec<ImapFlagBatchAction>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapMoveConfig {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth_type: String,
    pub secret: String,
    pub folder: String,
    pub uid: i64,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapDeleteConfig {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth_type: String,
    pub secret: String,
    pub folder: String,
    pub uid: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImapActionConfig {
    host: String,
    port: u16,
    security: String,
    username: String,
    auth_type: String,
    secret: String,
    folder: String,
    uid: i64,
    action: String,
    flag: String,
    value: bool,
    destination: String,
}

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)

function Quote-Imap([string] $Value) {
  return '"' + ($Value.Replace('\', '\\').Replace('"', '\"')) + '"'
}

function Test-NetEaseImapHost([string] $HostName) {
  $Lower = $HostName.Trim().ToLowerInvariant()
  return $Lower -eq 'imap.163.com' -or $Lower -eq 'imap.126.com' -or $Lower -eq 'imap.yeah.net'
}

function Open-Pair($Stream) {
  $Utf8 = New-Object System.Text.UTF8Encoding($false)
  $Reader = New-Object System.IO.StreamReader($Stream, $Utf8, $false, 4096, $true)
  $Writer = New-Object System.IO.StreamWriter($Stream, $Utf8, 4096, $true)
  $Writer.NewLine = "`r`n"
  $Writer.AutoFlush = $true
  return @($Reader, $Writer)
}

function Read-Response($Reader, [string] $Tag, $Writer = $null) {
  $Lines = New-Object System.Collections.Generic.List[string]
  while ($true) {
    $Line = $Reader.ReadLine()
    if ($null -eq $Line) { throw '服务器关闭连接' }
    $Lines.Add($Line) | Out-Null
    if ($null -ne $Writer -and $Line.StartsWith('+')) { $Writer.WriteLine(''); continue }
    if ($Line.StartsWith($Tag + ' ', [System.StringComparison]::OrdinalIgnoreCase)) {
      return ,$Lines.ToArray()
    }
  }
}

$Config = Get-Content -LiteralPath $env:GRC_IMAP_ACTION_CONFIG -Raw -Encoding UTF8 | ConvertFrom-Json
$Client = New-Object System.Net.Sockets.TcpClient
$Client.ReceiveTimeout = 20000
$Client.SendTimeout = 20000
$ConnectAsync = $Client.BeginConnect([string]$Config.host, [int]$Config.port, $null, $null)
if (-not $ConnectAsync.AsyncWaitHandle.WaitOne(20000)) { $Client.Close(); throw '连接 IMAP 服务器超时' }
$Client.EndConnect($ConnectAsync)
$Network = $Client.GetStream()
$Network.ReadTimeout = 20000
$Network.WriteTimeout = 20000
$Ssl = $null
$Reader = $null
$Writer = $null

try {
  if ($Config.security -eq 'tls') {
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = 20000
    $Ssl.WriteTimeout = 20000
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Pair = Open-Pair $Ssl
    $Reader = $Pair[0]
    $Writer = $Pair[1]
    $Greeting = $Reader.ReadLine()
  } elseif ($Config.security -eq 'starttls') {
    $Pair = Open-Pair $Network
    $Reader = $Pair[0]
    $Writer = $Pair[1]
    $Greeting = $Reader.ReadLine()
    $Writer.WriteLine('A001 STARTTLS')
    $Response = Read-Response $Reader 'A001'
    if (-not $Response[-1].StartsWith('A001 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw $Response[-1]
    }
    $Reader.Dispose()
    $Writer.Dispose()
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = 20000
    $Ssl.WriteTimeout = 20000
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Pair = Open-Pair $Ssl
    $Reader = $Pair[0]
    $Writer = $Pair[1]
  } else {
    throw '连接加密方式无效'
  }

  if ($null -eq $Greeting -or $Greeting -notmatch '^\*\s+(OK|PREAUTH)') {
    throw ('IMAP 服务器问候无效：' + $Greeting)
  }

  if ($Config.authType -eq 'oauth2') {
    $Auth = 'user=' + $Config.username + [char]1 + 'auth=Bearer ' + $Config.secret + [char]1 + [char]1
    $Encoded = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($Auth))
    $Writer.WriteLine('A010 AUTHENTICATE XOAUTH2 ' + $Encoded)
  } else {
    $Writer.WriteLine('A010 LOGIN ' + (Quote-Imap $Config.username) + ' ' + (Quote-Imap $Config.secret))
  }
  $Response = Read-Response $Reader 'A010' $Writer
  if (-not $Response[-1].StartsWith('A010 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw $Response[-1]
  }

  if (Test-NetEaseImapHost ([string]$Config.host)) {
    $Writer.WriteLine('A010ID ID ("name" "G Research Cockpit" "version" "1.1.0" "vendor" "GRC")')
    $IdResponse = Read-Response $Reader 'A010ID'
    if (-not $IdResponse[-1].StartsWith('A010ID OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('网易邮箱客户端身份声明失败：' + $IdResponse[-1])
    }
  }

  $Writer.WriteLine('A011 SELECT ' + (Quote-Imap $Config.folder))
  $Response = Read-Response $Reader 'A011'
  if (-not $Response[-1].StartsWith('A011 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw $Response[-1]
  }

  if ($Config.action -eq 'flag') {
    $Operation = if ($Config.value) { '+FLAGS.SILENT' } else { '-FLAGS.SILENT' }
    $Writer.WriteLine(('A012 UID STORE {0} {1} ({2})' -f $Config.uid, $Operation, $Config.flag))
    $Response = Read-Response $Reader 'A012'
    if (-not $Response[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw $Response[-1]
    }
  } elseif ($Config.action -eq 'gmailArchive') {
    $Writer.WriteLine(('A012 UID STORE {0} -X-GM-LABELS (\Inbox)' -f $Config.uid))
    $Response = Read-Response $Reader 'A012'
    if (-not $Response[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw $Response[-1]
    }
  } elseif ($Config.action -eq 'move') {
    if ([string]::IsNullOrWhiteSpace([string]$Config.destination)) { throw '目标文件夹不能为空' }
    $Writer.WriteLine(('A012 UID MOVE {0} {1}' -f $Config.uid, (Quote-Imap ([string]$Config.destination))))
    $Response = Read-Response $Reader 'A012'
    if (-not $Response[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      $Writer.WriteLine(('A013 UID COPY {0} {1}' -f $Config.uid, (Quote-Imap ([string]$Config.destination))))
      $CopyResponse = Read-Response $Reader 'A013'
      if (-not $CopyResponse[-1].StartsWith('A013 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw $CopyResponse[-1]
      }
      $Writer.WriteLine(('A014 UID STORE {0} +FLAGS.SILENT (\Deleted)' -f $Config.uid))
      $DeleteResponse = Read-Response $Reader 'A014'
      if (-not $DeleteResponse[-1].StartsWith('A014 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw $DeleteResponse[-1]
      }
      $Writer.WriteLine(('A015 UID EXPUNGE {0}' -f $Config.uid))
      $ExpungeResponse = Read-Response $Reader 'A015'
      if (-not $ExpungeResponse[-1].StartsWith('A015 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        $Writer.WriteLine('A016 EXPUNGE')
        $FallbackExpunge = Read-Response $Reader 'A016'
        if (-not $FallbackExpunge[-1].StartsWith('A016 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
          throw $FallbackExpunge[-1]
        }
      }
    }
  } elseif ($Config.action -eq 'delete') {
    $Writer.WriteLine(('A012 UID STORE {0} +FLAGS.SILENT (\Deleted)' -f $Config.uid))
    $Response = Read-Response $Reader 'A012'
    if (-not $Response[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw $Response[-1]
    }
    $Writer.WriteLine(('A013 UID EXPUNGE {0}' -f $Config.uid))
    $ExpungeResponse = Read-Response $Reader 'A013'
    if (-not $ExpungeResponse[-1].StartsWith('A013 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      $Writer.WriteLine('A014 EXPUNGE')
      $FallbackExpunge = Read-Response $Reader 'A014'
      if (-not $FallbackExpunge[-1].StartsWith('A014 OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw $FallbackExpunge[-1]
      }
    }
  } else {
    throw ('不支持的 IMAP 操作：' + [string]$Config.action)
  }

  $Writer.WriteLine('A099 LOGOUT')
  try { [void](Read-Response $Reader 'A099') } catch {}
} finally {
  if ($null -ne $Reader) { $Reader.Dispose() }
  if ($null -ne $Writer) { $Writer.Dispose() }
  if ($null -ne $Ssl) { $Ssl.Dispose() }
  $Network.Dispose()
  $Client.Close()
}
"#;

const FLAG_BATCH_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)

function Quote-Imap([string] $Value) {
  return '"' + ($Value.Replace('\', '\\').Replace('"', '\"')) + '"'
}

function Test-NetEaseImapHost([string] $HostName) {
  $Lower = $HostName.Trim().ToLowerInvariant()
  return $Lower -eq 'imap.163.com' -or $Lower -eq 'imap.126.com' -or $Lower -eq 'imap.yeah.net'
}

function Open-Pair($Stream) {
  $Utf8 = New-Object System.Text.UTF8Encoding($false)
  $Reader = New-Object System.IO.StreamReader($Stream, $Utf8, $false, 4096, $true)
  $Writer = New-Object System.IO.StreamWriter($Stream, $Utf8, 4096, $true)
  $Writer.NewLine = "`r`n"
  $Writer.AutoFlush = $true
  return @($Reader, $Writer)
}

function Read-Response($Reader, [string] $Tag, $Writer = $null) {
  $Lines = New-Object System.Collections.Generic.List[string]
  while ($true) {
    $Line = $Reader.ReadLine()
    if ($null -eq $Line) { throw '服务器关闭连接' }
    $Lines.Add($Line) | Out-Null
    if ($null -ne $Writer -and $Line.StartsWith('+')) { $Writer.WriteLine(''); continue }
    if ($Line.StartsWith($Tag + ' ', [System.StringComparison]::OrdinalIgnoreCase)) {
      return ,$Lines.ToArray()
    }
  }
}

$Config = Get-Content -LiteralPath $env:GRC_IMAP_ACTION_CONFIG -Raw -Encoding UTF8 | ConvertFrom-Json
if ($null -eq $Config.actions -or $Config.actions.Count -eq 0) { exit 0 }
$Client = New-Object System.Net.Sockets.TcpClient
$Client.ReceiveTimeout = 20000
$Client.SendTimeout = 20000
$ConnectAsync = $Client.BeginConnect([string]$Config.host, [int]$Config.port, $null, $null)
if (-not $ConnectAsync.AsyncWaitHandle.WaitOne(20000)) { $Client.Close(); throw '连接 IMAP 服务器超时' }
$Client.EndConnect($ConnectAsync)
$Network = $Client.GetStream()
$Network.ReadTimeout = 20000
$Network.WriteTimeout = 20000
$Ssl = $null
$Reader = $null
$Writer = $null

try {
  if ($Config.security -eq 'tls') {
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = 20000
    $Ssl.WriteTimeout = 20000
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Pair = Open-Pair $Ssl
    $Reader = $Pair[0]
    $Writer = $Pair[1]
    $Greeting = $Reader.ReadLine()
  } elseif ($Config.security -eq 'starttls') {
    $Pair = Open-Pair $Network
    $Reader = $Pair[0]
    $Writer = $Pair[1]
    $Greeting = $Reader.ReadLine()
    $Writer.WriteLine('A001 STARTTLS')
    $Response = Read-Response $Reader 'A001'
    if (-not $Response[-1].StartsWith('A001 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $Response[-1] }
    $Reader.Dispose()
    $Writer.Dispose()
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = 20000
    $Ssl.WriteTimeout = 20000
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Pair = Open-Pair $Ssl
    $Reader = $Pair[0]
    $Writer = $Pair[1]
  } else {
    throw '连接加密方式无效'
  }

  if ($null -eq $Greeting -or $Greeting -notmatch '^\*\s+(OK|PREAUTH)') { throw ('IMAP 服务器问候无效：' + $Greeting) }

  if ($Config.authType -eq 'oauth2') {
    $Auth = 'user=' + $Config.username + [char]1 + 'auth=Bearer ' + $Config.secret + [char]1 + [char]1
    $Encoded = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($Auth))
    $Writer.WriteLine('A010 AUTHENTICATE XOAUTH2 ' + $Encoded)
  } else {
    $Writer.WriteLine('A010 LOGIN ' + (Quote-Imap $Config.username) + ' ' + (Quote-Imap $Config.secret))
  }
  $Response = Read-Response $Reader 'A010' $Writer
  if (-not $Response[-1].StartsWith('A010 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $Response[-1] }

  if (Test-NetEaseImapHost ([string]$Config.host)) {
    $Writer.WriteLine('A010ID ID ("name" "G Research Cockpit" "version" "1.1.0" "vendor" "GRC")')
    $IdResponse = Read-Response $Reader 'A010ID'
    if (-not $IdResponse[-1].StartsWith('A010ID OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('网易邮箱客户端身份声明失败：' + $IdResponse[-1])
    }
  }

  $CurrentFolder = $null
  $CommandNo = 20
  foreach ($Item in $Config.actions) {
    if ($CurrentFolder -ne [string]$Item.folder) {
      $SelectTag = ('B{0:D5}' -f $CommandNo)
      $CommandNo += 1
      $Writer.WriteLine($SelectTag + ' SELECT ' + (Quote-Imap ([string]$Item.folder)))
      $SelectResponse = Read-Response $Reader $SelectTag
      if (-not $SelectResponse[-1].StartsWith($SelectTag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $SelectResponse[-1] }
      $CurrentFolder = [string]$Item.folder
    }

    $StoreTag = ('B{0:D5}' -f $CommandNo)
    $CommandNo += 1
    $Operation = if ([bool]$Item.value) { '+FLAGS.SILENT' } else { '-FLAGS.SILENT' }
    $Writer.WriteLine(($StoreTag + ' UID STORE {0} {1} ({2})' -f [long]$Item.uid, $Operation, [string]$Item.flag))
    $StoreResponse = Read-Response $Reader $StoreTag
    if (-not $StoreResponse[-1].StartsWith($StoreTag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $StoreResponse[-1] }
  }

  $Writer.WriteLine('Z99999 LOGOUT')
  try { [void](Read-Response $Reader 'Z99999') } catch {}
} finally {
  if ($null -ne $Reader) { $Reader.Dispose() }
  if ($null -ne $Writer) { $Writer.Dispose() }
  if ($null -ne $Ssl) { $Ssl.Dispose() }
  $Network.Dispose()
  $Client.Close()
}
"#;

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        scrub_and_remove(&self.0);
    }
}

fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "***")
    }
}

fn temp_file(label: &str, extension: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "g-research-cockpit-{label}-{}.{}",
        Uuid::new_v4(),
        extension
    ))
}

fn write_utf8_bom(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create(path).map_err(|error| error.to_string())?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())
}

fn concise_action_error(detail: &str) -> String {
    let lines = detail
        .replace('\r', "")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();

    if let Some(line) = lines.iter().find(|line| {
        let upper = line.to_ascii_uppercase();
        (upper.starts_with('A')
            && (upper.contains(" NO ") || upper.contains(" BAD ") || upper.contains(" BYE ")))
            || line.contains("网易邮箱客户端身份声明失败")
            || line.contains("服务器关闭连接")
            || line.contains("连接 IMAP 服务器")
    }) {
        return line.chars().take(600).collect();
    }

    if let Some(line) = lines.iter().find(|line| {
        !line.starts_with("所在位置")
            && !line.starts_with("At ")
            && !line.starts_with("CategoryInfo")
            && !line.starts_with("FullyQualifiedErrorId")
            && !line.starts_with('+')
    }) {
        return line.chars().take(600).collect();
    }

    "服务器未接受邮件操作".into()
}

fn run_action(config: &ImapActionConfig) -> Result<(), String> {
    let script_guard = TempFileGuard(temp_file("imap-action", "ps1"));
    let config_guard = TempFileGuard(temp_file("imap-action", "json"));
    write_utf8_bom(&script_guard.0, SCRIPT.as_bytes())?;
    let config_json = serde_json::to_vec(config).map_err(|error| error.to_string())?;
    write_utf8_bom(&config_guard.0, &config_json)?;

    let mut command = external_process::hidden_powershell();
    command
        .arg("-File")
        .arg(&script_guard.0)
        .env("GRC_IMAP_ACTION_CONFIG", &config_guard.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(120),
        "IMAP 邮件操作",
    )?;
    if output.status.success() {
        return Ok(());
    }
    let detail = redact_secret(&String::from_utf8_lossy(&output.stderr), &config.secret);
    if detail.trim().is_empty() {
        Err("服务器未接受邮件操作".into())
    } else {
        Err(concise_action_error(&detail))
    }
}

pub fn set_flags_batch(config: &ImapFlagBatchConfig) -> Result<(), String> {
    if config.actions.is_empty() {
        return Ok(());
    }
    let script_guard = TempFileGuard(temp_file("imap-flag-batch", "ps1"));
    let config_guard = TempFileGuard(temp_file("imap-flag-batch", "json"));
    write_utf8_bom(&script_guard.0, FLAG_BATCH_SCRIPT.as_bytes())?;
    let config_json = serde_json::to_vec(config).map_err(|error| error.to_string())?;
    write_utf8_bom(&config_guard.0, &config_json)?;

    let mut command = external_process::hidden_powershell();
    command
        .arg("-File")
        .arg(&script_guard.0)
        .env("GRC_IMAP_ACTION_CONFIG", &config_guard.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // 批量脚本可能连续处理数百个动作，给更宽的上限但仍需有界。
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(300),
        "IMAP 批量状态同步",
    )?;
    if output.status.success() {
        return Ok(());
    }
    let detail = redact_secret(&String::from_utf8_lossy(&output.stderr), &config.secret);
    if detail.trim().is_empty() {
        Err("服务器未接受批量邮件状态同步".into())
    } else {
        Err(concise_action_error(&detail))
    }
}

pub fn archive_gmail(config: &ImapMoveConfig) -> Result<(), String> {
    run_action(&ImapActionConfig {
        host: config.host.clone(),
        port: config.port,
        security: config.security.clone(),
        username: config.username.clone(),
        auth_type: config.auth_type.clone(),
        secret: config.secret.clone(),
        folder: config.folder.clone(),
        uid: config.uid,
        action: "gmailArchive".into(),
        flag: String::new(),
        value: false,
        destination: config.destination.clone(),
    })
}

pub fn move_message(config: &ImapMoveConfig) -> Result<(), String> {
    run_action(&ImapActionConfig {
        host: config.host.clone(),
        port: config.port,
        security: config.security.clone(),
        username: config.username.clone(),
        auth_type: config.auth_type.clone(),
        secret: config.secret.clone(),
        folder: config.folder.clone(),
        uid: config.uid,
        action: "move".into(),
        flag: String::new(),
        value: false,
        destination: config.destination.clone(),
    })
}

pub fn delete_message(config: &ImapDeleteConfig) -> Result<(), String> {
    run_action(&ImapActionConfig {
        host: config.host.clone(),
        port: config.port,
        security: config.security.clone(),
        username: config.username.clone(),
        auth_type: config.auth_type.clone(),
        secret: config.secret.clone(),
        folder: config.folder.clone(),
        uid: config.uid,
        action: "delete".into(),
        flag: String::new(),
        value: false,
        destination: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_script_supports_move_delete_and_gmail_archive() {
        assert!(SCRIPT.contains("UID MOVE"));
        assert!(SCRIPT.contains("UID COPY"));
        assert!(SCRIPT.contains("UID EXPUNGE"));
        assert!(SCRIPT.contains("-X-GM-LABELS (\\Inbox)"));
    }

    #[test]
    fn action_script_reads_secret_from_config_file() {
        assert!(SCRIPT.contains("$Config.secret"));
        assert!(!SCRIPT.contains("password = '"));
    }

    #[test]
    fn action_script_sends_netease_client_id_before_select() {
        assert!(SCRIPT.contains("imap.163.com"));
        assert!(SCRIPT.contains("imap.126.com"));
        assert!(SCRIPT.contains("imap.yeah.net"));
        let id_position = SCRIPT
            .find("A010ID ID (\"name\" \"G Research Cockpit\"")
            .expect("NetEase ID command");
        let select_position = SCRIPT.find("A011 SELECT").expect("SELECT command");
        assert!(id_position < select_position);
    }

    #[test]
    fn flag_batch_script_reuses_one_login_and_selects_only_when_folder_changes() {
        assert_eq!(FLAG_BATCH_SCRIPT.matches("A010 LOGIN").count(), 1);
        assert!(FLAG_BATCH_SCRIPT.contains("$CurrentFolder"));
        assert!(FLAG_BATCH_SCRIPT.contains("UID STORE"));
        assert!(FLAG_BATCH_SCRIPT.contains("imap.163.com"));
        let id_position = FLAG_BATCH_SCRIPT
            .find("A010ID ID (\"name\" \"G Research Cockpit\"")
            .expect("NetEase ID command");
        let select_position = FLAG_BATCH_SCRIPT.find(" SELECT ").expect("SELECT command");
        assert!(id_position < select_position);
    }

    /// 两份脚本各自实现了一份 Quote-Imap，转义必须完全一致。
    /// 历史上 FLAG_BATCH_SCRIPT 把反斜杠写成了双重转义，导致含引号或结尾反斜杠的
    /// 文件夹名拼出非法 IMAP 字符串；这条测试防止两份实现再次漂移。
    #[test]
    fn both_scripts_escape_imap_strings_identically() {
        fn quote_function(script: &str) -> String {
            let start = script
                .find("function Quote-Imap")
                .expect("Quote-Imap must exist");
            script[start..]
                .lines()
                .take(3)
                .collect::<Vec<_>>()
                .join("\n")
        }
        assert_eq!(quote_function(SCRIPT), quote_function(FLAG_BATCH_SCRIPT));
    }

    #[test]
    fn action_error_is_reduced_to_server_response() {
        let detail = "A011 NO SELECT Unsafe Login. Please contact kefu@188.com for help\r\n所在位置 C:\\Temp\\grc-imap-action.ps1:90 字符: 5\r\n+ throw $Response[-1]\r\nCategoryInfo : OperationStopped";
        assert_eq!(
            concise_action_error(detail),
            "A011 NO SELECT Unsafe Login. Please contact kefu@188.com for help"
        );
    }
}
