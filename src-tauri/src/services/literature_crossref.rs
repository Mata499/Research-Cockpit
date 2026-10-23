use reqwest::{redirect::Policy, Client, Url};
use serde::{Deserialize, Serialize};
use std::{sync::OnceLock, time::Duration};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossrefLookupInput {
    pub doi: Option<String>,
    pub query: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CrossrefLookupResponse {
    pub status: u16,
    pub body: String,
}

fn lookup_url(input: &CrossrefLookupInput) -> Result<Url, String> {
    let mut url = Url::parse("https://api.crossref.org/works")
        .map_err(|_| "Crossref 服务地址无效".to_string())?;
    match (input.doi.as_deref(), input.query.as_deref()) {
        (Some(doi), None) => {
            let doi = doi.trim();
            if doi.len() > 512
                || !doi.starts_with("10.")
                || !doi.contains('/')
                || doi.chars().any(char::is_whitespace)
                || doi.split('/').any(|segment| matches!(segment, "." | ".."))
            {
                return Err("DOI 格式无效，请检查后重试".into());
            }
            url.path_segments_mut()
                .map_err(|_| "Crossref 路径无效".to_string())?
                .extend(doi.split('/'));
        }
        (None, Some(query)) if !query.trim().is_empty() && query.chars().count() <= 2000 => {
            url.query_pairs_mut()
                .append_pair("query.bibliographic", query.trim())
                .append_pair("rows", "5");
        }
        _ => return Err("请选择 DOI 查询或有效的题录查询".into()),
    }
    Ok(url)
}

pub async fn lookup(input: CrossrefLookupInput) -> Result<CrossrefLookupResponse, String> {
    let url = lookup_url(&input)?;
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            Client::builder()
                .user_agent("G-Research-Cockpit/1.1.0 (literature metadata lookup)")
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(10))
                // The endpoint is fixed; never follow a redirect to an arbitrary host.
                .redirect(Policy::none())
                .build()
                .map_err(|_| "无法初始化 Crossref 网络连接".to_string())
        })
        .as_ref()
        .map_err(Clone::clone)?;
    read_response(client, url).await
}

async fn read_response(client: &Client, url: Url) -> Result<CrossrefLookupResponse, String> {
    let mut response = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status().as_u16();
    // Error bodies are unnecessary, and may contain proxy diagnostics or URLs.
    if !(200..300).contains(&status) {
        return Ok(CrossrefLookupResponse {
            status,
            body: "{}".into(),
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err("Crossref 响应过大，已停止读取".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err("Crossref 响应过大，已停止读取".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let body =
        String::from_utf8(bytes).map_err(|_| "Crossref 响应不是有效的 UTF-8 文本".to_string())?;
    serde_json::from_str::<serde_json::Value>(&body)
        .map_err(|_| "Crossref 返回了无法解析的元数据，请稍后重试".to_string())?;
    Ok(CrossrefLookupResponse { status, body })
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Crossref 请求超时，请检查网络后重试".into()
    } else if error.is_connect() {
        "无法连接 Crossref，请检查网络、代理或证书设置".into()
    } else {
        "Crossref 网络响应读取失败，请稍后重试".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn queries_are_fixed_to_crossref_and_parameters_are_encoded() {
        let url = lookup_url(&CrossrefLookupInput {
            doi: None,
            query: Some("中文 title & author?".into()),
        })
        .unwrap();
        assert_eq!(url.host_str(), Some("api.crossref.org"));
        assert!(url
            .query_pairs()
            .any(|(key, value)| key == "query.bibliographic" && value == "中文 title & author?"));
        let url = lookup_url(&CrossrefLookupInput {
            doi: Some("10.1234/foo?bar#baz".into()),
            query: None,
        })
        .unwrap();
        assert_eq!(url.host_str(), Some("api.crossref.org"));
        assert_eq!(url.query(), None);
        assert_eq!(url.fragment(), None);
        assert!(lookup_url(&CrossrefLookupInput {
            doi: Some("https://example.com".into()),
            query: None
        })
        .is_err());
        assert!(lookup_url(&CrossrefLookupInput {
            doi: Some("10.1234/../foo".into()),
            query: None
        })
        .is_err());
        assert!(lookup_url(&CrossrefLookupInput {
            doi: Some("10.1234/foo".into()),
            query: Some("title".into())
        })
        .is_err());
    }

    #[test]
    fn transport_preserves_http_status_and_rejects_invalid_and_oversized_bodies() {
        for (reply, expected_status, succeeds) in [
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string(),
                200,
                true,
            ),
            (
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string(),
                404,
                true,
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nhtml".to_string(),
                200,
                false,
            ),
            (
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    MAX_RESPONSE_BYTES + 1
                ),
                200,
                false,
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut buffer = [0; 4096];
                let mut request = Vec::new();
                while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                    let received = stream.read(&mut buffer).unwrap();
                    assert!(received > 0 && request.len() + received <= 16384);
                    request.extend_from_slice(&buffer[..received]);
                }
                stream.write_all(reply.as_bytes()).unwrap();
            });
            let result = tauri::async_runtime::block_on(async {
                let client = Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(3))
                    .build()
                    .unwrap();
                read_response(
                    &client,
                    Url::parse(&format!("http://{address}/works")).unwrap(),
                )
                .await
            });
            server.join().unwrap();
            if succeeds {
                assert_eq!(result.unwrap().status, expected_status);
            } else {
                assert!(result.is_err());
            }
        }
    }
}
