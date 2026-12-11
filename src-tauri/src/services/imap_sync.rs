use crate::services::external_process::{self, WaitForOutputError};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSyncConfig {
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth_type: String,
    pub secret: String,
    pub max_messages_per_folder: usize,
    pub history: bool,
    pub spool_dir: String,
    pub folders: Vec<FolderCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCursor {
    pub remote_name: String,
    pub last_uid: i64,
    pub lowest_uid: i64,
    pub uid_validity: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapFlagUpdate {
    pub uid: i64,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSyncMessage {
    pub uid: i64,
    pub flags: Vec<String>,
    pub internal_date: String,
    pub size: i64,
    pub raw_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSyncFolder {
    pub remote_name: String,
    pub display_name: String,
    pub delimiter: String,
    pub special_use: String,
    pub selectable: bool,
    #[serde(default)]
    pub synced: bool,
    pub uid_validity: Option<i64>,
    pub message_count: i64,
    pub unread_count: i64,
    pub all_uids: Vec<i64>,
    pub flag_updates: Vec<ImapFlagUpdate>,
    pub messages: Vec<ImapSyncMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSyncResult {
    pub folders: Vec<ImapSyncFolder>,
    pub capabilities: Vec<String>,
    pub warning: String,
}

const POWERSHELL_SYNC: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = [Console]::OutputEncoding

function Read-ExactBytes($Stream, [int] $Count) {
  $Buffer = New-Object byte[] $Count
  $Offset = 0
  while ($Offset -lt $Count) {
    $Read = $Stream.Read($Buffer, $Offset, $Count - $Offset)
    if ($Read -le 0) { throw '服务器在 IMAP literal 完成前关闭连接' }
    $Offset += $Read
  }
  return ,$Buffer
}

function Read-LineAscii($Stream) {
  $Bytes = New-Object System.Collections.Generic.List[byte]
  while ($true) {
    $Value = $Stream.ReadByte()
    if ($Value -lt 0) {
      if ($Bytes.Count -eq 0) { return $null }
      break
    }
    if ($Value -eq 10) { break }
    if ($Value -ne 13) { $Bytes.Add([byte]$Value) | Out-Null }
    if ($Bytes.Count -gt 1048576) { throw 'IMAP 响应行过长' }
  }
  return [System.Text.Encoding]::ASCII.GetString($Bytes.ToArray())
}

function Write-LineAscii($Stream, [string] $Value) {
  $Bytes = [System.Text.Encoding]::ASCII.GetBytes($Value + "`r`n")
  $Stream.Write($Bytes, 0, $Bytes.Length)
  $Stream.Flush()
}

function Read-ImapResponse($Stream, [string] $Tag) {
  $Lines = New-Object System.Collections.Generic.List[string]
  $Literals = [System.Collections.Generic.List[object]]::new()
  $TotalLiteralBytes = [int64]0
  while ($true) {
    $Line = Read-LineAscii $Stream
    if ($null -eq $Line) { throw '服务器在响应完成前关闭连接' }
    $Lines.Add($Line) | Out-Null
    if ($Line -match '\{([0-9]+)\}$') {
      # 字面量长度由服务器决定，必须先设上限再分配，否则一封超大字面量就能把内存打满。
      $LiteralLength = [int64]$Matches[1]
      $TotalLiteralBytes += $LiteralLength
      if ($LiteralLength -gt 67108864 -or $TotalLiteralBytes -gt 268435456) {
        throw ('邮件服务器返回了过大的邮件内容（单封 {0} 字节、本次响应累计 {1} 字节），已拒绝接收' -f $LiteralLength, $TotalLiteralBytes)
      }
      $Literal = Read-ExactBytes $Stream ([int]$LiteralLength)
      $Literals.Add($Literal) | Out-Null
    }
    if ($Line.StartsWith($Tag + ' ', [System.StringComparison]::OrdinalIgnoreCase)) {
      return [pscustomobject]@{ lines = @($Lines); literals = @($Literals) }
    }
  }
}

function Quote-Imap([string] $Value) {
  return '"' + ($Value.Replace('\', '\\').Replace('"', '\"')) + '"'
}

function Unquote-Imap([string] $Value) {
  $Text = $Value.Trim()
  if ($Text.StartsWith('"') -and $Text.EndsWith('"')) {
    $Text = $Text.Substring(1, $Text.Length - 2)
    $Text = $Text.Replace('\"', '"').Replace('\\', '\')
  }
  return $Text
}

function Special-Use([string[]] $Flags, [string] $Name) {
  $Joined = ($Flags -join ' ').ToLowerInvariant()
  $Lower = $Name.ToLowerInvariant()
  if ($Lower -eq 'inbox' -or $Joined.Contains('\inbox')) { return 'inbox' }
  if ($Joined.Contains('\sent') -or $Lower -match '(^|[/.])sent($|[/.])|已发送|发件箱') { return 'sent' }
  if ($Joined.Contains('\drafts') -or $Lower -match 'draft|草稿') { return 'drafts' }
  if ($Joined.Contains('\archive') -or $Lower -match '(^|[/.])archive($|[/.])|归档') { return 'archive' }
  if ($Joined.Contains('\trash') -or $Lower -match 'trash|deleted|deleted items|deleted messages|已删除|已删除邮件|垃圾箱|回收站') { return 'trash' }
  if ($Joined.Contains('\junk') -or $Lower -match 'junk|spam|垃圾邮件') { return 'junk' }
  if ($Joined.Contains('\all') -or $Lower -match 'all mail|所有邮件') { return 'all' }
  if ($Joined.Contains('\flagged') -or $Lower -match 'starred|flagged|星标') { return 'starred' }
  return ''
}

function Decode-ModifiedUtf7([string] $Value) {
  try {
    return [regex]::Replace($Value, '&([^-]*)-', {
      param($Match)
      if ($Match.Groups[1].Value -eq '') { return '&' }
      $Encoded = $Match.Groups[1].Value.Replace(',', '/')
      while (($Encoded.Length % 4) -ne 0) { $Encoded += '=' }
      $Bytes = [Convert]::FromBase64String($Encoded)
      if ([BitConverter]::IsLittleEndian) {
        for ($Index = 0; $Index -lt $Bytes.Length; $Index += 2) {
          $Temp = $Bytes[$Index]; $Bytes[$Index] = $Bytes[$Index + 1]; $Bytes[$Index + 1] = $Temp
        }
      }
      return [System.Text.Encoding]::Unicode.GetString($Bytes)
    })
  } catch { return $Value }
}

function Test-NetEaseImapHost([string] $HostName) {
  $Lower = $HostName.Trim().ToLowerInvariant()
  return $Lower -eq 'imap.163.com' -or $Lower -eq 'imap.126.com' -or $Lower -eq 'imap.yeah.net'
}

$ConfigPath = $env:GRC_IMAP_CONFIG
$OutputPath = $env:GRC_IMAP_OUTPUT
$Config = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8 | ConvertFrom-Json
$SpoolDir = [string]$Config.spoolDir
if ([string]::IsNullOrWhiteSpace($SpoolDir)) { throw '邮件同步临时目录无效' }
[System.IO.Directory]::CreateDirectory($SpoolDir) | Out-Null
$TimeoutMs = 30000
$Client = New-Object System.Net.Sockets.TcpClient
$Client.ReceiveTimeout = $TimeoutMs
$Client.SendTimeout = $TimeoutMs
$Async = $Client.BeginConnect($Config.host, [int]$Config.port, $null, $null)
if (-not $Async.AsyncWaitHandle.WaitOne($TimeoutMs)) { $Client.Close(); throw '连接 IMAP 服务器超时' }
$Client.EndConnect($Async)
$Network = $Client.GetStream()
$Network.ReadTimeout = $TimeoutMs
$Network.WriteTimeout = $TimeoutMs
$Ssl = $null
$Stream = $Network
$TagNumber = 1
$Capabilities = New-Object System.Collections.Generic.List[string]

function Next-Tag() {
  $script:TagNumber += 1
  return ('G{0:D4}' -f $script:TagNumber)
}

try {
  if ($Config.security -eq 'tls') {
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = $TimeoutMs; $Ssl.WriteTimeout = $TimeoutMs
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Stream = $Ssl
    $Greeting = Read-LineAscii $Stream
  } elseif ($Config.security -eq 'starttls') {
    $Greeting = Read-LineAscii $Stream
    $Tag = Next-Tag
    Write-LineAscii $Stream ($Tag + ' STARTTLS')
    $Response = Read-ImapResponse $Stream $Tag
    if (-not $Response.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('服务器拒绝 STARTTLS：' + $Response.lines[-1])
    }
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = $TimeoutMs; $Ssl.WriteTimeout = $TimeoutMs
    $Ssl.AuthenticateAsClient([string]$Config.host)
    $Stream = $Ssl
  } else { throw '仅允许 TLS 或 STARTTLS' }

  if ($null -eq $Greeting -or ($Greeting -notmatch '^\*\s+(OK|PREAUTH)')) {
    throw ('IMAP 服务器问候无效：' + $Greeting)
  }

  $Tag = Next-Tag
  Write-LineAscii $Stream ($Tag + ' CAPABILITY')
  $Response = Read-ImapResponse $Stream $Tag
  foreach ($Line in $Response.lines) {
    if ($Line -match '^\*\s+CAPABILITY\s+(.+)$') {
      foreach ($Item in $Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)) {
        if (-not $Capabilities.Contains($Item)) { $Capabilities.Add($Item) | Out-Null }
      }
    }
  }

  $Tag = Next-Tag
  if ($Config.authType -eq 'oauth2') {
    $AuthText = 'user=' + $Config.username + [char]1 + 'auth=Bearer ' + $Config.secret + [char]1 + [char]1
    $Auth = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($AuthText))
    Write-LineAscii $Stream ($Tag + ' AUTHENTICATE XOAUTH2 ' + $Auth)
  } else {
    Write-LineAscii $Stream ($Tag + ' LOGIN ' + (Quote-Imap ([string]$Config.username)) + ' ' + (Quote-Imap ([string]$Config.secret)))
  }
  $Response = Read-ImapResponse $Stream $Tag
  if (-not $Response.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw ('IMAP 身份验证失败：' + $Response.lines[-1])
  }

  if (Test-NetEaseImapHost ([string]$Config.host)) {
    $Tag = Next-Tag
    Write-LineAscii $Stream ($Tag + ' ID ("name" "G Research Cockpit" "version" "1.1.0" "vendor" "GRC")')
    $IdResponse = Read-ImapResponse $Stream $Tag
    if (-not $IdResponse.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) {
      throw ('网易邮箱客户端身份声明失败：' + $IdResponse.lines[-1])
    }
  }

  $Tag = Next-Tag
  Write-LineAscii $Stream ($Tag + ' LIST "" "*"')
  $Response = Read-ImapResponse $Stream $Tag
  $Folders = [System.Collections.Generic.List[object]]::new()
  foreach ($Line in $Response.lines) {
    if ($Line -match '^\*\s+LIST\s+\((?<flags>[^)]*)\)\s+(?<delimiter>NIL|"(?:\\.|[^"])*")\s+(?<name>.+)$') {
      $Flags = @($Matches['flags'].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries))
      $RemoteName = Unquote-Imap $Matches['name']
      $Delimiter = if ($Matches['delimiter'] -eq 'NIL') { '/' } else { Unquote-Imap $Matches['delimiter'] }
      $Selectable = -not ($Flags | Where-Object { $_ -ieq '\Noselect' })
      $Folders.Add([pscustomobject]@{
        remoteName = $RemoteName
        displayName = Decode-ModifiedUtf7 $RemoteName
        delimiter = $Delimiter
        specialUse = Special-Use $Flags $RemoteName
        selectable = $Selectable
        synced = $false
        uidValidity = $null
        messageCount = 0
        unreadCount = 0
        allUids = @()
        flagUpdates = @()
        messages = @()
      }) | Out-Null
    }
  }
  if (-not ($Folders | Where-Object { $_.remoteName -ieq 'INBOX' })) {
    $Folders.Insert(0, [pscustomobject]@{ remoteName='INBOX'; displayName='收件箱'; delimiter='/'; specialUse='inbox'; selectable=$true; synced=$false; uidValidity=$null; messageCount=0; unreadCount=0; allUids=@(); flagUpdates=@(); messages=@() })
  }

  $CursorMap = @{}
  foreach ($Cursor in @($Config.folders)) {
    $CursorMap[[string]$Cursor.remoteName] = [pscustomobject]@{
      lastUid = [long]$Cursor.lastUid
      lowestUid = [long]$Cursor.lowestUid
      uidValidity = $Cursor.uidValidity
    }
  }
  $Max = [Math]::Max(1, [Math]::Min(1000, [int]$Config.maxMessagesPerFolder))
  $Warnings = New-Object System.Collections.Generic.List[string]

  foreach ($Folder in $Folders) {
    if (-not $Folder.selectable) { continue }
    try {
      $Tag = Next-Tag
      Write-LineAscii $Stream ($Tag + ' SELECT ' + (Quote-Imap ([string]$Folder.remoteName)))
      $Select = Read-ImapResponse $Stream $Tag
      if (-not $Select.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        $Warnings.Add(('无法选择文件夹 {0}: {1}' -f $Folder.displayName, $Select.lines[-1])) | Out-Null
        continue
      }
      foreach ($Line in $Select.lines) {
        if ($Line -match '^\*\s+([0-9]+)\s+EXISTS') { $Folder.messageCount = [long]$Matches[1] }
        if ($Line -match '\[UIDVALIDITY\s+([0-9]+)\]') { $Folder.uidValidity = [long]$Matches[1] }
        if ($Line -match '\[UNSEEN\s+([0-9]+)\]') { $Folder.unreadCount = [long]$Matches[1] }
      }

      $Tag = Next-Tag
      Write-LineAscii $Stream ($Tag + ' UID SEARCH ALL')
      $Search = Read-ImapResponse $Stream $Tag
      if (-not $Search.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) {
        $Warnings.Add(('读取文件夹 {0} 邮件列表失败：{1}' -f $Folder.displayName, $Search.lines[-1])) | Out-Null
        continue
      }
      $AllUids = New-Object System.Collections.Generic.List[long]
      foreach ($Line in $Search.lines) {
        if ($Line -match '^\*\s+SEARCH\s*(.*)$') {
          foreach ($Item in $Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)) {
            $Parsed = 0L
            if ([long]::TryParse($Item, [ref]$Parsed)) { $AllUids.Add($Parsed) | Out-Null }
          }
        }
      }
      $Folder.allUids = @($AllUids)
      $Folder.synced = $true
      $FlagUpdates = [System.Collections.Generic.List[object]]::new()
      if ($AllUids.Count -gt 0) {
        $Tag = Next-Tag
        Write-LineAscii $Stream ($Tag + ' UID FETCH 1:* (UID FLAGS)')
        $FlagsResponse = Read-ImapResponse $Stream $Tag
        foreach ($Line in $FlagsResponse.lines) {
          if ($Line -match 'UID\s+([0-9]+)') {
            $FlagUid = [long]$Matches[1]
            if ($Line -match 'FLAGS\s+\(([^)]*)\)') {
              $FlagUpdates.Add([pscustomobject]@{
                uid = $FlagUid
                flags = @($Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries))
              }) | Out-Null
            }
          }
        }
      }
      $Folder.flagUpdates = $FlagUpdates.ToArray()
      $Folder.unreadCount = @($FlagUpdates | Where-Object { -not ($_.flags | Where-Object { $_ -ieq '\Seen' }) }).Count
      $Cursor = if ($CursorMap.ContainsKey([string]$Folder.remoteName)) { $CursorMap[[string]$Folder.remoteName] } else { [pscustomobject]@{ lastUid=0L; lowestUid=0L; uidValidity=$null } }
      if ($null -ne $Cursor.uidValidity -and $null -ne $Folder.uidValidity -and [long]$Cursor.uidValidity -ne [long]$Folder.uidValidity) {
        $Cursor = [pscustomobject]@{ lastUid=0L; lowestUid=0L; uidValidity=$Folder.uidValidity }
      }
      if ([bool]$Config.history -and [long]$Cursor.lowestUid -gt 0) {
        $ToFetch = @($AllUids | Where-Object { $_ -lt [long]$Cursor.lowestUid } | Select-Object -Last $Max)
      } else {
        $ToFetch = @($AllUids | Where-Object { $_ -gt [long]$Cursor.lastUid })
        if ([long]$Cursor.lastUid -eq 0 -and $ToFetch.Count -gt $Max) { $ToFetch = @($ToFetch | Select-Object -Last $Max) }
        if ($ToFetch.Count -gt $Max) { $ToFetch = @($ToFetch | Select-Object -First $Max) }
      }
      $Messages = [System.Collections.Generic.List[object]]::new()
      foreach ($Uid in $ToFetch) {
        $Tag = Next-Tag
        Write-LineAscii $Stream ($Tag + ' UID FETCH ' + $Uid + ' (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])')
        $Fetch = Read-ImapResponse $Stream $Tag
        if (-not $Fetch.lines[-1].StartsWith($Tag + ' OK', [System.StringComparison]::OrdinalIgnoreCase)) { continue }
        if ($Fetch.literals.Count -eq 0) { continue }
        $Joined = $Fetch.lines -join ' '
        $Flags = @()
        if ($Joined -match 'FLAGS\s+\(([^)]*)\)') { $Flags = @($Matches[1].Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)) }
        $InternalDate = ''
        if ($Joined -match 'INTERNALDATE\s+"([^"]*)"') { $InternalDate = $Matches[1] }
        $Size = 0L
        if ($Joined -match 'RFC822\.SIZE\s+([0-9]+)') { $Size = [long]$Matches[1] }
        $RawPath = Join-Path $SpoolDir (([string]$Uid) + '-' + [guid]::NewGuid().ToString('N') + '.eml')
        [System.IO.File]::WriteAllBytes($RawPath, [byte[]]$Fetch.literals[0])
        $Messages.Add([pscustomobject]@{ uid=[long]$Uid; flags=$Flags; internalDate=$InternalDate; size=$Size; rawPath=$RawPath }) | Out-Null
      }
      $Folder.messages = $Messages.ToArray()
    } catch {
      $Warnings.Add(('同步文件夹 {0} 失败：{1}' -f $Folder.displayName, $_.Exception.Message)) | Out-Null
    }
  }

  $Tag = Next-Tag
  Write-LineAscii $Stream ($Tag + ' LOGOUT')
  try { [void](Read-ImapResponse $Stream $Tag) } catch { }

  $Result = [pscustomobject]@{ folders=$Folders.ToArray(); capabilities=@($Capabilities | Sort-Object -Unique); warning=($Warnings -join "`n") }
  [System.IO.File]::WriteAllText($OutputPath, ($Result | ConvertTo-Json -Depth 10 -Compress), (New-Object System.Text.UTF8Encoding($false)))
} finally {
  if ($null -ne $Ssl) { $Ssl.Dispose() }
  if ($null -ne $Network) { $Network.Dispose() }
  $Client.Close()
}
"#;

fn temporary_path(label: &str, extension: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "g-research-cockpit-{label}-{}.{}",
        Uuid::new_v4(),
        extension
    ))
}

fn write_utf8_bom(path: &Path, content: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create(path).map_err(|error| error.to_string())?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| error.to_string())?;
    file.write_all(content).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())
}

const IMAP_PROCESS_TIMEOUT: Duration = Duration::from_secs(300);
const IMAP_PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

fn cleanup_sync_temp_files(paths: &[&Path]) {
    for path in paths {
        scrub_and_remove(path);
    }
}

/// Temp files contain IMAP credentials: overwrite before deletion so a failed
/// delete does not leave readable secrets behind in the temp directory.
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

fn sanitized_process_error(stderr: &[u8], secret: &str, fallback: &str) -> String {
    let value = String::from_utf8_lossy(stderr).trim().to_string();
    let value = if secret.is_empty() {
        value
    } else {
        value.replace(secret, "***")
    };
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

pub fn sync_with_cancel<F>(
    config: &ImapSyncConfig,
    is_cancelled: &F,
) -> Result<ImapSyncResult, String>
where
    F: Fn() -> bool,
{
    if config.security != "tls" && config.security != "starttls" {
        return Err("仅允许 TLS 或 STARTTLS".into());
    }
    if is_cancelled() {
        return Err("邮箱同步已取消".into());
    }

    let script_path = temporary_path("imap-sync", "ps1");
    let config_path = temporary_path("imap-sync-config", "json");
    let output_path = temporary_path("imap-sync-output", "json");
    write_utf8_bom(&script_path, POWERSHELL_SYNC.as_bytes())?;
    let config_json = serde_json::to_vec(config).map_err(|error| error.to_string())?;
    if let Err(error) = write_utf8_bom(&config_path, &config_json) {
        cleanup_sync_temp_files(&[&script_path, &config_path, &output_path]);
        return Err(error);
    }

    let child = match external_process::hidden_powershell()
        .arg("-File")
        .arg(&script_path)
        .env("GRC_IMAP_CONFIG", &config_path)
        .env("GRC_IMAP_OUTPUT", &output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            cleanup_sync_temp_files(&[&script_path, &config_path, &output_path]);
            return Err(format!("启动 IMAP 同步失败：{error}"));
        }
    };

    let output = match external_process::wait_for_output(
        child,
        IMAP_PROCESS_TIMEOUT,
        IMAP_PROCESS_POLL_INTERVAL,
        is_cancelled,
    ) {
        Ok(output) => output,
        Err(WaitForOutputError::Cancelled) => {
            cleanup_sync_temp_files(&[&script_path, &config_path, &output_path]);
            return Err("邮箱同步已取消".into());
        }
        Err(WaitForOutputError::TimedOut) => {
            cleanup_sync_temp_files(&[&script_path, &config_path, &output_path]);
            return Err("IMAP 同步超时（5 分钟），已终止本次同步，请检查网络或缩小同步批量".into());
        }
        Err(error) => {
            cleanup_sync_temp_files(&[&script_path, &config_path, &output_path]);
            return Err(format!("等待 IMAP 同步进程失败：{error}"));
        }
    };
    cleanup_sync_temp_files(&[&script_path, &config_path]);

    if !output.status.success() {
        let _ = fs::remove_file(&output_path);
        return Err(sanitized_process_error(
            &output.stderr,
            &config.secret,
            "IMAP 同步失败，服务器未返回详细信息",
        ));
    }
    if is_cancelled() {
        let _ = fs::remove_file(&output_path);
        return Err("邮箱同步已取消".into());
    }

    let bytes = match fs::read(&output_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let process_detail = sanitized_process_error(&output.stderr, &config.secret, "");
            let _ = fs::remove_file(&output_path);
            return Err(if process_detail.is_empty() {
                format!("读取 IMAP 同步结果失败：{error}")
            } else {
                format!("读取 IMAP 同步结果失败：{error}；{process_detail}")
            });
        }
    };
    let _ = fs::remove_file(&output_path);
    serde_json::from_slice(&bytes).map_err(|error| format!("解析 IMAP 同步结果失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_reads_secret_from_config_file() {
        assert!(!POWERSHELL_SYNC.contains("password = '"));
        assert!(POWERSHELL_SYNC.contains("$Config.secret"));
    }

    #[test]
    fn script_recognizes_archive_special_use() {
        assert!(POWERSHELL_SYNC.contains("\\archive"));
        assert!(POWERSHELL_SYNC.contains("归档"));
    }

    #[test]
    fn script_recognizes_trash_special_use_aliases() {
        assert!(POWERSHELL_SYNC.contains("\\trash"));
        assert!(POWERSHELL_SYNC.contains("deleted items"));
        assert!(POWERSHELL_SYNC.contains("deleted messages"));
        assert!(POWERSHELL_SYNC.contains("已删除邮件"));
        assert!(POWERSHELL_SYNC.contains("垃圾箱"));
        assert!(POWERSHELL_SYNC.contains("回收站"));
    }

    #[test]
    fn script_avoids_new_object_list_object_array_bug() {
        assert!(!POWERSHELL_SYNC.contains("New-Object System.Collections.Generic.List[object]"));
        assert!(POWERSHELL_SYNC.contains("$Folders.ToArray()"));
        assert!(POWERSHELL_SYNC.contains("$FlagUpdates.ToArray()"));
        assert!(POWERSHELL_SYNC.contains("$Messages.ToArray()"));
    }

    #[test]
    fn message_bodies_are_spooled_instead_of_embedded_in_json() {
        assert!(POWERSHELL_SYNC.contains("WriteAllBytes"));
        assert!(POWERSHELL_SYNC.contains("rawPath=$RawPath"));
        assert!(!POWERSHELL_SYNC.contains("rawBase64"));
    }

    #[test]
    fn process_errors_never_echo_the_mail_secret() {
        let error = sanitized_process_error(
            b"authentication failed for secret-token",
            "secret-token",
            "fallback",
        );
        assert_eq!(error, "authentication failed for ***");
    }

    #[test]
    fn process_timeout_is_bounded() {
        assert_eq!(IMAP_PROCESS_TIMEOUT, Duration::from_secs(300));
        assert!(IMAP_PROCESS_POLL_INTERVAL <= Duration::from_millis(250));
    }

    #[test]
    fn netease_client_id_is_sent_before_folder_select() {
        assert!(POWERSHELL_SYNC.contains("imap.163.com"));
        assert!(POWERSHELL_SYNC.contains("imap.126.com"));
        assert!(POWERSHELL_SYNC.contains("imap.yeah.net"));
        let id = POWERSHELL_SYNC
            .find(" ID (\"name\" \"G Research Cockpit\"")
            .expect("NetEase IMAP ID command");
        let select = POWERSHELL_SYNC
            .find(" SELECT ")
            .expect("folder SELECT command");
        assert!(id < select);
    }
}
