//! QQ CalDAV read and guarded write operations. All requests are restricted to dav.qq.com.
use chrono::{Duration as ChronoDuration, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use quick_xml::{events::Event, Reader};
use reqwest::{header, Client, Method, Url};
use std::{collections::HashSet, time::Duration};

const QQ_CALDAV: &str = "https://dav.qq.com/calendar/";
const MAX_RESPONSE_BYTES: usize = 12 * 1024 * 1024;
// Keep fallback collection scans bounded even when the provider returns old events.
const MAX_FALLBACK_OBJECTS: usize = 500;
const MAX_TOTAL_FALLBACK_OBJECTS: usize = 1000;
const MULTIGET_BATCH_SIZE: usize = 20;
// Stop quickly if every listed item is unreachable instead of hammering QQ.
const MAX_CONSECUTIVE_NOT_FOUND: usize = 12;
const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<D:propfind xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:current-user-principal/><C:calendar-home-set/><D:resourcetype/><D:displayname/></D:prop>
</D:propfind>"#;

#[derive(Debug, Clone)]
pub struct RemoteEvent {
    pub calendar_url: String,
    pub uid: String,
    pub recurrence_id: String,
    pub title: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub all_day: bool,
    pub resource_href: String,
    pub etag: String,
    /// None means the server did not specify a task completion state.
    pub completed: Option<bool>,
}

#[derive(Default, Clone, Debug)]
struct DavResponse {
    href: String,
    principal: String,
    calendar_home: String,
    display_name: String,
    is_calendar: bool,
    is_collection: bool,
    calendar_data: String,
    etag: String,
}

#[derive(Debug, Clone)]
pub struct CalendarCollection {
    pub url: String,
    pub display_name: String,
}

#[derive(Debug)]
pub struct FetchResult {
    pub events: Vec<RemoteEvent>,
    pub skipped_recurring: usize,
    pub calendar_count: usize,
    /// Only non-sensitive counts and request stages; never contains event text or credentials.
    pub diagnostic: String,
    /// At least one advertised resource could not be retrieved; never overwrite a complete cache.
    pub incomplete: bool,
}

fn safe_qq_url(base: &str, target: &str) -> Result<Url, String> {
    let base = Url::parse(base).map_err(|_| "日历服务器地址无效")?;
    let result = base.join(target).map_err(|_| "日历资源地址无效")?;
    if result.scheme() != "https"
        || result.host_str() != Some("dav.qq.com")
        || result.port_or_known_default() != Some(443)
        || !result.username().is_empty()
        || result.password().is_some()
    {
        return Err("QQ 日历返回了非官方的资源地址，已阻止凭据发送".into());
    }
    Ok(result)
}

fn local_name(raw: &[u8]) -> String {
    let bytes = raw.rsplit(|item| *item == b':').next().unwrap_or(raw);
    String::from_utf8_lossy(bytes).to_ascii_lowercase()
}

fn decode_text(raw: &[u8]) -> Result<String, String> {
    let value = std::str::from_utf8(raw).map_err(|_| "日历 XML 字符编码无效")?;
    quick_xml::escape::unescape(value)
        .map(|text| text.into_owned())
        .map_err(|_| "日历 XML 实体编码无效".into())
}

// XML text can be split into Text and GeneralRef events by quick-xml 0.38.
// Always route both types through the same destination; otherwise numeric
// character references such as &#13;&#10; disappear before ICS parsing.
fn append_dav_text(current: &mut DavResponse, stack: &[String], data: &str) {
    match stack.last().map(String::as_str) {
        Some("href") => {
            if stack.iter().any(|item| item == "current-user-principal") {
                current.principal.push_str(data);
            } else if stack.iter().any(|item| item == "calendar-home-set") {
                current.calendar_home.push_str(data);
            } else if stack.len() >= 2 && stack[stack.len() - 2] == "response" {
                current.href.push_str(data);
            }
        }
        Some("calendar-data") => current.calendar_data.push_str(data),
        Some("getetag") => current.etag.push_str(data),
        Some("displayname") => current.display_name.push_str(data),
        _ => {}
    }
}

fn parse_multistatus(xml: &str) -> Result<Vec<DavResponse>, String> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<String> = Vec::new();
    let mut responses = Vec::new();
    let mut current = DavResponse::default();
    loop {
        match reader
            .read_event()
            .map_err(|_| "QQ 日历返回了不合法的 XML")?
        {
            Event::Start(element) => {
                let name = local_name(element.name().as_ref());
                if name == "response" {
                    current = DavResponse::default();
                }
                if stack.iter().any(|item| item == "resourcetype") {
                    if name == "calendar" {
                        current.is_calendar = true;
                    }
                    if name == "collection" {
                        current.is_collection = true;
                    }
                }
                stack.push(name);
            }
            Event::Empty(element) => {
                if stack.iter().any(|item| item == "resourcetype") {
                    let name = local_name(element.name().as_ref());
                    if name == "calendar" {
                        current.is_calendar = true;
                    }
                    if name == "collection" {
                        current.is_collection = true;
                    }
                }
            }
            Event::Text(text) => {
                let data = decode_text(text.as_ref())?;
                append_dav_text(&mut current, &stack, &data);
            }
            Event::GeneralRef(reference) => {
                // GeneralRef is NOT a Text event in quick-xml 0.38.4.
                // Recreate the reference exactly once and XML-unescape it.
                // For &amp;#13; this appends '&', then the following Text
                // appends '#13;' (handled by normalized_ics_body later).
                // For &#13; this directly appends the CR character.
                let entity = std::str::from_utf8(reference.as_ref())
                    .map_err(|_| "QQ 日历 XML 实体编码无效")?;
                let encoded = format!("&{entity};");
                let data = decode_text(encoded.as_bytes())?;
                append_dav_text(&mut current, &stack, &data);
            }
            Event::CData(text) => {
                // CDATA is already unescaped; do not XML-unescape it again.
                if stack.last().map(String::as_str) == Some("calendar-data") {
                    current
                        .calendar_data
                        .push_str(&String::from_utf8_lossy(text.as_ref()));
                }
            }
            Event::End(element) => {
                let name = local_name(element.name().as_ref());
                if stack.pop().as_deref() != Some(name.as_str()) {
                    return Err("QQ 日历 XML 标签不匹配".into());
                }
                if name == "response" {
                    responses.push(std::mem::take(&mut current));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("QQ 日历 XML 提前结束".into());
    }
    Ok(responses)
}

// Some CalDAV providers double-escape CR/LF character references inside
// <calendar-data>. XML decoding then leaves literal "&#13;&#10;" rather than
// iCalendar content-line separators. Only decode numeric references for CR/LF;
// never decode arbitrary HTML entities in event titles or descriptions.
fn decode_numeric_ics_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut remaining = input;
    while let Some(start) = remaining.find("&#") {
        out.push_str(&remaining[..start]);
        let after = &remaining[start + 2..];
        if let Some(end) = after.find(';').filter(|end| *end <= 12) {
            let number = &after[..end];
            let parsed = if let Some(hex) = number
                .strip_prefix('x')
                .or_else(|| number.strip_prefix('X'))
            {
                u32::from_str_radix(hex, 16).ok()
            } else {
                number.parse::<u32>().ok()
            };
            if let Some(code @ (10 | 13)) = parsed {
                out.push(if code == 10 { '\n' } else { '\r' });
                remaining = &after[end + 1..];
                continue;
            }
        }
        out.push_str("&#");
        remaining = after;
    }
    out.push_str(remaining);
    out
}

fn normalized_ics_body(body: &str) -> String {
    let mut text = body.replace("\r\n", "\n").replace('\r', "\n");
    if text.contains('\n') {
        return text;
    }

    // These fallbacks are applied only when *no* physical line breaks exist.
    // Do not blindly split on property names: SUMMARY and DESCRIPTION may
    // legitimately contain those strings in user-authored text.
    text = decode_numeric_ics_newlines(&text)
        .replace("\r\n", "\n")
        .replace(['\r', '\u{0085}', '\u{2028}', '\u{2029}'], "\n");
    if !text.contains('\n') {
        text = text
            .replace(r"\r\n", "\n")
            .replace(r"\n", "\n")
            .replace(r"\r", "\n");
    }
    text
}

fn unfold_ics(body: &str) -> Result<Vec<String>, String> {
    let normalized = normalized_ics_body(body);
    if !normalized.contains('\n')
        && (normalized.contains("BEGIN:VEVENT") || normalized.contains("BEGIN:VTODO"))
    {
        return Err("QQ 日历响应包含日程，但 calendar-data 缺少可识别的行分隔符；解析已停止，原有日程缓存保持不变".into());
    }
    let mut result: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(previous) = result.last_mut() {
                previous.push_str(&line[1..]);
            }
        } else {
            result.push(line.to_string());
        }
    }
    Ok(result)
}

fn ics_value(line: &str, key: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once(':')?;
    let (field, _) = name.split_once(';').unwrap_or((name, ""));
    if field.eq_ignore_ascii_case(key) {
        Some((name.to_string(), value.to_string()))
    } else {
        None
    }
}

fn unescape_ics(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => output.push('\n'),
                Some(',') => output.push(','),
                Some(';') => output.push(';'),
                Some('\\') => output.push('\\'),
                Some(other) => {
                    output.push('\\');
                    output.push(other);
                }
                None => output.push('\\'),
            }
        } else {
            output.push(c);
        }
    }
    output
}

fn beijing_time(raw: &str, name: &str) -> Result<(String, bool), String> {
    let timezone = FixedOffset::east_opt(8 * 3600).expect("fixed offset");
    if raw.len() == 8 {
        let date = NaiveDate::parse_from_str(raw, "%Y%m%d").map_err(|_| "全天日程日期无效")?;
        return Ok((format!("{}T00:00:00", date.format("%Y-%m-%d")), true));
    }
    if raw.ends_with('Z') {
        let dt = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%SZ")
            .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%MZ"))
            .map_err(|_| "UTC 日程时间无效")?;
        return Ok((
            Utc.from_utc_datetime(&dt)
                .with_timezone(&timezone)
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string(),
            false,
        ));
    }
    let dt = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M"))
        .map_err(|_| "日程时间格式无效")?;
    // QQ Calendar normally uses Asia/Shanghai. Do not silently misinterpret other zones.
    if let Some(tzid) = name.split(';').find_map(|p| p.strip_prefix("TZID=")) {
        let tzid = tzid.trim_matches('"');
        if tzid != "Asia/Shanghai"
            && tzid != "Asia/Chongqing"
            && tzid != "Asia/Hong_Kong"
            && tzid != "Asia/Tokyo"
            && tzid != "UTC"
            && tzid != "TZ08"
        {
            return Err(format!("暂不支持日历时区 {tzid}，已保留原缓存"));
        }
        let utc_offset = if tzid == "Asia/Tokyo" {
            9
        } else if tzid == "UTC" {
            0
        } else {
            8
        };
        let instant = dt - ChronoDuration::hours(utc_offset);
        return Ok((
            (instant + ChronoDuration::hours(8))
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string(),
            false,
        ));
    }
    Ok((dt.format("%Y-%m-%dT%H:%M:%S").to_string(), false))
}

fn parse_ics(body: &str, calendar_url: &str) -> Result<(Vec<RemoteEvent>, usize), String> {
    let mut events = Vec::new();
    let mut inside = false;
    let mut event_kind = "";
    let mut fields: Vec<String> = Vec::new();
    let mut skipped_recurring = 0;
    for line in unfold_ics(body)? {
        if line == "BEGIN:VEVENT" || line == "BEGIN:VTODO" {
            if inside {
                return Err("日程 iCalendar 嵌套结构错误".into());
            }
            inside = true;
            event_kind = if line == "BEGIN:VTODO" {
                "VTODO"
            } else {
                "VEVENT"
            };
            fields.clear();
            continue;
        }
        if line == "END:VEVENT" || line == "END:VTODO" {
            if !inside || (line == "END:VTODO") != (event_kind == "VTODO") {
                return Err("日程 iCalendar 结构错误".into());
            }
            inside = false;
            let get = |key: &str| fields.iter().find_map(|line| ics_value(line, key));
            if get("STATUS").is_some_and(|(_, v)| v == "CANCELLED") {
                continue;
            }
            if get("RRULE").is_some() || get("RDATE").is_some() || get("EXDATE").is_some() {
                // Servers that implement calendar-data/expand return standalone instances.
                // Unexpanded recurrences must not be silently turned into single events.
                skipped_recurring += 1;
                continue;
            }
            let (_, uid) = get("UID").ok_or("日历日程缺少 UID")?;
            if uid.trim().is_empty() {
                return Err("日历日程 UID 不能为空".into());
            }
            // A VTODO may have DUE without DTSTART. Such reminders appear on the due date.
            let start_field = get("DTSTART").or_else(|| {
                if event_kind == "VTODO" {
                    get("DUE")
                } else {
                    None
                }
            });
            // VTODO is valid without DTSTART/DUE; it belongs in Todo List,
            // but has no calendar date. Never invent a due date for it.
            let (start_at, all_day) = match start_field {
                Some((name, value)) => beijing_time(&value, &name)?,
                None if event_kind == "VTODO" => (String::new(), false),
                None => return Err("日历日程缺少 DTSTART".into()),
            };
            let end_at = get("DTEND")
                .or_else(|| {
                    if event_kind == "VTODO" {
                        get("DUE")
                    } else {
                        None
                    }
                })
                .map(|(name, value)| beijing_time(&value, &name).map(|(time, _)| time))
                .transpose()?;
            let recurrence_id = get("RECURRENCE-ID").map(|(_, s)| s).unwrap_or_default();
            let mut title = get("SUMMARY")
                .map(|(_, s)| unescape_ics(&s))
                .unwrap_or_else(|| "(无标题)".into());
            let uid = if event_kind == "VTODO" {
                title = format!("提醒 · {title}");
                format!("todo:{uid}")
            } else {
                uid
            };
            let location = get("LOCATION")
                .map(|(_, s)| unescape_ics(&s))
                .unwrap_or_default();
            let notes = get("DESCRIPTION")
                .map(|(_, s)| unescape_ics(&s))
                .unwrap_or_default();
            let completed = if event_kind == "VTODO" {
                match get("STATUS").map(|(_, value)| value.to_ascii_uppercase()) {
                    Some(value) if value == "COMPLETED" => Some(true),
                    Some(value) if value == "NEEDS-ACTION" || value == "IN-PROCESS" => Some(false),
                    _ if get("COMPLETED").is_some() => Some(true),
                    _ => None,
                }
            } else {
                None
            };
            events.push(RemoteEvent {
                calendar_url: calendar_url.into(),
                uid,
                recurrence_id,
                title,
                start_at,
                end_at,
                location,
                notes,
                all_day,
                resource_href: String::new(),
                etag: String::new(),
                completed,
            });
            continue;
        }
        if inside {
            fields.push(line);
        }
    }
    if inside {
        return Err("日历数据包含未闭合的 VEVENT".into());
    }
    Ok((events, skipped_recurring))
}

async fn request(
    client: &Client,
    method: &str,
    url: &Url,
    username: &str,
    password: &str,
    depth: &str,
    body: &str,
) -> Result<String, String> {
    let method = Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let method_name = method.as_str().to_string();
    let response = client
        .request(method, url.clone())
        .basic_auth(username, Some(password))
        .header("Depth", depth)
        .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
        .header(header::ACCEPT, "application/xml")
        .body(body.to_owned())
        .send()
        .await
        .map_err(|e| format!("连接 QQ 日历失败：{e}"))?;
    if response.status().as_u16() == 401 || response.status().as_u16() == 403 {
        return Err("QQ 日历认证失败或 CalDAV 未启用，请检查授权码及账户设置".into());
    }
    if !response.status().is_success() {
        eprintln!("[QQ-CALDAV-DIAG-1013] stage={} status={} path_depth={} path_is_calendar={} redirected={}",
            method_name, response.status().as_u16(), url.path_segments().map(|s| s.count()).unwrap_or(0),
            url.path().ends_with("/calendar/"), response.url().path() != url.path());
        return Err(format!(
            "QQ 日历 {method_name} {} 返回 HTTP {}",
            url.path(),
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err("QQ 日历响应超过大小限制".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("QQ 日历响应超过大小限制".into());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "QQ 日历响应非 UTF-8".into())
}

fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if url.scheme() == "https"
                && url.host_str() == Some("dav.qq.com")
                && url.port_or_known_default() == Some(443)
                && attempt.previous().len() < 5
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}

async fn discover(
    client: &Client,
    username: &str,
    password: &str,
) -> Result<Vec<CalendarCollection>, String> {
    let base = Url::parse(QQ_CALDAV).expect("constant url");
    let root_xml = request(
        client,
        "PROPFIND",
        &base,
        username,
        password,
        "0",
        PROPFIND_BODY,
    )
    .await?;
    let root = parse_multistatus(&root_xml)?
        .into_iter()
        .next()
        .ok_or("QQ 日历未返回账户信息")?;
    if root.is_calendar {
        return Ok(vec![CalendarCollection {
            url: base.to_string(),
            display_name: "QQ 日历".into(),
        }]);
    }
    let home = if !root.calendar_home.is_empty() {
        safe_qq_url(QQ_CALDAV, &root.calendar_home)?
    } else if !root.principal.is_empty() {
        let principal = safe_qq_url(QQ_CALDAV, &root.principal)?;
        let xml = request(
            client,
            "PROPFIND",
            &principal,
            username,
            password,
            "0",
            PROPFIND_BODY,
        )
        .await?;
        let principal_response = parse_multistatus(&xml)?
            .into_iter()
            .next()
            .ok_or("QQ 日历未返回日历目录")?;
        if principal_response.calendar_home.is_empty() {
            return Err("QQ 日历没有提供 calendar-home-set".into());
        }
        safe_qq_url(principal.as_str(), &principal_response.calendar_home)?
    } else {
        return Err("QQ 日历服务未提供 CalDAV 账户发现信息".into());
    };
    let xml = request(
        client,
        "PROPFIND",
        &home,
        username,
        password,
        "1",
        PROPFIND_BODY,
    )
    .await?;
    let mut calendars: Vec<CalendarCollection> = Vec::new();
    for item in parse_multistatus(&xml)? {
        if item.is_calendar && !item.href.is_empty() {
            let url = safe_qq_url(home.as_str(), &item.href)?.to_string();
            if !calendars.iter().any(|candidate| candidate.url == url) {
                let display_name = if item.display_name.trim().is_empty() {
                    format!("日历集合 {}", calendars.len() + 1)
                } else {
                    item.display_name.trim().to_string()
                };
                calendars.push(CalendarCollection { url, display_name });
            }
        }
    }
    if calendars.is_empty() {
        return Err("QQ 日历账户连接成功，但没有发现可读取的日历集合".into());
    }
    Ok(calendars)
}

/// Discover calendars using only PROPFIND: no per-event GET or REPORT requests.
pub async fn discover_collections(
    username: &str,
    password: &str,
) -> Result<Vec<CalendarCollection>, String> {
    let client = http_client()?;
    discover(&client, username, password).await
}

// Limit the snapshot to roughly the same interval as the normal server-side query.
fn within_window(event: &RemoteEvent, from: NaiveDate, to: NaiveDate) -> bool {
    if event.uid.starts_with("todo:") {
        // A VTODO is a task, not a time-range event. Retain even overdue
        // and undated items returned by a VTODO query.
        return true;
    }
    let start = &event.start_at[..10];
    let from_key = from.format("%Y-%m-%d").to_string();
    let to_key = to.format("%Y-%m-%d").to_string();
    let end = event.end_at.as_deref().unwrap_or(&event.start_at);
    start < to_key.as_str() && &end[..10] >= from_key.as_str()
}

// If a server does not implement REPORT/calendar-data reliably, collect resource
// hrefs with PROPFIND and retrieve their .ics bodies via GET. Never log the body.
async fn request_ics(
    client: &Client,
    url: &Url,
    username: &str,
    password: &str,
) -> Result<String, String> {
    let response = client
        .get(url.clone())
        .basic_auth(username, Some(password))
        .header(header::ACCEPT, "text/calendar")
        .send()
        .await
        .map_err(|e| format!("读取 QQ 日程资源失败：{e}"))?;
    if response.status().as_u16() == 401 || response.status().as_u16() == 403 {
        return Err("QQ 日历日程资源认证失败".into());
    }
    if !response.status().is_success() {
        eprintln!("[QQ-CALDAV-DIAG-1013] GET status={} path_depth={} path_ics={} redirected={} final_status={}",
            response.status().as_u16(), url.path_segments().map(|s| s.count()).unwrap_or(0),
            url.path().ends_with(".ics"), response.url().path() != url.path(), response.status().as_u16());
        return Err(format!(
            "QQ 日程资源 GET 返回 HTTP {}",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
    {
        return Err("QQ 日程资源体积过大".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("QQ 日程资源体积过大".into());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "QQ 日程资源编码非 UTF-8".into())
}

// CalDAV multiget accepts resource URI paths in DAV:href. Using the full
// `https://...` URL causes interoperability problems on some DAV servers.
fn multiget_body(batch: &[Url]) -> String {
    let hrefs = batch
        .iter()
        .map(|resource| {
            let escaped = resource
                .path()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;");
            format!("<D:href>{escaped}</D:href>")
        })
        .collect::<Vec<_>>()
        .join("");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<C:calendar-multiget xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:getetag/><C:calendar-data/></D:prop>{hrefs}
</C:calendar-multiget>"#
    )
}

/// Parse a CalDAV multistatus body without interpreting a successful 207 as
/// proof that the server actually supplied any event objects.
fn read_report(
    xml: &str,
    calendar: &Url,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<(Vec<RemoteEvent>, usize, usize, usize, usize), String> {
    let rows = parse_multistatus(xml)?;
    let response_count = rows.len();
    let mut events = Vec::new();
    let mut recurring = 0;
    let mut ical_count = 0;
    let mut task_count = 0;
    // Aggregate only non-sensitive shape/count data, never content, dates, or IDs.
    let mut raw_event_markers = 0usize;
    let mut parsed_before_filter = 0usize;
    let mut data_without_newline = 0usize;
    let mut literal_escaped_newline = 0usize;
    let mut normalized_rows = 0usize;
    for row in rows {
        if row.calendar_data.trim().is_empty() {
            continue;
        }
        ical_count += 1;
        raw_event_markers += row.calendar_data.matches("BEGIN:VEVENT").count();
        task_count += row.calendar_data.matches("BEGIN:VTODO").count();
        if !row.calendar_data.contains('\n') && !row.calendar_data.contains('\r') {
            data_without_newline += 1;
        }
        if row.calendar_data.contains(r"\nBEGIN:") || row.calendar_data.contains(r"\r\nBEGIN:") {
            literal_escaped_newline += 1;
        }
        if !row.calendar_data.contains('\n')
            && normalized_ics_body(&row.calendar_data).contains('\n')
        {
            normalized_rows += 1;
        }
        let (mut parsed, skipped) = parse_ics(&row.calendar_data, calendar.as_str())?;
        let href = if row.href.is_empty() {
            String::new()
        } else {
            safe_qq_url(calendar.as_str(), &row.href)?.to_string()
        };
        for event in &mut parsed {
            event.resource_href = href.clone();
            event.etag = row.etag.trim().to_string();
        }
        parsed_before_filter += parsed.len();
        recurring += skipped;
        events.extend(
            parsed
                .into_iter()
                .filter(|event| within_window(event, from, to)),
        );
    }
    eprintln!(
        "[QQ-CALDAV-PARSE-1013] query rows={} data_rows={} vevent_markers={} vtodo_markers={} parsed={} kept={} recurrence_skipped={} no_linebreak={} escaped_break_rows={} normalized_rows={}",
        response_count, ical_count, raw_event_markers, task_count, parsed_before_filter,
        events.len(), recurring, data_without_newline, literal_escaped_newline, normalized_rows,
    );
    Ok((events, recurring, response_count, ical_count, task_count))
}

pub async fn fetch_selected(
    username: &str,
    password: &str,
    selected_urls: &[String],
) -> Result<FetchResult, String> {
    eprintln!(
        "[QQ-CALDAV-DIAG-1013] fetch-selected calendars={}",
        selected_urls.len()
    );
    let client = http_client()?;
    let mut calendars = Vec::new();
    let mut seen = HashSet::new();
    for target in selected_urls {
        let url = safe_qq_url(QQ_CALDAV, target)?;
        if seen.insert(url.to_string()) {
            calendars.push(url);
        }
    }
    let today = Utc::now().date_naive();
    let from = today - ChronoDuration::days(90);
    let to = today + ChronoDuration::days(370);
    let start = format!("{}T000000Z", from.format("%Y%m%d"));
    let end = format!("{}T000000Z", to.format("%Y%m%d"));
    let expanded_report = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:getetag/><C:calendar-data><C:expand start="{start}" end="{end}"/></C:calendar-data></D:prop>
<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT"><C:time-range start="{start}" end="{end}"/></C:comp-filter></C:comp-filter></C:filter>
</C:calendar-query>"#
    );
    let plain_report =
        expanded_report.replace(&format!("<C:expand start=\"{start}\" end=\"{end}\"/>"), "");
    // No server-side time filter; used only if the filtered REPORT is empty.
    let simple_report = r#"<?xml version="1.0" encoding="UTF-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:getetag/><C:calendar-data/></D:prop>
<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT"/></C:comp-filter></C:filter>
</C:calendar-query>"#;
    let todo_report = r#"<?xml version="1.0" encoding="UTF-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:getetag/><C:calendar-data/></D:prop>
<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VTODO"/></C:comp-filter></C:filter>
</C:calendar-query>"#;
    let property_probe = r#"<?xml version="1.0" encoding="UTF-8"?>
<D:propfind xmlns:D="DAV:"><D:prop><D:getetag/><D:resourcetype/></D:prop></D:propfind>"#;

    let mut result = FetchResult {
        events: Vec::new(),
        skipped_recurring: 0,
        calendar_count: calendars.len(),
        diagnostic: String::new(),
        incomplete: false,
    };
    let mut details: Vec<String> = Vec::new();
    let mut total_fallback_resources = 0usize;
    for calendar in calendars {
        eprintln!(
            "[QQ-CALDAV-DIAG-1013] calendar-begin path_depth={}",
            calendar.path_segments().map(|s| s.count()).unwrap_or(0)
        );
        // First try the existing RFC 4791 request; some providers return a
        // successful but empty 207 when expansion/time-range is unsupported.
        let mut xml = match request(
            &client,
            "REPORT",
            &calendar,
            username,
            password,
            "1",
            &expanded_report,
        )
        .await
        {
            Ok(body) => body,
            Err(error)
                if error.contains("HTTP 400")
                    || error.contains("HTTP 500")
                    || error.contains("HTTP 501") =>
            {
                request(
                    &client,
                    "REPORT",
                    &calendar,
                    username,
                    password,
                    "1",
                    &plain_report,
                )
                .await?
            }
            Err(error) => return Err(error),
        };
        let (mut events, mut skipped, mut response_count, mut object_count, mut todos) =
            read_report(&xml, &calendar, from, to)?;
        let mut stages = format!("限时查询:回应{response_count}/日程资源{object_count}");

        if events.is_empty() && skipped == 0 {
            // Retry without expand even if the first REPORT returned HTTP 207.
            xml = request(
                &client,
                "REPORT",
                &calendar,
                username,
                password,
                "1",
                &plain_report,
            )
            .await?;
            (events, skipped, response_count, object_count, todos) =
                read_report(&xml, &calendar, from, to)?;
            stages.push_str(&format!("，不展开:回应{response_count}/资源{object_count}"));
        }
        if events.is_empty() && skipped == 0 {
            // Retry without server-side time-range filtering.
            match request(
                &client,
                "REPORT",
                &calendar,
                username,
                password,
                "1",
                simple_report,
            )
            .await
            {
                Ok(body) => {
                    xml = body;
                    (events, skipped, response_count, object_count, todos) =
                        read_report(&xml, &calendar, from, to)?;
                    stages.push_str(&format!(
                        "，简化查询:回应{response_count}/资源{object_count}"
                    ));
                }
                Err(error)
                    if error.contains("HTTP 400")
                        || error.contains("HTTP 405")
                        || error.contains("HTTP 501")
                        || error.contains("HTTP 500") =>
                {
                    stages.push_str("，简化查询:服务器不支持");
                }
                Err(error) => return Err(error),
            }
        }
        if events.is_empty() && skipped == 0 {
            // Last-resort standard WebDAV fallback. Useful for servers that
            // advertise calendar-query but do not return object contents.
            let listing = request(
                &client,
                "PROPFIND",
                &calendar,
                username,
                password,
                "1",
                property_probe,
            )
            .await?;
            let resources: Vec<Url> = parse_multistatus(&listing)?
                .into_iter()
                .filter(|row| !row.href.is_empty() && !row.is_collection && !row.is_calendar)
                .map(|row| safe_qq_url(calendar.as_str(), &row.href))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|url| url != &calendar && !url.path().ends_with('/'))
                .collect();
            stages.push_str(&format!("，资源探测:{}项", resources.len()));
            eprintln!(
                "[QQ-CALDAV-DIAG-1013] fallback resources={} ics_urls={} on_calendar_host={}",
                resources.len(),
                resources
                    .iter()
                    .filter(|u| u.path().ends_with(".ics"))
                    .count(),
                resources.iter().all(|u| u.host_str() == Some("dav.qq.com"))
            );
            if resources.len() > MAX_FALLBACK_OBJECTS {
                return Err(format!(
                    "QQ 日历单个集合返回 {} 个资源，超出兼容读取上限 {}；未替换本地缓存",
                    resources.len(),
                    MAX_FALLBACK_OBJECTS
                ));
            }
            total_fallback_resources += resources.len();
            if total_fallback_resources > MAX_TOTAL_FALLBACK_OBJECTS {
                return Err(format!(
                    "QQ 日历本次共列出 {} 个资源，超过全账户上限 {}；未替换本地缓存",
                    total_fallback_resources, MAX_TOTAL_FALLBACK_OBJECTS
                ));
            }
            // Query the resource paths via calendar-multiget first. A 207 may
            // contain successful and missing objects in the same response.
            // Falling back to GET for only the missing objects avoids duplicate
            // reads; 404/410 objects are skipped without hiding partial syncs.
            let mut multiget_objects = 0usize;
            let mut get_objects = 0usize;
            let mut not_found = 0usize;
            let mut consecutive_not_found = 0usize;
            for batch in resources.chunks(MULTIGET_BATCH_SIZE) {
                let mut fetched_in_batch: HashSet<Url> = HashSet::new();
                let mut multiget_data_rows = 0usize;
                let mut multiget_vevent_markers = 0usize;
                let mut multiget_vtodo_markers = 0usize;
                let mut multiget_parsed = 0usize;
                let mut multiget_kept = 0usize;
                let mut multiget_no_linebreak = 0usize;
                let mut multiget_escaped_newlines = 0usize;
                let mut multiget_normalized_rows = 0usize;
                let xml = multiget_body(batch);
                match request(&client, "REPORT", &calendar, username, password, "1", &xml).await {
                    Ok(body) => {
                        eprintln!("[QQ-CALDAV-DIAG-1013] multiget http-success response_bytes={} batch={}",
                            body.len(), batch.len());
                        // Some servers reply with 207 but omit calendar-data.
                        // Treat those as not loaded, and try individual GET.
                        if let Ok(rows) = parse_multistatus(&body) {
                            for row in rows {
                                if row.href.is_empty() || row.calendar_data.trim().is_empty() {
                                    continue;
                                }
                                let object_url = safe_qq_url(calendar.as_str(), &row.href)?;
                                if !batch.contains(&object_url)
                                    || !fetched_in_batch.insert(object_url.clone())
                                {
                                    continue;
                                }
                                multiget_data_rows += 1;
                                multiget_vevent_markers +=
                                    row.calendar_data.matches("BEGIN:VEVENT").count();
                                multiget_vtodo_markers +=
                                    row.calendar_data.matches("BEGIN:VTODO").count();
                                if !row.calendar_data.contains('\n')
                                    && !row.calendar_data.contains('\r')
                                {
                                    multiget_no_linebreak += 1;
                                }
                                if row.calendar_data.contains(r"\nBEGIN:")
                                    || row.calendar_data.contains(r"\r\nBEGIN:")
                                {
                                    multiget_escaped_newlines += 1;
                                }
                                if !row.calendar_data.contains('\n')
                                    && normalized_ics_body(&row.calendar_data).contains('\n')
                                {
                                    multiget_normalized_rows += 1;
                                }
                                todos += row.calendar_data.matches("BEGIN:VTODO").count();
                                let (mut parsed, recurrent) =
                                    parse_ics(&row.calendar_data, calendar.as_str())?;
                                for event in &mut parsed {
                                    event.resource_href = object_url.to_string();
                                    event.etag = row.etag.trim().to_string();
                                }
                                multiget_parsed += parsed.len();
                                multiget_kept += parsed
                                    .iter()
                                    .filter(|event| within_window(event, from, to))
                                    .count();
                                skipped += recurrent;
                                events.extend(
                                    parsed
                                        .into_iter()
                                        .filter(|event| within_window(event, from, to)),
                                );
                                multiget_objects += 1;
                                consecutive_not_found = 0;
                            }
                        }
                    }
                    Err(error) if error.contains("认证失败") => return Err(error),
                    Err(error)
                        if ["HTTP 400", "HTTP 404", "HTTP 405", "HTTP 415", "HTTP 501"]
                            .iter()
                            .any(|status| error.contains(status)) =>
                    {
                        eprintln!(
                            "[QQ-CALDAV-DIAG-1013] multiget unsupported or missing; trying GET"
                        );
                    }
                    Err(error) => return Err(error),
                }
                eprintln!(
                    "[QQ-CALDAV-PARSE-1013] multiget batch={} data_rows={} vevent_markers={} vtodo_markers={} parsed={} kept={} no_linebreak={} escaped_break_rows={} normalized_rows={}",
                    batch.len(), multiget_data_rows, multiget_vevent_markers, multiget_vtodo_markers,
                    multiget_parsed, multiget_kept, multiget_no_linebreak, multiget_escaped_newlines, multiget_normalized_rows,
                );
                for resource in batch {
                    if fetched_in_batch.contains(resource) {
                        continue;
                    }
                    match request_ics(&client, resource, username, password).await {
                        Ok(body) => {
                            consecutive_not_found = 0;
                            if !body.contains("BEGIN:VCALENDAR") {
                                // An HTML login/error page must not count as a fetched ICS.
                                result.incomplete = true;
                                continue;
                            }
                            get_objects += 1;
                            todos += body.matches("BEGIN:VTODO").count();
                            let (mut parsed, recurrent) = parse_ics(&body, calendar.as_str())?;
                            for event in &mut parsed {
                                event.resource_href = resource.to_string();
                            }
                            skipped += recurrent;
                            events.extend(
                                parsed
                                    .into_iter()
                                    .filter(|event| within_window(event, from, to)),
                            );
                        }
                        Err(error)
                            if error.contains("GET 返回 HTTP 404")
                                || error.contains("GET 返回 HTTP 410") =>
                        {
                            eprintln!("[QQ-CALDAV-DIAG-1013] GET not-found handled by fallback");
                            not_found += 1;
                            consecutive_not_found += 1;
                            result.incomplete = true;
                            if consecutive_not_found >= MAX_CONSECUTIVE_NOT_FOUND {
                                return Err(format!(
                                    "QQ 日历列出了 {} 个资源，但连续 {} 项 GET 返回 404/410。可能是资源路径不匹配或服务器不支持逐项读取；已保留原缓存。请反馈此信息。",
                                    resources.len(), consecutive_not_found,
                                ));
                            }
                        }
                        Err(error) => {
                            eprintln!(
                                "[QQ-CALDAV-DIAG-1013] GET failed with unhandled error category"
                            );
                            return Err(error);
                        }
                    }
                }
            }
            if multiget_objects + get_objects == 0 && !resources.is_empty() {
                return Err(format!(
                    "QQ 日历列出了 {} 个资源，但批量读取及 GET 均未取得可访问资源（404/410: {}）；已保留原缓存",
                    resources.len(), not_found,
                ));
            }
            stages.push_str(&format!(
                "，批量读取{}项/逐个读取{}项/404或410跳过{}项",
                multiget_objects, get_objects, not_found
            ));
        }
        // QQ may expose reminders as VTODO instead of VEVENT. Query those too.
        // A provider can legitimately reject VTODO queries when unsupported.
        match request(
            &client,
            "REPORT",
            &calendar,
            username,
            password,
            "1",
            todo_report,
        )
        .await
        {
            Ok(body) => {
                let (todo_events, skipped_todos, _, _, task_rows) =
                    read_report(&body, &calendar, from, to)?;
                todos += task_rows;
                skipped += skipped_todos;
                events.extend(todo_events);
            }
            Err(error)
                if error.contains("认证失败")
                    || ["HTTP 400", "HTTP 404", "HTTP 405", "HTTP 415", "HTTP 501"]
                        .iter()
                        .any(|status| error.contains(status)) => {}
            Err(error) => return Err(error),
        }
        let mut seen = HashSet::new();
        events.retain(|item| seen.insert((item.uid.clone(), item.recurrence_id.clone())));
        stages.push_str(&format!(
            "，读取{}项，跳过周期{}项，发现VTODO{}项",
            events.len(),
            skipped,
            todos
        ));
        details.push(stages);
        result.events.extend(events);
        result.skipped_recurring += skipped;
    }
    result.diagnostic = details.join("；");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qq_double_encoded_numeric_crlf_is_parsed() {
        // &amp;#13; survives one XML-unescape pass as a literal &#13;.
        let xml = r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:response><D:href>/calendar/a.ics</D:href><D:propstat><D:prop><C:calendar-data>BEGIN:VCALENDAR&amp;#13;&amp;#10;BEGIN:VEVENT&amp;#13;&amp;#10;UID:qq-test&amp;#13;&amp;#10;DTSTART;TZID=TZ08:20261012T190000&amp;#13;&amp;#10;SUMMARY:Sample&amp;#13;&amp;#10;END:VEVENT&amp;#13;&amp;#10;END:VCALENDAR</C:calendar-data></D:prop></D:propstat></D:response></D:multistatus>"#;
        let rows = parse_multistatus(xml).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].calendar_data.contains('\n'));
        let (events, skipped) = parse_ics(&rows[0].calendar_data, QQ_CALDAV).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start_at, "2026-10-12T19:00:00");
    }

    #[test]
    fn xml_general_refs_preserve_lines_and_text() {
        let xml = r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:response><D:href>/calendar/test.ics</D:href><D:propstat><D:prop><C:calendar-data>BEGIN:VCALENDAR&#xD;&#xA;BEGIN:VEVENT&#10;UID:general-ref&#10;DTSTART:20261012T190000&#10;SUMMARY:Research &amp; Testing&#10;END:VEVENT&#10;END:VCALENDAR</C:calendar-data></D:prop></D:propstat></D:response></D:multistatus>"#;
        let rows = parse_multistatus(xml).unwrap();
        assert_eq!(rows.len(), 1);
        let (events, skipped) = parse_ics(&rows[0].calendar_data, QQ_CALDAV).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Research & Testing");
    }

    #[test]
    fn qq_double_encoded_hex_newline_is_parsed() {
        let ics = "BEGIN:VCALENDAR&#x0D;&#x0A;BEGIN:VEVENT&#x0A;UID:hex-test&#x0A;DTSTART:20261012T190000&#x0A;END:VEVENT&#x0A;END:VCALENDAR";
        let (events, _) = parse_ics(ics, QQ_CALDAV).unwrap();
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn unseparated_ics_is_rejected_not_silently_zero() {
        let ics = "BEGIN:VCALENDARBEGIN:VEVENTUID:flattenedDTSTART:20261012T190000END:VEVENTEND:VCALENDAR";
        let err = parse_ics(ics, QQ_CALDAV).unwrap_err();
        assert!(err.contains("行分隔符"));
    }

    #[test]
    fn xml_namespace_and_escaped_ical() {
        let xml = r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:response><D:href>/cal/a.ics</D:href><D:propstat><D:prop><C:calendar-data>BEGIN:VCALENDAR&#13;&#10;BEGIN:VEVENT&#13;&#10;UID:abc&#13;&#10;DTSTART:20261101T120000Z&#13;&#10;SUMMARY:A &amp; B&#13;&#10;END:VEVENT&#13;&#10;END:VCALENDAR</C:calendar-data></D:prop></D:propstat></D:response></D:multistatus>"#;
        let rows = parse_multistatus(xml).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].href, "/cal/a.ics");
        let (events, _) = parse_ics(&rows[0].calendar_data, "https://dav.qq.com/cal/").unwrap();
        assert_eq!(events[0].start_at, "2026-11-01T20:00:00");
        assert_eq!(events[0].title, "A & B");
    }
    #[test]
    fn recurrence_not_silently_flattened() {
        let ics="BEGIN:VEVENT\nUID:id\nSUMMARY:Meeting\nDTSTART:20261011T100000\nRRULE:FREQ=WEEKLY\nEND:VEVENT";
        let (events, skipped) = parse_ics(ics, QQ_CALDAV).unwrap();
        assert_eq!(events.len(), 0);
        assert_eq!(skipped, 1);
    }
    #[test]
    fn qq_reminder_with_due_is_visible() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:reminder1\nDUE;TZID=TZ08:20261012T190000\nSUMMARY:新提醒事项\nEND:VTODO\nEND:VCALENDAR";
        let (events, skipped) = parse_ics(ics, QQ_CALDAV).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "提醒 · 新提醒事项");
        assert_eq!(events[0].start_at, "2026-10-12T19:00:00");
    }
    #[test]
    fn undated_todo_and_completed_status_are_preserved() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:undated-1\nSUMMARY:写论文\nSTATUS:COMPLETED\nEND:VTODO\nEND:VCALENDAR";
        let (events, skipped) = parse_ics(ics, QQ_CALDAV).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(events.len(), 1);
        assert!(events[0].start_at.is_empty());
        assert_eq!(events[0].completed, Some(true));
        let today = NaiveDate::from_ymd_opt(2026, 10, 20).unwrap();
        assert!(within_window(&events[0], today, today));
    }

    #[test]
    fn empty_report_is_not_an_error_or_a_successful_import() {
        let xml = r#"<D:multistatus xmlns:D="DAV:"/>"#;
        let url = Url::parse(QQ_CALDAV).unwrap();
        let from = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let (events, skipped, rows, objects, tasks) = read_report(xml, &url, from, to).unwrap();
        assert!(events.is_empty());
        assert_eq!((skipped, rows, objects, tasks), (0, 0, 0, 0));
    }
    #[test]
    fn qq_tz08_is_beijing_time() {
        let (when, is_all_day) = beijing_time("20261012T190000", "DTSTART;TZID=TZ08").unwrap();
        assert_eq!(when, "2026-10-12T19:00:00");
        assert!(!is_all_day);
    }
    #[test]
    fn multiget_uses_escaped_resource_paths_not_absolute_urls() {
        let resources = vec![
            Url::parse("https://dav.qq.com/calendar/a/a%20b.ics").unwrap(),
            Url::parse("https://dav.qq.com/calendar/a/x%26y.ics").unwrap(),
        ];
        let body = multiget_body(&resources);
        assert!(body.contains("<D:href>/calendar/a/a%20b.ics</D:href>"));
        assert!(body.contains("<D:href>/calendar/a/x%26y.ics</D:href>"));
        assert!(!body.contains("<D:href>https://"));
    }
    #[test]
    fn forbid_cross_origin_dav_resource() {
        assert!(safe_qq_url(QQ_CALDAV, "https://attacker.example/calendar").is_err());
        assert!(safe_qq_url(QQ_CALDAV, "//attacker.example/calendar").is_err());
        assert!(safe_qq_url(QQ_CALDAV, "/calendars/a/").is_ok());
    }

    #[test]
    fn write_report_detects_missing_properties_without_treating_207_as_data() {
        let calendar = Url::parse("https://dav.qq.com/calendar/a/").unwrap();
        let resource = calendar.join("pickup.ics").unwrap();
        let xml = r#"<D:multistatus xmlns:D="DAV:"><D:response>
            <D:href>/calendar/a/pickup.ics</D:href>
            <D:propstat><D:prop><D:getetag>"tag1"</D:getetag></D:prop></D:propstat>
            </D:response></D:multistatus>"#;
        let row = write_report_resource(xml, &calendar, &resource)
            .unwrap()
            .unwrap();
        assert_eq!(row.etag, "\"tag1\"");
        assert!(!valid_write_ics(&row.calendar_data));
    }

    #[test]
    fn collection_query_can_recover_exact_href_when_multiget_is_incomplete() {
        let calendar = Url::parse("https://dav.qq.com/calendar/a/").unwrap();
        let resource = calendar.join("pickup.ics").unwrap();
        let xml = r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
          <D:response><D:href>/calendar/a/wrong.ics</D:href><D:propstat><D:prop>
            <D:getetag>"wrong"</D:getetag><C:calendar-data>BEGIN:VCALENDAR&#10;BEGIN:VEVENT&#10;UID:wrong&#10;END:VEVENT&#10;END:VCALENDAR</C:calendar-data>
          </D:prop></D:propstat></D:response>
          <D:response><D:href>/calendar/a/pickup.ics</D:href><D:propstat><D:prop>
            <D:getetag>"right"</D:getetag><C:calendar-data>BEGIN:VCALENDAR&#13;&#10;BEGIN:VEVENT&#13;&#10;UID:pickup&#13;&#10;SUMMARY:⭕ 取快递&#13;&#10;DTSTART;VALUE=DATE:20261020&#13;&#10;END:VEVENT&#13;&#10;END:VCALENDAR</C:calendar-data>
          </D:prop></D:propstat></D:response></D:multistatus>"#;
        let row = write_report_resource(xml, &calendar, &resource)
            .unwrap()
            .unwrap();
        assert_eq!(row.etag, "\"right\"");
        assert!(valid_write_ics(&row.calendar_data));
        assert!(!write_collection_query(false).contains("VTODO"));
        assert!(write_collection_query(true).contains("VTODO"));
    }

    #[test]
    fn write_report_rejects_unrelated_href_and_accepts_normalized_ics() {
        let calendar = Url::parse("https://dav.qq.com/calendar/a/").unwrap();
        let resource = calendar.join("pickup.ics").unwrap();
        let xml = r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
            <D:response><D:href>/calendar/a/another.ics</D:href><D:propstat><D:prop>
            <D:getetag>"tag1"</D:getetag><C:calendar-data>BEGIN:VCALENDAR&#13;&#10;BEGIN:VEVENT&#13;&#10;END:VEVENT&#13;&#10;END:VCALENDAR</C:calendar-data>
            </D:prop></D:propstat></D:response></D:multistatus>"#;
        assert!(write_report_resource(xml, &calendar, &resource)
            .unwrap()
            .is_none());
        assert!(valid_write_ics(
            "BEGIN:VCALENDAR&#13;&#10;BEGIN:VEVENT&#13;&#10;END:VEVENT&#13;&#10;END:VCALENDAR"
        ));
        assert!(!valid_write_ics("<html>login required</html>"));
    }
}

// --- Guarded QQ CalDAV writes -------------------------------------------------
// Edits must never silently replace an event modified by another CalDAV client.
// For updates preserve the remote VCALENDAR and any unrecognized fields.
#[derive(Clone, Debug)]
pub struct WriteFields {
    pub title: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub all_day: bool,
}

fn safe_event_fields(input: &WriteFields) -> Result<(), String> {
    if input.title.trim().is_empty() || input.title.chars().count() > 255 {
        return Err("日程标题不能为空，且不能超过 255 字".into());
    }
    if input.location.len() > 4096 || input.notes.len() > 65536 {
        return Err("日程备注或地点内容过长".into());
    }
    let start = NaiveDateTime::parse_from_str(&input.start_at, "%Y-%m-%dT%H:%M:%S")
        .map_err(|_| "开始时间格式无效".to_string())?;
    if input.all_day {
        return Ok(());
    }
    let end = NaiveDateTime::parse_from_str(
        input.end_at.as_deref().ok_or("结束时间不能为空")?,
        "%Y-%m-%dT%H:%M:%S",
    )
    .map_err(|_| "结束时间格式无效".to_string())?;
    if end <= start {
        return Err("结束时间必须晚于开始时间".into());
    }
    Ok(())
}

fn ics_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\r', "")
        .replace('\n', "\\n")
        .replace(';', "\\;")
        .replace(',', "\\,")
}

fn folded_line(line: &str) -> String {
    // RFC 5545 content lines: at most 75 octets excluding CRLF; fold on UTF-8 boundaries.
    let mut out = String::new();
    let mut count = 0;
    for ch in line.chars() {
        if count + ch.len_utf8() > 75 {
            out.push_str("\r\n ");
            count = 1;
        }
        out.push(ch);
        count += ch.len_utf8();
    }
    out
}

fn write_properties(fields: &WriteFields) -> Result<Vec<String>, String> {
    safe_event_fields(fields)?;
    let start = NaiveDateTime::parse_from_str(&fields.start_at, "%Y-%m-%dT%H:%M:%S")
        .map_err(|_| "开始时间格式无效")?;
    let (start_line, end_line) = if fields.all_day {
        let next = start.date().succ_opt().ok_or("全天日程日期越界")?;
        (
            format!("DTSTART;VALUE=DATE:{}", start.format("%Y%m%d")),
            format!("DTEND;VALUE=DATE:{}", next.format("%Y%m%d")),
        )
    } else {
        let end = NaiveDateTime::parse_from_str(
            fields.end_at.as_deref().ok_or("结束时间不能为空")?,
            "%Y-%m-%dT%H:%M:%S",
        )
        .map_err(|_| "结束时间格式无效")?;
        let utc_start = start - ChronoDuration::hours(8);
        let utc_end = end - ChronoDuration::hours(8);
        (
            format!("DTSTART:{}Z", utc_start.format("%Y%m%dT%H%M%S")),
            format!("DTEND:{}Z", utc_end.format("%Y%m%dT%H%M%S")),
        )
    };
    Ok(vec![
        format!("SUMMARY:{}", ics_escape(fields.title.trim())),
        start_line,
        end_line,
        format!("LOCATION:{}", ics_escape(&fields.location)),
        format!("DESCRIPTION:{}", ics_escape(&fields.notes)),
        format!("DTSTAMP:{}", Utc::now().format("%Y%m%dT%H%M%SZ")),
    ])
}

fn create_ics(uid: &str, fields: &WriteFields) -> Result<String, String> {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//G Research Cockpit//QQ CalDAV//CN".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:{uid}"),
    ];
    lines.extend(write_properties(fields)?);
    lines.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    Ok(lines
        .iter()
        .map(|line| folded_line(line))
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n")
}

fn update_ics(original: &str, expected_uid: &str, fields: &WriteFields) -> Result<String, String> {
    let lines = unfold_ics(original)?;
    let count = lines
        .iter()
        .filter(|line| line.as_str() == "BEGIN:VEVENT")
        .count();
    if count != 1 || lines.iter().any(|line| line.as_str() == "BEGIN:VTODO") {
        return Err("只支持修改普通单次 VEVENT，暂不支持复合或任务日程".into());
    }
    if lines
        .iter()
        .filter_map(|line| ics_value(line, "UID"))
        .filter(|(_, value)| value == expected_uid)
        .count()
        != 1
    {
        return Err("日程 UID 已变化，拒绝覆盖 QQ 上的其他日程".into());
    }
    let mut inside = false;
    let mut depth = 0usize;
    let mut rewritten = Vec::new();
    for line in lines {
        if line == "BEGIN:VEVENT" {
            inside = true;
            depth = 1;
            rewritten.push(line);
            continue;
        }
        if inside && line == "END:VEVENT" && depth == 1 {
            rewritten.extend(write_properties(fields)?);
            inside = false;
            depth = 0;
            rewritten.push(line);
            continue;
        }
        if inside && line.starts_with("BEGIN:") {
            depth += 1;
            rewritten.push(line);
            continue;
        }
        if inside && line.starts_with("END:") {
            depth = depth.saturating_sub(1);
            rewritten.push(line);
            continue;
        }
        if inside && depth == 1 {
            let key = line
                .split_once(':')
                .map(|(key, _)| key)
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            if ["RRULE", "RDATE", "EXDATE", "RECURRENCE-ID"].contains(&key.as_str()) {
                return Err("周期日程暂不支持远程编辑，以免破坏重复规则".into());
            }
            if [
                "SUMMARY",
                "DTSTART",
                "DTEND",
                "DURATION",
                "LOCATION",
                "DESCRIPTION",
                "DTSTAMP",
            ]
            .contains(&key.as_str())
            {
                continue;
            }
        }
        rewritten.push(line);
    }
    if inside {
        return Err("远程 iCalendar 内容不完整".into());
    }
    Ok(rewritten
        .iter()
        .map(|line| folded_line(line))
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n")
}

/// Edit only one task's completion fields inside its existing CalDAV resource.
/// VEVENT (EVminders): update the explicit leading status emoji in SUMMARY.
/// VTODO: update STATUS, PERCENT-COMPLETE and COMPLETED without touching dates,
/// descriptions, alarms, recurrence data or unrelated calendar components.
struct TaskCompletionPatch {
    body: String,
    /// Full VEVENT title (including the emoji) for the local calendar cache.
    event_title: Option<String>,
}

fn task_emoji_title(title: &str) -> Option<&str> {
    let title = title.trim_start();
    const MARKERS: [&str; 9] = ["✔️", "☑️", "✅", "✔", "☑", "✓", "⭕️", "⭕", "🔘"];
    MARKERS.iter().find_map(|marker| {
        title.strip_prefix(*marker).and_then(|rest| {
            let rest =
                rest.trim_start_matches(|c: char| c.is_whitespace() || c == '：' || c == ':');
            if rest.is_empty() {
                None
            } else {
                Some(rest)
            }
        })
    })
}

fn change_task_completion_ics(
    original: &str,
    cached_uid: &str,
    completed: bool,
) -> Result<TaskCompletionPatch, String> {
    let is_todo = cached_uid.starts_with("todo:");
    let uid = cached_uid.strip_prefix("todo:").unwrap_or(cached_uid);
    let expected_kind = if is_todo { "VTODO" } else { "VEVENT" };
    let lines = unfold_ics(original)?;
    let start_tag = format!("BEGIN:{expected_kind}");
    let end_tag = format!("END:{expected_kind}");
    // Multiple VEVENT/VTODO in one resource, including recurrence expansions,
    // must never be overwritten by a single-task status update.
    if lines
        .iter()
        .filter(|line| line.as_str() == "BEGIN:VEVENT" || line.as_str() == "BEGIN:VTODO")
        .count()
        != 1
    {
        return Err("日历资源包含多个事件/待办，无法安全更新完成状态".into());
    }
    let start = lines
        .iter()
        .position(|line| line.as_str() == start_tag.as_str())
        .ok_or("远程待办类型与本地记录不一致，请先同步")?;
    let end = lines
        .iter()
        .position(|line| line.as_str() == end_tag.as_str())
        .ok_or("远程待办缺少结束标记")?;
    if end <= start {
        return Err("远程待办结构错误".into());
    }
    let mut depth = 1usize;
    let mut remote_uids = Vec::new();
    let mut summary = Vec::new();
    let mut status = Vec::new();
    for line in &lines[start + 1..end] {
        if line.starts_with("BEGIN:") {
            depth += 1;
            continue;
        }
        if line.starts_with("END:") {
            depth = depth.saturating_sub(1);
            continue;
        }
        if depth != 1 {
            continue;
        }
        if let Some((_, value)) = ics_value(line, "UID") {
            remote_uids.push(value);
        }
        if let Some((_, value)) = ics_value(line, "SUMMARY") {
            summary.push(unescape_ics(&value));
        }
        if let Some((_, value)) = ics_value(line, "STATUS") {
            status.push(value);
        }
        for name in ["RRULE", "RDATE", "EXDATE", "RECURRENCE-ID"] {
            if ics_value(line, name).is_some() {
                return Err("重复日程/周期实例暂不支持直接回写完成状态".into());
            }
        }
    }
    if remote_uids.len() != 1 || remote_uids[0] != uid {
        return Err("远程 UID 与本地待办不符，为防止误修改已停止同步".into());
    }
    if status
        .iter()
        .any(|value| value.eq_ignore_ascii_case("CANCELLED"))
    {
        return Err("QQ 日历中该待办已取消，请先同步".into());
    }
    if is_todo && status.len() > 1 {
        return Err("QQ 待办存在多个 STATUS 字段，请先检查原始任务".into());
    }
    let event_title = if is_todo {
        None
    } else {
        if summary.len() != 1 {
            return Err("QQ 日程缺少唯一标题，无法识别 EVminders 状态".into());
        }
        let task_title =
            task_emoji_title(&summary[0]).ok_or("QQ 日程不再带有 EVminders 待办标记，请先同步")?;
        Some(format!(
            "{} {task_title}",
            if completed { "✔️" } else { "⭕" }
        ))
    };

    let utc = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut changed = Vec::with_capacity(lines.len() + 3);
    let mut depth = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if index == start {
            depth = 1;
            changed.push(line.clone());
            continue;
        }
        if index == end {
            if is_todo {
                changed.push(format!(
                    "STATUS:{}",
                    if completed {
                        "COMPLETED"
                    } else {
                        "NEEDS-ACTION"
                    }
                ));
                changed.push(format!(
                    "PERCENT-COMPLETE:{}",
                    if completed { 100 } else { 0 }
                ));
                if completed {
                    changed.push(format!("COMPLETED:{utc}"));
                }
            }
            changed.push(line.clone());
            depth = 0;
            continue;
        }
        if index > start && index < end {
            if line.starts_with("BEGIN:") {
                depth += 1;
                changed.push(line.clone());
                continue;
            }
            if line.starts_with("END:") {
                depth = depth.saturating_sub(1);
                changed.push(line.clone());
                continue;
            }
            if depth == 1 {
                if is_todo
                    && ["STATUS", "PERCENT-COMPLETE", "COMPLETED"]
                        .iter()
                        .any(|name| ics_value(line, name).is_some())
                {
                    continue;
                }
                if !is_todo && ics_value(line, "SUMMARY").is_some() {
                    let (name, _) = line.split_once(':').ok_or("QQ 日程标题格式错误")?;
                    changed.push(format!(
                        "{name}:{}",
                        ics_escape(event_title.as_deref().unwrap_or_default())
                    ));
                    continue;
                }
            }
        }
        changed.push(line.clone());
    }
    Ok(TaskCompletionPatch {
        body: changed
            .iter()
            .map(|line| folded_line(line))
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n",
        event_title,
    })
}

/// Write with ETag preconditions. The caller must NOT mark local Done if this
/// fails. On success the caller updates its local cache before next sync.
pub async fn set_remote_task_completion(
    username: &str,
    password: &str,
    calendar_url: &str,
    resource_href: &str,
    uid: &str,
    cached_etag: &str,
    completed: bool,
) -> Result<Option<String>, String> {
    if cached_etag.is_empty() {
        return Err("QQ 待办缺少可写入的 ETag，请先执行一次日历同步".into());
    }
    let (calendar, resource) = guarded_resource(calendar_url, resource_href)?;
    let client = writable_http_client()?;
    let (original, current_etag) =
        fetch_for_write(&client, username, password, &calendar, &resource, uid).await?;
    if current_etag != cached_etag {
        return Err("QQ 待办已被其他设备修改，请先点击“立即同步”后再操作".into());
    }
    let patch = change_task_completion_ics(&original, uid, completed)?;
    send_write(
        &client,
        Method::PUT,
        &resource,
        username,
        password,
        Some(&current_etag),
        Some(patch.body),
    )
    .await?;
    Ok(patch.event_title)
}

fn guarded_resource(calendar_url: &str, resource_href: &str) -> Result<(Url, Url), String> {
    let calendar = safe_qq_url(QQ_CALDAV, calendar_url)?;
    let resource = safe_qq_url(calendar.as_str(), resource_href)?;
    if !calendar.path().ends_with('/')
        || !resource.path().starts_with(calendar.path())
        || resource == calendar
    {
        return Err("远程日程资源不属于选中的日历集合，已阻止操作".into());
    }
    Ok((calendar, resource))
}

fn writable_http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())
}

// QQ can provide a usable calendar snapshot during normal sync, yet answer a
// single-resource calendar-multiget with an empty calendar-data / getetag
// property. Never treat a 207 alone as proof that the resource is editable.
fn write_report_resource(
    xml: &str,
    calendar: &Url,
    resource: &Url,
) -> Result<Option<DavResponse>, String> {
    // A collection query can have many rows; match the *exact* resource URI.
    // Do not guess a URL from UID, SUMMARY or an arbitrary response row.
    Ok(parse_multistatus(xml)?
        .into_iter()
        .find(|row| safe_qq_url(calendar.as_str(), &row.href).ok().as_ref() == Some(resource)))
}

// Collection-level calendar-query is already used by normal QQ sync. In
// particular, certain QQ servers expose calendar-data via the collection
// report even when a single-resource GET returns 404. Retrieve exactly one
// component kind so that tasks and ordinary events are handled separately.
fn write_collection_query(is_todo: bool) -> String {
    let kind = if is_todo { "VTODO" } else { "VEVENT" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<D:prop><D:getetag/><C:calendar-data/></D:prop>
<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="{kind}"/></C:comp-filter></C:filter>
</C:calendar-query>"#
    )
}

fn valid_write_ics(body: &str) -> bool {
    let normalized = normalized_ics_body(body);
    normalized.lines().any(|line| line == "BEGIN:VCALENDAR")
        && normalized.lines().any(|line| line == "END:VCALENDAR")
        && (normalized.lines().any(|line| line == "BEGIN:VEVENT")
            || normalized.lines().any(|line| line == "BEGIN:VTODO"))
}

// Read the current resource's version without needing the entire ICS body.
// Do not use a guessed ETag or omit If-Match: edits must remain conditional.
async fn resource_etag_for_write(
    client: &Client,
    username: &str,
    password: &str,
    resource: &Url,
) -> Option<String> {
    const ETAG_PROPFIND: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<D:propfind xmlns:D="DAV:"><D:prop><D:getetag/></D:prop></D:propfind>"#;
    if let Ok(xml) = request(
        client,
        "PROPFIND",
        resource,
        username,
        password,
        "0",
        ETAG_PROPFIND,
    )
    .await
    {
        if let Ok(rows) = parse_multistatus(&xml) {
            if let Some(tag) = rows.into_iter().find_map(|row| {
                (safe_qq_url(resource.as_str(), &row.href).ok().as_ref() == Some(resource)
                    && !row.etag.trim().is_empty())
                .then(|| row.etag.trim().to_string())
            }) {
                return Some(tag);
            }
        }
    }
    // Some CalDAV implementations provide an HTTP ETag but not DAV:getetag.
    if let Ok(response) = client
        .head(resource.clone())
        .basic_auth(username, Some(password))
        .send()
        .await
    {
        if response.status().is_success() {
            return response
                .headers()
                .get(header::ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
        }
    }
    None
}

async fn fetch_for_write(
    client: &Client,
    username: &str,
    password: &str,
    calendar: &Url,
    resource: &Url,
    expected_uid: &str,
) -> Result<(String, String), String> {
    let xml = multiget_body(std::slice::from_ref(resource));
    let mut report_etag = String::new();
    let mut report_body = String::new();
    match request(client, "REPORT", calendar, username, password, "1", &xml).await {
        Ok(body) => {
            if let Some(row) = write_report_resource(&body, calendar, resource)? {
                report_etag = row.etag.trim().to_string();
                if valid_write_ics(&row.calendar_data) {
                    report_body = row.calendar_data;
                }
            }
        }
        Err(error)
            if ["HTTP 400", "HTTP 404", "HTTP 405", "HTTP 415", "HTTP 501"]
                .iter()
                .any(|status| error.contains(status)) =>
        {
            // Some QQ collections cannot answer a single-resource multiget.
        }
        Err(error) => return Err(error),
    }
    if !report_body.is_empty() && !report_etag.is_empty() {
        return Ok((report_body, report_etag));
    }
    eprintln!(
        "[QQ-CALDAV-WRITE] multiget incomplete; content_present={} etag_present={}; trying collection-query",
        !report_body.is_empty(), !report_etag.is_empty(),
    );

    // A normal calendar-query can return the authoritative ICS and ETag even
    // when calendar-multiget returns empty properties and resource GET is 404.
    // Restrict the lookup to exactly the same href; a matching title or UID is
    // not proof that a different resource is safe to overwrite.
    let query_body = write_collection_query(expected_uid.starts_with("todo:"));
    match request(
        client,
        "REPORT",
        calendar,
        username,
        password,
        "1",
        &query_body,
    )
    .await
    {
        Ok(xml) => {
            if let Some(row) = write_report_resource(&xml, calendar, resource)? {
                if valid_write_ics(&row.calendar_data) {
                    // Prefer the ETag accompanying the current body. A mixed
                    // version from another request is unsafe if it changed.
                    let live_etag = row.etag.trim().to_string();
                    if !live_etag.is_empty() {
                        eprintln!("[QQ-CALDAV-WRITE] collection-query recovered body and etag");
                        return Ok((row.calendar_data, live_etag));
                    }
                    // Do not guess from the cached ETag. The caller verifies
                    // this fresh value against its cache before conditional PUT.
                    if let Some(live_etag) =
                        resource_etag_for_write(client, username, password, resource).await
                    {
                        eprintln!("[QQ-CALDAV-WRITE] collection-query recovered body; resource properties provided etag");
                        return Ok((row.calendar_data, live_etag));
                    }
                    eprintln!("[QQ-CALDAV-WRITE] collection-query body present but no etag");
                } else {
                    eprintln!("[QQ-CALDAV-WRITE] collection-query matched href but body invalid");
                }
            } else {
                eprintln!("[QQ-CALDAV-WRITE] collection-query did not include exact href");
            }
        }
        Err(error)
            if ["HTTP 400", "HTTP 404", "HTTP 405", "HTTP 415", "HTTP 501"]
                .iter()
                .any(|status| error.contains(status)) =>
        {
            eprintln!("[QQ-CALDAV-WRITE] collection-query unsupported; trying GET");
        }
        Err(error) => return Err(error),
    }
    eprintln!("[QQ-CALDAV-WRITE] collection-query could not recover resource; trying GET");

    // A single-resource GET is already used for QQ's normal read fallback.
    // For guarded writes, also extract the ETag from the HTTP response.
    let response = client
        .get(resource.clone())
        .basic_auth(username, Some(password))
        .header(header::ACCEPT, "text/calendar")
        .send()
        .await
        .map_err(|error| format!("QQ 日程单条 GET 失败，无法安全编辑：{error}"))?;
    let status = response.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err("QQ 日程单条 GET 无权限，请检查授权码".into());
    }
    if !status.is_success() {
        return Err(format!(
            "QQ 日历单条 GET 返回 HTTP {}，批量及集合查询也未取得完整可编辑资源。可能是 QQ 返回了不可逐项读取的虚拟资源地址，已停止写入。请保留日志供诊断",
            status.as_u16(),
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err("QQ 日程内容过大，为安全起见未写入".into());
    }
    let get_etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let bytes = response.bytes().await.map_err(|error| error.to_string())?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("QQ 日程内容过大，为安全起见未写入".into());
    }
    let get_body =
        String::from_utf8(bytes.to_vec()).map_err(|_| "QQ 日程内容编码非 UTF-8，已停止写入")?;
    if !valid_write_ics(&get_body) {
        return Err("QQ 日程单条 GET 没有返回完整的 VCALENDAR，已停止写入".into());
    }
    let (current_etag, etag_source) = if !get_etag.is_empty() {
        (get_etag, "GET")
    } else if let Some(etag) = resource_etag_for_write(client, username, password, resource).await {
        (etag, "PROPFIND_or_HEAD")
    } else {
        // The REPORT ETag is only used conditionally with If-Match, never
        // written without a remote version precondition.
        (report_etag, "REPORT")
    };
    if current_etag.is_empty() {
        return Err("QQ 的 REPORT、GET 和 PROPFIND/HEAD 都没有提供 ETag；为避免覆盖其他设备修改，已停止写入".into());
    }
    eprintln!("[QQ-CALDAV-WRITE] compatible GET used; etag_source={etag_source}");
    Ok((get_body, current_etag))
}

async fn send_write(
    client: &Client,
    method: Method,
    resource: &Url,
    username: &str,
    password: &str,
    expected_etag: Option<&str>,
    body: Option<String>,
) -> Result<(), String> {
    let mut builder = client
        .request(method, resource.clone())
        .basic_auth(username, Some(password));
    if let Some(etag) = expected_etag {
        builder = builder.header(header::IF_MATCH, etag);
    } else {
        builder = builder.header(header::IF_NONE_MATCH, "*");
    }
    if let Some(content) = body {
        builder = builder
            .header(header::CONTENT_TYPE, "text/calendar; charset=utf-8")
            .body(content);
    }
    let response = builder
        .send()
        .await
        .map_err(|error| format!("QQ 日历写入失败：{error}"))?;
    let status = response.status().as_u16();
    match status {
        200 | 201 | 202 | 204 => Ok(()),
        409 | 412 => {
            Err("QQ 日程已被其他设备修改或存在同名资源，请先同步再操作（不会覆盖远程版本）".into())
        }
        401 | 403 => Err("QQ 日历没有写入权限，请检查 CalDAV 服务和客户端授权码".into()),
        301 | 302 | 307 | 308 => Err("QQ 日历写入请求发生重定向，为避免凭据泄漏已停止".into()),
        _ => Err(format!("QQ 日历写入请求返回 HTTP {status}，本地数据未修改")),
    }
}

pub async fn create_remote(
    username: &str,
    password: &str,
    calendar_url: &str,
    fields: &WriteFields,
) -> Result<(), String> {
    let calendar = safe_qq_url(QQ_CALDAV, calendar_url)?;
    if !calendar.path().ends_with('/') {
        return Err("日历集合路径必须以 / 结束".into());
    }
    let uid = format!("{}@g-research-cockpit", uuid::Uuid::new_v4());
    let resource = safe_qq_url(calendar.as_str(), &format!("{uid}.ics"))?;
    let body = create_ics(&uid, fields)?;
    let client = writable_http_client()?;
    send_write(
        &client,
        Method::PUT,
        &resource,
        username,
        password,
        None,
        Some(body),
    )
    .await
}

pub async fn edit_remote(
    username: &str,
    password: &str,
    calendar_url: &str,
    resource_href: &str,
    uid: &str,
    cached_etag: &str,
    fields: &WriteFields,
) -> Result<(), String> {
    if cached_etag.is_empty() {
        return Err("此日程尚无 ETag，请先同步后再修改".into());
    }
    let (calendar, resource) = guarded_resource(calendar_url, resource_href)?;
    let client = writable_http_client()?;
    let (original, live_etag) =
        fetch_for_write(&client, username, password, &calendar, &resource, uid).await?;
    if live_etag != cached_etag {
        return Err("该日程已被其他设备修改，请先同步再编辑".into());
    }
    let body = update_ics(&original, uid, fields)?;
    send_write(
        &client,
        Method::PUT,
        &resource,
        username,
        password,
        Some(&live_etag),
        Some(body),
    )
    .await
}

pub async fn delete_remote(
    username: &str,
    password: &str,
    calendar_url: &str,
    resource_href: &str,
    uid: &str,
    cached_etag: &str,
) -> Result<(), String> {
    if cached_etag.is_empty() {
        return Err("此日程尚无 ETag，请先同步后再删除".into());
    }
    let (calendar, resource) = guarded_resource(calendar_url, resource_href)?;
    let client = writable_http_client()?;
    let (original, live_etag) =
        fetch_for_write(&client, username, password, &calendar, &resource, uid).await?;
    if live_etag != cached_etag {
        return Err("该日程已被其他设备修改，请先同步再删除".into());
    }
    let (events, skipped) = parse_ics(&original, calendar_url)?;
    if skipped > 0
        || events.len() != 1
        || events[0].uid != uid
        || !events[0].recurrence_id.is_empty()
    {
        return Err("无法验证独立的单次日程，已阻止远程删除".into());
    }
    send_write(
        &client,
        Method::DELETE,
        &resource,
        username,
        password,
        Some(&live_etag),
        None,
    )
    .await
}

#[cfg(test)]
mod write_tests {
    use super::*;
    fn sample() -> WriteFields {
        WriteFields {
            title: "学术会议".into(),
            start_at: "2026-10-13T09:00:00".into(),
            end_at: Some("2026-10-13T10:00:00".into()),
            location: "Lab".into(),
            notes: "notes".into(),
            all_day: false,
        }
    }
    #[test]
    fn create_valid_ics_and_beijing_utc_conversion() {
        let ics = create_ics("abc@grc", &sample()).unwrap();
        assert!(ics.contains("DTSTART:20261013T010000Z"));
        let (events, _) = parse_ics(&ics, QQ_CALDAV).unwrap();
        assert_eq!(events[0].start_at, "2026-10-13T09:00:00");
    }
    #[test]
    fn emoji_todo_completion_updates_only_summary_and_is_reversible() {
        let original = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a-1\r\nSUMMARY:⭕ 完成建模设计\r\nDTSTART;VALUE=DATE:20261020\r\nDTEND;VALUE=DATE:20261021\r\nDESCRIPTION:保留笔记\\n第二行\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let done = change_task_completion_ics(original, "a-1", true).unwrap();
        assert_eq!(done.event_title.as_deref(), Some("✔️ 完成建模设计"));
        assert!(done.body.contains("SUMMARY:✔️ 完成建模设计"));
        assert!(done.body.contains("DESCRIPTION:保留笔记\\n第二行"));
        assert!(done.body.contains("TRIGGER:-PT15M"));
        let (events, _) = parse_ics(&done.body, QQ_CALDAV).unwrap();
        assert_eq!(events[0].title, "✔️ 完成建模设计");
        let restored = change_task_completion_ics(&done.body, "a-1", false).unwrap();
        assert!(restored.body.contains("SUMMARY:⭕ 完成建模设计"));
    }

    #[test]
    fn native_vtodo_status_is_reversible() {
        let original="BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:vt-1\r\nSUMMARY:购买材料\r\nSTATUS:NEEDS-ACTION\r\nDUE;VALUE=DATE:20261021\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let done = change_task_completion_ics(original, "todo:vt-1", true).unwrap();
        assert!(done.body.contains("STATUS:COMPLETED"));
        assert!(done.body.contains("PERCENT-COMPLETE:100"));
        assert!(done.body.contains("COMPLETED:"));
        let (parsed, _) = parse_ics(&done.body, QQ_CALDAV).unwrap();
        assert_eq!(parsed[0].completed, Some(true));
        let restored = change_task_completion_ics(&done.body, "todo:vt-1", false).unwrap();
        assert!(restored.body.contains("STATUS:NEEDS-ACTION"));
        assert!(!restored.body.contains("COMPLETED:"));
        let (parsed, _) = parse_ics(&restored.body, QQ_CALDAV).unwrap();
        assert_eq!(parsed[0].completed, Some(false));
    }

    #[test]
    fn task_completion_refuses_recurrence_uid_changes_and_plain_events() {
        let original="BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:u1\nSUMMARY:⭕ Work\nRRULE:FREQ=DAILY\nDTSTART;VALUE=DATE:20261020\nEND:VEVENT\nEND:VCALENDAR\n";
        assert!(change_task_completion_ics(original, "u1", true).is_err());
        let original = original.replace("RRULE:FREQ=DAILY\n", "");
        assert!(change_task_completion_ics(&original, "u2", true).is_err());
        assert!(change_task_completion_ics(
            &original.replace("⭕ Work", "Ordinary event"),
            "u1",
            true
        )
        .is_err());
    }

    #[test]
    fn preserve_alarms_on_update() {
        let original="BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:abc\r\nDTSTART:20261012T010000Z\r\nSUMMARY:Before\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let revised = update_ics(original, "abc", &sample()).unwrap();
        assert!(revised.contains("BEGIN:VALARM"));
        assert!(revised.contains("TRIGGER:-PT15M"));
        assert_eq!(revised.matches("SUMMARY:").count(), 1);
        let (events, _) = parse_ics(&revised, QQ_CALDAV).unwrap();
        assert_eq!(events[0].title, "学术会议");
    }
    #[test]
    fn reject_recurring_edit() {
        let original =
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:abc\nRRULE:FREQ=WEEKLY\nEND:VEVENT\nEND:VCALENDAR";
        assert!(update_ics(original, "abc", &sample()).is_err());
    }
    #[test]
    fn forbid_resource_outside_collection() {
        assert!(guarded_resource(
            "https://dav.qq.com/calendar/a/",
            "https://dav.qq.com/calendar/b/x.ics"
        )
        .is_err());
    }
}
