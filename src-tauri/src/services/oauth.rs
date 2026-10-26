use crate::services::external_process;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthToken {
    #[serde(alias = "access_token")]
    pub access_token: String,
    #[serde(alias = "refresh_token")]
    pub refresh_token: String,
    #[serde(alias = "expires_at")]
    pub expires_at: i64,
    #[serde(alias = "token_type")]
    pub token_type: String,
    pub provider: String,
    #[serde(alias = "client_id")]
    pub client_id: String,
    #[serde(default, alias = "client_secret")]
    pub client_secret: String,
    pub tenant: String,
    pub email: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthAuthorizeResult {
    pub token_json: String,
    pub expires_at: i64,
    pub has_refresh_token: bool,
}

const POWERSHELL_OAUTH: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = [Console]::OutputEncoding

function Base64Url([byte[]] $Bytes) {
  return [Convert]::ToBase64String($Bytes).TrimEnd('=').Replace('+','-').Replace('/','_')
}
function Url([string] $Value) { return [Uri]::EscapeDataString($Value) }

function Invoke-OAuthToken([string] $Uri, [hashtable] $Body) {
  try {
    return Invoke-RestMethod -Method Post -Uri $Uri -ContentType 'application/x-www-form-urlencoded' -Body $Body
  } catch {
    $Status = ''
    $Detail = ''
    $Response = $_.Exception.Response
    if ($null -ne $Response) {
      try { $Status = [string][int]$Response.StatusCode } catch {}
      try {
        $Stream = $Response.GetResponseStream()
        if ($null -ne $Stream) {
          try {
            $ResponseReader = New-Object System.IO.StreamReader($Stream, [System.Text.Encoding]::UTF8)
            try { $Detail = $ResponseReader.ReadToEnd() } finally { $ResponseReader.Dispose() }
          } finally { $Stream.Dispose() }
        }
      } catch {}
    }
    $OAuthError = ''
    $OAuthDescription = ''
    if (-not [string]::IsNullOrWhiteSpace($Detail)) {
      try {
        $ErrorJson = $Detail | ConvertFrom-Json
        $OAuthError = [string]$ErrorJson.error
        $OAuthDescription = [string]$ErrorJson.error_description
      } catch {}
    }
    $Parts = New-Object System.Collections.Generic.List[string]
    if (-not [string]::IsNullOrWhiteSpace($Status)) { $Parts.Add("HTTP $Status") }
    if (-not [string]::IsNullOrWhiteSpace($OAuthError)) { $Parts.Add($OAuthError) }
    if (-not [string]::IsNullOrWhiteSpace($OAuthDescription)) { $Parts.Add($OAuthDescription) }
    if ($Parts.Count -eq 0) { $Parts.Add($_.Exception.Message) }
    throw ('OAuth2 令牌请求失败：' + ($Parts -join ' · '))
  }
}

$Config = Get-Content -LiteralPath $env:GRC_OAUTH_CONFIG -Raw -Encoding UTF8 | ConvertFrom-Json
$OutputPath = $env:GRC_OAUTH_OUTPUT
if ($Config.mode -eq 'authorize') {
  $Random = New-Object byte[] 64
  $Rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
  try { $Rng.GetBytes($Random) } finally { $Rng.Dispose() }
  $Verifier = Base64Url $Random
  $Sha = [System.Security.Cryptography.SHA256]::Create()
  try { $Challenge = Base64Url ($Sha.ComputeHash([System.Text.Encoding]::ASCII.GetBytes($Verifier))) } finally { $Sha.Dispose() }
  $StateBytes = New-Object byte[] 24
  $StateRng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
  try { $StateRng.GetBytes($StateBytes) } finally { $StateRng.Dispose() }
  $State = Base64Url $StateBytes
  $Listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
  $Listener.Start()
  $Port = ([System.Net.IPEndPoint]$Listener.LocalEndpoint).Port
  $Redirect = "http://127.0.0.1:$Port/"
  if ($Config.provider -eq 'gmail') {
    $AuthorizeEndpoint = 'https://accounts.google.com/o/oauth2/v2/auth'
    $TokenEndpoint = 'https://oauth2.googleapis.com/token'
    $Scope = 'https://mail.google.com/'
    $Extra = '&access_type=offline&prompt=consent'
  } elseif ($Config.provider -eq 'outlook') {
    $Tenant = if ([string]::IsNullOrWhiteSpace($Config.tenant)) { 'common' } else { $Config.tenant }
    $AuthorizeEndpoint = "https://login.microsoftonline.com/$Tenant/oauth2/v2.0/authorize"
    $TokenEndpoint = "https://login.microsoftonline.com/$Tenant/oauth2/v2.0/token"
    $Scope = 'offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send'
    $Extra = ''
  } else { throw '仅 Gmail 和 Outlook 支持 OAuth2' }
  $AuthUrl = $AuthorizeEndpoint + '?client_id=' + (Url $Config.clientId) + '&response_type=code&redirect_uri=' + (Url $Redirect) + '&scope=' + (Url $Scope) + '&state=' + (Url $State) + '&code_challenge=' + (Url $Challenge) + '&code_challenge_method=S256' + $Extra
  try {
    Start-Process $AuthUrl
    $Async = $Listener.BeginAcceptTcpClient($null, $null)
    if (-not $Async.AsyncWaitHandle.WaitOne(180000)) { throw 'OAuth2 浏览器授权超时' }
    $CallbackClient = $Listener.EndAcceptTcpClient($Async)
    try {
      $CallbackStream = $CallbackClient.GetStream()
      $Reader = New-Object System.IO.StreamReader($CallbackStream, (New-Object System.Text.UTF8Encoding($false)), $false, 4096, $true)
      $RequestLine = $Reader.ReadLine()
      while (-not [string]::IsNullOrEmpty($Reader.ReadLine())) {}
      if ([string]::IsNullOrWhiteSpace($RequestLine)) { throw 'OAuth2 回调请求无效' }
      $Parts = $RequestLine.Split(' ')
      if ($Parts.Length -lt 2) { throw 'OAuth2 回调地址无效' }
      $CallbackUri = [Uri]("http://127.0.0.1:$Port" + $Parts[1])
      $Query = @{}
      foreach ($Pair in $CallbackUri.Query.TrimStart('?').Split('&', [System.StringSplitOptions]::RemoveEmptyEntries)) {
        $PairParts = $Pair.Split('=', 2)
        $Key = [Uri]::UnescapeDataString($PairParts[0].Replace('+', ' '))
        $Value = if ($PairParts.Length -gt 1) { [Uri]::UnescapeDataString($PairParts[1].Replace('+', ' ')) } else { '' }
        $Query[$Key] = $Value
      }
      $Body = '<!doctype html><meta charset="utf-8"><title>授权完成</title><style>body{font-family:Segoe UI,sans-serif;padding:40px}h1{color:#2f6fed}</style><h1>授权已完成</h1><p>可以关闭此窗口并返回 G Research Cockpit。</p>'
      $Bytes = [System.Text.Encoding]::UTF8.GetBytes($Body)
      $Header = [System.Text.Encoding]::ASCII.GetBytes(("HTTP/1.1 200 OK`r`nContent-Type: text/html; charset=utf-8`r`nContent-Length: {0}`r`nConnection: close`r`n`r`n" -f $Bytes.Length))
      $CallbackStream.Write($Header, 0, $Header.Length)
      $CallbackStream.Write($Bytes, 0, $Bytes.Length)
      $CallbackStream.Flush()
      $Reader.Dispose()
      $CallbackStream.Dispose()
    } finally { $CallbackClient.Close() }
    if ($Query['state'] -ne $State) { throw 'OAuth2 state 校验失败' }
    if (-not [string]::IsNullOrWhiteSpace($Query['error'])) { throw ('OAuth2 授权失败：' + $Query['error_description']) }
    $Code = $Query['code']; if ([string]::IsNullOrWhiteSpace($Code)) { throw 'OAuth2 未返回授权码' }
    $TokenBody = @{
      client_id=$Config.clientId; code=$Code; redirect_uri=$Redirect; grant_type='authorization_code'; code_verifier=$Verifier
    }
    if (-not [string]::IsNullOrWhiteSpace($Config.clientSecret)) { $TokenBody.client_secret = [string]$Config.clientSecret }
    $Token = Invoke-OAuthToken $TokenEndpoint $TokenBody
    $Now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $Result = [pscustomobject]@{
      accessToken=[string]$Token.access_token
      refreshToken=[string]$Token.refresh_token
      expiresAt=$Now + [Math]::Max(60,[int]$Token.expires_in)
      tokenType=[string]$Token.token_type
      provider=[string]$Config.provider
      clientId=[string]$Config.clientId
      clientSecret=[string]$Config.clientSecret
      tenant=[string]$Config.tenant
      email=[string]$Config.email
    }
  } finally { $Listener.Stop() }
} elseif ($Config.mode -eq 'refresh') {
  $Current = $Config.token
  if ([string]::IsNullOrWhiteSpace($Current.refreshToken)) { throw 'OAuth2 没有刷新令牌，请重新授权' }
  if ($Current.provider -eq 'gmail') {
    $TokenEndpoint = 'https://oauth2.googleapis.com/token'
    $Scope = $null
  } elseif ($Current.provider -eq 'outlook') {
    $Tenant = if ([string]::IsNullOrWhiteSpace($Current.tenant)) { 'common' } else { $Current.tenant }
    $TokenEndpoint = "https://login.microsoftonline.com/$Tenant/oauth2/v2.0/token"
    $Scope = 'offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send'
  } else { throw 'OAuth2 服务商无效' }
  $Body = @{ client_id=$Current.clientId; refresh_token=$Current.refreshToken; grant_type='refresh_token' }
  if (-not [string]::IsNullOrWhiteSpace($Current.clientSecret)) { $Body.client_secret = [string]$Current.clientSecret }
  if ($null -ne $Scope) { $Body.scope = $Scope }
  $Token = Invoke-OAuthToken $TokenEndpoint $Body
  $Now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
  $Result = [pscustomobject]@{
    accessToken=[string]$Token.access_token
    refreshToken=if ([string]::IsNullOrWhiteSpace($Token.refresh_token)) { [string]$Current.refreshToken } else { [string]$Token.refresh_token }
    expiresAt=$Now + [Math]::Max(60,[int]$Token.expires_in)
    tokenType=[string]$Token.token_type
    provider=[string]$Current.provider
    clientId=[string]$Current.clientId
    clientSecret=[string]$Current.clientSecret
    tenant=[string]$Current.tenant
    email=[string]$Current.email
  }
} else { throw 'OAuth2 模式无效' }
[System.IO.File]::WriteAllText($OutputPath, ($Result | ConvertTo-Json -Compress -Depth 8), (New-Object System.Text.UTF8Encoding($false)))
"#;

fn temp_path(label: &str, extension: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "g-research-cockpit-{label}-{}.{}",
        Uuid::new_v4(),
        extension
    ))
}

fn write_bom(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create(path).map_err(|error| error.to_string())?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())
}

fn execute(config: serde_json::Value) -> Result<OAuthToken, String> {
    let script = temp_path("oauth", "ps1");
    let input = temp_path("oauth-input", "json");
    let output = temp_path("oauth-output", "json");
    write_bom(&script, POWERSHELL_OAUTH.as_bytes())?;
    write_bom(
        &input,
        serde_json::to_string(&config)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )?;
    let mut command = external_process::hidden_powershell();
    command
        .arg("-File")
        .arg(&script)
        .env("GRC_OAUTH_CONFIG", &input)
        .env("GRC_OAUTH_OUTPUT", &output)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // 脚本内部最多等 180 秒浏览器授权，这里留出余量；超时即终止，避免永久占住
    // 后台任务。
    let result = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(300),
        "OAuth2 授权",
    );
    scrub_and_remove(&script);
    scrub_and_remove(&input);
    let result = result?;
    let stderr = String::from_utf8_lossy(&result.stderr).trim().to_string();
    if !result.status.success() {
        scrub_and_remove(&output);
        return Err(if stderr.is_empty() {
            "OAuth2 授权失败".into()
        } else {
            stderr
        });
    }
    let bytes = fs::read(&output).map_err(|error| error.to_string())?;
    scrub_and_remove(&output);
    serde_json::from_slice(&bytes).map_err(|error| format!("解析 OAuth2 令牌失败：{error}"))
}

/// 先用零字节覆盖再删除：临时文件里有 client_secret 与 refresh_token。
fn scrub_and_remove(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        let length = metadata.len() as usize;
        if length > 0 {
            if let Ok(mut file) = fs::OpenOptions::new().write(true).open(path) {
                let _ = file.write_all(&vec![0u8; length]);
                let _ = file.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

pub fn authorize(
    provider: &str,
    client_id: &str,
    client_secret: &str,
    tenant: &str,
    email: &str,
) -> Result<OAuthAuthorizeResult, String> {
    if client_id.trim().is_empty() {
        return Err("请输入 OAuth2 客户端 ID".into());
    }
    let token = execute(serde_json::json!({
        "mode":"authorize","provider":provider,"clientId":client_id.trim(),"clientSecret":client_secret.trim(),"tenant":tenant.trim(),"email":email.trim()
    }))?;
    let token_json = serde_json::to_string(&token).map_err(|error| error.to_string())?;
    Ok(OAuthAuthorizeResult {
        expires_at: token.expires_at,
        has_refresh_token: !token.refresh_token.is_empty(),
        token_json,
    })
}

pub fn access_token(secret: &str) -> Result<(String, Option<String>), String> {
    let token: OAuthToken =
        serde_json::from_str(secret).map_err(|_| "OAuth2 凭据格式无效，请重新授权".to_string())?;
    let now = chrono::Utc::now().timestamp();
    if token.expires_at > now + 120 {
        return Ok((token.access_token, None));
    }
    let refreshed = execute(serde_json::json!({"mode":"refresh","token":token}))?;
    let refreshed_json = serde_json::to_string(&refreshed).map_err(|error| error.to_string())?;
    Ok((refreshed.access_token, Some(refreshed_json)))
}

pub fn stored_client_secret(secret: &str, expected_client_id: &str) -> Option<String> {
    let token: OAuthToken = serde_json::from_str(secret).ok()?;
    if token.client_id != expected_client_id || token.client_secret.trim().is_empty() {
        return None;
    }
    Some(token.client_secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_oauth_tokens_without_client_secret_remain_readable() {
        let token: OAuthToken = serde_json::from_str(
            r#"{"accessToken":"a","refreshToken":"r","expiresAt":1,"tokenType":"Bearer","provider":"gmail","clientId":"client","tenant":"","email":"user@example.com"}"#,
        )
        .expect("legacy token should deserialize");
        assert!(token.client_secret.is_empty());
    }

    #[test]
    fn stored_client_secret_is_scoped_to_matching_client_id() {
        let token = OAuthToken {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_at: 1,
            token_type: "Bearer".into(),
            provider: "gmail".into(),
            client_id: "client-a".into(),
            client_secret: "secret".into(),
            tenant: String::new(),
            email: "user@example.com".into(),
        };
        let encoded = serde_json::to_string(&token).expect("serialize token");
        assert_eq!(
            stored_client_secret(&encoded, "client-a").as_deref(),
            Some("secret")
        );
        assert_eq!(stored_client_secret(&encoded, "client-b"), None);
    }
}
