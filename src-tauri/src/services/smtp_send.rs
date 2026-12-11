use crate::services::external_process;
use serde::Serialize;
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
};
use uuid::Uuid;

const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
const MAX_TOTAL_ATTACHMENT_BYTES: u64 = 35 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtpAttachment {
    pub path: String,
    pub display_name: String,
    pub mime_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtpSendConfig {
    pub provider: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: String,
    pub smtp_username: String,
    pub auth_type: String,
    pub secret: String,
    pub from_address: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub body_html: String,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: String,
    pub attachments: Vec<SmtpAttachment>,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: String,
    pub imap_username: String,
    pub sent_folder: String,
    pub append_sent: bool,
}

#[derive(Debug, Clone)]
pub struct SmtpSendOutcome {
    pub sent_folder_appended: bool,
    pub warning: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptOutcome {
    sent_folder_appended: bool,
    warning: String,
}

fn scrub_and_remove(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.is_file() {
            if let Ok(mut file) = fs::OpenOptions::new().read(true).write(true).open(path) {
                let length = metadata.len();
                let zeros = vec![0_u8; 64 * 1024];
                let _ = file.seek(SeekFrom::Start(0));
                let mut remaining = length;
                while remaining > 0 {
                    let amount = remaining.min(zeros.len() as u64) as usize;
                    if file.write_all(&zeros[..amount]).is_err() {
                        break;
                    }
                    remaining -= amount as u64;
                }
                let _ = file.flush();
            }
        }
    }
    let _ = fs::remove_file(path);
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
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())
}

fn validate_config(config: &SmtpSendConfig) -> Result<(), String> {
    if config.smtp_host.trim().is_empty() || config.smtp_port == 0 {
        return Err("该邮箱尚未配置 SMTP 服务器".into());
    }
    if !matches!(config.smtp_security.as_str(), "tls" | "starttls") {
        return Err("SMTP 加密方式无效".into());
    }
    if config.smtp_username.trim().is_empty() {
        return Err("SMTP 登录用户名不能为空".into());
    }
    if config.from_address.trim().is_empty() {
        return Err("发件邮箱地址不能为空".into());
    }
    if config.to.is_empty() && config.cc.is_empty() && config.bcc.is_empty() {
        return Err("至少需要一个收件人".into());
    }
    if config.subject.contains(['\r', '\n']) {
        return Err("邮件主题不能包含换行符".into());
    }
    for (field, label) in [
        (config.smtp_username.as_str(), "SMTP 用户名"),
        (config.from_address.as_str(), "发件地址"),
        (config.message_id.as_str(), "Message-ID"),
        (config.in_reply_to.as_str(), "In-Reply-To"),
        (config.references.as_str(), "References"),
    ] {
        if field.contains(['\r', '\n']) {
            return Err(format!("{label}不能包含换行符"));
        }
    }
    for address in config
        .to
        .iter()
        .chain(config.cc.iter())
        .chain(config.bcc.iter())
    {
        if address.contains(['\r', '\n']) {
            return Err("收件人地址不能包含换行符".into());
        }
    }
    let mut total = 0_u64;
    for attachment in &config.attachments {
        if attachment.mime_type.contains(['\r', '\n']) {
            return Err("附件 MIME 类型不能包含换行符".into());
        }
        let metadata = fs::metadata(&attachment.path)
            .map_err(|error| format!("无法读取附件“{}”：{error}", attachment.display_name))?;
        if !metadata.is_file() {
            return Err(format!("附件“{}”不是普通文件", attachment.display_name));
        }
        if metadata.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!("附件“{}”超过 25 MB 限制", attachment.display_name));
        }
        total = total.saturating_add(metadata.len());
    }
    if total > MAX_TOTAL_ATTACHMENT_BYTES {
        return Err("附件总大小超过 35 MB 限制".into());
    }
    Ok(())
}

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = [Console]::OutputEncoding

function Open-Pair($Stream) {
  $Utf8 = New-Object System.Text.UTF8Encoding($false)
  $Reader = New-Object System.IO.StreamReader($Stream, $Utf8, $false, 8192, $true)
  $Writer = New-Object System.IO.StreamWriter($Stream, $Utf8, 8192, $true)
  $Writer.NewLine = "`r`n"
  $Writer.AutoFlush = $true
  return @($Reader, $Writer)
}

function Read-SmtpResponse($Reader) {
  $Lines = New-Object System.Collections.Generic.List[string]
  $First = $Reader.ReadLine()
  if ($null -eq $First) { throw 'SMTP 服务器关闭连接' }
  $Lines.Add($First) | Out-Null
  if ($First.Length -lt 3 -or $First.Substring(0,3) -notmatch '^\d{3}$') { throw ('SMTP 响应无效：' + $First) }
  $Code = [int]$First.Substring(0,3)
  if ($First.Length -ge 4 -and $First[3] -eq '-') {
    while ($true) {
      $Line = $Reader.ReadLine()
      if ($null -eq $Line) { throw 'SMTP 服务器关闭连接' }
      $Lines.Add($Line) | Out-Null
      if ($Line.StartsWith(([string]$Code + ' '))) { break }
    }
  }
  return [pscustomobject]@{ code=$Code; text=($Lines -join "`n") }
}

function Expect-Smtp($Response, [int[]] $Codes) {
  if ($Codes -notcontains [int]$Response.code) { throw ([string]$Response.text) }
}

function Send-SmtpCommand($Writer, $Reader, [string] $Command, [int[]] $Codes) {
  $Writer.WriteLine($Command)
  $Response = Read-SmtpResponse $Reader
  Expect-Smtp $Response $Codes
  return $Response
}

function Read-ImapResponse($Reader, [string] $Tag, $Writer = $null) {
  $Lines = New-Object System.Collections.Generic.List[string]
  while ($true) {
    $Line = $Reader.ReadLine()
    if ($null -eq $Line) { throw 'IMAP 服务器关闭连接' }
    $Lines.Add($Line) | Out-Null
    if ($null -ne $Writer -and $Line.StartsWith('+')) { $Writer.WriteLine(''); continue }
    if ($Line.StartsWith($Tag + ' ', [System.StringComparison]::OrdinalIgnoreCase)) {
      return ,$Lines.ToArray()
    }
  }
}

function Test-NetEaseImapHost([string] $HostName) {
  $Lower = $HostName.Trim().ToLowerInvariant()
  return $Lower -eq 'imap.163.com' -or $Lower -eq 'imap.126.com' -or $Lower -eq 'imap.yeah.net' -or $Lower.EndsWith('.163.com') -or $Lower.EndsWith('.126.com') -or $Lower.EndsWith('.yeah.net')
}

function Quote-Imap([string] $Value) {
  return '"' + ($Value.Replace('\', '\\').Replace('"', '\"')) + '"'
}

function Base64-Lines([byte[]] $Bytes) {
  $Encoded = [Convert]::ToBase64String($Bytes)
  $Lines = New-Object System.Collections.Generic.List[string]
  for ($Index = 0; $Index -lt $Encoded.Length; $Index += 76) {
    $Length = [Math]::Min(76, $Encoded.Length - $Index)
    $Lines.Add($Encoded.Substring($Index, $Length)) | Out-Null
  }
  if ($Lines.Count -eq 0) { $Lines.Add('') | Out-Null }
  return ,$Lines.ToArray()
}

function Encode-Header([string] $Value) {
  if ([string]::IsNullOrEmpty($Value)) { return '' }
  $Bytes = [System.Text.Encoding]::UTF8.GetBytes($Value)
  return '=?UTF-8?B?' + [Convert]::ToBase64String($Bytes) + '?='
}

function Safe-Filename([string] $Value) {
  return ($Value.Replace('"','').Replace("`r",'').Replace("`n",''))
}

function Message-Id-Header([string] $Value) {
  $Clean = $Value.Trim().Trim('<','>')
  if ([string]::IsNullOrWhiteSpace($Clean)) { return '' }
  return '<' + $Clean + '>'
}

function Build-Message($Config) {
  $MixBoundary = 'grc-mix-' + [Guid]::NewGuid().ToString('N')
  $AltBoundary = 'grc-alt-' + [Guid]::NewGuid().ToString('N')
  $Lines = New-Object System.Collections.Generic.List[string]
  $DateFormatted = [regex]::Replace([DateTimeOffset]::Now.ToString('ddd, dd MMM yyyy HH:mm:ss zzz', [Globalization.CultureInfo]::InvariantCulture), '([+-]\d{2}):(\d{2})$', '$1$2')
  $Lines.Add('Date: ' + $DateFormatted) | Out-Null
  $Lines.Add('From: <' + [string]$Config.fromAddress + '>') | Out-Null
  if ($Config.to.Count -gt 0) { $Lines.Add('To: ' + (($Config.to | ForEach-Object { '<' + [string]$_ + '>' }) -join ', ')) | Out-Null }
  if ($Config.cc.Count -gt 0) { $Lines.Add('Cc: ' + (($Config.cc | ForEach-Object { '<' + [string]$_ + '>' }) -join ', ')) | Out-Null }
  $Lines.Add('Subject: ' + (Encode-Header ([string]$Config.subject))) | Out-Null
  $Lines.Add('Message-ID: ' + (Message-Id-Header ([string]$Config.messageId))) | Out-Null
  if (-not [string]::IsNullOrWhiteSpace([string]$Config.inReplyTo)) { $Lines.Add('In-Reply-To: ' + (Message-Id-Header ([string]$Config.inReplyTo))) | Out-Null }
  if (-not [string]::IsNullOrWhiteSpace([string]$Config.references)) {
    $Refs = ([string]$Config.references).Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries) | ForEach-Object { Message-Id-Header $_ }
    if ($Refs.Count -gt 0) { $Lines.Add('References: ' + ($Refs -join ' ')) | Out-Null }
  }
  $Lines.Add('MIME-Version: 1.0') | Out-Null
  $HasAttachments = $Config.attachments.Count -gt 0
  if ($HasAttachments) {
    $Lines.Add('Content-Type: multipart/mixed; boundary="' + $MixBoundary + '"') | Out-Null
    $Lines.Add('') | Out-Null
    $Lines.Add('--' + $MixBoundary) | Out-Null
  }
  $Lines.Add('Content-Type: multipart/alternative; boundary="' + $AltBoundary + '"') | Out-Null
  $Lines.Add('') | Out-Null
  $Lines.Add('--' + $AltBoundary) | Out-Null
  $Lines.Add('Content-Type: text/plain; charset=utf-8') | Out-Null
  $Lines.Add('Content-Transfer-Encoding: base64') | Out-Null
  $Lines.Add('') | Out-Null
  foreach ($Line in (Base64-Lines ([System.Text.Encoding]::UTF8.GetBytes([string]$Config.bodyText)))) { $Lines.Add($Line) | Out-Null }
  $Lines.Add('--' + $AltBoundary) | Out-Null
  $Lines.Add('Content-Type: text/html; charset=utf-8') | Out-Null
  $Lines.Add('Content-Transfer-Encoding: base64') | Out-Null
  $Lines.Add('') | Out-Null
  if ([string]::IsNullOrWhiteSpace([string]$Config.bodyHtml)) {
    $Escaped = [System.Net.WebUtility]::HtmlEncode([string]$Config.bodyText)
    $HtmlBody = '<div style="white-space:pre-wrap;font-family:Segoe UI,Arial,sans-serif">' + $Escaped + '</div>'
  } else {
    $HtmlBody = [string]$Config.bodyHtml
  }
  $Html = '<html><body>' + $HtmlBody + '</body></html>'
  foreach ($Line in (Base64-Lines ([System.Text.Encoding]::UTF8.GetBytes($Html)))) { $Lines.Add($Line) | Out-Null }
  $Lines.Add('--' + $AltBoundary + '--') | Out-Null

  if ($HasAttachments) {
    foreach ($Attachment in $Config.attachments) {
      $Name = Safe-Filename ([string]$Attachment.displayName)
      $Lines.Add('--' + $MixBoundary) | Out-Null
      $Lines.Add('Content-Type: ' + [string]$Attachment.mimeType + '; name="' + (Encode-Header $Name) + '"') | Out-Null
      $Lines.Add('Content-Transfer-Encoding: base64') | Out-Null
      $Lines.Add('Content-Disposition: attachment; filename="' + (Encode-Header $Name) + '"') | Out-Null
      $Lines.Add('') | Out-Null
      $Bytes = [System.IO.File]::ReadAllBytes([string]$Attachment.path)
      foreach ($Line in (Base64-Lines $Bytes)) { $Lines.Add($Line) | Out-Null }
    }
    $Lines.Add('--' + $MixBoundary + '--') | Out-Null
  }
  return ($Lines -join "`r`n") + "`r`n"
}

function Open-Mail-Stream([string] $HostName, [int] $Port, [string] $Security, [string] $Protocol) {
  $Client = New-Object System.Net.Sockets.TcpClient
  $Client.ReceiveTimeout = 30000
  $Client.SendTimeout = 30000
  $ConnectAsync = $Client.BeginConnect($HostName, $Port, $null, $null)
  if (-not $ConnectAsync.AsyncWaitHandle.WaitOne(30000)) { $Client.Close(); throw ($Protocol + ' 连接超时') }
  $Client.EndConnect($ConnectAsync)
  $Network = $Client.GetStream()
  $Network.ReadTimeout = 30000
  $Network.WriteTimeout = 30000
  if ($Security -eq 'tls') {
    $Ssl = New-Object System.Net.Security.SslStream($Network, $false)
    $Ssl.ReadTimeout = 30000
    $Ssl.WriteTimeout = 30000
    $Ssl.AuthenticateAsClient($HostName)
    return [pscustomobject]@{ client=$Client; network=$Network; stream=$Ssl; ssl=$Ssl; upgraded=$true }
  }
  if ($Security -eq 'starttls') {
    return [pscustomobject]@{ client=$Client; network=$Network; stream=$Network; ssl=$null; upgraded=$false }
  }
  throw ($Protocol + ' 加密方式无效')
}

function Close-Mail-Stream($Connection, $Reader, $Writer) {
  if ($null -ne $Reader) { $Reader.Dispose() }
  if ($null -ne $Writer) { $Writer.Dispose() }
  if ($null -ne $Connection.ssl) { $Connection.ssl.Dispose() }
  $Connection.network.Dispose()
  $Connection.client.Close()
}

function Authenticate-Imap($Writer, $Reader, $Config, [string] $Username) {
  if ($Config.authType -eq 'oauth2') {
    $Auth = 'user=' + $Username + [char]1 + 'auth=Bearer ' + [string]$Config.secret + [char]1 + [char]1
    $Encoded = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($Auth))
    $Writer.WriteLine('A010 AUTHENTICATE XOAUTH2 ' + $Encoded)
  } else {
    $Writer.WriteLine('A010 LOGIN ' + (Quote-Imap $Username) + ' ' + (Quote-Imap ([string]$Config.secret)))
  }
  $Response = Read-ImapResponse $Reader 'A010' $Writer
  if (-not $Response[-1].StartsWith('A010 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $Response[-1] }
}

function Append-Sent($Config, [string] $Message) {
  if (-not [bool]$Config.appendSent -or [string]::IsNullOrWhiteSpace([string]$Config.sentFolder)) { return $false }
  $Connection = Open-Mail-Stream ([string]$Config.imapHost) ([int]$Config.imapPort) ([string]$Config.imapSecurity) 'IMAP'
  $Pair = Open-Pair $Connection.stream
  $Reader = $Pair[0]
  $Writer = $Pair[1]
  try {
    $Greeting = $Reader.ReadLine()
    if ($null -eq $Greeting -or $Greeting -notmatch '^\*\s+(OK|PREAUTH)') {
      throw ('IMAP 服务器问候无效：' + $Greeting)
    }
    if ($Connection.upgraded -eq $false) {
      $Writer.WriteLine('A001 STARTTLS')
      $Response = Read-ImapResponse $Reader 'A001'
      if (-not $Response[-1].StartsWith('A001 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $Response[-1] }
      $Reader.Dispose(); $Writer.Dispose()
      $Ssl = New-Object System.Net.Security.SslStream($Connection.network, $false)
      $Ssl.ReadTimeout = 30000
      $Ssl.WriteTimeout = 30000
      $Ssl.AuthenticateAsClient([string]$Config.imapHost)
      $Connection.ssl = $Ssl; $Connection.stream = $Ssl; $Connection.upgraded = $true
      $Pair = Open-Pair $Ssl; $Reader = $Pair[0]; $Writer = $Pair[1]
    }
    Authenticate-Imap $Writer $Reader $Config ([string]$Config.imapUsername)
    if ($Config.provider -eq '163' -or (Test-NetEaseImapHost ([string]$Config.imapHost))) {
      $Writer.WriteLine('A011 ID ("name" "G Research Cockpit" "version" "1.1.0" "vendor" "GRC")')
      $IdResponse = Read-ImapResponse $Reader 'A011'
      if (-not $IdResponse[-1].StartsWith('A011 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $IdResponse[-1] }
    }
    $Bytes = [System.Text.Encoding]::UTF8.GetBytes($Message)
    $Writer.WriteLine(('A012 APPEND {0} (\Seen) {{{1}}}' -f (Quote-Imap ([string]$Config.sentFolder)), $Bytes.Length))
    $Continuation = $Reader.ReadLine()
    if ($null -eq $Continuation -or -not $Continuation.StartsWith('+')) { throw ('IMAP APPEND 未获准：' + $Continuation) }
    $Writer.Flush()
    $Connection.stream.Write($Bytes, 0, $Bytes.Length)
    $Crlf = [byte[]](13,10)
    $Connection.stream.Write($Crlf, 0, 2)
    $Connection.stream.Flush()
    $AppendResponse = Read-ImapResponse $Reader 'A012'
    if (-not $AppendResponse[-1].StartsWith('A012 OK', [System.StringComparison]::OrdinalIgnoreCase)) { throw $AppendResponse[-1] }
    $Writer.WriteLine('A099 LOGOUT')
    try { [void](Read-ImapResponse $Reader 'A099') } catch {}
    return $true
  } finally { Close-Mail-Stream $Connection $Reader $Writer }
}

$Config = Get-Content -LiteralPath $env:GRC_SMTP_SEND_CONFIG -Raw -Encoding UTF8 | ConvertFrom-Json
$OutputPath = $env:GRC_SMTP_SEND_OUTPUT
$Message = Build-Message $Config
$Connection = Open-Mail-Stream ([string]$Config.smtpHost) ([int]$Config.smtpPort) ([string]$Config.smtpSecurity) 'SMTP'
$Pair = Open-Pair $Connection.stream
$Reader = $Pair[0]
$Writer = $Pair[1]
$Warning = ''
$SentAppended = $false
try {
  $Greeting = Read-SmtpResponse $Reader
  Expect-Smtp $Greeting @(220)
  if ($Connection.upgraded -eq $false) {
    [void](Send-SmtpCommand $Writer $Reader 'EHLO localhost' @(250))
    [void](Send-SmtpCommand $Writer $Reader 'STARTTLS' @(220))
    $Reader.Dispose(); $Writer.Dispose()
    $Ssl = New-Object System.Net.Security.SslStream($Connection.network, $false)
    $Ssl.ReadTimeout = 30000
    $Ssl.WriteTimeout = 30000
    $Ssl.AuthenticateAsClient([string]$Config.smtpHost)
    $Connection.ssl = $Ssl; $Connection.stream = $Ssl; $Connection.upgraded = $true
    $Pair = Open-Pair $Ssl; $Reader = $Pair[0]; $Writer = $Pair[1]
  }
  [void](Send-SmtpCommand $Writer $Reader 'EHLO localhost' @(250))
  if ($Config.authType -eq 'oauth2') {
    $Auth = 'user=' + [string]$Config.smtpUsername + [char]1 + 'auth=Bearer ' + [string]$Config.secret + [char]1 + [char]1
    $Encoded = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($Auth))
    [void](Send-SmtpCommand $Writer $Reader ('AUTH XOAUTH2 ' + $Encoded) @(235))
  } else {
    [void](Send-SmtpCommand $Writer $Reader 'AUTH LOGIN' @(334))
    [void](Send-SmtpCommand $Writer $Reader ([Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes([string]$Config.smtpUsername))) @(334))
    [void](Send-SmtpCommand $Writer $Reader ([Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes([string]$Config.secret))) @(235))
  }
  [void](Send-SmtpCommand $Writer $Reader ('MAIL FROM:<' + [string]$Config.fromAddress + '>') @(250))
  $Recipients = @($Config.to) + @($Config.cc) + @($Config.bcc)
  foreach ($Recipient in $Recipients) {
    [void](Send-SmtpCommand $Writer $Reader ('RCPT TO:<' + [string]$Recipient + '>') @(250,251))
  }
  [void](Send-SmtpCommand $Writer $Reader 'DATA' @(354))
  foreach ($Line in $Message.Split(@("`r`n"), [System.StringSplitOptions]::None)) {
    if ($Line.StartsWith('.')) { $Writer.WriteLine('.' + $Line) } else { $Writer.WriteLine($Line) }
  }
  $Writer.WriteLine('.')
  $DataResult = Read-SmtpResponse $Reader
  Expect-Smtp $DataResult @(250)
  try { [void](Send-SmtpCommand $Writer $Reader 'QUIT' @(221)) } catch {}
} finally { Close-Mail-Stream $Connection $Reader $Writer }

if ([bool]$Config.appendSent) {
  try { $SentAppended = Append-Sent $Config $Message }
  catch { $Warning = '邮件已发送，但保存到服务器“已发送”文件夹失败：' + $_.Exception.Message }
}
$Result = [pscustomobject]@{ sentFolderAppended=$SentAppended; warning=$Warning }
[System.IO.File]::WriteAllText($OutputPath, ($Result | ConvertTo-Json -Compress), (New-Object System.Text.UTF8Encoding($false)))
"#;

pub fn send(config: &SmtpSendConfig) -> Result<SmtpSendOutcome, String> {
    validate_config(config)?;
    let script_path = temp_file("smtp-send", "ps1");
    let config_path = temp_file("smtp-send", "json");
    let output_path = temp_file("smtp-send", "out.json");

    let result = (|| -> Result<SmtpSendOutcome, String> {
        write_utf8_bom(&script_path, SCRIPT.as_bytes())?;
        write_utf8_bom(
            &config_path,
            &serde_json::to_vec(config).map_err(|error| error.to_string())?,
        )?;

        let mut command = external_process::hidden_powershell();
        command
            .arg("-File")
            .arg(&script_path)
            .env("GRC_SMTP_SEND_CONFIG", &config_path)
            .env("GRC_SMTP_SEND_OUTPUT", &output_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // 发信涉及多次网络往返与大附件上传，给 5 分钟上限；超时即终止，
        // 避免服务器不响应时把后台发送任务永久占住。
        let output = external_process::output_with_timeout(
            command,
            std::time::Duration::from_secs(300),
            "SMTP 发送",
        )?;

        if !output.status.success() {
            let mut detail = String::from_utf8_lossy(&output.stderr).to_string();
            let encoded_secret = base64_for_redaction(&config.secret);
            for secret in [
                config.secret.as_str(),
                encoded_secret.as_str(),
                config.smtp_username.as_str(),
                config.from_address.as_str(),
            ] {
                if !secret.is_empty() {
                    detail = detail.replace(secret, "***");
                }
            }
            return if detail.trim().is_empty() {
                Err("SMTP 服务器未接受邮件".into())
            } else {
                Err(detail.trim().into())
            };
        }

        let mut json = String::new();
        fs::File::open(&output_path)
            .and_then(|mut file| file.read_to_string(&mut json))
            .map_err(|error| error.to_string())?;
        let parsed: ScriptOutcome =
            serde_json::from_str(&json).map_err(|error| error.to_string())?;
        Ok(SmtpSendOutcome {
            sent_folder_appended: parsed.sent_folder_appended,
            warning: parsed.warning,
        })
    })();

    scrub_and_remove(&script_path);
    scrub_and_remove(&config_path);
    scrub_and_remove(&output_path);
    result
}

fn base64_for_redaction(value: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = value.as_bytes();
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        output.push(TABLE[(a >> 2) as usize] as char);
        output.push(TABLE[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(c & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smtp_script_supports_tls_starttls_password_oauth_and_sent_append() {
        assert!(SCRIPT.contains("AUTH LOGIN"));
        assert!(SCRIPT.contains("AUTH XOAUTH2"));
        assert!(SCRIPT.contains("STARTTLS"));
        assert!(SCRIPT.contains("APPEND"));
        assert!(SCRIPT.contains("multipart/alternative"));
        assert!(SCRIPT.contains("multipart/mixed"));
        assert!(SCRIPT.contains("bodyHtml"));
    }

    #[test]
    fn redaction_base64_matches_smtp_auth_encoding() {
        assert_eq!(base64_for_redaction("secret"), "c2VjcmV0");
    }

    #[test]
    fn smtp_config_rejects_missing_recipients() {
        let config = SmtpSendConfig {
            provider: "custom".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: 465,
            smtp_security: "tls".into(),
            smtp_username: "me@example.com".into(),
            auth_type: "password".into(),
            secret: "secret".into(),
            from_address: "me@example.com".into(),
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "hello".into(),
            body_text: String::new(),
            body_html: String::new(),
            message_id: "id@example.com".into(),
            in_reply_to: String::new(),
            references: String::new(),
            attachments: vec![],
            imap_host: "imap.example.com".into(),
            imap_port: 993,
            imap_security: "tls".into(),
            imap_username: "me@example.com".into(),
            sent_folder: String::new(),
            append_sent: false,
        };
        assert!(validate_config(&config).is_err());
    }
}
