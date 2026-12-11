use crate::services::credential_store;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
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

#[derive(Debug, Deserialize)]
struct OAuthTokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    token_type: String,
}

#[derive(Debug, Deserialize)]
struct OAuthErrorResponse {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        output.push(TABLE[(b0 >> 2) as usize] as char);
        output.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            output.push(TABLE[(b2 & 0x3F) as usize] as char);
        }
    }
    output
}

fn random_base64url(chunks: usize) -> String {
    let mut bytes = Vec::with_capacity(chunks * 16);
    for _ in 0..chunks {
        bytes.extend_from_slice(Uuid::new_v4().as_bytes());
    }
    base64url_encode(&bytes)
}

fn url_encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

fn url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                decoded.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex, 16) {
                        decoded.push(val);
                        i += 3;
                        continue;
                    }
                }
                decoded.push(bytes[i]);
                i += 1;
            }
            other => {
                decoded.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn validate_tenant(tenant: &str) -> Result<String, String> {
    let trimmed = tenant.trim();
    let normalized = if trimmed.is_empty() {
        "common"
    } else {
        trimmed
    };
    if normalized.len() > 128
        || !normalized
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.'))
    {
        return Err("Outlook 租户（Tenant）格式无效，只能包含字母、数字、连字符和点号".into());
    }
    Ok(normalized.to_string())
}

fn provider_endpoints(
    provider: &str,
    tenant: &str,
) -> Result<(String, String, &'static str, &'static str), String> {
    match provider {
        "gmail" => Ok((
            "https://accounts.google.com/o/oauth2/v2/auth".into(),
            "https://oauth2.googleapis.com/token".into(),
            "https://mail.google.com/",
            "&access_type=offline&prompt=consent",
        )),
        "outlook" => {
            let tenant = validate_tenant(tenant)?;
            Ok((
                format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"),
                format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
                "offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send",
                "",
            ))
        }
        _ => Err("仅 Gmail 和 Outlook 支持 OAuth2".into()),
    }
}

fn parse_query_params(target: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some((_, query)) = target.split_once('?') else {
        return map;
    };
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&').filter(|part| !part.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(url_decode(k), url_decode(v));
    }
    map
}

fn write_http_response(stream: &mut std::net::TcpStream, status: &str, html: &str) {
    let bytes = html.as_bytes();
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn wait_for_oauth_callback(
    listener: &TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, String> {
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("初始化 OAuth2 本地回调监听失败：{error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err("OAuth2 浏览器授权超时".into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut reader = BufReader::new(&mut stream);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() || request_line.trim().is_empty() {
                    continue;
                }
                // Drain remaining request headers cleanly.
                let mut header_line = String::new();
                for _ in 0..64 {
                    header_line.clear();
                    match reader.read_line(&mut header_line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if header_line == "\r\n" || header_line == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let target = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let path = target.split('?').next().unwrap_or("");
                // Ignore browser preconnects, /favicon.ico, or unrelated probes.
                if path != "/" && !target.contains("code=") && !target.contains("error=") {
                    write_http_response(&mut stream, "404 Not Found", "");
                    continue;
                }
                let query = parse_query_params(&target);
                if query.is_empty() {
                    write_http_response(&mut stream, "404 Not Found", "");
                    continue;
                }
                if query.get("state").map(String::as_str) != Some(expected_state) {
                    write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "<!doctype html><meta charset=\"utf-8\"><title>授权校验失败</title><h1>授权校验失败</h1><p>state 参数不匹配，请返回 G Research Cockpit 重试。</p>",
                    );
                    return Err("OAuth2 state 校验失败".into());
                }
                if let Some(err) = query.get("error").filter(|v| !v.trim().is_empty()) {
                    let desc = query
                        .get("error_description")
                        .map(String::as_str)
                        .unwrap_or("")
                        .trim();
                    write_http_response(
                        &mut stream,
                        "200 OK",
                        "<!doctype html><meta charset=\"utf-8\"><title>授权未完成</title><h1>授权未完成</h1><p>请返回 G Research Cockpit 查看原因。</p>",
                    );
                    return Err(if desc.is_empty() {
                        format!("OAuth2 授权失败：{err}")
                    } else {
                        format!("OAuth2 授权失败：{err} · {desc}")
                    });
                }
                let Some(code) = query.get("code").filter(|v| !v.trim().is_empty()) else {
                    write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "<!doctype html><meta charset=\"utf-8\"><title>授权失败</title><h1>未收到授权码</h1>",
                    );
                    return Err("OAuth2 未返回授权码".into());
                };
                write_http_response(
                    &mut stream,
                    "200 OK",
                    "<!doctype html><meta charset=\"utf-8\"><title>授权完成</title><style>body{font-family:Segoe UI,sans-serif;padding:40px}h1{color:#2f6fed}</style><h1>授权已完成</h1><p>可以关闭此窗口并返回 G Research Cockpit。</p>",
                );
                return Ok(code.clone());
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(format!("OAuth2 本地回调监听出错：{error}")),
        }
    }
}

fn post_token_request(
    endpoint: &str,
    form: &[(&str, String)],
) -> Result<OAuthTokenEndpointResponse, String> {
    let encoded_body = form
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let endpoint = endpoint.to_string();
    let run = async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| format!("初始化 OAuth2 HTTP 客户端失败：{error}"))?;
        let response = client
            .post(&endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(encoded_body)
            .send()
            .await
            .map_err(|error| format!("OAuth2 令牌请求失败：{error}"))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| format!("读取 OAuth2 令牌响应失败：{error}"))?;
        if !status.is_success() {
            let mut parts = vec![format!("HTTP {}", status.as_u16())];
            if let Ok(err) = serde_json::from_str::<OAuthErrorResponse>(&text) {
                if !err.error.trim().is_empty() {
                    parts.push(err.error);
                }
                if !err.error_description.trim().is_empty() {
                    parts.push(err.error_description);
                }
            }
            return Err(format!("OAuth2 令牌请求失败：{}", parts.join(" · ")));
        }
        serde_json::from_str::<OAuthTokenEndpointResponse>(&text)
            .map_err(|error| format!("解析 OAuth2 令牌失败：{error}"))
    };
    std::thread::spawn(move || tauri::async_runtime::block_on(run))
        .join()
        .map_err(|_| "OAuth2 令牌请求线程异常终止".to_string())?
}

pub fn authorize(
    provider: &str,
    client_id: &str,
    client_secret: &str,
    tenant: &str,
    email: &str,
) -> Result<OAuthAuthorizeResult, String> {
    let client_id = client_id.trim();
    let client_secret = client_secret.trim();
    let tenant = tenant.trim();
    let email = email.trim();
    if client_id.is_empty() {
        return Err("请输入 OAuth2 客户端 ID".into());
    }
    let (authorize_endpoint, token_endpoint, scope, extra) = provider_endpoints(provider, tenant)?;

    let verifier = random_base64url(4);
    let challenge = base64url_encode(&Sha256::digest(verifier.as_bytes()));
    let state = random_base64url(2);

    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .map_err(|error| format!("绑定本地 OAuth2 回调端口失败：{error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let redirect = format!("http://127.0.0.1:{port}/");
    let auth_url = format!(
        "{authorize_endpoint}?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256{extra}",
        url_encode(client_id),
        url_encode(&redirect),
        url_encode(scope),
        url_encode(&state),
        url_encode(&challenge),
    );

    open::that(&auth_url).map_err(|error| format!("无法打开浏览器完成 OAuth2 授权：{error}"))?;
    let code = wait_for_oauth_callback(&listener, &state, Duration::from_secs(180))?;

    let mut form = vec![
        ("client_id", client_id.to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("grant_type", "authorization_code".into()),
        ("code_verifier", verifier),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret.to_string()));
    }
    let response = post_token_request(&token_endpoint, &form)?;
    let now = chrono::Utc::now().timestamp();
    let token = OAuthToken {
        access_token: response.access_token,
        refresh_token: response.refresh_token,
        expires_at: now + response.expires_in.max(60),
        token_type: response.token_type,
        provider: provider.to_string(),
        client_id: client_id.to_string(),
        client_secret: client_secret.to_string(),
        tenant: tenant.to_string(),
        email: email.to_string(),
    };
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
    if token.refresh_token.trim().is_empty() {
        return Err("OAuth2 没有刷新令牌，请重新授权".into());
    }
    let (_, token_endpoint, scope, _) = provider_endpoints(&token.provider, &token.tenant)?;
    let mut form = vec![
        ("client_id", token.client_id.clone()),
        ("refresh_token", token.refresh_token.clone()),
        ("grant_type", "refresh_token".into()),
    ];
    if !token.client_secret.trim().is_empty() {
        form.push(("client_secret", token.client_secret.clone()));
    }
    if token.provider == "outlook" {
        form.push(("scope", scope.to_string()));
    }
    let response = post_token_request(&token_endpoint, &form)?;
    let refreshed_now = chrono::Utc::now().timestamp();
    let refreshed = OAuthToken {
        access_token: response.access_token,
        refresh_token: if response.refresh_token.trim().is_empty() {
            token.refresh_token
        } else {
            response.refresh_token
        },
        expires_at: refreshed_now + response.expires_in.max(60),
        token_type: if response.token_type.trim().is_empty() {
            token.token_type
        } else {
            response.token_type
        },
        provider: token.provider,
        client_id: token.client_id,
        client_secret: token.client_secret,
        tenant: token.tenant,
        email: token.email,
    };
    let refreshed_json = serde_json::to_string(&refreshed).map_err(|error| error.to_string())?;
    Ok((refreshed.access_token, Some(refreshed_json)))
}

pub fn access_token_for_credential(target: &str, username: &str) -> Result<String, String> {
    static REFRESH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = REFRESH_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = credential_store::read(target)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "Windows 凭据管理器中没有该邮箱的凭据，请重新编辑账号".to_string())?;
    let (token, refreshed) = access_token(&stored)?;
    if let Some(refreshed_json) = refreshed {
        credential_store::write(target, username, &refreshed_json)?;
    }
    Ok(token)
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

    #[test]
    fn validates_outlook_tenant_strictly() {
        assert_eq!(validate_tenant("").unwrap(), "common");
        assert_eq!(
            validate_tenant("contoso.onmicrosoft.com").unwrap(),
            "contoso.onmicrosoft.com"
        );
        assert!(validate_tenant("common/../../evil").is_err());
        assert!(validate_tenant("common?foo=bar").is_err());
    }
}
