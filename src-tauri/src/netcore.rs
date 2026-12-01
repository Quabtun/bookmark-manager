//! 纯网络 / HTML 原语：不依赖 `AppState`、`service` 或 `jobs`。
//!
//! 放在 crate 根层是为了打破 `jobs -> service::net -> state -> jobs` 的循环依赖：
//! 后台作业与 service 层都只单向依赖这里。

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use url::Host;

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                      (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

/// 按 UTF-8 字符边界安全截断（超过 max_bytes 时回退到最近的字符边界）。
pub fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 流式读取响应体：先看 `Content-Length`，再按 chunk 累加，超限立即中止。
pub async fn read_body_limited(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(len) = response.content_length() {
        if len as usize > max_bytes {
            return Err(format!("响应体超过上限（{len} > {max_bytes} 字节）"));
        }
    }
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("读取响应失败: {e}"))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("响应体超过上限（超过 {max_bytes} 字节）"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// 流式读取响应体前缀：累积到 `max_bytes` 立即截断并返回 `Ok`。
/// 用于 HTML 嗅探（标题 / OG / favicon）：大页面不应因为超过限额而整体丢弃，
/// 同时绝不把超长页面全读进内存。
pub async fn read_body_prefix(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    while out.len() < max_bytes {
        match response
            .chunk()
            .await
            .map_err(|e| format!("读取响应失败: {e}"))?
        {
            Some(chunk) => {
                let remain = max_bytes - out.len();
                if chunk.len() >= remain {
                    out.extend_from_slice(&chunk[..remain]);
                    break;
                }
                out.extend_from_slice(&chunk);
            }
            None => break,
        }
    }
    Ok(out)
}

/// 在阻塞线程池执行同步 IO（DNS / 文件对话框等），不再裸起系统线程。
pub async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("后台任务失败: {e}"))
}

/// URL → 短哈希（favicon 文件名）。统一复用 `hash::short_hash`，避免多份实现。
pub fn hash_of(url: &str) -> String {
    crate::hash::short_hash(url)
}

// ---------------------------------------------------------------------------
// HTML 解析（全部使用 ASCII 小写，保证与原文字节偏移一致）
// ---------------------------------------------------------------------------

/// 查找标签结束的 `>`，跳过引号内的 `>`（`content="a>b"` 不会提前截断）。
pub fn find_tag_end(text: &str, from: usize) -> Option<usize> {
    // 防御性守卫：调用方可能因未闭合标签把游标推到 len 之外（Release panic=abort 会闪退）
    if from >= text.len() {
        return None;
    }
    let mut quote: Option<char> = None;
    for (offset, ch) in text[from..].char_indices() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '>' {
                    return Some(from + offset);
                }
            }
        }
    }
    None
}

/// 从 `cursor` 起查找完整开始标签 `<name ...>` 的起始位置（要求标签名边界）。
pub(crate) fn find_tag_start(lower: &str, cursor: usize, name: &str) -> Option<usize> {
    let needle = format!("<{name}");
    // 关键守卫：未闭合标签会把游标推到 len（甚至 len+1），
    // 直接切片 `lower[search..]` 在 Release（panic = "abort"）下会直接闪退。
    if cursor >= lower.len() {
        return None;
    }
    let mut search = cursor;
    while let Some(pos) = lower[search..].find(&needle) {
        let start = search + pos;
        let after = lower[start + needle.len()..].chars().next();
        let boundary = after.map(|c| c.is_ascii_whitespace() || c == '>' || c == '/').unwrap_or(true);
        if boundary {
            return Some(start);
        }
        search = start + needle.len();
    }
    None
}

/// 解析标签内的属性值。
/// 属性名前必须是空白或标签起始分隔符（避免 `data-name=` 命中 `name=`），
/// 支持 `=` 两侧空白与单/双引号。
pub fn attr(tag: &str, name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            if i == name_start {
                i += 1;
            }
            continue;
        }
        i += 1; // '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let quote = bytes[i];
            i += 1;
            let value_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let text = &tag[value_start..i];
            if i < bytes.len() {
                i += 1;
            }
            text
        } else {
            // 无引号值：扫描到空白或 `>` 为止，绝不因 `/` 提前截断
            // （`action=https://evil.xyz/steal` / `content=0;url=/setup.exe` 必须完整提取）。
            let value_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            let mut text = &tag[value_start..i];
            // 自闭合标签 `<meta name=description/>`：仅当 `/` 紧跟 `>` 时剥离末尾单个 `/`
            if text.ends_with('/') && bytes.get(i).copied() == Some(b'>') {
                text = &text[..text.len() - 1];
            }
            text
        };
        if attr_name.eq_ignore_ascii_case(name) {
            return Some(value.to_string());
        }
    }
    None
}

/// 判断标签是否声明了某个布尔属性（如 `<iframe hidden>`，没有 `=value`）。
/// `attr()` 只识别带值的属性，布尔属性必须走这里。
pub fn has_attr(tag: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let has_value = i < bytes.len() && bytes[i] == b'=';
        if attr_name.eq_ignore_ascii_case(name) {
            return true;
        }
        if !has_value {
            if i == name_start {
                i += 1;
            }
            continue;
        }
        // 跳过 `=value`，避免把值内部的文本当作属性名
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
        } else {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
        }
    }
    false
}

/// 提取 `<meta property/name=...>` 的 content。
pub fn extract_meta(html: &str, keys: &[&str]) -> Option<String> {
    let html = truncate_utf8(html, 512 * 1024);
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(start) = find_tag_start(&lower, cursor, "meta") {
        let Some(end) = find_tag_end(&lower, start) else {
            break;
        };
        let tag = &html[start..=end];
        let key = attr(tag, "property")
            .or_else(|| attr(tag, "name"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if keys.iter().any(|k| key == *k) {
            if let Some(content) = attr(tag, "content") {
                let content = content.trim();
                if !content.is_empty() {
                    return Some(content.to_string());
                }
            }
        }
        cursor = end + 1;
    }
    None
}

pub fn extract_title(html: &str) -> Option<String> {
    let html = truncate_utf8(html, 512 * 1024);
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open = lower[start..].find('>')? + start + 1;
    let close = lower[open..].find("</title>")? + open;
    let title = html[open..close].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

/// 从页面里抽取 `<link rel="icon|shortcut icon">`。
pub fn extract_icon_links(html: &str, base: &str) -> Vec<String> {
    let html = truncate_utf8(html, 512 * 1024);
    let mut out = Vec::new();
    let lowered = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(start) = find_tag_start(&lowered, cursor, "link") {
        let Some(end) = find_tag_end(&lowered, start) else {
            break;
        };
        let tag = &html[start..=end];
        let rel = attr(tag, "rel").unwrap_or_default().to_ascii_lowercase();
        if rel.contains("icon") {
            if let Some(href) = attr(tag, "href") {
                if let Ok(joined) = url::Url::parse(base).and_then(|b| b.join(&href)) {
                    out.push(joined.to_string());
                }
            }
        }
        cursor = end + 1;
    }
    out
}

// ---------------------------------------------------------------------------
// 出站安全：SSRF / 本地文件路径 / SVG 消毒
// ---------------------------------------------------------------------------

/// 回环、私网、链路本地、云元数据、保留/多播/基准测试网段一律不可信。
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || o[0] >= 240
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
                || (seg[0] & 0xffc0) == 0xfec0 // fec0::/10 site local
                || v6.to_ipv4_mapped()
                    .map(|v4| is_blocked_ip(IpAddr::V4(v4)))
                    .unwrap_or(false)
                || v6.to_ipv4()
                    .map(|v4| is_blocked_ip(IpAddr::V4(v4)))
                    .unwrap_or(false)
        }
    }
}

/// 规范化主机名：域名去尾点并小写；IPv6 去掉方括号（`url::Host` 天然不带括号）。
pub fn normalized_host(parsed: &url::Url) -> Option<String> {
    match parsed.host()? {
        Host::Domain(domain) => {
            let trimmed = domain.trim_end_matches('.');
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_ascii_lowercase())
            }
        }
        Host::Ipv4(v4) => Some(v4.to_string()),
        Host::Ipv6(v6) => Some(v6.to_string()),
    }
}

/// 主机名比较归一化：去空白 / 尾点 / IPv6 方括号并小写。
/// 重定向与代理主机比较必须走这里，才能和 `SafeResolver` 的判定口径一致
/// （`evil.` 与 `[::1]` 都不能绕过）。
pub fn normalize_host_for_compare(value: &str) -> String {
    value
        .trim()
        .trim_end_matches('.')
        .trim_matches(['[', ']'])
        .to_ascii_lowercase()
}

/// localhost / *.localhost（允许末尾点写法）。
pub fn is_local_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "localhost" || lower.ends_with(".localhost")
}

/// 常见多段公共后缀（用于把 `docs.github.com` 收敛为 `github.com`）。
const MULTI_PART_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "ltd.uk",
    "com.cn", "net.cn", "org.cn", "gov.cn", "edu.cn", "ac.cn",
    "com.hk", "org.hk", "net.hk", "edu.hk", "gov.hk",
    "com.tw", "org.tw", "net.tw", "edu.tw", "gov.tw",
    "com.au", "net.au", "org.au", "edu.au", "gov.au",
    "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp",
    "co.kr", "or.kr", "ne.kr", "go.kr",
    "com.sg", "net.sg", "org.sg", "edu.sg", "gov.sg",
    "com.br", "net.br", "org.br", "gov.br",
    "co.in", "net.in", "org.in", "gov.in",
    "com.mx", "org.mx", "gob.mx",
    "com.tr", "org.tr", "net.tr", "gov.tr",
    "com.ru", "net.ru", "org.ru",
    "com.ar", "org.ar", "net.ar",
    "co.nz", "net.nz", "org.nz", "govt.nz",
    "co.za", "org.za", "net.za", "gov.za",
    "com.my", "org.my", "net.my", "gov.my",
    "com.ph", "org.ph", "net.ph", "gov.ph",
    "com.vn", "org.vn", "net.vn", "gov.vn",
    "com.ua", "org.ua", "net.ua", "gov.ua",
    "com.pl", "org.pl", "net.pl", "gov.pl",
    "co.il", "org.il", "net.il", "gov.il",
    "com.es", "org.es", "net.es", "gob.es",
];

/// 提取可注册主域名：`docs.github.com` → `github.com`，`a.b.co.uk` → `b.co.uk`。
/// IP 与单标签主机原样返回。
pub fn registrable_domain(host: &str) -> String {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.parse::<IpAddr>().is_ok() {
        return host;
    }
    let labels: Vec<&str> = host.split('.').filter(|part| !part.is_empty()).collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }
    for suffix in MULTI_PART_SUFFIXES {
        let parts: Vec<&str> = suffix.split('.').collect();
        if labels.len() > parts.len() {
            let tail = &labels[labels.len() - parts.len()..];
            if tail.iter().zip(parts.iter()).all(|(a, b)| a == b) {
                return labels[labels.len() - parts.len() - 1..].join(".");
            }
        }
    }
    labels[labels.len() - 2..].join(".")
}

/// URL 归一化键：忽略尾部 `/`、默认端口、主机与键的大小写。
/// 返回 `(可注册主域名, 归一化完整键)`，供重定向 / 官方地址变更比较。
pub fn normalized_url_key(raw: &str) -> Option<(String, String)> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    let host = normalized_host(&parsed)?;
    let registered = registrable_domain(&host);
    let scheme = parsed.scheme().to_ascii_lowercase();
    let port = match (scheme.as_str(), parsed.port()) {
        (_, None) => String::new(),
        ("http", Some(80)) | ("https", Some(443)) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    let mut path = parsed.path().trim_end_matches('/').to_string();
    if path.is_empty() {
        path = "/".to_string();
    }
    let query = parsed.query().unwrap_or("");
    let key = format!(
        "{scheme}://{host}{port}{path}{}",
        if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        }
    );
    Some((registered, key.to_ascii_lowercase()))
}

/// 校验结果分类：返回 `(status, redirected, domainChanged, message)`。
/// 先按 HTTP 状态判定：`code >= 400` 一律 `warn`（仍保留跳转标记供提示）；
/// 仅 2xx/3xx 且发生实质跳转（跨主域或路径变化）时才标 `redirect`。
pub fn classify_validation(
    original: &str,
    final_url: &str,
    code: u16,
) -> (String, bool, bool, String) {
    let mut redirected = false;
    let mut domain_changed = false;
    let mut redirect_message = String::new();
    if let (Some((original_reg, original_key)), Some((final_reg, final_key))) =
        (normalized_url_key(original), normalized_url_key(final_url))
    {
        if original_key != final_key {
            redirected = true;
            domain_changed = original_reg != final_reg;
            let final_host = url::Url::parse(final_url)
                .ok()
                .and_then(|parsed| normalized_host(&parsed))
                .unwrap_or_default();
            redirect_message = if domain_changed {
                format!("官方地址已跳转至 {final_host}")
            } else {
                format!("地址已跳转至 {final_url}")
            };
        }
    }
    if code >= 400 {
        let message = match code {
            500..=599 => format!("server error ({code})"),
            _ => format!("HTTP {code}"),
        };
        return ("warn".to_string(), redirected, domain_changed, message);
    }
    if redirected {
        return ("redirect".to_string(), true, domain_changed, redirect_message);
    }
    if !(200..=399).contains(&code) {
        return (
            "warn".to_string(),
            false,
            false,
            format!("unexpected ({code})"),
        );
    }
    ("ok".to_string(), false, false, "ok".to_string())
}

/// 从 `Content-Type` 或 `<meta charset>` 嗅探编码并解码 HTML。
/// 支持 UTF-8 / GBK / GB18030（encoding_rs）。
pub fn decode_html(bytes: &[u8], content_type: &str) -> String {
    let from_header = content_type
        .to_ascii_lowercase()
        .split("charset=")
        .nth(1)
        .map(|rest| {
            rest.trim_start_matches('"')
                .split(['"', '\'', ';', ' '])
                .next()
                .unwrap_or("")
                .to_string()
        })
        .filter(|label| !label.is_empty());
    let label = from_header.or_else(|| sniff_meta_charset(bytes));
    let encoding = label
        .as_deref()
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

fn sniff_meta_charset(bytes: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let lower = head.to_ascii_lowercase();
    let index = lower.find("charset=")?;
    let rest = &head[index + "charset=".len()..];
    let rest = rest.trim_start_matches(['"', '\'', ' ']);
    let end = rest
        .find(['"', '\'', ';', '>', ' ', '\n', '\r'])
        .unwrap_or(rest.len());
    let label = rest[..end].trim();
    if label.is_empty() {
        None
    } else {
        Some(label.to_string())
    }
}

/// 合法主题色（仅接受 #rgb / #rrggbb，杜绝 CSS 注入）。
pub fn is_valid_theme_color(text: &str) -> bool {
    let value = text.trim();
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn html_lang_attr(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = find_tag_start(&lower, 0, "html")?;
    let end = find_tag_end(&lower, start)?;
    attr(&html[start..=end], "lang")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 查找 `<link rel=... type=...>` 的 href（用于 RSS / manifest / canonical）。
fn link_href(html: &str, rel: &str, mime: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(start) = find_tag_start(&lower, cursor, "link") {
        let end = find_tag_end(&lower, start)?;
        let tag = &html[start..=end];
        let rel_value = attr(tag, "rel").unwrap_or_default().to_ascii_lowercase();
        let type_value = attr(tag, "type").unwrap_or_default().to_ascii_lowercase();
        if rel_value.contains(rel) && (mime.is_empty() || type_value.contains(mime)) {
            if let Some(href) = attr(tag, "href") {
                if !href.trim().is_empty() {
                    return Some(href);
                }
            }
        }
        cursor = end + 1;
    }
    None
}

fn absolute_url(base: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_string());
    }
    url::Url::parse(base).ok()?.join(raw).ok().map(|u| u.to_string())
}

/// 提取同一个 meta 键的全部取值（article:tag 等可能重复）。
fn extract_meta_all(html: &str, key: &str) -> Vec<String> {
    let html = truncate_utf8(html, 512 * 1024);
    let lower = html.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while let Some(start) = find_tag_start(&lower, cursor, "meta") {
        let Some(end) = find_tag_end(&lower, start) else {
            break;
        };
        let tag = &html[start..=end];
        let name = attr(tag, "property")
            .or_else(|| attr(tag, "name"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name == key {
            if let Some(content) = attr(tag, "content") {
                let content = decode_entities(content.trim());
                if !content.trim().is_empty() && !out.iter().any(|item| item.eq_ignore_ascii_case(&content)) {
                    out.push(content.trim().to_string());
                }
            }
        }
        cursor = end + 1;
    }
    out
}

fn push_keyword_list(out: &mut Vec<String>, raw: &str) {
    for part in raw.split([',', '，', ';', '；', '|']) {
        let text = part.trim();
        if text.is_empty() || text.chars().count() > 24 {
            continue;
        }
        if !out.iter().any(|item| item.eq_ignore_ascii_case(text)) {
            out.push(text.to_string());
        }
        if out.len() >= 12 {
            break;
        }
    }
}

fn meta_keywords(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(raw) = extract_meta(html, &["keywords"]) {
        push_keyword_list(&mut out, &raw);
    }
    if out.is_empty() {
        for tag in extract_meta_all(html, "article:tag") {
            push_keyword_list(&mut out, &tag);
        }
    }
    if out.is_empty() {
        for keyword in json_ld_keywords(html) {
            push_keyword_list(&mut out, &keyword);
        }
    }
    out
}

/// 轻量 JSON-LD 扫描：只扫描前 512KB / 最多 3 段，安全失败即空。
fn json_ld_documents(html: &str) -> Vec<Value> {
    let html = truncate_utf8(html, 512 * 1024);
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while out.len() < 3 {
        let Some(start) = find_tag_start(&lower, cursor, "script") else {
            break;
        };
        let Some(end) = find_tag_end(&lower, start) else {
            break;
        };
        let open_tag = &html[start..=end];
        let type_value = attr(open_tag, "type").unwrap_or_default().to_ascii_lowercase();
        let content_start = end + 1;
        let Some(close_pos) = lower[content_start..].find("</script") else {
            break;
        };
        let content_end = content_start + close_pos;
        if type_value.contains("ld+json") {
            let raw = truncate_utf8(&html[content_start..content_end], 32 * 1024);
            if let Ok(value) = serde_json::from_str::<Value>(raw) {
                out.push(value);
            }
        }
        cursor = content_end + "</script".len();
    }
    out
}

fn collect_json_strings(value: &Value, field: &str, out: &mut Vec<String>, depth: usize) {
    if depth > 6 {
        return;
    }
    match value {
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get(field) {
                let text = text.trim();
                if !text.is_empty() && !out.iter().any(|item| item.eq_ignore_ascii_case(text)) {
                    out.push(text.to_string());
                }
            }
            if field == "keywords" {
                if let Some(Value::Array(items)) = map.get(field) {
                    for item in items {
                        if let Some(text) = item.as_str() {
                            let text = text.trim();
                            if !text.is_empty()
                                && !out.iter().any(|existing| existing.eq_ignore_ascii_case(text))
                            {
                                out.push(text.to_string());
                            }
                        }
                    }
                }
            }
            if field == "@type" {
                if let Some(Value::Array(items)) = map.get(field) {
                    for item in items {
                        if let Some(text) = item.as_str() {
                            let text = text.trim();
                            if !text.is_empty()
                                && !out.iter().any(|existing| existing.eq_ignore_ascii_case(text))
                            {
                                out.push(text.to_string());
                            }
                        }
                    }
                }
            }
            for child in map.values() {
                collect_json_strings(child, field, out, depth + 1);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, field, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn json_ld_types(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for doc in json_ld_documents(html) {
        collect_json_strings(&doc, "@type", &mut out, 0);
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn json_ld_keywords(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for doc in json_ld_documents(html) {
        collect_json_strings(&doc, "keywords", &mut out, 0);
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// 短英文词必须命中词边界（避免 `ai` 命中 `email` / `detail`）。
fn word_hit(haystack: &str, keyword: &str) -> bool {
    let keyword = keyword.trim().to_lowercase();
    if keyword.is_empty() {
        return false;
    }
    let short_ascii = keyword.chars().count() <= 4
        && keyword.chars().all(|ch| ch.is_ascii_alphanumeric());
    if !short_ascii {
        return haystack.contains(&keyword);
    }
    for (index, _) in haystack.match_indices(&keyword) {
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + keyword.len()..].chars().next();
        let boundary = |ch: Option<char>| ch.map(|c| !c.is_ascii_alphanumeric()).unwrap_or(true);
        if boundary(before) && boundary(after) {
            return true;
        }
    }
    false
}

fn any_hit(haystack: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|keyword| word_hit(haystack, keyword))
}

/// 站点类型启发式：按特异性由高到低匹配。
/// `context` 应包含标题 / 站点名 / 摘要 / 关键词 / og:type / JSON-LD 类型。
pub fn guess_site_type(host: &str, context: &str) -> &'static str {
    let host = host.to_ascii_lowercase();
    let haystack = format!("{host} {}", context.to_ascii_lowercase());
    let hit = |keywords: &[&str]| any_hit(&haystack, keywords);
    // 先匹配高确定性的主机名 / 品牌特征，避免文案提到 AI 就把阿里云、涂鸦、B 站劫持成 AI 应用
    let host_hit = |keywords: &[&str]| any_hit(&host, keywords);
    if host_hit(&[
        "aliyun",
        "cloud.tencent",
        "tencentcloud",
        "huaweicloud",
        "aws.amazon",
        "azure",
        "volcengine",
        "qiniu",
        "upyun",
    ]) {
        return "云服务";
    }
    if host.starts_with("docs.") || host.starts_with("doc.") {
        return "技术文档";
    }
    if host_hit(&["zhihu"]) {
        return "社区论坛";
    }
    if host_hit(&["taobao", "tmall", "jd.com", "pinduoduo", "amazon"]) {
        return "电商购物";
    }
    if host_hit(&["wikipedia"]) {
        return "百科知识";
    }
    if host.starts_with("developer.")
        || host.starts_with("dev.")
        || host_hit(&["tuya", "vercel", "netlify", "supabase", "firebase", "cloudflare"])
    {
        return "开发平台";
    }
    if host_hit(&["bilibili", "youtube", "netflix", "spotify", "iqiyi", "youku"]) {
        return "视频影音";
    }
    if host.ends_with(".ai")
        || host_hit(&[
            "kling",
            "openai",
            "anthropic",
            "claude",
            "gemini",
            "deepseek",
            "huggingface",
            "ollama",
            "cursor",
            "midjourney",
            "runway",
            "suno",
            "kimi",
            "doubao",
            "qwen",
        ])
    {
        return "AI 应用";
    }
    // Schema.org 显式类型优先级高于泛化文案
    if hit(&["blogposting"]) {
        return "个人博客";
    }
    if hit(&["newsarticle"]) {
        return "新闻资讯";
    }
    if hit(&["techarticle"]) {
        return "技术文档";
    }
    if hit(&["softwareapplication"]) {
        return "在线工具";
    }
    if host.contains("github")
        || host.contains("gitlab")
        || host.contains("gitee")
        || host.contains("codeberg")
        || hit(&["开源项目", "open source"])
    {
        return "开源项目";
    }
    if host.ends_with(".ai")
        || host.contains("kling")
        || hit(&[
            "openai", "anthropic", "claude", "gemini", "deepseek", "huggingface", "ollama",
            "cursor", "midjourney", "runway", "sora", "suno", "kimi", "doubao", "qwen",
            "copilot", "comfyui", "tapnow", "aigc", "可灵", "豆包",
            "通义", "文心", "智谱", "智能体", "大模型", "人工智能", "创意生产力", "视频生成",
            "生图", "ai 应用", "ai 工具",
        ])
    {
        return "AI 应用";
    }
    if host.starts_with("developer.")
        || host.starts_with("dev.")
        || hit(&[
            "tuya", "涂鸦", "零代码", "低代码", "iot", "物联网", "sdk", "开放平台",
            "api 平台", "小程序", "serverless", "vercel", "netlify", "supabase", "firebase",
            "cloudflare", "开发者平台",
        ])
    {
        return "开发平台";
    }
    if hit(&[
        "aliyun", "阿里云", "cloud.tencent", "腾讯云", "huaweicloud", "华为云", "aws.amazon",
        "azure", "gcp", "火山引擎", "七牛", "又拍", "云主机", "对象存储", "idc", "云服务",
    ]) {
        return "云服务";
    }
    if host.starts_with("docs.")
        || host.starts_with("doc.")
        || hit(&[
            "readthedocs", "gitbook", "mdn", "vitepress", "docusaurus", "开发文档", "接口文档",
            "手册", "tutorial",
        ])
    {
        return "技术文档";
    }
    if hit(&[
        "bilibili", "youtube", "netflix", "spotify", "iqiyi", "youku", "视频", "音乐", "影视",
        "直播", "动漫", "电影", "video",
    ]) {
        return "视频影音";
    }
    if hit(&["dribbble", "behance", "figma", "zcool", "ui.cn", "设计", "素材", "灵感", "配色"]) {
        return "设计灵感";
    }
    if hit(&["bbs", "forum", "discord", "reddit", "v2ex", "知乎", "贴吧", "社区", "论坛"]) {
        return "社区论坛";
    }
    if hit(&["news", "新闻", "日报", "资讯", "reuters", "bbc", "thepaper", "头条"]) {
        return "新闻资讯";
    }
    if hit(&["taobao", "tmall", "jd.com", "amazon", "pinduoduo", "商城", "购物", "电商", "优惠"]) {
        return "电商购物";
    }
    if hit(&["wikipedia", "baike", "wiki", "百科", "词条"]) {
        return "百科知识";
    }
    if hit(&["blog", "博客", "wordpress", "hexo", "jekyll", "专栏"]) {
        return "个人博客";
    }
    if hit(&[
        "转换", "格式化", "在线工具", "generator", "converter", "calculator", "计算器", "工具箱",
        "tool",
    ]) {
        return "在线工具";
    }
    if hit(&["网盘", "云盘", "pan.baidu", "aliyundrive", "123pan", "文件存储"]) {
        return "网盘存储";
    }
    if hit(&["about us", "公司简介", "官方网站", "企业官网", "联系我们"]) {
        return "企业官网";
    }
    // 泛化 AI 文案最后兜底，优先级低于所有确定性分类
    if hit(&["ai", "llm", "gpt", "ai 应用", "ai 工具"]) {
        return "AI 应用";
    }
    "网站"
}

fn fp_text(headers: &Value, key: &str) -> String {
    headers
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn detect_cdn(server: &str, headers: &Value) -> &'static str {
    let has = |key: &str| !fp_text(headers, key).is_empty();
    // 综合 Server / Via / X-CDN / X-Cache，避免只看 Server 漏掉 CDN 指纹
    let via = fp_text(headers, "via");
    let cdn_header = fp_text(headers, "cdnHeader");
    let cache = fp_text(headers, "cache");
    let edge = format!("{server} {via} {cdn_header} {cache}");
    if server.contains("cloudflare") || edge.contains("cloudflare") || has("cfRay") {
        "Cloudflare"
    } else if edge.contains("tengine")
        || has("eagleId")
        || has("aliSwift")
        || has("swiftCache")
    {
        "阿里云 CDN"
    } else if has("eoLog") || has("nwsLog") || edge.contains("edgeone") {
        "腾讯云 EdgeOne / CDN"
    } else if has("ttLog") {
        "火山引擎 CDN"
    } else if has("kscRequest") {
        "金山云 CDN"
    } else if has("huaweiRequest") {
        "华为云 CDN"
    } else if has("bceRequest") {
        "百度云 CDN"
    } else if has("qiniuZone") || edge.contains("qiniu") {
        "七牛云 CDN"
    } else if edge.contains("wangsu") || edge.contains("chinanetcenter") {
        "网宿 CDN"
    } else if has("amzCfId") || edge.contains("cloudfront") || server.contains("amazon") {
        "Amazon CloudFront"
    } else if has("vercelId") || edge.contains("vercel") {
        "Vercel"
    } else if edge.contains("netlify") {
        "Netlify"
    } else if edge.contains("fastly")
        || (has("servedBy") && fp_text(headers, "servedBy").contains("cache"))
    {
        "Fastly"
    } else if edge.contains("varnish") {
        "Varnish"
    } else if edge.contains("akamai") {
        "Akamai"
    } else if server.contains("github.com") {
        "GitHub Pages"
    } else {
        ""
    }
}

fn detect_stack(lower_html: &str, headers: &Value, generator: &str) -> (Vec<String>, String) {
    let server = fp_text(headers, "server");
    let mut tech: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        let name = name.trim();
        if name.is_empty() || tech.iter().any(|item| item.eq_ignore_ascii_case(name)) {
            return;
        }
        tech.push(name.to_string());
    };
    if server.contains("tengine") {
        push("Tengine");
    }
    if server.contains("openresty") {
        push("OpenResty");
    }
    if server.contains("nginx") {
        push("Nginx");
    }
    if server.contains("apache") {
        push("Apache");
    }
    if server.contains("caddy") {
        push("Caddy");
    }
    if server.contains("microsoft-iis") || server.contains("iis") {
        push("IIS");
    }
    if lower_html.contains("_next/static") || lower_html.contains("__next_data__") {
        push("Next.js");
    }
    if lower_html.contains("__nuxt__") || lower_html.contains("_nuxt/") {
        push("Nuxt");
    }
    if lower_html.contains("wp-content") || lower_html.contains("wp-includes") {
        push("WordPress");
    }
    if lower_html.contains("docusaurus") {
        push("Docusaurus");
    }
    if lower_html.contains("vitepress") {
        push("VitePress");
    }
    if lower_html.contains("sveltekit") {
        push("SvelteKit");
    }
    if lower_html.contains("__remixcontext") {
        push("Remix");
    }
    if lower_html.contains("astro-island") {
        push("Astro");
    }
    if lower_html.contains("webpackchunk") || lower_html.contains("webpackjsonp") {
        push("Webpack");
    }
    if lower_html.contains("type=\"module\"")
        && (lower_html.contains("/assets/index-") || lower_html.contains("vite"))
    {
        push("Vite");
    }
    if lower_html.contains("data-v-") || lower_html.contains("__vue__") || lower_html.contains("createapp(") {
        push("Vue");
    }
    if lower_html.contains("data-reactroot")
        || lower_html.contains("__react")
        || lower_html.contains("react-dom")
    {
        push("React");
    }
    if lower_html.contains("element-plus") || lower_html.contains("el-button") {
        push("Element Plus");
    }
    if lower_html.contains("ant-btn") || lower_html.contains("antd") {
        push("Ant Design");
    }
    if lower_html.contains("tailwind") {
        push("Tailwind CSS");
    }
    // 实际消费 X-Powered-By，补足 Next.js / PHP / Express / ASP.NET 识别
    let powered_by = fp_text(headers, "poweredBy");
    if powered_by.contains("next.js") {
        push("Next.js");
    }
    if powered_by.contains("php") {
        push("PHP");
    }
    if powered_by.contains("express") {
        push("Express");
    }
    if powered_by.contains("asp.net") {
        push("ASP.NET");
    }
    // 版本号归一化：WordPress 6.5 与 WordPress 只保留首个词，避免重复芯片
    let generator_name = generator.split_whitespace().next().unwrap_or("");
    push(generator_name);
    let cdn = detect_cdn(&server, headers);
    // CDN 名称只出现在 cdn 字段，不重复进技术栈；同时过滤空值与大小写重复
    tech.retain(|item| !item.is_empty() && !item.eq_ignore_ascii_case(cdn));
    (tech, cdn.to_string())
}

/// 关键响应头指纹：结构化保存，供 CDN / 技术栈 / 安全能力识别。
pub fn header_fingerprint(headers: &reqwest::header::HeaderMap) -> Value {
    const KEYS: [(&str, &str); 23] = [
        ("server", "server"),
        ("x-powered-by", "poweredBy"),
        ("via", "via"),
        ("content-disposition", "contentDisposition"),
        ("cf-ray", "cfRay"),
        ("x-vercel-id", "vercelId"),
        ("x-amz-cf-id", "amzCfId"),
        ("x-served-by", "servedBy"),
        ("x-cache", "cache"),
        ("x-cdn", "cdnHeader"),
        ("eagleid", "eagleId"),
        ("ali-swift-global-savetime", "aliSwift"),
        ("x-swift-cachetime", "swiftCache"),
        ("x-nws-log-uuid", "nwsLog"),
        ("eo-log-uuid", "eoLog"),
        ("x-tt-logid", "ttLog"),
        ("x-ksc-request-id", "kscRequest"),
        ("x-huawei-request-id", "huaweiRequest"),
        ("x-bce-request-id", "bceRequest"),
        ("x-qiniu-zone", "qiniuZone"),
        ("server-timing", "serverTiming"),
        ("strict-transport-security", "hsts"),
        ("content-security-policy", "csp"),
    ];
    let mut map = serde_json::Map::new();
    for (name, key) in KEYS {
        if let Some(value) = headers.get(name).and_then(|value| value.to_str().ok()) {
            let value = truncate_utf8(value.trim(), 160).to_string();
            if !value.is_empty() {
                map.insert(key.to_string(), json!(value));
            }
        }
    }
    let display = ["server", "poweredBy", "via"]
        .iter()
        .filter_map(|key| map.get(*key).and_then(|value| value.as_str()))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    map.insert("display".into(), json!(truncate_utf8(&display, 160)));
    Value::Object(map)
}

/// 站点画像（兼容旧签名：仅提供 Server 展示串）。
pub fn site_profile(
    html: &str,
    final_url: &str,
    server_header: &str,
    remote_title: &str,
) -> Value {
    let mut map = serde_json::Map::new();
    if !server_header.trim().is_empty() {
        map.insert("display".into(), json!(server_header.trim()));
        map.insert("server".into(), json!(server_header.trim()));
    }
    site_profile_with_headers(html, final_url, &Value::Object(map), remote_title)
}

/// 站点画像：从已解码 HTML + 结构化响应头提取名片所需的全部字段。
/// 所有文本最后均以纯文本交给前端插值渲染，不在此处拼 HTML。
pub fn site_profile_with_headers(
    html: &str,
    final_url: &str,
    headers: &Value,
    remote_title: &str,
) -> Value {
    let lower = html.to_ascii_lowercase();
    let host = url::Url::parse(final_url.trim())
        .ok()
        .and_then(|parsed| parsed.host_str().map(|value| value.to_string()))
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let meta_text = |keys: &[&str]| -> String {
        extract_meta(html, keys)
            .map(|value| decode_entities(value.trim()))
            .unwrap_or_default()
    };
    let json_types = json_ld_types(html);
    let og_type = meta_text(&["og:type"]).to_lowercase();
    let site_name = {
        let raw = meta_text(&["og:site_name", "application-name"]);
        if !raw.trim().is_empty() {
            raw.trim().to_string()
        } else if !remote_title.trim().is_empty() && !remote_title.eq_ignore_ascii_case(final_url) {
            remote_title.trim().to_string()
        } else {
            host.clone()
        }
    };
    let summary = {
        let raw = meta_text(&["og:description", "twitter:description", "description"]);
        raw.chars().take(180).collect::<String>().trim().to_string()
    };
    let theme_color = meta_text(&["theme-color"]);
    let theme_color = if is_valid_theme_color(&theme_color) {
        theme_color.trim().to_string()
    } else {
        String::new()
    };
    let lang = html_lang_attr(html)
        .or_else(|| {
            let value = meta_text(&["content-language", "language"]);
            if value.trim().is_empty() {
                None
            } else {
                Some(value.trim().to_string())
            }
        })
        .unwrap_or_default();
    let author = {
        let value = meta_text(&["author"]);
        let value = if value.trim().is_empty() {
            meta_text(&["article:author", "twitter:creator"])
        } else {
            value
        };
        value.trim().to_string()
    };
    let generator = meta_text(&["generator"]).trim().to_string();
    let keywords = meta_keywords(html);
    let canonical_url = link_href(html, "canonical", "")
        .and_then(|href| absolute_url(final_url, &href))
        .unwrap_or_default();
    let rss_url = link_href(html, "alternate", "rss")
        .or_else(|| link_href(html, "alternate", "atom"))
        .and_then(|href| absolute_url(final_url, &href))
        .unwrap_or_default();
    let manifest = link_href(html, "manifest", "");
    let has_search = lower.contains("type=\"search\"")
        || lower.contains("type='search'")
        || lower.contains("name=\"q\"")
        || lower.contains("name='q'")
        || lower.contains("action=\"/search");
    let has_login = lower.contains("type=\"password\"") || lower.contains("type='password'");
    let mut capabilities: Vec<String> = Vec::new();
    if final_url.trim().starts_with("https://") {
        capabilities.push("HTTPS 加密".to_string());
    }
    if !rss_url.is_empty() {
        capabilities.push("支持 RSS 订阅".to_string());
    }
    if has_search {
        capabilities.push("提供站内搜索".to_string());
    }
    if manifest.is_some() {
        capabilities.push("支持 PWA".to_string());
    }
    if has_login {
        capabilities.push("登录体系".to_string());
    }
    if extract_meta(html, &["og:title", "og:image"]).is_some() {
        capabilities.push("OpenGraph 卡片".to_string());
    }
    if lower.contains("name=\"viewport\"") || lower.contains("name='viewport'") {
        capabilities.push("响应式布局".to_string());
    }
    if !fp_text(headers, "hsts").is_empty() {
        capabilities.push("HSTS 安全头".to_string());
    }
    if !fp_text(headers, "csp").is_empty() {
        capabilities.push("CSP 安全策略".to_string());
    }
    if lower.contains("prefers-color-scheme") {
        capabilities.push("暗黑模式".to_string());
    }
    if !lang.is_empty() && (lower.contains("hreflang") || lang.contains(',')) {
        capabilities.push("多语言".to_string());
    }
    if lower.contains("/api/") || lower.contains("developer") || lower.contains("openapi") {
        capabilities.push("API / 开发者入口".to_string());
    }
    if !json_types.is_empty() {
        capabilities.push("结构化数据".to_string());
    }
    if lower.contains("<video") || lower.contains("<audio") {
        capabilities.push("媒体播放".to_string());
    }
    let (tech_stack, cdn) = detect_stack(&lower, headers, &generator);
    let context = format!(
        "{remote_title} {site_name} {summary} {} {og_type} {}",
        keywords.join(" "),
        json_types.join(" ")
    );
    let site_type = guess_site_type(&host, &context);
    json!({
        "siteName": site_name,
        "siteType": site_type,
        "summary": summary,
        "themeColor": theme_color,
        "lang": lang,
        "author": author,
        "generator": generator,
        "keywords": keywords,
        "capabilities": capabilities,
        "techStack": tech_stack,
        "cdn": cdn,
        "rssUrl": rss_url,
        "canonicalUrl": canonical_url,
        "ogType": og_type,
        "jsonLdTypes": json_types,
        "imageWidth": 0,
        "imageHeight": 0,
        "imageFit": ""
    })
}

/// 标题是否「明显不同」：忽略大小写、空白与首尾符号。
pub fn titles_differ(current: &str, remote: &str) -> bool {    let normalize = |text: &str| -> String {
        text.chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .to_lowercase()
    };
    let current = normalize(current);
    let remote = normalize(remote);
    !remote.is_empty() && !current.is_empty() && current != remote
}

/// 仅做字面量检查（供重定向回调使用，不能阻塞等 DNS）。
///
/// 除了 `is_local_hostname`（localhost / *.localhost），还必须覆盖
/// `*.local` / `*.lan` / `*.internal` / 单标签主机名 —— 否则代理模式下
/// 公网站点 302 跳 `http://nas.local/` 或 `http://intranet:80/` 就能探测内网。
pub fn is_blocked_outbound_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return true;
    };
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return true;
    }
    // 与诊断侧共用同一份内网口径（含 100.64/10 Tailscale、单标签主机名等）
    if crate::diagnose::is_local_service_url(raw) {
        return true;
    }
    match parsed.host() {
        Some(Host::Ipv4(v4)) => is_blocked_ip(IpAddr::V4(v4)),
        Some(Host::Ipv6(v6)) => is_blocked_ip(IpAddr::V6(v6)),
        Some(Host::Domain(domain)) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            lower.is_empty() || is_local_hostname(&lower)
        }
        None => true,
    }
}

/// 完整校验：协议 + 字面 IP + localhost。DNS 解析在连接期由 `SafeResolver` 复核，
/// 不在这里做同步解析（避免阻塞 async 线程，也彻底堵住 DNS 重绑定）。
pub fn validate_outbound_url(raw: &str, allow_private: bool) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|_| "URL 格式无效".to_string())?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("仅允许 http/https 出站请求".to_string());
    }
    match parsed.host() {
        Some(Host::Ipv4(v4)) => {
            if !allow_private && is_blocked_ip(IpAddr::V4(v4)) {
                return Err("禁止访问内网/本机地址".to_string());
            }
        }
        Some(Host::Ipv6(v6)) => {
            if !allow_private && is_blocked_ip(IpAddr::V6(v6)) {
                return Err("禁止访问内网/本机地址".to_string());
            }
        }
        Some(Host::Domain(domain)) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty() {
                return Err("URL 缺少主机名".to_string());
            }
            if !allow_private && is_local_hostname(&lower) {
                return Err("禁止访问本机地址".to_string());
            }
        }
        None => return Err("URL 缺少主机名".to_string()),
    }
    Ok(parsed)
}

/// Clash / Mihomo / Sing-box TUN 模式使用的 Fake-IP 虚拟网段 `198.18.0.0/15`。
///
/// 在 TUN 代理环境下，公网域名会被解析成该网段的假 IP，再由代理栈内部映射回真实目标。
/// 若一律按内网地址拦截，所有 TUN 用户的安全扫描 / 体检 / 威胁库都会彻底瘫痪。
///
/// **安全边界**：只允许「域名解析结果」落在该网段（`SafeResolver` 路径）；
/// 用户直接写 `http://198.18.1.1/` 这类字面量 IP 仍由 `is_blocked_ip` 拦截，
/// 展示层 `is_public_ip_str` / `remoteIp` 也继续排除该网段。
pub fn is_tun_fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 198 && (o[1] == 18 || o[1] == 19)
        }
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(|v4| is_tun_fake_ip(IpAddr::V4(v4)))
            .unwrap_or(false),
    }
}

/// 连接期 DNS 校验：解析出的每个 IP 都必须通过 `is_blocked_ip`，
/// 任何一个落到内网/本机就直接拒绝（DNS 重绑定与 302 换域均无缝隙）。
/// `allow_hosts` 仅用于用户显式配置的代理主机（只豁免代理连接本身）。
pub struct SafeResolver {
    allow_private: bool,
    allow_hosts: Vec<String>,
}

impl reqwest::dns::Resolve for SafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let allow_private = self.allow_private;
        let host = name.as_str().to_string();
        let exempt = allow_private
            || self.allow_hosts.iter().any(|allowed| {
                allowed
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(host.trim_end_matches('.'))
            });
        Box::pin(async move {
            let lookup = run_blocking(move || {
                use std::net::ToSocketAddrs;
                (host.as_str(), 0u16)
                    .to_socket_addrs()
                    .map(|it| it.collect::<Vec<SocketAddr>>())
                    .map_err(|e| format!("DNS 解析失败: {e}"))
            })
            .await
            .map_err(boxed_io_error)?
            .map_err(boxed_io_error)?;
            let filtered: Vec<SocketAddr> = lookup
                .into_iter()
                .filter(|addr| {
                    if exempt || !is_blocked_ip(addr.ip()) {
                        return true;
                    }
                    // TUN 代理（Clash / Mihomo / Sing-box）会把公网域名解析成 Fake-IP。
                    // 这里只处理「域名解析结果」——字面量 IP 根本不走 resolve，
                    // 因此放行 `198.18.0.0/15` 不会开 SSRF 口子。
                    is_tun_fake_ip(addr.ip())
                })
                .collect();
            if filtered.is_empty() {
                return Err(boxed_io_error("目标域名解析到内网/本机地址，已阻止".to_string()));
            }
            Ok(Box::new(filtered.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// 解析用户填写的代理主机（支持带协议、端口、IPv6 方括号）。
pub fn proxy_host_name(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return String::new();
    }
    if let Ok(parsed) = url::Url::parse(text) {
        if let Some(host) = parsed.host_str() {
            return host.trim_matches(['[', ']']).to_string();
        }
    }
    let without_scheme = text.split("://").last().unwrap_or(text);
    let host_port = without_scheme.split('/').next().unwrap_or("").trim();
    if host_port.starts_with('[') {
        return host_port
            .trim_start_matches('[')
            .split(']')
            .next()
            .unwrap_or("")
            .to_string();
    }
    match host_port.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|ch| ch.is_ascii_digit()) => host.to_string(),
        _ => host_port.to_string(),
    }
}

/// 重定向目标是否指向代理主机（SSRF 绕过防线）。
/// 两侧都走 `normalize_host_for_compare`，尾随点与 IPv6 方括号都无法绕过。
pub fn redirect_hits_proxy_host(target: &str, proxy_host: &str) -> bool {
    if proxy_host.trim().is_empty() {
        return false;
    }
    normalize_host_for_compare(target) == normalize_host_for_compare(proxy_host)
}

/// 构造「经代理探测」客户端（`state` 与 `jobs` 共用同一实现，避免两处规则漂移）。
///
/// 三个红线必须同时成立：
/// 1. 重定向次数上限 5；
/// 2. 重定向目标不得落在本机 / 内网 / `*.local` / 单标签主机（`is_blocked_outbound_url`）；
/// 3. 重定向目标不得指向代理主机本身（否则可借代理探测局域网端口）。
pub fn build_proxy_probe_client(addr: &str, proxy_host: &str) -> Option<reqwest::Client> {
    let proxy_host = proxy_host.to_string();
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(addr).ok()?)
        // 代理自身证书由系统决定；目标站点证书仍严格校验
        .danger_accept_invalid_certs(false)
        .timeout(std::time::Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error(blocked_redirect_error());
            }
            if is_blocked_outbound_url(attempt.url().as_str()) {
                return attempt.error(blocked_redirect_error());
            }
            if let Some(host) = attempt.url().host_str() {
                if redirect_hits_proxy_host(host, &proxy_host) {
                    return attempt.error(blocked_redirect_error());
                }
            }
            attempt.follow()
        }))
        .user_agent(UA)
        .build()
        .ok()?;
    Some(client)
}

fn boxed_io_error(message: String) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        message,
    ))
}

/// 允许少量显式主机豁免（仅代理主机），目标站点仍受完整 SSRF 校验。
pub fn safe_dns_resolver_with_hosts(
    allow_private: bool,
    allow_hosts: &[String],
) -> Arc<dyn reqwest::dns::Resolve> {
    Arc::new(SafeResolver {
        allow_private,
        allow_hosts: allow_hosts.to_vec(),
    })
}

/// 重定向被拦截时返回给 reqwest 的错误（必须用 `error` 而非 `stop`，
/// 否则调用方会把拦截误判为成功响应）。
pub fn blocked_redirect_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "重定向目标被 SSRF 防护拦截",
    )
}

/// 安全文件名：单段、允许字符、白名单图片后缀。
pub fn is_safe_media_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 160 || name.contains("..") {
        return false;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    [".png", ".ico", ".jpg", ".jpeg", ".webp", ".gif", ".svg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// 把子目录内的文件名解析为 canonical 路径，并确保仍在目录内。
pub fn safe_media_path(
    base: &std::path::Path,
    subdir: &str,
    name: &str,
) -> Option<std::path::PathBuf> {
    if !is_safe_media_name(name) {
        return None;
    }
    let dir = base.join(subdir);
    let canon_dir = dir.canonicalize().ok()?;
    let canon = canon_dir.join(name).canonicalize().ok()?;
    if !canon.starts_with(&canon_dir) {
        return None;
    }
    Some(canon)
}

/// HTML/XML 字符实体解码（十进制 / 十六进制 / 常见命名实体）。
/// SVG 消毒、书签导入与正文提取共用同一实现。
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi) = text[i..].find(';').filter(|s| *s <= 12) {
                let entity = &text[i + 1..i + semi];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" | "#39" => Some('\''),
                    "nbsp" => Some(' '),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "hellip" => Some('…'),
                    "ldquo" => Some('“'),
                    "rdquo" => Some('”'),
                    "lsquo" => Some('‘'),
                    "rsquo" => Some('’'),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i += semi + 1;
                    continue;
                }
                if let Some(number) = entity.strip_prefix('#') {
                    let code = if let Some(hex) =
                        number.strip_prefix('x').or_else(|| number.strip_prefix('X'))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        number.parse::<u32>().ok()
                    };
                    if let Some(code) = code.and_then(char::from_u32) {
                        out.push(code);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// HTML 文本转义（导出 HTML 时使用）。
pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn has_xml_tag(text: &str, local: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(pos) = text[cursor..].find('<') {
        let start = cursor + pos + 1;
        let rest = text[start..].trim_start_matches(|c: char| c.is_whitespace());
        let after_prefix = match rest.split_once(':') {
            Some((prefix, tail))
                if !prefix.is_empty()
                    && prefix
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
            {
                tail
            }
            _ => rest,
        };
        let name: String = after_prefix
            .chars()
            .take_while(|c| c.is_ascii_alphabetic() || *c == '-')
            .collect();
        if name.eq_ignore_ascii_case(local) {
            return true;
        }
        cursor = start;
    }
    false
}

/// 事件处理器检测：`on[a-z]+\s*=`，且 `on` 前必须是词边界，
/// 因此 `font=` / `content=` / `orientation=` 不会误杀。
fn has_event_handler(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 2 <= bytes.len() {
        if bytes[i] != b'o' || bytes[i + 1] != b'n' {
            i += 1;
            continue;
        }
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'-' | b':') {
                i += 1;
                continue;
            }
        }
        let mut j = i + 2;
        let start = j;
        while j < bytes.len() && bytes[j].is_ascii_alphabetic() && j - start < 24 {
            j += 1;
        }
        if j == start {
            i += 1;
            continue;
        }
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'=' {
            return true;
        }
        i += 1;
    }
    false
}

/// 拒绝带脚本/事件处理器/foreignObject 的 SVG。
/// 先拒绝 UTF-16 BOM 与非 UTF-8 输入，再做实体解码与命名空间标签检测。
pub fn svg_bytes_are_safe(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    // UTF-16 BOM 伪装成 SVG，直接拒绝
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = decode_entities(raw).to_ascii_lowercase();
    for marker in [
        "javascript:",
        "vbscript:",
        "data:text/html",
        "data:text/xml",
        "data:image/svg",
        "<!entity",
    ] {
        if text.contains(marker) {
            return false;
        }
    }
    for tag in [
        "script",
        "foreignobject",
        "iframe",
        "embed",
        "object",
        "animate",
        "set",
        "handler",
        "listener",
    ] {
        if has_xml_tag(&text, tag) {
            return false;
        }
    }
    !has_event_handler(&text)
}

/// 内容嗅探：即使没有 .svg 后缀或 content-type 也识别 SVG。
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(2048)];
    let text = String::from_utf8_lossy(head);
    let trimmed = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let lower = trimmed.to_ascii_lowercase();
    let starts_like_svg = lower.starts_with("<svg")
        || lower.starts_with("<!doctype svg")
        // `<?xml` 只是通用 XML 声明：必须在前 2KB 内真的出现 `<svg`，
        // 否则 S3 XML 报错 / RSS 源会被误当成图标。
        || (lower.starts_with("<?xml") && lower.contains("<svg"));
    // 防止内联 <svg> 的 HTML 页面伪装成图片
    starts_like_svg && !lower.contains("<html") && !lower.contains("<!doctype html")
}

/// 媒体文件 MIME 推断（favicon / 截图共用）。
pub fn mime_of(path: &std::path::Path) -> &'static str {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".ico") {
        "image/x-icon"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "image/png"
    }
}

/// 按文件名推断图片 MIME（预览缓存默认 JPEG）。
pub fn mime_of_name(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".ico") {
        "image/x-icon"
    } else {
        "image/jpeg"
    }
}

// ---------------------------------------------------------------------------
// 单体校验 / favicon / Geo（可脱离 AppState 复用）
// ---------------------------------------------------------------------------

/// URL → 规范化主机名（IPv6 去掉方括号）：DNS 预检与镜像规则都必须用它，
/// 否则 `http://[::1]/` 之类的字面量 IPv6 永远解析失败。
fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| normalized_host(&parsed))
}

/// 字符串是否为可解析且非内网 / 保留地址的公网 IP。
/// `"localhost"` 等非 IP 文本一律返回 false。
pub fn is_public_ip_str(value: &str) -> bool {
    value
        .trim()
        .parse::<IpAddr>()
        .map(|ip| !is_blocked_ip(ip))
        .unwrap_or(false)
}

/// 只含请求 URL 的外层包装（reqwest Display），不能作为诊断依据。
fn is_url_only_wrapper(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("error sending request") && lower.contains("url")
}

/// 把底层请求错误映射为可读中文原因，同时保留最深错误链摘要便于排查。
/// 注意：只匹配 `source()` 错误链，绝不把请求 URL 当作关键字来源。
pub fn describe_request_error(err: &reqwest::Error) -> String {
    let mut chain: Vec<String> = Vec::new();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        let text = cause.to_string();
        let trimmed = text.trim();
        if !trimmed.is_empty() && !is_url_only_wrapper(trimmed) {
            chain.push(trimmed.to_string());
        }
        source = cause.source();
    }
    describe_error_chain(
        err.is_timeout(),
        err.is_connect(),
        err.is_redirect(),
        &err.to_string(),
        &chain,
    )
}

/// 连接被重置 / 握手中断的错误特征。
///
/// 这类错误（尤其 `ssl_error_syscall`、`unexpected eof`、`os error 10054`）
/// 常出现在 TLS 握手阶段被墙 RST 的场景，必须优先于证书校验判断，
/// 否则会被错误归类成「TLS 证书校验失败」，让上层 `is_blocking_signal` 失效。
const RESET_SIGNALS: &[&str] = &[
    "10054",
    "connection reset",
    "connection aborted",
    "unexpected eof",
    "broken pipe",
    "ssl_error_syscall",
    "econnreset",
    "epipe",
];

/// 证书校验类错误特征（非重置类 TLS 错误才会走到这里）。
const CERT_SIGNALS: &[&str] = &[
    "certificate",
    "unknown issuer",
    "expired",
    "hostname mismatch",
    "self signed",
    "self-signed",
    "cert_",
];

fn has_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| lower.contains(needle))
}

/// 供跨模块单测调用纯函数版本（`diagnose` 需要断言 TLS 重置归类）。
#[cfg(test)]
pub fn describe_error_chain_for_test(
    is_timeout: bool,
    is_connect: bool,
    is_redirect: bool,
    display: &str,
    chain: &[String],
) -> String {
    describe_error_chain(is_timeout, is_connect, is_redirect, display, chain)
}

/// 纯函数版本：便于用可控错误链覆盖 TLS / DNS / 拒绝连接等分支。
fn describe_error_chain(
    is_timeout: bool,
    is_connect: bool,
    is_redirect: bool,
    display: &str,
    chain: &[String],
) -> String {
    let cause_chain = chain.join(": ");
    let lower = cause_chain.to_ascii_lowercase();
    // 重置类必须排在证书类之前：TLS 握手被 RST 时报的也是 ssl/schannel 错误。
    // `is_timeout` 保持原有最高优先级（真实超时不该被错误链里的零散关键词改写）。
    let reset = has_any(&lower, RESET_SIGNALS);
    let cert = has_any(&lower, CERT_SIGNALS);
    let tls_like = lower.contains("tls") || lower.contains("ssl") || lower.contains("schannel") || lower.contains("handshake");
    let label = if is_timeout {
        "连接超时"
    } else if reset {
        "连接被重置"
    } else if cert || tls_like {
        "TLS 证书校验失败"
    } else if lower.contains("refused") || lower.contains("10061") {
        "连接被拒绝"
    } else if lower.contains("dns")
        || lower.contains("lookup")
        || lower.contains("getaddrinfo")
        || lower.contains("no such host")
    {
        "DNS 域名无法解析"
    } else if lower.contains("proxy") || lower.contains("socks") {
        "代理连接失败"
    } else if lower.contains("内网") || lower.contains("本机") || lower.contains("ssrf") {
        "已拦截内网或保留地址"
    } else if is_connect {
        "连接失败"
    } else if is_redirect {
        "重定向被拦截"
    } else {
        "请求失败"
    };
    // 优先展示最深一层 cause；错误链为空时才退回 Display 摘要
    let fallback = display.trim();
    let deepest = chain.last().map(|text| text.as_str()).unwrap_or(fallback);
    format!("{label}: {}", truncate_utf8(deepest.trim(), 140))
}

/// 带代理双路复核的单体校验（L1 升级版）。
///
/// 与旧实现的差异：
/// - 本地 / 内网 URL 先做受控 TCP 探活，返回 `local_ok` / `local_offline`，**绝不判 dead**；
/// - 直连失败后若提供 `proxy_client`，经代理复核成功即归为 `proxy_required`；
/// - 无代理但命中「国内直连受阻」特征时同样归为 `proxy_required`（疑似）。
pub async fn validate_one_full(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    url: &str,
    proxy_enabled: bool,
) -> Value {
    let invalid = || {
        json!({ "status": "dead", "code": 0, "message": "invalid URL", "finalUrl": url, "ms": 0 })
    };
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return invalid();
    }
    // 本地 / 内网服务：只做受控端口探活，绝不因为「拒绝出站」把用户 NAS 判成失效
    if crate::diagnose::is_local_service_url(url) {
        return crate::diagnose::probe_local_service(url).await;
    }
    if let Err(err) = validate_outbound_url(url, false) {
        return json!({ "status": "dead", "code": 0, "message": err, "finalUrl": url, "ms": 0 });
    }
    let Some(host) = host_of(url) else {
        return invalid();
    };
    if host.is_empty() {
        return invalid();
    }

    let started = std::time::Instant::now();
    // 直连模式先做 DNS 预检（域名不存在时不必等满 15 秒）；
    // 代理模式跳过，避免被墙域名在本地解析失败被误判 dead。
    let mut dns_ip = String::new();
    if !proxy_enabled {
        let lookup = run_blocking({
            let host = host.clone();
            move || {
                use std::net::ToSocketAddrs;
                (host.as_str(), 0u16)
                    .to_socket_addrs()
                    .map(|it| it.map(|addr| addr.ip()).collect::<Vec<_>>())
                    .unwrap_or_default()
            }
        })
        .await
        .unwrap_or_default();
        if lookup.is_empty() {
            // DNS 解析失败同样是「直连受阻」的典型信号（污染 / 被墙域名），
            // 交给统一的失败归因：能经代理验证 → proxy_confirmed，命中海外清单 → proxy_suspected。
            return unreachable_payload(
                client,
                proxy_client,
                url,
                proxy_enabled,
                "DNS: 域名无法解析",
                started,
            )
            .await;
        }
        if let Some(ip) = lookup
            .iter()
            .copied()
            .find(|ip| !is_blocked_ip(*ip) && !is_tun_fake_ip(*ip))
        {
            dns_ip = ip.to_string();
        }
        // 只有「所有解析结果都不被允许」才算直连受阻。
        // Clash / Mihomo TUN 会把公网域名解析成 Fake-IP（198.18.0.0/15）：
        // 它既不是内网也不是投毒，必须放行继续走 HTTP 请求，
        // 但 `dns_ip` 仍保持为空，不把它写进 remoteIp。
        let any_allowed = lookup
            .iter()
            .any(|ip| !is_blocked_ip(*ip) || is_tun_fake_ip(*ip));
        if !any_allowed {
            return unreachable_payload(
                client,
                proxy_client,
                url,
                proxy_enabled,
                "DNS: 解析到保留或投毒地址",
                started,
            )
            .await;
        }
    }
    // 瞬态抖动自动重试：超时 / 连接重置 / 429 / 502 / 503 / 504 退避 600ms 重试一次，
    // 避免一次网络抖动直接把书签判成失效（Prompt L1 3.1.3）。
    let mut last_error = String::new();
    let mut response = None;
    for attempt in 0..2u32 {
        match send_probe_request(client, url).await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if matches!(status, 429 | 502 | 503 | 504) && attempt == 0 {
                    last_error = format!("HTTP {status}");
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    continue;
                }
                response = Some(resp);
                break;
            }
            Err(message) => {
                last_error = message;
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                }
            }
        }
    }
    let Some(response) = response else {
        return unreachable_payload(client, proxy_client, url, proxy_enabled, &last_error, started)
            .await;
    };

    let code = response.status().as_u16() as i64;
    let final_url = response.url().to_string();
    // 响应头 / 远端 IP 必须在读取 body（消费 response）之前采集
    let fingerprint = header_fingerprint(response.headers());
    let server_header = fingerprint
        .get("display")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let remote_ip = response
        .remote_addr()
        .map(|addr| addr.ip())
        .filter(|ip| !is_blocked_ip(*ip))
        .map(|ip| ip.to_string())
        .or_else(|| {
            if is_public_ip_str(&dns_ip) {
                Some(dns_ip.clone())
            } else {
                None
            }
        })
        .unwrap_or_default();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    // HTML / XHTML / 无 Content-Type：读取 256KB 前缀做标题与站点画像
    let mut remote_title = String::new();
    let mut html_text = String::new();
    let is_html = content_type.is_empty()
        || content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml");
    if is_html {
        if let Ok(bytes) = read_body_prefix(response, 256 * 1024).await {
            html_text = decode_html(&bytes, &content_type);
            remote_title = extract_title(&html_text)
                .map(|title| decode_entities(title.trim()))
                .unwrap_or_default();
        }
    }
    let site_profile = site_profile_with_headers(&html_text, &final_url, &fingerprint, &remote_title);

    let (status, redirected, domain_changed, message) =
        classify_validation(url, &final_url, code as u16);
    json!({
        "status": status,
        "code": code,
        "message": message,
        "statusMessage": message,
        "finalUrl": final_url,
        "redirected": redirected,
        "domainChanged": domain_changed,
        "serverHeader": server_header,
        "remoteIp": remote_ip,
        "dnsIp": dns_ip,
        "remoteTitle": remote_title,
        "siteProfile": site_profile,
        "headerFingerprint": fingerprint,
        "ms": started.elapsed().as_millis() as u64
    })
}

/// 单次探测请求（GET）。
async fn send_probe_request(
    client: &reqwest::Client,
    url: &str,
) -> Result<reqwest::Response, String> {
    client
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|err| describe_request_error(&err))
}

/// 直连确实不可达：先做代理双路复核，再按网络阻断特征升级为需代理，
/// 最后才落到 `dead`——绝不把「国内直连受阻」误判成失效链接。
///
/// 供 `inspect::fetch_page_full` 直接调用：抓取失败时不应再跑一遍
/// `validate_one_full`（那会叠加 2 轮重复 DNS + GET，死链级联等待可达 85s）。
pub(crate) async fn unreachable_payload(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    url: &str,
    proxy_enabled: bool,
    message: &str,
    started: std::time::Instant,
) -> Value {
    let ms = started.elapsed().as_millis() as u64;
    if let Some(proxy) = proxy_client.filter(|_| !proxy_enabled) {
        if let Some(verified) = verify_via_proxy(proxy, url).await {
            let mut payload = crate::diagnose::proxy_required_payload(
                url,
                "proxy_confirmed",
                "直连受阻，经代理验证可正常访问",
                true,
            );
            payload["ms"] = json!(ms);
            payload["code"] = json!(verified.0);
            payload["finalUrl"] = json!(verified.1);
            payload["remoteTitle"] = json!(verified.2);
            payload["siteProfile"] = json!(verified.3);
            return payload;
        }
    }
    if !proxy_enabled {
        let online = crate::diagnose::cn_online(client).await;
        if let Some(reason) = crate::diagnose::proxy_suspected_reason(url, message, online) {
            let mut payload =
                crate::diagnose::proxy_required_payload(url, "proxy_suspected", &reason, false);
            payload["ms"] = json!(ms);
            return payload;
        }
    }
    json!({
        "status": "dead",
        "code": 0,
        "message": message,
        "statusMessage": message,
        "finalUrl": url,
        "diagnosis": {
            "kind": "closed",
            "via": "direct",
            "message": "站点持续不可达",
            "detail": message
        },
        "ms": ms
    })
}

/// 通过代理做一次验证请求：成功时返回 `(code, finalUrl, title, siteProfile)`。
async fn verify_via_proxy(
    proxy: &reqwest::Client,
    url: &str,
) -> Option<(i64, String, String, Value)> {
    let response = proxy
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml,*/*;q=0.8")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let code = response.status().as_u16() as i64;
    if code >= 500 || code == 404 || code == 410 {
        return None;
    }
    let final_url = response.url().to_string();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut title = String::new();
    let mut profile = Value::Null;
    if content_type.is_empty()
        || content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml")
    {
        if let Ok(bytes) = read_body_prefix(response, 128 * 1024).await {
            let html = decode_html(&bytes, &content_type);
            title = extract_title(&html)
                .map(|value| decode_entities(value.trim()))
                .unwrap_or_default();
            profile = site_profile(&html, &final_url, "", &title);
        }
    }
    Some((code, final_url, title, profile))
}

/// 抓取并缓存 favicon，返回文件名（失败为 None）。
pub async fn fetch_favicon(
    client: &reqwest::Client,
    dir: &std::path::Path,
    url: &str,
) -> Option<String> {
    fetch_favicon_with_html(client, dir, url, url, None, false).await
}

/// favicon 抓取：`url` 决定缓存键，`base_url` 用于解析 `<link rel=icon>` 相对路径；
/// `force` 允许覆盖坏缓存，且先下载成功再清理旧后缀文件。
pub async fn fetch_favicon_with_html(
    client: &reqwest::Client,
    dir: &std::path::Path,
    url: &str,
    base_url: &str,
    html: Option<&str>,
    force: bool,
) -> Option<String> {
    let parsed = validate_outbound_url(url, false).ok()?;
    let resolve_base = if base_url.trim().is_empty() { url } else { base_url };
    let base_parsed = validate_outbound_url(resolve_base, false)
        .ok()
        .unwrap_or_else(|| parsed.clone());
    let origin = format!(
        "{}://{}{}",
        base_parsed.scheme(),
        base_parsed.host_str()?,
        base_parsed.port().map(|p| format!(":{p}")).unwrap_or_default()
    );
    let _ = std::fs::create_dir_all(dir);
    let hash = hash_of(url);
    const EXTS: [&str; 6] = [".png", ".ico", ".jpg", ".svg", ".webp", ".gif"];
    if !force {
        for ext in EXTS {
            let candidate = dir.join(format!("{hash}{ext}"));
            if candidate.exists() && cached_icon_valid(&candidate) {
                return Some(format!("{hash}{ext}"));
            }
        }
    }

    let mut candidates: Vec<String> = Vec::new();
    if let Some(html) = html {
        candidates.extend(extract_icon_links(html, resolve_base));
    } else if let Ok(resp) = client
        .get(&origin)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(8))
        .send()
        .await
    {
        if resp.status().is_success() {
            // 相对图标路径必须基于「重定向后」的真实地址解析，
            // 否则 http→https / 换域名后会拼出错误 URL。
            let effective_base = resp.url().as_str().to_string();
            if let Ok(bytes) = read_body_prefix(resp, 512 * 1024).await {
                let html = decode_html(&bytes, "text/html");
                candidates.extend(extract_icon_links(&html, &effective_base));
            }
        }
    }
    candidates.push(format!("{origin}/favicon.ico"));
    if let Some(host) = parsed.host_str() {
        candidates.push(format!("https://www.google.com/s2/favicons?sz=64&domain={host}"));
        // 第二兜底：DuckDuckGo 图标服务，Google 被墙/限流时仍可用
        candidates.push(format!("https://icons.duckduckgo.com/ip3/{host}.ico"));
    }

    const MAX_ICON: usize = 512 * 1024;
    for candidate in candidates {
        if validate_outbound_url(&candidate, false).is_err() {
            continue;
        }
        let Ok(resp) = client
            .get(&candidate)
            .header("User-Agent", UA)
            .timeout(Duration::from_secs(8))
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let Ok(bytes) = read_body_limited(resp, MAX_ICON).await else {
            continue;
        };
        if bytes.len() < 100 {
            continue;
        }
        // 只接受真实图片魔数：防盗链返回的 200 HTML 绝不写进图标缓存
        let Some(kind) = icon_kind(&bytes) else {
            continue;
        };
        if kind == "svg" && !svg_bytes_are_safe(&bytes) {
            continue;
        }
        if content_type.contains("text/html") {
            continue;
        }
        let ext = if candidate.contains("google.com/s2") {
            ".png"
        } else {
            match kind {
                "svg" => ".svg",
                "ico" => ".ico",
                "jpg" => ".jpg",
                "webp" => ".webp",
                "gif" => ".gif",
                _ => ".png",
            }
        };
        let file = format!("{hash}{ext}");
        if std::fs::write(dir.join(&file), &bytes).is_ok() {
            // 下载并验证成功后再清理旧后缀，避免网络瞬断误删原有可用图标
            for old_ext in EXTS {
                if old_ext != ext {
                    let _ = std::fs::remove_file(dir.join(format!("{hash}{old_ext}")));
                }
            }
            return Some(file);
        }
    }
    None
}

/// 图标真实类型（拒绝 HTML / 空壳文件）。
fn icon_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Some("ico");
    }
    if looks_like_svg(bytes) {
        return Some("svg");
    }
    None
}

fn cached_icon_valid(path: &std::path::Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.len() < 16 {
        return false;
    }
    match icon_kind(&bytes) {
        Some("svg") => svg_bytes_are_safe(&bytes),
        Some(_) => true,
        None => false,
    }
}

fn is_ip(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

async fn resolve_host(host: &str) -> Option<String> {
    let host = host.to_string();
    run_blocking(move || {
        use std::net::ToSocketAddrs;
        (host.as_str(), 0u16)
            .to_socket_addrs()
            .ok()
            .and_then(|it| it.map(|addr| addr.ip()).find(|ip| !is_blocked_ip(*ip)))
            .map(|ip| ip.to_string())
    })
    .await
    .ok()
    .flatten()
}

/// 常见 ISO-3166 / 英文国家名 → 中文规范名（覆盖高频地区）。
const COUNTRY_ZH: &[(&str, &str)] = &[
    ("CN", "中国"),
    ("HK", "中国香港"),
    ("MO", "中国澳门"),
    ("TW", "中国台湾"),
    ("US", "美国"),
    ("JP", "日本"),
    ("SG", "新加坡"),
    ("KR", "韩国"),
    ("GB", "英国"),
    ("DE", "德国"),
    ("FR", "法国"),
    ("CA", "加拿大"),
    ("AU", "澳大利亚"),
    ("NL", "荷兰"),
    ("IN", "印度"),
    ("RU", "俄罗斯"),
    ("BR", "巴西"),
    ("SE", "瑞典"),
    ("CH", "瑞士"),
    ("IE", "爱尔兰"),
    ("FI", "芬兰"),
    ("IT", "意大利"),
    ("ES", "西班牙"),
    ("NZ", "新西兰"),
];

fn canonical_country(country: &str, code: &str) -> String {
    let code = code.trim().to_ascii_uppercase();
    if let Some((_, zh)) = COUNTRY_ZH.iter().find(|(key, _)| *key == code) {
        return (*zh).to_string();
    }
    let lower = country.trim().to_ascii_lowercase();
    let english = [
        ("china", "中国"),
        ("hong kong", "中国香港"),
        ("macao", "中国澳门"),
        ("macau", "中国澳门"),
        ("taiwan", "中国台湾"),
        ("united states", "美国"),
        ("united states of america", "美国"),
        ("japan", "日本"),
        ("singapore", "新加坡"),
        ("south korea", "韩国"),
        ("korea", "韩国"),
        ("united kingdom", "英国"),
        ("germany", "德国"),
        ("france", "法国"),
        ("canada", "加拿大"),
        ("australia", "澳大利亚"),
        ("netherlands", "荷兰"),
        ("india", "印度"),
        ("russia", "俄罗斯"),
        ("brazil", "巴西"),
        ("sweden", "瑞典"),
        ("switzerland", "瑞士"),
        ("ireland", "爱尔兰"),
        ("finland", "芬兰"),
        ("italy", "意大利"),
        ("spain", "西班牙"),
        ("new zealand", "新西兰"),
    ];
    if let Some((_, zh)) = english.iter().find(|(name, _)| *name == lower) {
        return (*zh).to_string();
    }
    country.trim().to_string()
}

/// GeoIP 字段归一化：国家统一中文、countryCode 大写、省/市去重。
pub fn normalize_geo(mut geo: Value) -> Value {
    let Some(map) = geo.as_object_mut() else {
        return geo;
    };
    let code = map
        .get("countryCode")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    let country = map
        .get("country")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let canonical = canonical_country(country, &code);
    if !code.is_empty() {
        map.insert("countryCode".into(), json!(code));
    }
    if !canonical.is_empty() {
        map.insert("country".into(), json!(canonical));
    }
    let region = map
        .get("region")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let city = map
        .get("city")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !region.is_empty() && !city.is_empty() && (region == city || region.contains(&city) || city.contains(&region))
    {
        map.insert("city".into(), json!(""));
    }
    geo
}

fn finalize_geo(mut geo: Value, host: &str, ip: &str) -> Value {
    geo = normalize_geo(geo);
    if let Some(map) = geo.as_object_mut() {
        map.insert("host".into(), json!(host));
        if map
            .get("ip")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .is_empty()
        {
            map.insert("ip".into(), json!(ip));
        }
    }
    geo
}

/// Geo 查询（可注入 client 与在线开关），供后台作业复用。
/// 主源 ipwho.is（HTTPS），备源 ipinfo.io；非公网 / Fake-IP 不发外部查询。
pub async fn lookup_geo_with(client: &reqwest::Client, allow_online: bool, url: &str) -> Value {
    let Ok(parsed) = url::Url::parse(url) else {
        return json!({ "error": "invalid url" });
    };
    let host = normalized_host(&parsed).unwrap_or_default();
    let ip = if is_ip(&host) {
        host.clone()
    } else {
        match resolve_host(&host).await {
            Some(ip) => ip,
            None => return json!({ "host": host, "error": "dns 解析失败", "source": "none" }),
        }
    };
    if !is_public_ip_str(&ip) {
        return json!({
            "host": host,
            "ip": ip,
            "source": "none",
            "error": "仅支持公网 IP 定位（代理 / Fake-IP 地址不查询）"
        });
    }
    if !allow_online {
        return json!({ "host": host, "ip": ip, "source": "none", "error": "未配置离线库" });
    }

    if let Some(geo) = geo_from_ipwhois(client, &ip).await {
        return finalize_geo(geo, &host, &ip);
    }
    if let Some(geo) = geo_from_ipinfo(client, &ip).await {
        return finalize_geo(geo, &host, &ip);
    }
    json!({ "host": host, "ip": ip, "source": "none", "error": "在线查询无结果" })
}

fn parse_ipwhois_body(body: &Value, ip: &str) -> Option<Value> {
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    let connection = body.get("connection");
    let asn = connection
        .and_then(|c| c.get("asn"))
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => format!("AS{number}"),
            _ => String::new(),
        })
        .unwrap_or_default();
    Some(json!({
        "ip": body.get("ip").and_then(|v| v.as_str()).unwrap_or(ip),
        "country": body.get("country").and_then(|v| v.as_str()).unwrap_or(""),
        "countryCode": body.get("country_code").and_then(|v| v.as_str()).unwrap_or(""),
        "region": body.get("region").and_then(|v| v.as_str()).unwrap_or(""),
        "city": body.get("city").and_then(|v| v.as_str()).unwrap_or(""),
        "isp": connection.and_then(|c| c.get("isp")).and_then(|v| v.as_str()).unwrap_or(""),
        "asn": asn,
        "org": connection.and_then(|c| c.get("org")).and_then(|v| v.as_str()).unwrap_or(""),
        "source": "ipwho.is"
    }))
}

fn parse_ipinfo_body(body: &Value, ip: &str) -> Option<Value> {
    if body.get("bogon").and_then(|v| v.as_bool()) == Some(true) {
        return None;
    }
    let org = body.get("org").and_then(|v| v.as_str()).unwrap_or("");
    let (asn, org_name) = match org.split_once(' ') {
        Some((head, rest)) if head.to_ascii_uppercase().starts_with("AS") => {
            (head.to_string(), rest.to_string())
        }
        _ => (String::new(), org.to_string()),
    };
    Some(json!({
        "ip": body.get("ip").and_then(|v| v.as_str()).unwrap_or(ip),
        "country": body.get("country").and_then(|v| v.as_str()).unwrap_or(""),
        "countryCode": body.get("country").and_then(|v| v.as_str()).unwrap_or(""),
        "region": body.get("region").and_then(|v| v.as_str()).unwrap_or(""),
        "city": body.get("city").and_then(|v| v.as_str()).unwrap_or(""),
        "isp": org_name,
        "asn": asn,
        "org": org_name,
        "source": "ipinfo.io"
    }))
}

async fn geo_from_ipwhois(client: &reqwest::Client, ip: &str) -> Option<Value> {
    let endpoint = format!("https://ipwho.is/{ip}?lang=zh-CN");
    validate_outbound_url(&endpoint, false).ok()?;
    let response = client
        .get(&endpoint)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = read_body_limited(response, 256 * 1024).await.ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    parse_ipwhois_body(&body, ip)
}

async fn geo_from_ipinfo(client: &reqwest::Client, ip: &str) -> Option<Value> {
    let endpoint = format!("https://ipinfo.io/{ip}/json");
    validate_outbound_url(&endpoint, false).ok()?;
    let response = client
        .get(&endpoint)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = read_body_limited(response, 256 * 1024).await.ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    parse_ipinfo_body(&body, ip)
}

// ---------------------------------------------------------------------------
// WHOIS / RDAP
// ---------------------------------------------------------------------------

const WHOIS_SERVERS: &[(&str, &str)] = &[
    ("com.cn", "whois.cnnic.cn"),
    ("net.cn", "whois.cnnic.cn"),
    ("org.cn", "whois.cnnic.cn"),
    ("gov.cn", "whois.cnnic.cn"),
    ("edu.cn", "whois.cnnic.cn"),
    ("com", "whois.verisign-grs.com"),
    ("net", "whois.verisign-grs.com"),
    ("org", "whois.pir.org"),
    ("info", "whois.afilias.net"),
    ("biz", "whois.biz"),
    ("cn", "whois.cnnic.cn"),
    ("jp", "whois.jprs.jp"),
    ("uk", "whois.nic.uk"),
    ("de", "whois.denic.de"),
    ("fr", "whois.afnic.fr"),
    ("au", "whois.auda.org.au"),
    ("io", "whois.nic.io"),
    ("me", "whois.nic.me"),
    ("dev", "whois.nic.google"),
    ("app", "whois.nic.google"),
    ("google", "whois.nic.google"),
    ("xyz", "whois.nic.xyz"),
    ("top", "whois.nic.top"),
    ("site", "whois.nic.site"),
    ("online", "whois.nic.online"),
    ("tech", "whois.nic.tech"),
    ("store", "whois.nic.store"),
    ("club", "whois.nic.club"),
    ("vip", "whois.nic.vip"),
    ("cc", "ccwhois.verisign-grs.com"),
    ("tv", "whois.nic.tv"),
    ("ai", "whois.nic.ai"),
    ("co", "whois.nic.co"),
    ("cloud", "whois.nic.cloud"),
];

fn whois_server(domain: &str) -> &'static str {
    let lower = domain.trim_end_matches('.').to_ascii_lowercase();
    for (suffix, server) in WHOIS_SERVERS {
        if lower == *suffix || lower.ends_with(&format!(".{suffix}")) {
            return server;
        }
    }
    "whois.iana.org"
}

fn whois_tcp(domain: &str, server: &str, timeout: Duration) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    let host = server.trim().trim_end_matches('.');
    if host.is_empty() || is_local_hostname(host) {
        return Err(format!("WHOIS 服务器不可信: {server}"));
    }
    let addrs: Vec<SocketAddr> = (host, 43u16)
        .to_socket_addrs()
        .map_err(|e| format!("无法解析 WHOIS 服务器 {server}: {e}"))?
        .collect();
    // 连接前逐个 IP 做 SSRF 校验：referral 可能把查询引向内网地址
    let addr = addrs
        .into_iter()
        .find(|addr| !is_blocked_ip(addr.ip()))
        .ok_or_else(|| format!("WHOIS 服务器 {server} 解析到内网/本机地址，已阻止"))?;
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("连接 {server} 失败: {e}"))?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    stream
        .write_all(format!("{domain}\r\n").as_bytes())
        .map_err(|e| format!("发送 WHOIS 查询失败: {e}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 100_000 {
                    break;
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break
            }
            Err(err) => {
                if buf.is_empty() {
                    return Err(err.to_string());
                }
                break;
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

/// 跟踪 `refer:` / `Registrar WHOIS Server:`，最多 2 跳。
/// 后续跳失败时保留已取得的前一跳数据，不整体丢弃。
fn whois_query(domain: &str, server: &str, timeout: Duration) -> Result<(String, String), String> {
    let mut current = server.to_string();
    let mut combined = String::new();
    for _ in 0..3 {
        let raw = match whois_tcp(domain, &current, timeout) {
            Ok(raw) => raw,
            Err(err) => {
                if combined.trim().is_empty() {
                    return Err(err);
                }
                break;
            }
        };
        if raw.trim().is_empty() {
            break;
        }
        combined.push_str(&raw);
        combined.push('\n');
        match parse_referral(&raw) {
            Some(next) if next != current => current = next,
            _ => break,
        }
    }
    Ok((combined, current))
}

fn parse_referral(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();
        let Some(rest) = lower
            .strip_prefix("refer:")
            .or_else(|| lower.strip_prefix("registrar whois server:"))
            .or_else(|| lower.strip_prefix("whois server:"))
        else {
            continue;
        };
        let candidate = rest.trim().trim_end_matches('.').to_string();
        if candidate.contains('.')
            && candidate
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
        {
            return Some(candidate);
        }
    }
    None
}

fn parse_whois(raw: &str) -> Value {
    let pattern = |prefixes: &[&str]| -> String {
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('%') || line.starts_with('#') || line.starts_with('>') {
                continue;
            }
            let lower = line.to_lowercase();
            for prefix in prefixes {
                if lower.starts_with(&prefix.to_lowercase()) {
                    if let Some((_, value)) = line.split_once(':') {
                        let value = value.trim();
                        if !value.is_empty() {
                            return value.to_string();
                        }
                    }
                }
            }
        }
        String::new()
    };
    let mut name_servers: Vec<String> = Vec::new();
    let mut statuses: Vec<String> = Vec::new();
    for line in raw.lines() {
        let lower = line.to_lowercase();
        if lower.starts_with("name server:") || lower.starts_with("nameserver:") {
            if let Some((_, value)) = line.split_once(':') {
                let value = value.trim().to_lowercase();
                if !value.is_empty() && !name_servers.contains(&value) {
                    name_servers.push(value);
                }
            }
        }
        if lower.starts_with("domain status:") || lower.starts_with("status:") {
            if let Some((_, value)) = line.split_once(':') {
                let value = value
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !value.is_empty() && !statuses.contains(&value) {
                    statuses.push(value);
                }
            }
        }
    }
    let expiration = pattern(&[
        "registry expiry date:",
        "registrar registration expiration date:",
        "expiry date:",
        "expiration time:",
        "expires:",
    ]);
    let registrar = pattern(&["registrar:"]);
    // 标准「未注册 / 无记录」文本：必须打标 notFound，否则过期与未注册域名
    // 会因为 expirationDate 为空而无法升级为 domain_expired。
    //
    // 但注册局 + 注册商响应是拼接的：注册商那半边常回 `no match`，若只按关键字
    // 判断，会把已解析出有效期 / 注册商 / NS 的有效域名误标成未注册。
    // 只有三项元数据全都没解析出来时，关键字才具判定力。
    let has_real_record = !expiration.trim().is_empty()
        || !registrar.trim().is_empty()
        || !name_servers.is_empty();
    let lower_raw = raw.to_ascii_lowercase();
    let looks_absent = [
        "no match for",
        "not found",
        "no data found",
        "no entries found",
        "no matching record",
        "domain not found",
        "status: free",
        "is available for registration",
    ]
    .iter()
    .any(|needle| lower_raw.contains(needle));
    let not_found = looks_absent && !has_real_record;
    if not_found {
        return json!({
            "domain": pattern(&["domain name:", "domain:"]),
            "notFound": true,
            "status": statuses,
            "nameServers": name_servers,
            "daysRemaining": 0,
            "raw": raw.chars().take(3000).collect::<String>()
        });
    }
    json!({
        "domain": pattern(&["domain name:", "domain:"]),
        "registrar": registrar,
        "registrant": pattern(&["registrant name:", "registrant:"]),
        "creationDate": pattern(&["creation date:", "created:", "creation time:", "registration time:"]),
        "expirationDate": expiration,
        "updatedDate": pattern(&["updated date:", "last modified:", "updated:"]),
        "status": statuses,
        "dnssec": pattern(&["dnssec:"]),
        "nameServers": name_servers,
        "daysRemaining": days_until(&expiration),
        "raw": raw.chars().take(3000).collect::<String>()
    })
}

fn days_until(date: &str) -> Option<i64> {
    let head = date.trim().get(0..10)?;
    let normalized = head.replace(['.', '/'], "-");
    let mut parts = normalized.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let expiry = days_from_civil(year, month, day);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64
        / 86_400;
    Some(expiry - now)
}

/// Howard Hinnant 的 civil date → days since epoch。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month_index = (month + 9) % 12;
    let doy = (153 * month_index + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn vcard_fn(entity: &Value) -> Option<&str> {
    let properties = entity.get("vcardArray")?.as_array()?.get(1)?.as_array()?;
    for property in properties {
        let fields = property.as_array()?;
        if fields.first()?.as_str()? == "fn" {
            if let Some(value) = fields.get(3).and_then(|value| value.as_str()) {
                return Some(value);
            }
        }
    }
    None
}

fn rdap_event(body: &Value, action: &str) -> String {
    if let Some(events) = body.get("events").and_then(|value| value.as_array()) {
        for event in events {
            if event.get("eventAction").and_then(|value| value.as_str()) == Some(action) {
                return event
                    .get("eventDate")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
    }
    String::new()
}

fn parse_rdap(body: &Value, domain: &str) -> Value {
    let mut registrar = String::new();
    let mut registrant = String::new();
    if let Some(entities) = body.get("entities").and_then(|value| value.as_array()) {
        for entity in entities {
            let roles: Vec<&str> = entity
                .get("roles")
                .and_then(|value| value.as_array())
                .map(|items| items.iter().filter_map(|item| item.as_str()).collect())
                .unwrap_or_default();
            if roles.contains(&"registrar") && registrar.is_empty() {
                registrar = vcard_fn(entity).unwrap_or("").to_string();
            }
            if roles.contains(&"registrant") && registrant.is_empty() {
                registrant = vcard_fn(entity).unwrap_or("").to_string();
            }
        }
    }
    let mut name_servers: Vec<String> = Vec::new();
    if let Some(items) = body.get("nameservers").and_then(|value| value.as_array()) {
        for item in items {
            if let Some(name) = item.get("ldhName").and_then(|value| value.as_str()) {
                let name = name.to_ascii_lowercase();
                if !name.is_empty() && !name_servers.contains(&name) {
                    name_servers.push(name);
                }
            }
        }
    }
    let statuses: Vec<String> = body
        .get("status")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let expiration = rdap_event(body, "expiration");
    json!({
        "domain": body.get("ldhName").and_then(|value| value.as_str()).unwrap_or(domain),
        "registrar": registrar,
        "registrant": registrant,
        "creationDate": rdap_event(body, "registration"),
        "expirationDate": expiration,
        "updatedDate": rdap_event(body, "last changed"),
        "status": statuses,
        "nameServers": name_servers,
        "daysRemaining": days_until(&expiration),
        "source": "rdap"
    })
}

async fn rdap_lookup(client: &reqwest::Client, domain: &str) -> Option<Value> {
    let endpoint = format!("https://rdap.org/domain/{domain}");
    validate_outbound_url(&endpoint, false).ok()?;
    let response = client
        .get(&endpoint)
        .header("User-Agent", UA)
        .header("Accept", "application/rdap+json, application/json")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    if response.status().as_u16() == 404 {
        // RDAP 明确 404：域名未注册（不是查询失败），这条证据必须保留给诊断引擎
        return Some(json!({
            "domain": domain,
            "notFound": true,
            "source": "rdap",
            "daysRemaining": 0
        }));
    }
    if !response.status().is_success() {
        return None;
    }
    let bytes = read_body_limited(response, 1024 * 1024).await.ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    Some(parse_rdap(&body, domain))
}

fn merge_whois(base: &mut Value, extra: &Value) {
    let (Some(base_map), Some(extra_map)) = (base.as_object_mut(), extra.as_object()) else {
        return;
    };
    // `notFound` 是布尔证据（RDAP 404 / WHOIS 未注册文本）：
    // 一旦为 true 必须无条件透传，否则 `domain_expired` 判定会丢失最关键的一环。
    if extra_map.get("notFound").and_then(|value| value.as_bool()) == Some(true) {
        base_map.insert("notFound".into(), json!(true));
        base_map.insert("daysRemaining".into(), json!(0));
    }
    for key in [
        "domain",
        "registrar",
        "registrant",
        "creationDate",
        "expirationDate",
        "updatedDate",
        "daysRemaining",
    ] {
        let empty = base_map
            .get(key)
            .map(|value| {
                value.is_null()
                    || value
                        .as_str()
                        .map(|text| text.trim().is_empty())
                        .unwrap_or(false)
            })
            .unwrap_or(true);
        if empty {
            if let Some(value) = extra_map.get(key) {
                base_map.insert(key.to_string(), value.clone());
            }
        }
    }
    for key in ["nameServers", "status"] {
        let mut merged: Vec<String> = base_map
            .get(key)
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|text| text.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(items) = extra_map.get(key).and_then(|value| value.as_array()) {
            for item in items {
                if let Some(text) = item.as_str() {
                    if !merged.iter().any(|existing| existing == text) {
                        merged.push(text.to_string());
                    }
                }
            }
        }
        if !merged.is_empty() {
            base_map.insert(key.to_string(), json!(merged));
        }
    }
}

/// WHOIS / RDAP 查询：TCP 43（含 referral）→ HTTPS RDAP 兜底。
/// 结果字段：domain/registrar/creationDate/expirationDate/status/nameServers/daysRemaining。
pub async fn lookup_whois_with(
    client: &reqwest::Client,
    allow_online: bool,
    url: &str,
) -> Value {
    let Ok(parsed) = url::Url::parse(url) else {
        return json!({ "error": "无效 URL", "url": url });
    };
    let host = normalized_host(&parsed).unwrap_or_default();
    let domain = registrable_domain(&host);
    if domain.is_empty() {
        return json!({ "error": "无效 URL", "url": url });
    }

    let server = whois_server(&domain).to_string();
    let lookup_domain = domain.clone();
    let lookup_server = server.clone();
    let tcp = run_blocking(move || {
        whois_query(&lookup_domain, &lookup_server, Duration::from_secs(8))
    })
    .await;

    let mut value: Option<Value> = None;
    let mut used_server = server;
    let mut raw_text = String::new();
    if let Ok(Ok((text, last_server))) = tcp {
        if text.len() > 10 {
            value = Some(parse_whois(&text));
            raw_text = text;
            used_server = last_server;
        }
    }

    // 已明确「未注册」时不需要再查 RDAP（结论已经是最强的证据）
    let already_not_found = value
        .as_ref()
        .and_then(|item| item.get("notFound"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let needs_rdap = !already_not_found
        && value
            .as_ref()
            .map(|item| {
                item.get("registrar")
                    .and_then(|value| value.as_str())
                    .map(|text| text.trim().is_empty())
                    .unwrap_or(true)
                    || item
                        .get("expirationDate")
                        .and_then(|value| value.as_str())
                        .map(|text| text.trim().is_empty())
                        .unwrap_or(true)
            })
            .unwrap_or(true);
    if allow_online && needs_rdap {
        if let Some(rdap) = rdap_lookup(client, &domain).await {
            let rdap_text = rdap.to_string();
            match value.as_mut() {
                Some(base) => merge_whois(base, &rdap),
                None => value = Some(rdap),
            }
            used_server = "rdap.org".to_string();
            if !raw_text.is_empty() {
                raw_text.push_str("\n\n[RDAP]\n");
            } else {
                raw_text.push_str("[RDAP]\n");
            }
            raw_text.push_str(&rdap_text);
        }
    }

    let Some(mut value) = value else {
        return json!({ "domain": domain, "error": "WHOIS 查询失败", "source": "none" });
    };
    if let Some(map) = value.as_object_mut() {
        if map
            .get("domain")
            .and_then(|item| item.as_str())
            .map(|text| text.trim().is_empty())
            .unwrap_or(true)
        {
            map.insert("domain".into(), json!(domain));
        }
        map.insert(
            "source".into(),
            json!(if used_server == "rdap.org" { "rdap" } else { "tcp-whois" }),
        );
        map.insert("server".into(), json!(used_server));
        if !raw_text.is_empty() {
            map.insert(
                "raw".into(),
                json!(raw_text.chars().take(3000).collect::<String>()),
            );
        }
    }
    value
}

/// favicon 缓存读取（供 service 层复用）。
pub fn read_cached_icon(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let ext_is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("svg"))
        .unwrap_or(false);
    let is_svg = ext_is_svg || looks_like_svg(&bytes);
    if is_svg && !svg_bytes_are_safe(&bytes) {
        return None;
    }
    let mime = if is_svg { "image/svg+xml" } else { mime_of(path) };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_utf8_never_splits_multibyte_chars() {
        let text = "中文".repeat(100_000);
        let cut = truncate_utf8(&text, 200_000);
        assert!(cut.len() <= 200_000);
        assert!(cut.is_char_boundary(cut.len()));
        assert!(text.starts_with(cut));
        // 边界外继续包含剩余内容（证明没有丢字符）
        assert_eq!(cut.chars().count(), 200_000 / 3);
    }

    #[test]
    fn html_parsing_survives_unicode_case_folding() {
        // İ / K 的 Unicode 小写化会改变字节长度，ASCII 小写化不会
        let html = format!(
            "<html><head><title>İK标题</title>\
             <meta property=\"og:title\" content=\"İK\">\
             <link rel=\"icon\" href=\"/i.ico\"></head></html>{}",
            "<meta ".repeat(10)
        );
        assert_eq!(extract_title(&html).as_deref(), Some("İK标题"));
        assert_eq!(extract_meta(&html, &["og:title"]).as_deref(), Some("İK"));
        let icons = extract_icon_links(&html, "https://example.com/");
        assert_eq!(icons, vec!["https://example.com/i.ico"]);
    }

    #[test]
    fn attr_handles_quotes_and_missing_values() {
        assert_eq!(attr("<a HREF=\"/x\">", "href").as_deref(), Some("/x"));
        assert_eq!(attr("<a href='/y'>", "href").as_deref(), Some("/y"));
        assert_eq!(attr("<a href=z>", "href").as_deref(), Some("z"));
        // 无引号值里的 `/` 属于值本身，只有紧跟 `>` 的自闭合斜杠才剥离
        assert_eq!(attr("<a href=/z>", "href").as_deref(), Some("/z"));
        assert_eq!(
            attr("<meta name=description/>", "name").as_deref(),
            Some("description")
        );
        assert_eq!(attr("<a>", "href"), None);
    }

    #[test]
    fn attr_extracts_unquoted_urls_with_slashes() {
        // 安全绕过回归：无引号 action / src / meta refresh 必须完整提取
        assert_eq!(
            attr("<form action=https://evil.xyz/steal>", "action").as_deref(),
            Some("https://evil.xyz/steal")
        );
        assert_eq!(
            attr("<iframe src=https://evil.xyz/x width=0>", "src").as_deref(),
            Some("https://evil.xyz/x")
        );
        assert_eq!(
            attr("<meta http-equiv=refresh content=0;url=/setup.exe>", "content").as_deref(),
            Some("0;url=/setup.exe")
        );
        assert_eq!(
            attr("<link rel=icon href=/favicon.ico>", "href").as_deref(),
            Some("/favicon.ico")
        );
    }

    #[test]
    fn has_attr_detects_boolean_and_valued_attributes() {
        // 布尔属性 `<iframe hidden>` 没有 `=value`，attr() 认不出，必须靠 has_attr
        assert!(has_attr("<iframe src=x hidden>", "hidden"));
        assert!(has_attr("<iframe hidden src=x>", "hidden"));
        assert!(has_attr("<iframe HIDDEN>", "hidden"));
        assert!(has_attr("<iframe hidden=\"hidden\">", "hidden"));
        assert!(!has_attr("<iframe src=x>", "hidden"));
        // 值内部出现同名文本不算属性
        assert!(!has_attr("<iframe src=\"a-hidden-b\">", "hidden"));
        assert!(!has_attr("<iframe>", "hidden"));
    }

    #[test]
    fn attr_ignores_attribute_text_inside_quoted_values() {
        let tag = r#"<meta content="set name=foo" name="description">"#;
        assert_eq!(attr(tag, "name").as_deref(), Some("description"));
        let tag = r#"<meta content='a name=evil' name='description'>"#;
        assert_eq!(attr(tag, "name").as_deref(), Some("description"));
        // 引号内的 `>` 也不能提前结束标签
        let tag = r#"<meta content="a>b" name="description">"#;
        assert_eq!(find_tag_end(tag, 0), Some(tag.len() - 1));
        assert_eq!(attr(tag, "name").as_deref(), Some("description"));
    }

    #[test]
    fn describe_error_chain_uses_deep_sources_not_target_url() {
        // Display 里带 dns.google，但真实 cause 是拒绝连接：不得把 URL 当诊断依据
        let refused = describe_error_chain(
            false,
            true,
            false,
            "error sending request for url (https://dns.google/)",
            &[
                "tcp connect error".to_string(),
                "No connection could be made because the target machine actively refused it. (os error 10061)"
                    .to_string(),
            ],
        );
        assert!(refused.starts_with("连接被拒绝:"), "{refused}");
        assert!(refused.contains("10061"), "{refused}");

        let dns = describe_error_chain(
            false,
            true,
            false,
            "error sending request for url (https://example.com/)",
            &["dns error: failed to lookup address information: No such host".to_string()],
        );
        assert!(dns.starts_with("DNS 域名无法解析:"), "{dns}");

        let tls = describe_error_chain(
            false,
            false,
            false,
            "error sending request",
            &["error:0A000086:SSL routines::certificate verify failed".to_string()],
        );
        assert!(tls.starts_with("TLS 证书校验失败:"), "{tls}");

        // 140 字节 UTF-8 安全截断
        let cut = describe_error_chain(false, false, false, "x", &["中".repeat(200)]);
        let payload = cut.split_once(": ").unwrap().1;
        assert!(payload.len() <= 140, "{payload}");
        assert!(payload.is_char_boundary(payload.len()));
    }

    /// P1-2：TLS 握手期被墙 RST 不能被归成证书校验失败。
    #[test]
    fn tls_reset_is_classified_as_connection_reset() {
        for chain in [
            vec!["tls handshake error".to_string(), "unexpected eof".to_string()],
            vec!["schannel".to_string(), "os error 10054".to_string()],
            vec!["ssl_error_syscall".to_string()],
            vec!["connection reset by peer".to_string()],
            vec!["broken pipe".to_string(), "econnreset".to_string()],
        ] {
            let text = describe_error_chain(false, true, false, "tls error", &chain);
            assert!(text.starts_with("连接被重置:"), "应归为连接被重置: {text}");
        }
        // 真正的证书错误（无重置关键词）仍归为证书失败
        for chain in [
            vec!["error:0A000086:SSL routines::certificate verify failed".to_string()],
            vec!["certificate has expired".to_string()],
            vec!["unknown issuer".to_string()],
            vec!["self signed certificate".to_string()],
            vec!["hostname mismatch".to_string()],
        ] {
            let text = describe_error_chain(false, true, false, "cert", &chain);
            assert!(text.starts_with("TLS 证书校验失败:"), "证书错误归类错误: {text}");
        }
    }

    /// P2：拼接注册局 + 注册商响应时，有效域名不能因注册商回 `no match` 被误标未注册。
    #[test]
    fn whois_not_found_requires_missing_metadata() {
        // 注册局给了有效期 + NS，注册商那半边回 no match：不是未注册
        let combined = "Domain Name: EXAMPLE.COM\n\
             Registry Expiry Date: 2030-01-01T00:00:00Z\n\
             Name Server: NS1.EXAMPLE.COM\n\
             Name Server: NS2.EXAMPLE.COM\n\
             \n\
             No match for \"EXAMPLE.COM\".\n";
        let parsed = parse_whois(combined);
        assert_ne!(parsed["notFound"], json!(true), "有效域名被误标未注册: {parsed}");
        assert_eq!(parsed["expirationDate"], json!("2030-01-01T00:00:00Z"));

        // 只有注册商的 no match，没有任何元数据：确实未注册
        let absent = parse_whois("No match for \"NOTREGISTERED.COM\".\n");
        assert_eq!(absent["notFound"], json!(true));

        // 有 registrar 但无有效期 / NS，同样是有效记录
        let with_registrar = "Domain Name: ok.com\nRegistrar: Example Registrar, Inc.\nNo match for other.\n";
        let parsed = parse_whois(with_registrar);
        assert_ne!(parsed["notFound"], json!(true), "有注册商即视为有效记录");
    }

    #[test]
    fn strict_svg_sniffing_rejects_html_with_inline_svg() {
        assert!(looks_like_svg(
            b"  \xEF\xBB\xBF<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"
        ));
        assert!(looks_like_svg(b"<?xml version=\"1.0\"?><svg></svg>"));
        assert!(!looks_like_svg(b"<html><body><svg></svg></body></html>"));
        assert!(!looks_like_svg(b"<!DOCTYPE html><html><svg></svg></html>"));
        // 只有 XML 声明、没有 <svg 的 S3 报错 / RSS 源不得当成图标
        assert!(!looks_like_svg(
            b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>"
        ));
        assert!(!looks_like_svg(b"<?xml version=\"1.0\"?><rss version=\"2.0\"></rss>"));
    }

    #[test]
    fn host_compare_normalization_matches_safe_resolver() {
        // 尾随点 / IPv6 方括号 / 大小写都必须归一，才能堵住重定向 SSRF 绕过
        assert_eq!(normalize_host_for_compare("Proxy.Local."), "proxy.local");
        assert_eq!(normalize_host_for_compare("[::1]"), "::1");
        assert_eq!(normalize_host_for_compare("  [::1]  "), "::1");
        assert_eq!(normalize_host_for_compare("evil.example"), "evil.example");
    }

    #[test]
    fn mime_of_name_maps_ico_and_known_images() {
        assert_eq!(mime_of_name("a.ICO"), "image/x-icon");
        assert_eq!(mime_of_name("a.png"), "image/png");
        assert_eq!(mime_of_name("a.webp"), "image/webp");
        assert_eq!(mime_of_name("a.svg"), "image/svg+xml");
        assert_eq!(mime_of_name("a.jpg"), "image/jpeg");
    }

    #[test]
    fn public_ip_str_rejects_hostnames_and_private_ranges() {
        assert!(!is_public_ip_str("localhost"));
        assert!(!is_public_ip_str("127.0.0.1"));
        assert!(!is_public_ip_str("192.168.1.1"));
        assert!(is_public_ip_str("8.8.8.8"));
        assert!(is_public_ip_str("2001:4860:4860::8888"));
    }

    #[test]
    fn tun_fake_ip_range_is_recognized_but_stays_blocked_as_literal() {
        // Clash / Mihomo / Sing-box TUN 的 Fake-IP 网段
        assert!(is_tun_fake_ip("198.18.0.1".parse().unwrap()));
        assert!(is_tun_fake_ip("198.19.255.254".parse().unwrap()));
        assert!(!is_tun_fake_ip("198.20.0.1".parse().unwrap()));
        assert!(!is_tun_fake_ip("8.8.8.8".parse().unwrap()));
        // Fake-IP 仍属于「非公网」：展示过滤与字面量 IP 拦截必须继续排除
        assert!(!is_public_ip_str("198.18.0.9"));
        assert!(is_blocked_ip("198.18.0.9".parse().unwrap()));
        assert!(is_blocked_ip("198.19.1.1".parse().unwrap()));
        // 字面量 Fake-IP URL 仍被拦截（只有 DNS 解析结果才在 SafeResolver 里放行）
        assert!(validate_outbound_url("http://198.18.0.1/", false).is_err());
    }

    #[test]
    fn tun_fake_ip_resolution_is_allowed_through_to_http_request() {
        // P0-2 回归：TUN 模式下 DNS 只解析到 Fake-IP 时，`validate_one_full`
        // 绝不能在 DNS 预检阶段就提前返回 proxy_required（那样 100% 书签会被误判）。
        // 这里直接验证判定表达式：纯 Fake-IP 结果 => any_allowed 必须为 true。
        let lookup: Vec<IpAddr> = vec![
            "198.18.0.1".parse().unwrap(),
            "198.19.255.254".parse().unwrap(),
        ];
        let any_allowed = lookup
            .iter()
            .any(|ip| !is_blocked_ip(*ip) || is_tun_fake_ip(*ip));
        assert!(any_allowed, "纯 Fake-IP 解析结果必须放行到 HTTP 请求阶段");

        // 纯保留段（非 Fake-IP）仍然必须被拦下
        let poisoned: Vec<IpAddr> = vec![
            "127.0.0.1".parse().unwrap(),
            "10.0.0.5".parse().unwrap(),
        ];
        let any_allowed = poisoned
            .iter()
            .any(|ip| !is_blocked_ip(*ip) || is_tun_fake_ip(*ip));
        assert!(!any_allowed, "纯保留段解析结果必须被拦截");

        // 混合场景：只要有一个合法公网地址就放行
        let mixed: Vec<IpAddr> = vec![
            "198.18.0.1".parse().unwrap(),
            "93.184.216.34".parse().unwrap(),
        ];
        assert!(mixed
            .iter()
            .any(|ip| !is_blocked_ip(*ip) || is_tun_fake_ip(*ip)));
    }

    #[test]
    fn whois_not_found_is_preserved_through_merge() {
        // P1-5：RDAP 的 `notFound: true` 必须透传，否则过期 / 未注册域名
        // 无法升级为 domain_expired（顶层结论会停在「确认关闭」）。
        let mut base = json!({ "domain": "expired.example", "registrar": "" });
        merge_whois(
            &mut base,
            &json!({ "domain": "expired.example", "notFound": true, "daysRemaining": 0 }),
        );
        assert_eq!(base["notFound"], json!(true), "{base}");
        assert_eq!(base["daysRemaining"], json!(0));

        // 顶层没有 notFound 时不得凭空造出
        let mut healthy = json!({ "domain": "ok.example" });
        merge_whois(&mut healthy, &json!({ "domain": "ok.example", "registrar": "X" }));
        assert!(healthy.get("notFound").is_none());
    }

    #[test]
    fn parse_whois_marks_unregistered_texts_as_not_found() {
        for raw in [
            "No match for \"NOT-REGISTERED.EXAMPLE\"\n>>> Last update of whois database",
            "Domain not found.\n% This query returned 0 objects.",
            "NOT FOUND\nNo entries found for the selected source(s).",
            "No Data Found\nThis domain is available for registration",
        ] {
            let parsed = parse_whois(raw);
            assert_eq!(parsed["notFound"], json!(true), "{raw} 应识别为未注册");
            assert_eq!(parsed["daysRemaining"], json!(0));
        }
        // 正常注册记录不得被误标
        let parsed = parse_whois(
            "Domain Name: EXAMPLE.COM\nRegistrar: Demo\nRegistry Expiry Date: 2030-01-01T00:00:00Z",
        );
        assert!(parsed.get("notFound").is_none(), "{parsed}");
        assert_eq!(parsed["registrar"], json!("Demo"));
    }

    #[test]
    fn host_of_strips_ipv6_brackets_for_dns_precheck() {
        // IPv6 字面量 URL 的 host_str 带方括号，直接拿去解析一定失败
        assert_eq!(host_of("http://[::1]/path"), Some("::1".to_string()));
        assert_eq!(host_of("https://[2001:db8::1]:8443/x"), Some("2001:db8::1".to_string()));
        assert_eq!(host_of("https://Example.COM./a"), Some("example.com".to_string()));
    }

    #[test]
    fn large_multibyte_html_is_truncated_safely() {
        // 先放 head 内容，再拼 700KB+ 中文正文：截断点必须落在字符边界
        let mut html = String::from(
            "<html><head><title>İK 大页面</title><link rel=\"icon\" href=\"/i.ico\"></head><body>",
        );
        html.push_str(&"中文内容".repeat(120_000));
        html.push_str("</body></html>");
        assert!(html.len() > 200_000);
        assert_eq!(
            extract_icon_links(&html, "https://example.com/"),
            vec!["https://example.com/i.ico"]
        );
        assert!(extract_title(&html).is_some());
        assert_eq!(extract_meta(&html, &["og:title"]), None);
    }

    #[test]
    fn ipv6_and_reserved_ranges_are_blocked() {
        for url in [
            "http://[::1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[fec0::1]/",
            "http://[::]/",
            "http://localhost./",
            "http://foo.localhost/",
            "http://224.0.0.1/",
            "http://240.0.0.1/",
            "http://198.18.0.1/",
            "http://192.0.2.1/",
        ] {
            assert!(is_blocked_outbound_url(url), "{url} 应被拦截");
            assert!(validate_outbound_url(url, false).is_err(), "{url} 应校验失败");
        }
        assert!(!is_blocked_outbound_url("https://example.com/"));
        assert!(validate_outbound_url("https://example.com/", false).is_ok());
    }

    #[test]
    fn svg_sanitizer_blocks_obfuscated_payloads_but_allows_normal_attrs() {
        for payload in [
            r#"<svg><x:script>alert(1)</x:script></svg>"#,
            r#"<svg onload = "alert(1)"></svg>"#,
            r#"<svg><a href="&#106;avascript:alert(1)"></a></svg>"#,
            r#"<svg><a href="&#x6a;avascript:alert(1)"></a></svg>"#,
            r#"<svg><use href="data:text/html;base64,PHNjcmlwdD4="/></svg>"#,
            r#"<svg><foreignObject><iframe src="https://evil.com"/></foreignObject></svg>"#,
            r#"<svg><animate attributeName="href" to="javascript:alert(1)"/></svg>"#,
        ] {
            assert!(!svg_bytes_are_safe(payload.as_bytes()), "payload 应被拒绝: {payload}");
        }
        // UTF-16 BOM 伪装
        assert!(!svg_bytes_are_safe(&[0xFF, 0xFE, 0x3C, 0x00, 0x73, 0x00]));
        // 正常属性不得误杀
        assert!(svg_bytes_are_safe(
            br#"<svg><rect font="serif" orientation="horizontal" content="ok"/></svg>"#
        ));
        assert!(svg_bytes_are_safe(br#"<svg><rect fill="red"/></svg>"#));
    }

    #[test]
    fn registrable_domain_strips_common_public_suffixes() {
        assert_eq!(registrable_domain("docs.github.com"), "github.com");
        assert_eq!(registrable_domain("a.b.co.uk"), "b.co.uk");
        assert_eq!(registrable_domain("www.example.com.cn"), "example.com.cn");
        assert_eq!(registrable_domain("example.com"), "example.com");
        assert_eq!(registrable_domain("localhost"), "localhost");
        assert_eq!(registrable_domain("127.0.0.1"), "127.0.0.1");
    }

    #[test]
    fn http_error_overrides_redirect_status_but_keeps_flags() {
        let (status, redirected, changed, message) =
            classify_validation("https://old.example.com/page", "https://new.example.net/", 404);
        assert_eq!(status, "warn");
        assert!(redirected, "跳转标记仍需保留供 UI 提示");
        assert!(changed);
        assert!(message.contains("404"), "message={message}");
    }

    #[test]
    fn read_body_prefix_keeps_title_from_oversized_html() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定测试端口失败");
        let addr = listener.local_addr().expect("读取测试端口失败");
        let body = format!(
            "<html><head><title>大页面标题</title></head><body>{}</body></html>",
            "x".repeat(200 * 1024)
        );
        let total = body.len();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {total}\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        tauri::async_runtime::block_on(async {
            let response = reqwest::Client::new()
                .get(format!("http://{addr}/"))
                .send()
                .await
                .expect("请求本地测试服务失败");
            // Content-Length 超过上限也必须成功返回前缀，而不是丢弃整页
            let bytes = read_body_prefix(response, 64 * 1024)
                .await
                .expect("读取前缀失败");
            assert!(bytes.len() <= 64 * 1024);
            let html = String::from_utf8_lossy(&bytes);
            assert_eq!(extract_title(&html).as_deref(), Some("大页面标题"));
        });
        let _ = server.join();
    }

    #[test]
    fn redirect_detection_marks_cross_domain_and_path_moves() {        let (status, redirected, changed, message) = classify_validation(
            "https://old.example.com/page",
            "https://new.example.net/landing",
            301,
        );
        assert_eq!(status, "redirect");
        assert!(redirected);
        assert!(changed);
        assert!(message.contains("new.example.net"));

        let (status, redirected, changed, _) =
            classify_validation("https://example.com/old", "https://example.com/new", 302);
        assert_eq!(status, "redirect");
        assert!(redirected);
        assert!(!changed, "同域名路径迁移不应标记 domainChanged");

        // 仅尾斜杠 / 大小写差异不算跳转
        let (status, redirected, _, _) = classify_validation(
            "https://Example.com/path/",
            "https://example.com/path",
            200,
        );
        assert_eq!(status, "ok");
        assert!(!redirected);
    }

    #[test]
    fn attr_respects_boundaries_spaces_and_quoted_gt() {
        let tag = r#"<meta data-name="x" name="description" content="a>b" data-content="no">"#;
        assert_eq!(attr(tag, "name").as_deref(), Some("description"));
        assert_eq!(attr(tag, "content").as_deref(), Some("a>b"));
        let spaced = r#"<meta name = 'q' content = "v">"#;
        assert_eq!(attr(spaced, "name").as_deref(), Some("q"));
        assert_eq!(attr(spaced, "content").as_deref(), Some("v"));
        let html = r#"<html><head><meta data-name="x" name="description" content="带>符号"><title>T</title></head></html>"#;
        assert_eq!(
            extract_meta(html, &["description"]).as_deref(),
            Some("带>符号"),
            "引号内的 > 不应提前截断标签"
        );
    }

    #[test]
    fn favicon_rejects_html_and_accepts_real_images() {
        assert!(icon_kind(b"<!DOCTYPE html><html>blocked</html>").is_none());
        assert_eq!(icon_kind(b"\x89PNG\r\n\x1a\nxxxx"), Some("png"));
        assert_eq!(icon_kind(b"GIF89axxxx"), Some("gif"));
        assert_eq!(icon_kind(b"\x00\x00\x01\x00xxxx"), Some("ico"));
    }

    #[test]
    fn site_type_covers_ai_and_developer_platforms() {
        assert_eq!(
            guess_site_type("klingai.com", "可灵 AI - 新一代 AI 创意生产力平台"),
            "AI 应用"
        );
        assert_eq!(
            guess_site_type("tuya.com", "零代码开发 - 涂鸦智能"),
            "开发平台"
        );
        assert_eq!(
            guess_site_type("github.com", "open source AI agent framework"),
            "开源项目"
        );
        // 产品站的「API文档」不能被抢判为技术文档
        assert_eq!(guess_site_type("example.com", "API文档 产品介绍"), "网站");
        assert_eq!(
            guess_site_type("docs.example.com", "开发文档"),
            "技术文档"
        );
    }

    #[test]
    fn brand_hosts_are_not_hijacked_by_ai_copy() {
        assert_eq!(
            guess_site_type("aliyun.com", "阿里云 AI 大模型与算力服务"),
            "云服务"
        );
        assert_eq!(
            guess_site_type("developer.tuya.com", "AI 智能体与 IoT 开发"),
            "开发平台"
        );
        assert_eq!(
            guess_site_type("www.bilibili.com", "AI 视频推荐与弹幕"),
            "视频影音"
        );
        // 内容平台同样按主机优先，不能被「AI」文案劫持
        assert_eq!(guess_site_type("zhihu.com", "AI 大模型讨论"), "社区论坛");
        assert_eq!(
            guess_site_type("www.taobao.com", "AI 推荐与购物优惠"),
            "电商购物"
        );
        assert_eq!(
            guess_site_type("zh.wikipedia.org", "AI 词条"),
            "百科知识"
        );
        assert_eq!(
            guess_site_type("docs.example.com", "AI 大模型开发文档"),
            "技术文档"
        );
        // Schema.org 显式类型优先于泛化文案
        assert_eq!(guess_site_type("example.com", "BlogPosting"), "个人博客");
        assert_eq!(
            guess_site_type("example.com", "NewsArticle 今日要闻"),
            "新闻资讯"
        );
    }

    #[test]
    fn cdn_and_stack_consume_via_and_powered_by() {
        let headers = json!({
            "server": "",
            "via": "1.1 varnish",
            "poweredBy": "Next.js 14.2"
        });
        assert_eq!(detect_cdn("", &headers), "Varnish");
        let (tech, cdn) = detect_stack("<html>wp-content</html>", &headers, "WordPress 6.5");
        assert_eq!(cdn, "Varnish");
        assert!(tech.iter().any(|item| item == "Next.js"), "{tech:?}");
        assert_eq!(
            tech.iter().filter(|item| *item == "WordPress").count(),
            1,
            "带版本号的 generator 必须按首词归一去重: {tech:?}"
        );
    }

    #[test]
    fn header_fingerprint_detects_domestic_cdn_and_dedupes_stack() {
        use reqwest::header::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert("server", HeaderValue::from_static("Tengine"));
        headers.insert("eagleid", HeaderValue::from_static("abc123"));
        let fingerprint = header_fingerprint(&headers);
        let profile = site_profile_with_headers(
            "<html><head><title>Example</title></head></html>",
            "https://example.com/",
            &fingerprint,
            "Example",
        );
        assert_eq!(profile["cdn"], json!("阿里云 CDN"));
        let stack = profile["techStack"].as_array().unwrap();
        assert!(
            !stack.iter().any(|item| item == "阿里云 CDN"),
            "CDN 名称不得重复进技术栈: {stack:?}"
        );

        let mut cf = HeaderMap::new();
        cf.insert("server", HeaderValue::from_static("cloudflare"));
        cf.insert("cf-ray", HeaderValue::from_static("8f00-HKG"));
        let fp = header_fingerprint(&cf);
        let profile = site_profile_with_headers("", "https://cf.example.com/", &fp, "");
        assert_eq!(profile["cdn"], json!("Cloudflare"));
        let stack = profile["techStack"].as_array().unwrap();
        assert!(!stack.iter().any(|item| item == "Cloudflare"));

        let mut tencent = HeaderMap::new();
        tencent.insert("eo-log-uuid", HeaderValue::from_static("e-1"));
        let fp = header_fingerprint(&tencent);
        let profile = site_profile_with_headers("", "https://qq.example.com/", &fp, "");
        assert_eq!(profile["cdn"], json!("腾讯云 EdgeOne / CDN"));
    }

    #[test]
    fn geo_normalization_maps_country_and_dedupes_region_city() {
        let geo = normalize_geo(json!({
            "country": "US",
            "countryCode": "us",
            "region": "北京市",
            "city": "北京"
        }));
        assert_eq!(geo["country"], json!("美国"));
        assert_eq!(geo["countryCode"], json!("US"));
        assert_eq!(geo["city"], json!(""), "北京市 · 北京 必须去重");

        let geo = normalize_geo(json!({ "country": "United States", "countryCode": "" }));
        assert_eq!(geo["country"], json!("美国"));

        assert!(!is_public_ip_str("127.0.0.1"));
        assert!(!is_public_ip_str("::1"));
        assert!(!is_public_ip_str("198.18.0.9"));
        assert!(!is_public_ip_str("localhost"));
        assert!(!is_public_ip_str(""));
        assert!(is_public_ip_str("8.8.8.8"));
    }

    #[test]
    fn proxy_host_name_handles_scheme_port_and_ipv6() {
        assert_eq!(proxy_host_name("http://127.0.0.1:7890"), "127.0.0.1");
        assert_eq!(proxy_host_name("localhost:1080"), "localhost");
        assert_eq!(proxy_host_name("socks5h://user@host.example:1080"), "host.example");
        assert_eq!(proxy_host_name("[::1]:7890"), "::1");
        assert_eq!(proxy_host_name(""), "");
    }

    #[test]
    fn site_profile_extracts_type_theme_rss_and_capabilities() {
        let html = r##"
          <html lang="en"><head>
          <title>Docs</title>
          <meta property="og:site_name" content="Example Docs">
          <meta property="og:description" content="A developer documentation site">
          <meta name="theme-color" content="#0ea5e9">
          <meta name="generator" content="Docusaurus">
          <meta name="keywords" content="docs, API, docs">
          <link rel="alternate" type="application/rss+xml" href="/feed.xml">
          <link rel="manifest" href="/manifest.json">
          <meta name="viewport" content="width=device-width">
          </head><body><input type="search"><input type="password"></body></html>"##;
        let profile = site_profile(
            html,
            "https://docs.example.com/",
            "nginx · Cloudflare",
            "Docs Page",
        );
        assert_eq!(profile["siteName"], json!("Example Docs"));
        assert_eq!(profile["siteType"], json!("技术文档"));
        assert_eq!(profile["themeColor"], json!("#0ea5e9"));
        assert_eq!(profile["lang"], json!("en"));
        assert_eq!(profile["rssUrl"], json!("https://docs.example.com/feed.xml"));
        assert_eq!(profile["keywords"], json!(["docs", "API"]));
        assert_eq!(profile["cdn"], json!("Cloudflare"));
        let capabilities = profile["capabilities"].as_array().unwrap();
        for expected in [
            "HTTPS 加密",
            "支持 RSS 订阅",
            "支持 PWA",
            "提供站内搜索",
            "登录体系",
        ] {
            assert!(
                capabilities.iter().any(|item| item == expected),
                "缺少能力 {expected}: {capabilities:?}"
            );
        }
        // 非法 themeColor 必须清空，避免 CSS 注入
        let bad = site_profile(
            "<meta name=\"theme-color\" content=\"javascript:alert(1)\">",
            "https://x.com/",
            "",
            "",
        );
        assert_eq!(bad["themeColor"], json!(""));
    }

    #[test]
    fn decodes_gbk_and_meta_charset_html() {
        let source = r#"<html><head><meta charset="gbk"><title>中文标题</title></head></html>"#;
        let (bytes, _, _) = encoding_rs::GBK.encode(source);
        let html = decode_html(&bytes, "text/html");
        assert!(html.contains("中文标题"));
        assert_eq!(extract_title(&html).as_deref(), Some("中文标题"));

        let utf8 = "<html><head><title>UTF8 标题</title></head></html>".as_bytes();
        assert!(decode_html(utf8, "text/html; charset=utf-8").contains("UTF8 标题"));
    }

    #[test]
    fn geo_json_parsing_keeps_plain_strings() {
        let ipwhois = json!({
            "success": true,
            "ip": "1.1.1.1",
            "country": "澳大利亚",
            "country_code": "AU",
            "region": "昆士兰",
            "city": "布里斯班",
            "connection": {
                "asn": 13335,
                "isp": "Cloudflare, Inc.",
                "org": "Cloudflare, Inc."
            }
        });
        let parsed = parse_ipwhois_body(&ipwhois, "1.1.1.1").expect("应解析成功");
        assert_eq!(parsed["country"], json!("澳大利亚"));
        assert_eq!(parsed["isp"], json!("Cloudflare, Inc."));
        assert_eq!(parsed["asn"], json!("AS13335"));
        assert_eq!(parsed["source"], json!("ipwho.is"));

        let ipinfo = json!({
            "ip": "8.8.8.8",
            "city": "Mountain View",
            "region": "California",
            "country": "US",
            "org": "AS15169 Google LLC"
        });
        let parsed = parse_ipinfo_body(&ipinfo, "8.8.8.8").expect("应解析成功");
        assert_eq!(parsed["asn"], json!("AS15169"));
        assert_eq!(parsed["isp"], json!("Google LLC"));
        assert_eq!(parsed["source"], json!("ipinfo.io"));
    }

    #[test]
    fn whois_referral_and_fields_are_parsed() {
        let raw = "\
Domain Name: GITHUB.COM\n\
Registrar: MarkMonitor Inc.\n\
Creation Date: 2007-10-09T18:20:50Z\n\
Registry Expiry Date: 2026-10-09T18:20:50Z\n\
Name Server: DNS1.P08.NSONE.NET\n\
Domain Status: clientTransferProhibited https://icann.org/epp\n\
refer: whois.markmonitor.com\n";
        assert_eq!(parse_referral(raw).as_deref(), Some("whois.markmonitor.com"));
        let parsed = parse_whois(raw);
        assert_eq!(parsed["registrar"], json!("MarkMonitor Inc."));
        assert_eq!(parsed["nameServers"], json!(["dns1.p08.nsone.net"]));
        assert_eq!(parsed["status"], json!(["clientTransferProhibited"]));
        assert!(parsed["daysRemaining"].as_i64().is_some());
    }

    #[test]
    fn rdap_response_is_normalized() {
        let body = json!({
            "ldhName": "GITHUB.COM",
            "status": ["client delete prohibited", "client transfer prohibited"],
            "events": [
                { "eventAction": "registration", "eventDate": "2007-10-09T18:20:50Z" },
                { "eventAction": "expiration", "eventDate": "2026-10-09T18:20:50Z" },
                { "eventAction": "last changed", "eventDate": "2025-09-08T09:00:00Z" }
            ],
            "nameservers": [
                { "ldhName": "DNS1.P08.NSONE.NET" },
                { "ldhName": "DNS2.P08.NSONE.NET" }
            ],
            "entities": [
                {
                    "roles": ["registrar"],
                    "vcardArray": ["vcard", [
                        ["version", {}, "text", "4.0"],
                        ["fn", {}, "text", "MarkMonitor Inc."]
                    ]]
                }
            ]
        });
        let parsed = parse_rdap(&body, "github.com");
        assert_eq!(parsed["registrar"], json!("MarkMonitor Inc."));
        assert_eq!(parsed["domain"], json!("GITHUB.COM"));
        assert_eq!(parsed["nameServers"], json!(["dns1.p08.nsone.net", "dns2.p08.nsone.net"]));
        assert_eq!(parsed["status"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["source"], json!("rdap"));
        assert!(parsed["daysRemaining"].as_i64().is_some());
    }
}
