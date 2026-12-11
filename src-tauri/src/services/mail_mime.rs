use encoding_rs::{Encoding, UTF_8};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 单封邮件允许的最大嵌套层级。
///
/// 超过后不再递归，而是把该子树整体存为附件：既不丢内容，也不会让恶意构造的
/// 深层 multipart 触发栈溢出，或造成 O(深度 × 体积) 的内存放大。
const MAX_MIME_DEPTH: usize = 10;
/// 单封邮件最多解析的分片数量，避免"超多分片"把解析量放大。
const MAX_MIME_PARTS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedAttachment {
    pub part_id: String,
    pub display_name: String,
    pub mime_type: String,
    pub content_id: String,
    pub transfer_encoding: String,
    pub content_disposition: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMail {
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub recipients: Vec<String>,
    pub cc: Vec<String>,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub sent_at: Option<String>,
    pub text_body: String,
    pub html_body: String,
    pub preview: String,
    pub raw_headers: String,
    pub attachments: Vec<ParsedAttachment>,
}

#[derive(Debug, Clone)]
struct MimePart {
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn split_header_body(raw: &[u8]) -> (&[u8], &[u8]) {
    for marker in [b"\r\n\r\n".as_slice(), b"\n\n".as_slice()] {
        if let Some(index) = raw
            .windows(marker.len())
            .position(|window| window == marker)
        {
            return (&raw[..index], &raw[index + marker.len()..]);
        }
    }
    (raw, &[])
}

fn parse_headers(raw: &[u8]) -> (HashMap<String, String>, String) {
    let text = String::from_utf8_lossy(raw).replace("\r\n", "\n");
    let mut unfolded = Vec::<String>::new();
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = unfolded.last_mut() {
                last.push(' ');
                last.push_str(line.trim());
            }
        } else {
            unfolded.push(line.to_string());
        }
    }
    let mut headers = HashMap::new();
    for line in &unfolded {
        if let Some((name, value)) = line.split_once(':') {
            headers
                .entry(name.trim().to_ascii_lowercase())
                .and_modify(|current: &mut String| {
                    current.push_str(", ");
                    current.push_str(value.trim());
                })
                .or_insert_with(|| value.trim().to_string());
        }
    }
    (headers, unfolded.join("\r\n"))
}

fn normalize_message_id(value: &str) -> String {
    value.trim().trim_matches(['<', '>']).trim().to_string()
}

fn parse_message_ids(value: &str) -> Vec<String> {
    let regex = Regex::new(r"<([^<>\s]+)>").expect("message id regex");
    let mut ids = regex
        .captures_iter(value)
        .filter_map(|captures| {
            captures
                .get(1)
                .map(|item| normalize_message_id(item.as_str()))
        })
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        ids = value
            .split_whitespace()
            .map(normalize_message_id)
            .filter(|value| value.contains('@'))
            .collect();
    }
    ids
}

pub fn thread_headers(raw_headers: &str) -> (String, Vec<String>) {
    let (headers, _) = parse_headers(raw_headers.as_bytes());
    let in_reply_to = headers
        .get("in-reply-to")
        .and_then(|value| parse_message_ids(value).into_iter().next())
        .unwrap_or_default();
    let references = headers
        .get("references")
        .map(|value| parse_message_ids(value))
        .unwrap_or_default();
    (in_reply_to, references)
}

fn parse_parameters(value: &str) -> (String, HashMap<String, String>) {
    let mut parts = value.split(';');
    let primary = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    let mut params = HashMap::new();
    for part in parts {
        if let Some((key, raw_value)) = part.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            let mut value = raw_value.trim().trim_matches('"').to_string();
            value = value.replace("\\\"", "\"").replace("\\\\", "\\");
            params.insert(key, value);
        }
    }
    (primary, params)
}

fn decode_base64_bytes(input: &[u8]) -> Vec<u8> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let filtered = input
        .iter()
        .copied()
        .filter(|byte| value(*byte).is_some() || *byte == b'=')
        .collect::<Vec<_>>();
    let mut output = Vec::with_capacity(filtered.len() * 3 / 4);
    for chunk in filtered.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        let a = value(chunk[0]).unwrap_or(0);
        let b = value(chunk[1]).unwrap_or(0);
        output.push((a << 2) | (b >> 4));
        if chunk.get(2).copied().unwrap_or(b'=') != b'=' {
            let c = value(chunk[2]).unwrap_or(0);
            output.push((b << 4) | (c >> 2));
            if chunk.get(3).copied().unwrap_or(b'=') != b'=' {
                let d = value(chunk[3]).unwrap_or(0);
                output.push((c << 6) | d);
            }
        }
    }
    output
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_quoted_printable(input: &[u8], header_mode: bool) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0usize;
    while index < input.len() {
        if header_mode && input[index] == b'_' {
            output.push(b' ');
            index += 1;
            continue;
        }
        if input[index] == b'=' && index + 2 < input.len() {
            if input[index + 1] == b'\r' && input[index + 2] == b'\n' {
                index += 3;
                continue;
            }
            if input[index + 1] == b'\n' {
                index += 2;
                continue;
            }
            if let (Some(high), Some(low)) =
                (hex_value(input[index + 1]), hex_value(input[index + 2]))
            {
                output.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        output.push(input[index]);
        index += 1;
    }
    output
}

fn decode_charset(bytes: &[u8], charset: Option<&str>) -> String {
    let encoding = charset
        .and_then(|label| Encoding::for_label(label.trim().as_bytes()))
        .unwrap_or(UTF_8);
    let (decoded, _, _) = encoding.decode(bytes);
    decoded.into_owned()
}

fn decode_encoded_words(value: &str) -> String {
    static ADJACENT_WS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static ENCODED_WORD: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let adjacent_ws = ADJACENT_WS.get_or_init(|| {
        Regex::new(r"(?i)(\?=)[ \t\r\n]+(=\?[^?]+\?[bq]\?[^?]+\?=)").expect("adjacent ws regex")
    });
    let regex = ENCODED_WORD.get_or_init(|| {
        Regex::new(r"(?i)=\?([^?]+)\?([bq])\?([^?]+)\?=").expect("encoded word regex")
    });
    // RFC 2047 §6.2: linear whitespace between adjacent encoded-words is ignored.
    let mut normalized = value.to_string();
    loop {
        let next = adjacent_ws.replace_all(&normalized, "$1$2").into_owned();
        if next == normalized {
            break;
        }
        normalized = next;
    }
    let mut output = String::new();
    let mut last = 0usize;
    for captures in regex.captures_iter(&normalized) {
        let matched = captures.get(0).expect("whole match");
        output.push_str(&normalized[last..matched.start()]);
        let charset = captures.get(1).map(|item| item.as_str()).unwrap_or("utf-8");
        let mode = captures.get(2).map(|item| item.as_str()).unwrap_or("q");
        let payload = captures
            .get(3)
            .map(|item| item.as_str())
            .unwrap_or_default();
        let bytes = if mode.eq_ignore_ascii_case("b") {
            decode_base64_bytes(payload.as_bytes())
        } else {
            decode_quoted_printable(payload.as_bytes(), true)
        };
        output.push_str(&decode_charset(&bytes, Some(charset)));
        last = matched.end();
    }
    output.push_str(&normalized[last..]);
    output.trim().to_string()
}

fn decode_body(headers: &HashMap<String, String>, body: &[u8]) -> String {
    let transfer = headers
        .get("content-transfer-encoding")
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let decoded = match transfer.as_str() {
        "base64" => decode_base64_bytes(body),
        "quoted-printable" => decode_quoted_printable(body, false),
        _ => body.to_vec(),
    };
    let (_, params) = parse_parameters(
        headers
            .get("content-type")
            .map(String::as_str)
            .unwrap_or("text/plain; charset=utf-8"),
    );
    decode_charset(&decoded, params.get("charset").map(String::as_str))
}

fn split_multipart(body: &[u8], boundary: &str) -> Vec<Vec<u8>> {
    let marker = format!("--{boundary}").into_bytes();
    let end_marker = format!("--{boundary}--").into_bytes();
    let mut parts = Vec::new();
    let mut current = Vec::new();
    let mut inside = false;
    for line in body.split_inclusive(|byte| *byte == b'\n') {
        let without_newline = line.strip_suffix(b"\n").unwrap_or(line);
        let trimmed = without_newline
            .strip_suffix(b"\r")
            .unwrap_or(without_newline);
        if trimmed == marker.as_slice() || trimmed == end_marker.as_slice() {
            if inside && !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            if trimmed == end_marker.as_slice() {
                break;
            }
            inside = true;
        } else if inside {
            current.extend_from_slice(line);
        }
    }
    parts
}

fn safe_filename(value: &str, fallback: &str) -> String {
    let decoded = decode_encoded_words(value);
    let cleaned: String = decoded
        .chars()
        .map(|character| {
            if matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            ) || character.is_control()
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

fn parse_address_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut angle_depth = 0usize;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if !in_quotes {
            if ch == '<' {
                angle_depth += 1;
            } else if ch == '>' {
                angle_depth = angle_depth.saturating_sub(1);
            } else if ch == ',' && angle_depth == 0 {
                let decoded = decode_encoded_words(&current).trim().to_string();
                if !decoded.is_empty() {
                    items.push(decoded);
                }
                current.clear();
                continue;
            }
        }
        current.push(ch);
    }
    let decoded = decode_encoded_words(&current).trim().to_string();
    if !decoded.is_empty() {
        items.push(decoded);
    }
    items
}

fn parse_sender(value: &str) -> (String, String) {
    static EMAIL_REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let decoded = decode_encoded_words(value);
    let email_regex = EMAIL_REGEX.get_or_init(|| {
        Regex::new(r"(?i)<?([A-Z0-9._%+\-]+@[A-Z0-9.\-]+\.[A-Z]{2,})>?").expect("email regex")
    });
    let email = email_regex
        .captures(&decoded)
        .and_then(|captures| captures.get(1))
        .map(|item| item.as_str().to_string())
        .unwrap_or_default();
    let name = if email.is_empty() {
        decoded.trim().to_string()
    } else {
        decoded
            .replace(&format!("<{email}>"), "")
            .replace(&email, "")
            .trim()
            .trim_matches('"')
            .trim()
            .to_string()
    };
    (name, email)
}

fn sanitize_css_length(value: &str, allow_negative: bool) -> Option<String> {
    let trimmed = value.trim();
    if trimmed == "0" || trimmed == "0.0" {
        return Some("0".to_string());
    }
    static CSS_LEN_REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let captures = CSS_LEN_REGEX
        .get_or_init(|| Regex::new(r"(?i)^(-?\d+(?:\.\d+)?)(em|rem|px|pt|%)$").expect("css len"))
        .captures(trimmed)?;
    let number = captures.get(1)?.as_str().parse::<f64>().ok()?;
    if !number.is_finite() || (!allow_negative && number < 0.0) {
        return None;
    }
    let unit = captures.get(2)?.as_str().to_ascii_lowercase();
    let limit = match unit.as_str() {
        "em" | "rem" => 12.0,
        "px" => 192.0,
        "pt" => 144.0,
        "%" => 100.0,
        _ => return None,
    };
    if number.abs() > limit {
        return None;
    }
    let number_text = captures.get(1)?.as_str();
    Some(format!("{number_text}{unit}"))
}

fn sanitize_inline_style(value: &str) -> String {
    let mut safe = Vec::new();
    for declaration in value.split(';') {
        let Some((property, raw_value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let raw_value = raw_value.trim();
        let normalized = match property.as_str() {
            "text-indent" => sanitize_css_length(raw_value, true),
            "margin-left" | "margin-right" => sanitize_css_length(raw_value, false),
            "text-align" => {
                let value = raw_value.to_ascii_lowercase();
                if matches!(
                    value.as_str(),
                    "left" | "center" | "right" | "justify" | "start" | "end"
                ) {
                    Some(value)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(value) = normalized {
            safe.push(format!("{property}:{value}"));
        }
    }
    safe.join(";")
}

fn escape_html_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn sanitize_html(input: &str) -> String {
    static STRIP_TAG_REGEXES: std::sync::OnceLock<Vec<(Regex, Regex)>> = std::sync::OnceLock::new();
    static DANGEROUS_ATTR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static STYLE_ATTR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static HREF_ATTR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static IMAGE_TAG: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static IMAGE_SRC: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static IMAGE_ALT: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();

    let tag_regexes = STRIP_TAG_REGEXES.get_or_init(|| {
        [
            "script", "style", "iframe", "object", "embed", "form", "input", "button", "textarea",
            "select", "option", "svg", "math", "canvas", "template", "meta", "link", "base",
            "video", "audio", "source",
        ]
        .iter()
        .map(|tag| {
            (
                Regex::new(&format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}\s*>"))
                    .expect("paired tag regex"),
                Regex::new(&format!(r"(?is)<{tag}\b[^>]*/?>")).expect("single tag regex"),
            )
        })
        .collect()
    });
    let dangerous_attr = DANGEROUS_ATTR.get_or_init(|| {
        Regex::new(
            r#"(?is)[\s/]+(on[a-z0-9_-]+|class|id|srcset|formaction|poster|background|xlink:href)\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)"#,
        )
        .expect("attribute regex")
    });
    let style_attr = STYLE_ATTR.get_or_init(|| {
        Regex::new(r#"(?is)[\s/]+style\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
            .expect("style attribute regex")
    });
    let href_attr = HREF_ATTR.get_or_init(|| {
        Regex::new(r#"(?is)[\s/]+href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
            .expect("href regex")
    });
    let image_tag = IMAGE_TAG.get_or_init(|| Regex::new(r"(?is)<img(?:\s|/)[^>]*>").expect("img"));
    let image_src = IMAGE_SRC.get_or_init(|| {
        Regex::new(r#"(?is)[\s/]+src\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
            .expect("image source regex")
    });
    let image_alt = IMAGE_ALT.get_or_init(|| {
        Regex::new(r#"(?is)[\s/]+alt\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
            .expect("image alt regex")
    });

    // Loop to prevent nested-tag bypasses like `<scr<script></script>ipt>`.
    let mut html = input.to_string();
    for _ in 0..4 {
        let before = html.clone();
        for (paired, single) in tag_regexes {
            html = paired.replace_all(&html, "").into_owned();
            html = single.replace_all(&html, "").into_owned();
        }
        if html == before {
            break;
        }
    }
    for _ in 0..3 {
        let next = dangerous_attr.replace_all(&html, "").into_owned();
        if next == html {
            break;
        }
        html = next;
    }
    html = style_attr
        .replace_all(&html, |captures: &regex::Captures<'_>| {
            let raw = captures
                .get(1)
                .or_else(|| captures.get(2))
                .or_else(|| captures.get(3))
                .map(|item| item.as_str())
                .unwrap_or_default();
            let safe = sanitize_inline_style(raw);
            if safe.is_empty() {
                String::new()
            } else {
                format!(" style=\"{safe}\"")
            }
        })
        .into_owned();
    html = href_attr
        .replace_all(&html, |captures: &regex::Captures<'_>| {
            let value = captures
                .get(1)
                .or_else(|| captures.get(2))
                .or_else(|| captures.get(3))
                .map(|item| item.as_str())
                .unwrap_or_default()
                .trim();
            let lower = value.to_ascii_lowercase();
            if lower.starts_with("https://")
                || lower.starts_with("http://")
                || lower.starts_with("mailto:")
                || lower.starts_with('#')
            {
                format!(
                    " href=\"{}\" rel=\"noreferrer noopener\"",
                    escape_html_attribute(value)
                )
            } else {
                " href=\"#\"".to_string()
            }
        })
        .into_owned();
    html = image_tag
        .replace_all(&html, |captures: &regex::Captures<'_>| {
            let tag = captures
                .get(0)
                .map(|item| item.as_str())
                .unwrap_or_default();
            let source_value = image_src
                .captures(tag)
                .and_then(|items| {
                    items
                        .get(1)
                        .or_else(|| items.get(2))
                        .or_else(|| items.get(3))
                })
                .map(|item| item.as_str().trim())
                .unwrap_or_default();
            let lower = source_value.to_ascii_lowercase();
            if lower.starts_with("data:image/png;base64,")
                || lower.starts_with("data:image/jpeg;base64,")
                || lower.starts_with("data:image/gif;base64,")
                || lower.starts_with("data:image/webp;base64,")
            {
                // Rebuild <img> from scratch so no bypassed event/attributes survive.
                let alt = image_alt
                    .captures(tag)
                    .and_then(|items| {
                        items
                            .get(1)
                            .or_else(|| items.get(2))
                            .or_else(|| items.get(3))
                    })
                    .map(|item| escape_html_attribute(item.as_str()))
                    .unwrap_or_default();
                format!(
                    "<img src=\"{}\" alt=\"{alt}\">",
                    escape_html_attribute(source_value)
                )
            } else if lower.starts_with("https://")
                || lower.starts_with("http://")
                || lower.starts_with("//")
            {
                format!(
                    "<span class=\"mail-remote-image-blocked\" data-remote-src=\"{}\">[远程图片已阻止]</span>",
                    escape_html_attribute(source_value)
                )
            } else {
                "<span class=\"mail-image-blocked\">[不安全图片已阻止]</span>".to_string()
            }
        })
        .into_owned();
    html
}

fn decode_rfc2231_param(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let Some((charset, rest)) = trimmed.split_once('\'') else {
        return decode_encoded_words(trimmed);
    };
    let Some((_lang, encoded)) = rest.split_once('\'') else {
        return decode_encoded_words(trimmed);
    };
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    decoded.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    decode_charset(
        &decoded,
        if charset.is_empty() {
            None
        } else {
            Some(charset)
        },
    )
}

fn collect_part(
    part: MimePart,
    part_id: &str,
    depth: usize,
    parts: &mut usize,
    text_body: &mut String,
    html_body: &mut String,
    attachments: &mut Vec<ParsedAttachment>,
) {
    *parts += 1;
    if *parts > MAX_MIME_PARTS {
        return;
    }
    let content_type_value = part
        .headers
        .get("content-type")
        .map(String::as_str)
        .unwrap_or("text/plain; charset=utf-8");
    let (content_type, content_type_params) = parse_parameters(content_type_value);
    if content_type.starts_with("multipart/") {
        if depth >= MAX_MIME_DEPTH {
            // 层级过深：把整段原始字节保留为附件，不再向下递归。
            attachments.push(ParsedAttachment {
                part_id: part_id.to_string(),
                display_name: format!("嵌套邮件部分-{}.eml", part_id.replace('.', "-")),
                mime_type: content_type,
                content_id: String::new(),
                transfer_encoding: String::new(),
                content_disposition: "attachment".to_string(),
                bytes: part.body,
            });
            return;
        }
        if let Some(boundary) = content_type_params.get("boundary") {
            for (index, raw_child) in split_multipart(&part.body, boundary)
                .into_iter()
                .enumerate()
            {
                let (header, body) = split_header_body(&raw_child);
                let (headers, _) = parse_headers(header);
                collect_part(
                    MimePart {
                        headers,
                        body: body.to_vec(),
                    },
                    &format!("{part_id}.{}", index + 1),
                    depth + 1,
                    parts,
                    text_body,
                    html_body,
                    attachments,
                );
            }
        }
        return;
    }

    let disposition_value = part
        .headers
        .get("content-disposition")
        .cloned()
        .unwrap_or_default();
    let (disposition, disposition_params) = parse_parameters(&disposition_value);
    let decoded_rfc2231 = disposition_params
        .get("filename*")
        .or_else(|| content_type_params.get("name*"))
        .map(|raw| decode_rfc2231_param(raw));
    let filename = decoded_rfc2231
        .as_deref()
        .or_else(|| disposition_params.get("filename").map(String::as_str))
        .or_else(|| content_type_params.get("name").map(String::as_str));
    let is_attachment = disposition == "attachment" || filename.is_some();
    if !is_attachment && content_type == "text/plain" {
        let decoded = decode_body(&part.headers, &part.body);
        if !decoded.trim().is_empty() {
            if !text_body.is_empty() {
                text_body.push_str("\n\n");
            }
            text_body.push_str(decoded.trim());
        }
        return;
    }
    if !is_attachment && content_type == "text/html" {
        let decoded = decode_body(&part.headers, &part.body);
        if !decoded.trim().is_empty() {
            if !html_body.is_empty() {
                html_body.push('\n');
            }
            html_body.push_str(&sanitize_html(&decoded));
        }
        return;
    }

    let transfer_encoding = part
        .headers
        .get("content-transfer-encoding")
        .cloned()
        .unwrap_or_default();
    let bytes = match transfer_encoding.trim().to_ascii_lowercase().as_str() {
        "base64" => decode_base64_bytes(&part.body),
        "quoted-printable" => decode_quoted_printable(&part.body, false),
        _ => part.body,
    };
    let fallback = format!("attachment-{}.bin", part_id.replace('.', "-"));
    attachments.push(ParsedAttachment {
        part_id: part_id.to_string(),
        display_name: safe_filename(filename.unwrap_or(&fallback), &fallback),
        mime_type: if content_type.is_empty() {
            "application/octet-stream".to_string()
        } else {
            content_type
        },
        content_id: part
            .headers
            .get("content-id")
            .map(|value| value.trim_matches(['<', '>']).to_string())
            .unwrap_or_default(),
        transfer_encoding,
        content_disposition: disposition,
        bytes,
    });
}

fn plain_preview(value: &str) -> String {
    let stripped = Regex::new(r"(?is)<[^>]+>")
        .expect("html tag regex")
        .replace_all(value, " ");
    let compact = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(320).collect()
}

pub fn parse(raw: &[u8]) -> ParsedMail {
    let (header_bytes, body) = split_header_body(raw);
    let (headers, raw_headers) = parse_headers(header_bytes);
    let mut text_body = String::new();
    let mut html_body = String::new();
    let mut attachments = Vec::new();
    let mut parts = 0usize;
    collect_part(
        MimePart {
            headers: headers.clone(),
            body: body.to_vec(),
        },
        "1",
        0,
        &mut parts,
        &mut text_body,
        &mut html_body,
        &mut attachments,
    );
    if text_body.trim().is_empty() && !html_body.trim().is_empty() {
        text_body = plain_preview(&html_body);
    }
    let (sender_name, sender_email) =
        parse_sender(headers.get("from").map(String::as_str).unwrap_or_default());
    ParsedMail {
        subject: decode_encoded_words(
            headers
                .get("subject")
                .map(String::as_str)
                .unwrap_or_default(),
        ),
        sender_name,
        sender_email,
        recipients: parse_address_list(headers.get("to").map(String::as_str).unwrap_or_default()),
        cc: parse_address_list(headers.get("cc").map(String::as_str).unwrap_or_default()),
        message_id: headers
            .get("message-id")
            .map(|value| normalize_message_id(value))
            .unwrap_or_default(),
        in_reply_to: headers
            .get("in-reply-to")
            .and_then(|value| parse_message_ids(value).into_iter().next())
            .unwrap_or_default(),
        references: headers
            .get("references")
            .map(|value| parse_message_ids(value))
            .unwrap_or_default(),
        sent_at: headers.get("date").cloned(),
        preview: plain_preview(if text_body.is_empty() {
            &html_body
        } else {
            &text_body
        }),
        text_body,
        html_body,
        raw_headers,
        attachments,
    }
}

pub fn attachment_by_part_id(raw: &[u8], part_id: &str) -> Option<ParsedAttachment> {
    parse(raw)
        .attachments
        .into_iter()
        .find(|attachment| attachment.part_id == part_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_thread_headers() {
        let raw = b"Message-ID: <reply@example.com>\r\nIn-Reply-To: <parent@example.com>\r\nReferences: <root@example.com> <parent@example.com>\r\nSubject: Re: Thread\r\n\r\nBody";
        let parsed = parse(raw);
        assert_eq!(parsed.message_id, "reply@example.com");
        assert_eq!(parsed.in_reply_to, "parent@example.com");
        assert_eq!(
            parsed.references,
            vec![
                "root@example.com".to_string(),
                "parent@example.com".to_string()
            ]
        );
    }

    #[test]
    fn parses_encoded_subject_and_attachment() {
        let raw = concat!(
            "From: =?UTF-8?B?5rWL6K+V?= <test@example.com>\r\n",
            "To: user@example.com\r\n",
            "Subject: =?UTF-8?B?56CU56m25oql5ZGK?=\r\n",
            "Content-Type: multipart/mixed; boundary=abc\r\n\r\n",
            "--abc\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n正文\r\n",
            "--abc\r\nContent-Type: application/pdf; name=paper.pdf\r\n",
            "Content-Disposition: attachment; filename=paper.pdf\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\nJVBERg==\r\n--abc--\r\n"
        );
        let parsed = parse(raw.as_bytes());
        assert_eq!(parsed.subject, "研究报告");
        assert_eq!(parsed.sender_name, "测试");
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].display_name, "paper.pdf");
        assert_eq!(parsed.attachments[0].bytes, b"%PDF");
    }

    #[test]
    fn blocks_remote_images_and_active_content() {
        let raw = b"Content-Type: text/html; charset=utf-8\r\n\r\n<script>alert(1)</script><img src=\"https://x.test/a.png\"><p onclick=\"x()\">safe</p>";
        let parsed = parse(raw);
        assert!(!parsed.html_body.contains("script"));
        assert!(!parsed.html_body.contains("onclick"));
        assert!(parsed
            .html_body
            .contains("data-remote-src=\"https://x.test/a.png\""));
        assert!(parsed.html_body.contains("远程图片已阻止"));
        assert!(!parsed
            .html_body
            .contains("<img src=\"https://x.test/a.png\""));
    }

    #[test]
    fn keeps_safe_paragraph_formatting_and_drops_unsafe_css() {
        let raw = concat!(
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<p style=\"text-indent:2em;margin-left:4em;text-align:right;color:red;",
            "background-image:url(https://evil.test/x)\" onclick=\"x()\">formatted</p>",
        );
        let parsed = parse(raw.as_bytes());
        assert!(parsed.html_body.contains("text-indent:2em"));
        assert!(parsed.html_body.contains("margin-left:4em"));
        assert!(parsed.html_body.contains("text-align:right"));
        assert!(!parsed.html_body.contains("color:red"));
        assert!(!parsed.html_body.contains("background-image"));
        assert!(!parsed.html_body.contains("onclick"));
    }

    #[test]
    fn sanitizes_unquoted_style_attributes() {
        let raw =
            b"Content-Type: text/html; charset=utf-8\r\n\r\n<p style=text-indent:2em>formatted</p>";
        let parsed = parse(raw);
        assert!(parsed.html_body.contains("style=\"text-indent:2em\""));
    }

    #[test]
    fn rejects_dangerous_or_excessive_paragraph_lengths() {
        let raw = concat!(
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<div style=\"text-indent:expression(alert(1));margin-left:9999px;",
            "margin-right:-2em;text-align:fixed\">safe</div>",
        );
        let parsed = parse(raw.as_bytes());
        assert!(!parsed.html_body.contains("expression"));
        assert!(!parsed.html_body.contains("9999px"));
        assert!(!parsed.html_body.contains("margin-right"));
        assert!(!parsed.html_body.contains("text-align"));
    }

    /// 构造 `depth` 层嵌套的 multipart/mixed 邮件。
    fn nested_multipart_message(depth: usize) -> Vec<u8> {
        fn part(level: usize, depth: usize) -> String {
            if level >= depth {
                return "Content-Type: text/plain; charset=utf-8\r\n\r\nhello".to_string();
            }
            format!(
                "Content-Type: multipart/mixed; boundary=b{level}\r\n\r\n--b{level}\r\n{}\r\n--b{level}--\r\n",
                part(level + 1, depth)
            )
        }
        let mut message =
            String::from("Content-Type: multipart/mixed; boundary=b0\r\n\r\n--b0\r\n");
        message.push_str(&part(1, depth));
        message.push_str("\r\n--b0--\r\n");
        message.into_bytes()
    }

    #[test]
    fn deep_multipart_nesting_is_capped_and_preserved_as_attachment() {
        // 远超 MAX_MIME_DEPTH 的嵌套必须被截断，且剩余内容不丢（转成附件）。
        let raw = nested_multipart_message(MAX_MIME_DEPTH + 8);
        let parsed = parse(&raw);
        assert!(
            parsed
                .attachments
                .iter()
                .any(|attachment| attachment.display_name.starts_with("嵌套邮件部分-")),
            "超过深度上限的子树应保留为附件"
        );
        assert!(parsed.attachments.len() <= MAX_MIME_PARTS);
    }

    #[test]
    fn part_count_is_capped() {
        let mut body = String::from("Content-Type: multipart/mixed; boundary=b\r\n\r\n");
        for index in 0..(MAX_MIME_PARTS + 120) {
            body.push_str(&format!(
                "--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nline{index}\r\n"
            ));
        }
        body.push_str("--b--\r\n");
        let parsed = parse(body.as_bytes());
        let parsed_parts = parsed
            .text_body
            .lines()
            .filter(|line| line.starts_with("line"))
            .count();
        assert!(
            parsed_parts <= MAX_MIME_PARTS,
            "解析分片数应被 {MAX_MIME_PARTS} 限制，实际 {parsed_parts}"
        );
        assert!(parsed_parts > 0, "截断后仍应保留前若干个分片");
    }

    #[test]
    fn sanitize_html_blocks_nested_scripts_unquoted_js_and_event_handlers() {
        let malicious = concat!(
            r#"<scr<script>ipt>alert(1)</scr</script>ipt>"#,
            r#"<a href=javascript:alert(1)>click</a>"#,
            r#"<div/onclick=alert(2)>hi</div>"#,
            r#"<img src="https://evil.example/a.png" onerror="alert(3)">"#,
            r#"<base href="https://evil.example/">"#,
        );
        let cleaned = sanitize_html(malicious);
        let lower = cleaned.to_ascii_lowercase();
        assert!(!lower.contains("<script"));
        assert!(!lower.contains("javascript:"));
        assert!(!lower.contains("onclick"));
        assert!(!lower.contains("onerror"));
        assert!(!lower.contains("<base"));
        assert!(cleaned.contains("data-remote-src=\"https://evil.example/a.png\""));
    }
}
