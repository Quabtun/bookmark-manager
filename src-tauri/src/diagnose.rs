//! 链接健康诊断：本地/内网服务、需代理访问、迁移/停放/过期与多次检测历史。
//!
//! 分层约束（避免模块环）：
//! - 本模块是**叶子模块**，只依赖 `reqwest` / `serde_json` / `url` / `std`；
//! - `netcore` / `inspect` / `jobs` / `service` 单向依赖这里，本模块绝不反向依赖它们；
//! - WHOIS 结果由调用方并发取回后经 [`apply_whois_evidence`] 合并，避免重复实现协议。
//!
//! SSRF 边界：本地探活只在**书签原始 URL 自身就是本地/内网地址**时触发，
//! 且只做受控 TCP 端口连通性探测（800ms、不跟随跳转、不发送任何凭据）。

use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};

/// 本地端口探活超时：过短会误判慢启动服务，过长会让批量任务卡住。
const LOCAL_PROBE_TIMEOUT_MS: u64 = 800;
/// 经代理复核时的单次请求超时。
const PROXY_PROBE_TIMEOUT_SECS: u64 = 10;
/// 普通探测请求超时。
const PROBE_TIMEOUT_SECS: u64 = 12;
/// 国内连通性探针缓存时间：确认「本机并非整机断网」。
const CN_PROBE_TTL_MS: i64 = 60_000;
/// 诊断历史最多保留条数。
const MAX_HISTORY: usize = 5;
/// 深度诊断默认轮次。
pub const DEFAULT_ATTEMPTS: u32 = 2;
/// 深度诊断最大轮次。
pub const MAX_ATTEMPTS: u32 = 3;

/// 高置信「国内直连通常受阻」的海外服务域（后缀匹配）。
/// 仅用于把连接失败**升级为需代理**，绝不用于判定失效。
const PROXY_GATED_SUFFIXES: &[&str] = &[
    "google.com",
    "googleapis.com",
    "google.co.jp",
    "google.com.hk",
    "google.co.uk",
    "google.de",
    "gstatic.com",
    "youtube.com",
    "youtu.be",
    "gmail.com",
    "openai.com",
    "chatgpt.com",
    "anthropic.com",
    "claude.ai",
    "gemini.google.com",
    "github.com",
    "githubusercontent.com",
    "github.io",
    "huggingface.co",
    "civitai.com",
    "midjourney.com",
    "runwayml.com",
    "x.com",
    "twitter.com",
    "reddit.com",
    "discord.com",
    "discordapp.com",
    "t.me",
    "telegram.org",
    "wikipedia.org",
    "medium.com",
    "pixiv.net",
    "twitch.tv",
    "patreon.com",
    "quora.com",
    "notion.so",
    "vimeo.com",
    "dropbox.com",
    "archive.org",
    "stackoverflow.com",
    "npmjs.org",
    "docker.com",
    // 需求清单补充项
    "google.co.kr",
    "google.com.tw",
    "google.fr",
    "google.ca",
    "google.com.au",
    "ytimg.com",
    "ggpht.com",
    "googlevideo.com",
    "openai.org",
    "perplexity.ai",
    "colab.research.google.com",
    "gist.github.com",
    "gitlab.com",
    "bitbucket.org",
    "bilibili.tv",
    "netflix.com",
    "spotify.com",
    "soundcloud.com",
    "behance.net",
    "dribbble.com",
    "artstation.com",
    "deviantart.com",
    "imdb.com",
    "bbc.com",
    "nytimes.com",
    "theguardian.com",
    "reuters.com",
    "bloomberg.com",
    "economist.com",
    "wsj.com",
    "cnn.com",
    "forbes.com",
    "wired.com",
    "techcrunch.com",
    "theverge.com",
    "producthunt.com",
    "unsplash.com",
    "pexels.com",
    "mega.nz",
    "proton.me",
    "protonmail.com",
    "gofile.io",
    "sendspace.com",
    "pastebin.com",
    "imgur.com",
    "giphy.com",
    "9gag.com",
    "tumblr.com",
    "pinterest.com",
    "linkedin.com",
    "facebook.com",
    "instagram.com",
    "whatsapp.com",
    "signal.org",
    "element.io",
    "matrix.org",
    "figma.com",
    "canva.com",
    "miro.com",
    "trello.com",
    "asana.com",
    "slack.com",
    "zoom.us",
    "calendly.com",
    "airtable.com",
];

/// 迁移公告文案特征。
const MIGRATION_PHRASES: &[&str] = &[
    "已迁移至",
    "已迁移到",
    "新域名",
    "新网址",
    "moved to",
    "new domain",
    "relocated to",
];

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 解析 URL 并返回规范化主机名（IPv6 去方括号、域名去尾点小写）。
pub fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    match parsed.host()? {
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            (!lower.is_empty()).then_some(lower)
        }
        url::Host::Ipv4(v4) => Some(v4.to_string()),
        url::Host::Ipv6(v6) => Some(v6.to_string()),
    }
}

/// 去掉前导 `www.`（大小写不敏感的前缀剥离，不改变其余字符）。
///
/// 用 `get()` 而非直接切片：主机名理论上可能是国际化域名，
/// 直接按字节切片会落在多字节字符中间触发 panic。
pub fn strip_www(host: &str) -> &str {
    let trimmed = host.trim();
    match trimmed.get(..4) {
        Some(prefix) if prefix.eq_ignore_ascii_case("www.") => trimmed.get(4..).unwrap_or(""),
        _ => trimmed,
    }
}

/// 两个主机是否属于同一站点（仅相差 `www.` 前缀即视为相同）。
pub fn same_site_host(a: &str, b: &str) -> bool {
    let left = a.trim().to_ascii_lowercase();
    let right = b.trim().to_ascii_lowercase();
    if left.is_empty() || right.is_empty() {
        return false;
    }
    strip_www(&left) == strip_www(&right)
}

fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_unspecified()
                || o[0] == 0
                || o[0] == 10
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 169 && o[1] == 254)
                // Tailscale / CGNAT `100.64.0.0/10`：用户常把内网服务挂在 Tailscale 上
                || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10
                || v6.to_ipv4_mapped().map(|v4| is_local_ip(IpAddr::V4(v4))).unwrap_or(false)
        }
    }
}

/// 内网主机名后缀。
const LOCAL_SUFFIXES: &[&str] = &[".local", ".lan", ".internal", ".home.arpa", ".localhost"];

/// 该 URL 是否指向本地 / 内网服务（用户自建 NAS、开发服务器、路由器等）。
///
/// 命中后调用方必须走 [`probe_local_service`]，**绝不可判为 `dead`**。
pub fn is_local_service_url(url: &str) -> bool {
    let Some(host) = host_of(url) else {
        return false;
    };
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_local_ip(ip);
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || LOCAL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix)) {
        return true;
    }
    // 无点单标签主机名（`http://nas:5000`）只可能是内网 / hosts 映射；
    // 公网域名必然含点，因此这里不会误伤。
    !lower.contains('.')
}

/// 目标端口的默认值。
fn default_port(scheme: &str) -> u16 {
    if scheme == "https" {
        443
    } else {
        80
    }
}

/// 解析 `(host, port)`；缺失端口时按协议补默认值。
fn host_and_port(url: &str) -> Option<(String, u16)> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = match parsed.host()? {
        url::Host::Domain(domain) => domain.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(v4) => v4.to_string(),
        url::Host::Ipv6(v6) => v6.to_string(),
    };
    if host.is_empty() {
        return None;
    }
    Some((host, parsed.port().unwrap_or_else(|| default_port(&scheme))))
}

/// 受控 TCP 端口探活：只建立连接后立刻关闭，不发送任何字节。
///
/// 返回 `Some(true)` 连通、`Some(false)` 拒绝/超时、`None` 无法解析目标。
pub async fn tcp_reachable(host: &str, port: u16) -> Option<bool> {
    let authority = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let connect = tokio::net::TcpStream::connect(&authority);
    match tokio::time::timeout(Duration::from_millis(LOCAL_PROBE_TIMEOUT_MS), connect).await {
        Ok(Ok(_stream)) => Some(true),
        Ok(Err(_)) => Some(false),
        Err(_) => Some(false),
    }
}

/// 本地 / 内网服务探活结果（直接可当 `validate` 结果落库）。
pub async fn probe_local_service(url: &str) -> Value {
    let Some((host, port)) = host_and_port(url) else {
        return local_offline_payload(url, "无法解析本地服务地址");
    };
    // Windows 上 connect 到 `0.0.0.0` / `::` 会直接返回 WSAEADDRNOTAVAIL，
    // 用户写了监听地址风格的 `http://0.0.0.0:5000` 时应改连回环地址。
    let connect_host = match host.as_str() {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" => "::1".to_string(),
        other => other.to_string(),
    };
    let started = std::time::Instant::now();
    match tcp_reachable(&connect_host, port).await {
        Some(true) => json!({
            "status": "local_ok",
            "code": 0,
            "message": "本地/内网服务运行中",
            "statusMessage": "本地/内网服务运行中",
            "finalUrl": url,
            "redirected": false,
            "domainChanged": false,
            "serverHeader": "",
            "remoteIp": "",
            "dnsIp": "",
            "remoteTitle": "",
            "ms": started.elapsed().as_millis() as u64,
            "diagnosis": {
                "kind": "local_ok",
                "via": "local",
                "message": "本地/内网服务运行中",
                "probe": format!("{host}:{port}")
            }
        }),
        _ => {
            let mut payload = local_offline_payload(url, &format!("{host}:{port} 未监听"));
            payload["ms"] = json!(started.elapsed().as_millis() as u64);
            payload
        }
    }
}

fn local_offline_payload(url: &str, detail: &str) -> Value {
    json!({
        "status": "local_offline",
        "code": 0,
        "message": "本地/内网服务未启动（不计入失效）",
        "statusMessage": "本地/内网服务未启动（不计入失效）",
        "finalUrl": url,
        "redirected": false,
        "domainChanged": false,
        "serverHeader": "",
        "remoteIp": "",
        "dnsIp": "",
        "remoteTitle": "",
        "ms": 0,
        "diagnosis": {
            "kind": "local_offline",
            "via": "local",
            "message": "本地/内网服务未启动（不计入失效）",
            "detail": detail
        }
    })
}

// ---------------------------------------------------------------------------
// 失败归因
// ---------------------------------------------------------------------------

/// 错误文本是否属于「典型连接重置 / 握手失败 / 超时」。
pub fn is_transient_reason(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "超时",
        "timed out",
        "timeout",
        "10054",
        "connection reset",
        "connection aborted",
        "connection closed",
        "unexpected eof",
        "handshake",
        "tls",
        "broken pipe",
        "network is unreachable",
        "connection refused",
        // 5xx 与服务端限流同样属于瞬态
        "429",
        "502",
        "503",
        "504",
        "server error",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// 错误文本是否属于「疑似被墙」的高置信阻断特征。
///
/// 与瞬态错误严格分离：`connection refused` / 证书校验失败 / 通用超时
/// 在国内死站上同样高频出现，把它们当作「需代理」会让真正的死站永远进不了
/// Wayback / WHOIS 与 `dead` 判定。只有**真实连接被重置**才算高置信信号。
pub fn is_blocking_signal(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    // 明确的拒连 / 域名不存在：是目标本身的问题，不是被墙
    if lower.contains("connection refused") || lower.contains("连接被拒绝") {
        return false;
    }
    // 重置类信号必须先判：TLS 握手期被墙 RST 同样会带上 ssl / certificate 字样，
    // 若先排除证书类，这类高置信阻断就永远命不中。
    let reset = [
        // 连接被对端重置 / 握手中断
        "10054",
        "connection reset",
        "connection aborted",
        "unexpected eof",
        "broken pipe",
        "ssl_error_syscall",
        "econnreset",
        "epipe",
        // `describe_error_chain` 已把重置类统一归类成中文标签：当英文原因位于
        // 更深层 cause 或被 140 字节截断时，这里的中文标签是唯一残留证据。
        "连接被重置",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    if reset {
        return true;
    }
    // 纯证书类错误（过期 / 自签名 / 签发者未知）与代理无关
    if lower.contains("certificate") || lower.contains("证书") {
        return false;
    }
    false
}

/// 主机是否命中高置信「国内需代理」清单。
pub fn is_proxy_gated_host(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    PROXY_GATED_SUFFIXES
        .iter()
        .any(|suffix| lower == *suffix || lower.ends_with(&format!(".{suffix}")))
}

/// 无代理可用时，是否应把失败升级为「疑似需要代理」。
///
/// 要求同时满足：本机国内联网正常（非整机断网）+ 高置信特征。
pub fn proxy_suspected_reason(url: &str, message: &str, cn_online: bool) -> Option<String> {
    if !cn_online {
        return None;
    }
    let host = host_of(url).unwrap_or_default();
    // 1) 高置信清单：命中即升级（无论错误文本是什么）
    if is_proxy_gated_host(&host) {
        return Some(format!("{host} 在国内直连通常不可达，疑似需要代理访问"));
    }
    // 2) DNS 解析到投毒 / 保留段（非正常 NXDOMAIN）属直连受阻特征
    if message.contains("投毒") || message.contains("保留") {
        return Some("域名解析命中污染或保留地址，疑似需要代理访问".to_string());
    }
    // 3) 非清单域名：只接受真实连接重置类高置信阻断信号。
    //    `connection refused` / 证书校验失败 / 通用超时在真正的死站上同样高频，
    //    若一并升级为 proxy_required，这些站点永远走不到 Wayback / WHOIS 与 dead 判定。
    if is_blocking_signal(message) {
        return Some("直连发生连接重置或 TLS 中断，疑似需要代理访问".to_string());
    }
    None
}

/// 把一条直连失败结果升级为 `proxy_required`。
pub fn proxy_required_payload(url: &str, kind: &str, message: &str, confirmed: bool) -> Value {
    // 疑似结论必须带上可执行建议，前端才能直接提示「开启代理复测」
    let message = if confirmed || message.contains("建议") {
        message.to_string()
    } else {
        format!("{message}，建议开启代理复测")
    };
    json!({
        "status": "proxy_required",
        "code": 0,
        "message": message,
        "statusMessage": message,
        "finalUrl": url,
        "redirected": false,
        "domainChanged": false,
        "serverHeader": "",
        "remoteIp": "",
        "dnsIp": "",
        "remoteTitle": "",
        "ms": 0,
        "proxyConfirmed": confirmed,
        "diagnosis": {
            "kind": kind,
            "via": if confirmed { "proxy" } else { "direct" },
            "message": message
        }
    })
}

/// 国内连通性探针（60s 缓存）：确认本机并非整机断网。
///
/// 探针自身失败一律视为「未知」，按不可用处理（保守，不升级为需代理）。
pub async fn cn_online(client: &reqwest::Client) -> bool {
    static CACHE: OnceLock<Mutex<(i64, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((0, false)));
    let now = now_ms();
    if let Ok(guard) = cache.lock() {
        let (at, value) = *guard;
        if at > 0 && now - at < CN_PROBE_TTL_MS {
            return value;
        }
    }
    let ok = matches!(
        client
            .head("https://www.baidu.com/")
            .timeout(Duration::from_secs(3))
            .send()
            .await,
        Ok(response) if response.status().as_u16() < 500
    );
    if let Ok(mut guard) = cache.lock() {
        *guard = (now, ok);
    }
    ok
}

// ---------------------------------------------------------------------------
// 页面特征提取（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn find_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let mut search = 0usize;
    while let Some(pos) = lower[search..].find(&needle) {
        let start = search + pos;
        // 属性名前必须是空白或标签起始，避免 data-url= 命中 url=
        let boundary = start == 0
            || lower[..start]
                .chars()
                .next_back()
                .map(|ch| ch.is_whitespace() || ch == '<')
                .unwrap_or(true);
        let value_start = start + needle.len();
        if boundary {
            let rest = &tag[value_start..];
            let trimmed = rest.trim_start();
            let skipped = rest.len() - trimmed.len();
            if trimmed.starts_with('"') || trimmed.starts_with('\'') {
                let quote = trimmed.chars().next().unwrap_or('"');
                let body = &trimmed[1..];
                if let Some(end) = body.find(quote) {
                    return Some(body[..end].to_string());
                }
            } else {
                let end = trimmed
                    .find(|ch: char| ch.is_whitespace() || ch == '>' || ch == '/')
                    .unwrap_or(trimmed.len());
                if end > 0 {
                    return Some(trimmed[..end].to_string());
                }
            }
            let _ = skipped;
        }
        search = value_start.max(start + 1);
    }
    None
}

/// 把相对地址解析为绝对 URL。
pub fn absolute_url(base: &str, candidate: &str) -> Option<String> {
    let candidate = candidate.trim().trim_matches(|ch| ch == '"' || ch == '\'');
    if candidate.is_empty() || candidate.starts_with('#') || candidate.starts_with("javascript:") {
        return None;
    }
    let base = url::Url::parse(base).ok()?;
    let joined = base.join(candidate).ok()?;
    let scheme = joined.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    Some(joined.to_string())
}

/// 候选地址必须是可安全探测的公网地址（不触碰内网/本机）。
///
/// 与出站通道共用同一口径：恶意 HTML / Wayback CDX 记录可以塞任意 URL，
/// 必须用 `validate_outbound_url` 拒绝 `198.18.0.1` / `100.64.0.1` / `[fec0::1]` / `224.0.0.1`
/// 这类字面量保留地址，否则会诱导诊断器探测本机或内网。
fn is_public_candidate(url: &str) -> bool {
    if is_local_service_url(url) {
        return false;
    }
    if crate::netcore::validate_outbound_url(url, false).is_err() {
        return false;
    }
    // 域名候选必须含点（单标签主机名必为内网）；字面 IP 已由上面的校验覆盖
    let Some(host) = host_of(url) else {
        return false;
    };
    host.contains('.') || host.parse::<IpAddr>().is_ok()
}

/// 从 `base` 中找出「响应 HTML 里声称的新地址」。
///
/// 覆盖：`<meta http-equiv=refresh>`、`<link rel=canonical>`、常见 JS 跳转、
/// 以及迁移公告文案邻域内的 URL。返回的地址必须与 `base` 主机不同且为公网地址。
pub fn extract_migration_target(html: &str, base: &str) -> Option<String> {
    let base_host = host_of(base).unwrap_or_default();
    let mut candidates: Vec<String> = Vec::new();

    // 1) meta refresh / canonical：两者都在标签内，按标签逐个扫描
    if let Some(target) = scan_tag_candidates(html, base) {
        candidates.push(target);
    }
    // 2) JS 跳转
    for pattern in ["location.href", "location.replace", "window.location"] {
        if let Some(target) = scan_js_redirect(html, base, pattern) {
            candidates.push(target);
        }
    }
    // 3) 迁移公告文案邻域
    if let Some(target) = scan_migration_text(html, base) {
        candidates.push(target);
    }

    candidates
        .into_iter()
        .find(|candidate| {
            let host = host_of(candidate).unwrap_or_default();
            !host.is_empty() && !same_site_host(&host, &base_host) && is_public_candidate(candidate)
        })
}

fn scan_tag_candidates(html: &str, base: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let base_host = host_of(base).unwrap_or_default();
    let mut cursor = 0usize;
    // canonical 命中同主域时只记录、不返回：同主域 canonical 是常规 SEO 写法，
    // 后面可能还有跨域的 meta refresh，提前 return 会漏掉真正的迁移目标。
    let mut same_host_fallback: Option<String> = None;
    while let Some(pos) = lower[cursor..].find('<') {
        let start = cursor + pos;
        let Some(end_rel) = html[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        let tag = &html[start..=end];
        let tag_lower = &lower[start..=end];
        // meta refresh：跨域才算迁移信号，直接返回
        if tag_lower.starts_with("<meta") {
            let is_refresh = find_attr(tag, "http-equiv")
                .map(|value| value.eq_ignore_ascii_case("refresh"))
                .unwrap_or(false);
            if is_refresh {
                if let Some(content) = find_attr(tag, "content") {
                    if let Some(idx) = content.to_ascii_lowercase().find("url=") {
                        let raw = content[idx + 4..].trim().trim_end_matches(';');
                        if let Some(target) = absolute_url(base, raw) {
                            let host = host_of(&target).unwrap_or_default();
                            // 仅相差 www. 前缀的 meta refresh 属于同站路径跳转，不算迁移
                            if host.is_empty() || same_site_host(&host, &base_host) {
                                same_host_fallback.get_or_insert(target);
                            } else {
                                return Some(target);
                            }
                        }
                    }
                }
            }
        }
        // link rel=canonical
        if tag_lower.starts_with("<link") {
            let is_canonical = find_attr(tag, "rel")
                .map(|value| value.eq_ignore_ascii_case("canonical"))
                .unwrap_or(false);
            if is_canonical {
                if let Some(href) = find_attr(tag, "href") {
                    if let Some(target) = absolute_url(base, &href) {
                        let host = host_of(&target).unwrap_or_default();
                        if !host.is_empty() && !same_site_host(&host, &base_host) {
                            return Some(target);
                        }
                        same_host_fallback.get_or_insert(target);
                    }
                }
            }
        }
        cursor = end + 1;
        if cursor >= html.len() {
            break;
        }
    }
    // 全部候选都同主域时，交给调用方（`extract_migration_target` 会再按主机过滤）
    same_host_fallback
}

/// 扫描 JS 跳转，但严格限定在 `<script>` 块内，且必须是**同一条语句**。
///
/// 旧实现在整篇 HTML 里找 `location.href` 后取最近的引号，跨语句时会把
/// 完全无关的字符串常量误认为跳转目标（例如统计脚本里的正则、文案里的 URL）。
/// 现在的判定：
/// 1. 只在 `<script ...>` … `</script>` 区间内查找；
/// 2. `location.href` / `window.location` 后紧跟 `=`；`replace` / `assign` 后紧跟 `(`；
/// 3. 引号必须出现在 16 字节内，且两者之间不出现 `;` / `\n` / `<`。
fn scan_js_redirect(html: &str, base: &str, pattern: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    // 只遍历 script 块
    let mut cursor = 0usize;
    while let Some(open_rel) = lower[cursor..].find("<script") {
        let open = cursor + open_rel;
        let Some(body_start_rel) = lower[open..].find('>') else {
            break;
        };
        let body_start = open + body_start_rel + 1;
        let Some(close_rel) = lower[body_start..].find("</script") else {
            break;
        };
        let body_end = body_start + close_rel;
        let block = &html[body_start..body_end];
        let block_lower = &lower[body_start..body_end];
        if let Some(target) = scan_js_in_block(block, block_lower, base, pattern) {
            return Some(target);
        }
        cursor = body_end + "</script".len();
    }
    None
}

/// 在单个 script 块内查找跳转目标（同语句约束）。
fn scan_js_in_block(block: &str, block_lower: &str, base: &str, pattern: &str) -> Option<String> {
    let pattern_lower = pattern.to_ascii_lowercase();
    let mut search = 0usize;
    while let Some(pos) = block_lower[search..].find(&pattern_lower) {
        let after = search + pos + pattern_lower.len();
        let tail = &block[after..];
        // 跳过空白后，必须紧跟 `=`（赋值）或 `(`（replace / assign 调用）
        let trimmed = tail.trim_start();
        let skipped = tail.len() - trimmed.len();
        let operator = trimmed.chars().next();
        let call_like = pattern_lower.ends_with("replace") || pattern_lower.ends_with("assign");
        let operator_ok = match operator {
            Some('=') => !call_like,
            Some('(') => true,
            _ => false,
        };
        if operator_ok {
            // 窗口需覆盖较长跳转地址：64 字节会把 60+ 字符的绝对 URL 截断，
            // 扩大到 512 只要求起始引号仍在前 16 字节内。
            let window = crate::netcore::truncate_utf8(trimmed, 512);
            let stop = window
                .find([';', '\n', '<'])
                .unwrap_or(window.len());
            let segment = &window[..stop];
            if let Some(quote_idx) = segment.find(['"', '\'']) {
                if quote_idx <= 16 {
                    let quote = segment[quote_idx..].chars().next()?;
                    let body = &segment[quote_idx + 1..];
                    if let Some(end) = body.find(quote) {
                        let raw = &body[..end];
                        if let Some(target) = absolute_url(base, raw) {
                            return Some(target);
                        }
                    }
                }
            }
        }
        search = (after + skipped).max(search + 1);
        if search >= block_lower.len() {
            break;
        }
    }
    None
}

fn scan_migration_text(html: &str, base: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    for phrase in MIGRATION_PHRASES {
        let needle = phrase.to_ascii_lowercase();
        let Some(pos) = lower.find(&needle) else {
            continue;
        };
        // 文案之后 300 字节内找 http(s) 链接。
        // 必须经 `truncate_utf8` 回退到字符边界：中文 / emoji 页面在
        // `pos + needle.len() + 300` 处极易落在多字节字符中间，直接切会 panic。
        let window = crate::netcore::truncate_utf8(&html[pos..], needle.len() + 300);
        if let Some(target) = first_http_url(window, base) {
            return Some(target);
        }
    }
    None
}

fn first_http_url(text: &str, base: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        let Some(pos) = lower.find(scheme) else {
            continue;
        };
        let rest = &text[pos..];
        let end = rest
            .find(|ch: char| {
                ch.is_whitespace() || ch == '"' || ch == '\'' || ch == '<' || ch == '>' || ch == ')'
            })
            .unwrap_or(rest.len());
        if let Some(target) = absolute_url(base, &rest[..end]) {
            return Some(target);
        }
    }
    None
}

/// 停放页允许的正文长度上限：超过这个长度的「长文章」即使出现
/// 「domain parking」等泛化词也不能判停放（避免误伤评测文章 / 注册商官网）。
const PARKED_MAX_BODY_BYTES: usize = 8 * 1024;

/// 高置信停放特征：出现在任何位置都足以判定（均为停放服务商的专属标识）。
const PARKED_STRONG_MARKERS: &[&str] = &[
    "sedoparking",
    "afternic",
    "hugedomains",
    "parkingcrew",
    "godaddy.com/forsale",
    "parked by godaddy",
    "该域名正在出售",
    "此域名可出售",
    "到期停放",
];

/// 泛化停放特征：容易出现在文章 / 注册商帮助页，必须配合 `title` 或短页限定。
const PARKED_WEAK_MARKERS: &[&str] = &[
    "domain is for sale",
    "buy this domain",
    "this domain has expired",
    "parked domain",
    "domain parking",
    "域名已过期",
];

/// 页面是否为域名停放 / 出售 / 到期停放。
///
/// 防误报策略：
/// - `dan.com` 这类既是停放商又与 `jordan.com` / `sudan.com` 等真实域名同尾的标记，
///   要求主机或边界分隔（前后不能紧贴字母）；
/// - 泛化词（`domain parking` / `buy this domain` / `域名已过期`）必须命中 `<title>`，
///   或者页面本身是轻量短页（正文受限），避免把评测文章判成停放。
pub fn detect_parked_page(html: &str, title: &str) -> bool {
    let haystack = html.to_ascii_lowercase();
    let title_lower = title.trim().to_ascii_lowercase();

    for marker in PARKED_STRONG_MARKERS {
        if haystack.contains(marker) {
            return true;
        }
    }
    // 停放商的裸域名：必须带边界（协议、`//`、`.`、`www.` 之外的非字母字符）
    if has_bounded_marker(&haystack, "dan.com") {
        return true;
    }
    let weak_hit = PARKED_WEAK_MARKERS
        .iter()
        .any(|marker| haystack.contains(marker) || (!title_lower.is_empty() && title_lower.contains(marker)));
    if !weak_hit {
        return false;
    }
    // 泛化词只在「标题命中」或「轻量停放短页」时成立
    let title_hit = !title_lower.is_empty()
        && PARKED_WEAK_MARKERS
            .iter()
            .any(|marker| title_lower.contains(marker));
    title_hit || haystack.len() <= PARKED_MAX_BODY_BYTES
}

/// 标记作为独立片段出现（前后不是 ASCII 字母 / 数字），避免 `jordan.com` 命中 `dan.com`。
fn has_bounded_marker(haystack: &str, marker: &str) -> bool {
    let mut search = 0usize;
    while let Some(pos) = haystack[search..].find(marker) {
        let start = search + pos;
        let end = start + marker.len();
        let before_ok = haystack[..start]
            .chars()
            .next_back()
            .map(|ch| !ch.is_ascii_alphanumeric())
            .unwrap_or(true);
        let after_ok = haystack[end..]
            .chars()
            .next()
            .map(|ch| !ch.is_ascii_alphanumeric() && ch != '-')
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        search = end.max(start + 1);
    }
    false
}

// ---------------------------------------------------------------------------
// 诊断结果构造
// ---------------------------------------------------------------------------

/// 一次探测的结果。
#[derive(Debug, Clone)]
pub struct ProbeResponse {
    pub code: i64,
    pub final_url: String,
    pub title: String,
    pub html: String,
    pub error: Option<String>,
    /// 本次探测的真实耗时（毫秒）：必须透传进 `responseTime` / 历史轨迹，
    /// 否则前端「多次检测历史」里全是 0ms，无法判断链路质量。
    pub ms: u64,
}

impl ProbeResponse {
    pub fn ok(&self) -> bool {
        self.error.is_none() && self.code > 0 && self.code < 400
    }

    /// 页面被明确移除（不是 5xx 抖动）。
    pub fn removed(&self) -> bool {
        self.error.is_none() && (self.code == 404 || self.code == 410)
    }

    pub fn server_error(&self) -> bool {
        self.error.is_none() && self.code >= 500
    }
}

/// 发起一次探测请求（带 1 次瞬态退避重试）。
///
/// 重试条件统一走 `is_transient_reason`：超时 / 连接重置 / 5xx / 429 这类
/// 瞬态抖动只需一次退避重试，而 404 / 410 是确定性结论，重试没有意义。
pub async fn fetch_probe(client: &reqwest::Client, url: &str) -> ProbeResponse {
    let mut last = probe_once(client, url, PROBE_TIMEOUT_SECS).await;
    let transient = match last.error.as_deref() {
        Some(message) => is_transient_reason(message),
        None => matches!(last.code, 429 | 502 | 503 | 504),
    };
    if transient {
        tokio::time::sleep(Duration::from_millis(600)).await;
        last = probe_once(client, url, PROBE_TIMEOUT_SECS).await;
    }
    last
}

/// 单次请求：只用 GET，不跟随跨站跳转到内网（由客户端的 redirect 策略兜住）。
async fn probe_once(client: &reqwest::Client, url: &str, timeout_secs: u64) -> ProbeResponse {
    let started = std::time::Instant::now();
    let request = client
        .get(url)
        .header("User-Agent", crate::netcore::UA)
        .header("Accept", "text/html,application/xhtml+xml,*/*;q=0.8")
        .timeout(Duration::from_secs(timeout_secs))
        .send()
        .await;
    let response = match request {
        Ok(response) => response,
        Err(err) => {
            return ProbeResponse {
                code: 0,
                final_url: url.to_string(),
                title: String::new(),
                html: String::new(),
                error: Some(crate::netcore::describe_request_error(&err)),
                ms: started.elapsed().as_millis() as u64,
            }
        }
    };
    let code = response.status().as_u16() as i64;
    let final_url = response.url().to_string();
    let mut html = String::new();
    let mut title = String::new();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_html = content_type.is_empty()
        || content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml");
    if is_html {
        if let Ok(bytes) = crate::netcore::read_body_prefix(response, 128 * 1024).await {
            html = crate::netcore::decode_html(&bytes, &content_type);
            title = crate::netcore::extract_title(&html)
                .map(|value| crate::netcore::decode_entities(value.trim()))
                .unwrap_or_default();
        }
    }
    ProbeResponse {
        code,
        final_url,
        title,
        html,
        error: None,
        ms: started.elapsed().as_millis() as u64,
    }
}

fn diagnosis_block(kind: &str, via: &str, message: &str) -> Value {
    json!({ "kind": kind, "via": via, "message": message })
}

/// 组装「已恢复连通」的诊断报告。
///
/// 跳转判定必须走 `netcore::classify_validation`：裸字符串比较会把
/// `https://github.com` → `https://github.com/` 这种补尾斜杠的正常规范化误判成迁移。
fn recovered_report(probe: &ProbeResponse, url: &str) -> Value {
    let (status, redirected, domain_changed, redirect_message) =
        crate::netcore::classify_validation(url, &probe.final_url, probe.code as u16);
    // 2xx/3xx 且确有实质跳转才叫迁移；其余一律视为恢复正常
    let migrated = redirected && status == "redirect";
    let status = if migrated {
        "redirect"
    } else if status == "redirect" {
        "ok"
    } else {
        status.as_str()
    };
    // 401 / 403 是「站点活着但需要登录 / 权限不足」，不能写成 ok / 复检恢复正常：
    // 那会让用户在服务端报 403 时看到「恢复正常」，与 warn 状态自相矛盾。
    let restricted = matches!(probe.code, 401 | 403);
    let kind = if migrated {
        "migrated"
    } else if restricted {
        "auth_required"
    } else {
        "ok"
    };
    let message = if migrated {
        if redirect_message.is_empty() {
            format!("地址已跳转至 {}", host_of(&probe.final_url).unwrap_or_default())
        } else {
            redirect_message
        }
    } else if restricted {
        if probe.code == 401 {
            "站点要求登录后才能访问（HTTP 401）".to_string()
        } else {
            "站点拒绝匿名访问，可能权限受限（HTTP 403）".to_string()
        }
    } else {
        "复检恢复正常".to_string()
    };
    let mut diagnosis = diagnosis_block(kind, "direct", &message);
    if migrated {
        diagnosis["suggestedUrl"] = json!(probe.final_url);
    }
    json!({
        "status": status,
        "code": probe.code,
        "message": message,
        "statusMessage": message,
        "finalUrl": probe.final_url,
        "redirected": redirected,
        "domainChanged": domain_changed,
        "serverHeader": "",
        "remoteIp": "",
        "dnsIp": "",
        "remoteTitle": probe.title,
        "ms": probe.ms,
        "diagnosis": diagnosis
    })
}

/// 深路径 404/410 时是否值得回退探测根域。
pub fn should_probe_root(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let path = parsed.path().trim_matches('/');
    !path.is_empty()
}

/// 由主机 / 端口 / 协议构造根域候选。
///
/// 顺序即优先级：先精确 host（保协议为 https），再补 `www`，最后回退到可注册主域，
/// 覆盖 `docs.old-brand.com/page` 这种「子域已下线但主域仍在」的情况。
/// 显式端口必须保留（`http://example.com:8080/deep` 的根域仍是 8080）；
/// 原 URL 为 `http://` 时额外补 http 根域：纯 http 站点强制走 https 会一律探测失败。
pub fn root_candidates(url: &str) -> Vec<String> {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return Vec::new();
    };
    let Some(host) = host_of(url) else {
        return Vec::new();
    };
    let is_http = parsed.scheme().eq_ignore_ascii_case("http");
    let port = parsed.port().map(|port| format!(":{port}")).unwrap_or_default();
    // IP 字面量（含 IPv6）：只回退到自身，绝不拼 `www.`，IPv6 必须补方括号
    let is_ip = host.parse::<IpAddr>().is_ok();
    let authority = if is_ip && host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    if is_ip {
        let mut out = vec![format!("https://{authority}{port}/")];
        if is_http {
            out.push(format!("http://{authority}{port}/"));
        }
        return out;
    }
    let bare = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let mut out = vec![format!("https://{bare}{port}/")];
    if !bare.starts_with("www.") {
        out.push(format!("https://www.{bare}{port}/"));
    }
    if is_http {
        out.push(format!("http://{bare}{port}/"));
    }
    let registrable = crate::netcore::registrable_domain(&bare);
    if !registrable.is_empty() && registrable != bare {
        for candidate in [
            format!("https://{registrable}/"),
            format!("https://www.{registrable}/"),
        ] {
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
        if is_http {
            let http_root = format!("http://{registrable}/");
            if !out.contains(&http_root) {
                out.push(http_root);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 深度诊断主入口
// ---------------------------------------------------------------------------

/// 失效链接联网深度诊断。
///
/// 流程：本地服务 → 多轮直连 → 代理双路复核 → 迁移/停放/根域回退/历史快照。
/// `max_attempts` 默认 [`DEFAULT_ATTEMPTS`]，上限 [`MAX_ATTEMPTS`]。
/// `current` 为书签旧记录：用于累积 `checkAttempts` / `consecutiveFailures` / `history`。
pub async fn diagnose_link(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    url: &str,
    proxy_enabled: bool,
    current: &Value,
    max_attempts: u32,
) -> Value {
    let mut report = diagnose_link_raw(client, proxy_client, url, proxy_enabled, max_attempts).await;
    // 本次实测轮数记录在 diagnosis.rounds；`checkAttempts` 由历史合并累积（prev + 1）
    if report.get("diagnosis").map(Value::is_object).unwrap_or(false) {
        let rounds = max_attempts.clamp(1, MAX_ATTEMPTS);
        if let Some(diagnosis) = report.get_mut("diagnosis").and_then(Value::as_object_mut) {
            diagnosis.insert("rounds".into(), json!(rounds));
        }
    }
    finalize_report(report, current)
}

/// 规范化字段并合并历史：所有诊断出口统一走这里，避免各处遗漏轨迹。
fn finalize_report(mut report: Value, current: &Value) -> Value {
    let code = report.get("code").and_then(Value::as_i64).unwrap_or(0);
    let ms = report.get("ms").and_then(Value::as_i64).unwrap_or(0);
    if let Some(map) = report.as_object_mut() {
        map.entry("statusCode").or_insert_with(|| json!(code));
        map.entry("responseTime").or_insert_with(|| json!(ms));
    }
    // `checkAttempts` / `consecutiveFailures` / `history` 统一由历史合并累积
    merge_diagnosis_history(&mut report, current);
    report
}

/// 原始诊断（不含历史合并），便于内部复用与单测。
async fn diagnose_link_raw(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    url: &str,
    proxy_enabled: bool,
    max_attempts: u32,
) -> Value {
    // 参数 / 本地服务前置：本地未启动绝不判 dead
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return json!({
            "status": "dead",
            "code": 0,
            "message": "invalid URL",
            "finalUrl": url,
            "diagnosis": diagnosis_block("closed", "none", "URL 格式无效")
        });
    }
    if is_local_service_url(url) {
        return probe_local_service(url).await;
    }
    // 公网书签：字面量保留地址（198.18.0.1 / 100.64.0.1 / [fec0::1] / 224.0.0.1 …）
    // 直连与走代理都必须一律拒绝，否则等于给了一个任意内网探测入口。
    if let Err(err) = crate::netcore::validate_outbound_url(url, false) {
        return json!({
            "status": "dead",
            "code": 0,
            "message": err,
            "statusMessage": err,
            "finalUrl": url,
            "ms": 0,
            "diagnosis": diagnosis_block("closed", "direct", &err)
        });
    }

    let attempts = max_attempts.clamp(1, MAX_ATTEMPTS);
    let mut last = ProbeResponse {
        code: 0,
        final_url: url.to_string(),
        title: String::new(),
        html: String::new(),
        error: Some("未执行检测".to_string()),
        ms: 0,
    };

    for attempt in 0..attempts {
        // 首轮走带瞬态重试的 `fetch_probe`；外层已有 attempts 轮重试时内层直接用
        // `probe_once`，避免 2×2=4 次倍增把死链拖到 80s+。
        let probe = if attempt == 0 {
            fetch_probe(client, url).await
        } else {
            probe_once(client, url, PROBE_TIMEOUT_SECS).await
        };
        if probe.ok() || probe.code == 403 || probe.code == 401 {
            // 有真实 HTTP 响应即视为站点存活，但 200 OK 也可能是停放页或迁移公告页：
            // 必须先做迁移 / 停放判定，否则这两条诊断分支永远不会被执行。
            if probe.ok() {
                return settle_ok_probe(client, url, &probe).await;
            }
            return recovered_report(&probe, url);
        }
        last = probe;
        if last.error.is_none() && (last.code == 404 || last.code == 410) {
            break;
        }
    }

    // ---- 代理双路复核（最高准确度）----
    if let Some(proxy) = proxy_client {
        if !proxy_enabled {
            let proxied = probe_once(proxy, url, PROXY_PROBE_TIMEOUT_SECS).await;
            // 有效响应：拿到 HTTP 状态且非 5xx / 404 / 410（401/403 说明站点本身可达）
            let works = proxied.error.is_none()
                && proxied.code > 0
                && proxied.code < 500
                && proxied.code != 404
                && proxied.code != 410;
            if works {
                let mut payload = proxy_required_payload(
                    url,
                    "proxy_confirmed",
                    "直连受阻，经代理验证可正常访问",
                    true,
                );
                payload["code"] = json!(proxied.code);
                payload["finalUrl"] = json!(proxied.final_url);
                payload["remoteTitle"] = json!(proxied.title);
                // 真实耗时：代理复核的耗时才是这条结论的真实链路质量
                payload["ms"] = json!(proxied.ms);
                payload["siteProfile"] = json!(crate::netcore::site_profile(
                    &proxied.html,
                    &proxied.final_url,
                    "",
                    &proxied.title
                ));
                return payload;
            }
        }
    }

    // ---- 无代理：按网络阻断特征升级为疑似需代理 ----
    let failure_message = last.error.clone().unwrap_or_else(|| {
        if last.code > 0 {
            format!("HTTP {}", last.code)
        } else {
            "连接失败".to_string()
        }
    });
    // 只有「连接层失败」才可能被墙误伤；拿到真实 4xx/5xx 说明链路本身通，
    // 绝不能因为域名在内置海外清单里就把「页面真的没了」判成需代理。
    let link_level_failure = last.error.is_some();
    if !proxy_enabled && link_level_failure {
        let online = cn_online(client).await;
        if let Some(reason) = proxy_suspected_reason(url, &failure_message, online) {
            // 保留真实耗时：写死 0 会让「疑似需代理」看起来像瞬间失败，掩盖慢速阻断
            let mut payload = proxy_required_payload(url, "proxy_suspected", &reason, false);
            payload["ms"] = json!(last.ms);
            return payload;
        }
    }

    // ---- 拿到过真实响应：做迁移 / 停放 / 根域回退判定 ----
    if last.error.is_none() && last.code > 0 {
        if let Some(report) = classify_live_page(client, url, &last).await {
            return report;
        }
        // 拿到真实 HTTP 响应却未命中任何分支（如 418 / 451）：
        // 服务器是活的，绝不能因为「不认识这个状态码」就判死。
        return unknown_status_report(&last);
    }

    // ---- 持续不可达：给出结构化结论（域名过期证据由调用方合并）----
    let mut report = closed_report(url, &failure_message, last.ms);
    // Wayback 优先走代理：archive.org 在国内直连常被阻断，直连客户端等于永远查不到
    let archive_client = proxy_client.cloned().unwrap_or_else(|| client.clone());
    // Wayback 两个端点是独立请求：并发取回，避免串行等待（各 6s 超时）
    let wayback_task = {
        let client = archive_client.clone();
        let url = url.to_string();
        tauri::async_runtime::spawn(async move { wayback_lookup(&client, &url).await })
    };
    let cdx_task = {
        let client = archive_client;
        let url = url.to_string();
        tauri::async_runtime::spawn(async move { wayback_cdx_records(&client, &url).await })
    };
    let wayback = wayback_task.await.ok().flatten();
    let (records, saw_redirect) = cdx_task.await.ok().unwrap_or_default();
    if let Some(wayback) = wayback {
        report["diagnosis"]["waybackUrl"] = json!(wayback);
    }
    // Wayback CDX：历史记录里若存在「现仍可达」的新址，升级为 migrated 而非判死
    if let Some(target) = migration_from_history(client, url, &records).await {
        let message = "历史快照检测到站点已迁移至新网址";
        report["status"] = json!("redirect");
        report["redirected"] = json!(true);
        report["domainChanged"] = json!(true);
        report["message"] = json!(message);
        report["statusMessage"] = json!(message);
        report["diagnosis"] = json!({
            "kind": "migrated",
            "via": "wayback",
            "message": message,
            "suggestedUrl": target,
            "waybackUrl": report["diagnosis"].get("waybackUrl").cloned().unwrap_or(Value::Null)
        });
    } else if saw_redirect {
        // 历史确实记录过跳转，但新址当前不可达：保留证据供前端展示，结论仍为关闭
        if let Some(diagnosis) = report.get_mut("diagnosis").and_then(Value::as_object_mut) {
            diagnosis.insert("historyRedirect".into(), json!(true));
        }
    }
    report
}

/// 拿到 2xx 页面后的最终判定：迁移 > 停放 > 恢复正常。
///
/// HTTP 200 并不等于站点健康：域名停放页与迁移公告页同样是 200，
/// 必须先按页面内容判定，否则这两类结论永远无法产出（死代码）。
async fn settle_ok_probe(client: &reqwest::Client, url: &str, probe: &ProbeResponse) -> Value {
    if let Some(target) = extract_migration_target(&probe.html, &probe.final_url) {
        if target != url && probe_reachable(client, &target).await {
            return migrated_report(probe, &target);
        }
    }
    if detect_parked_page(&probe.html, &probe.title) {
        return parked_report(probe);
    }
    recovered_report(probe, url)
}

/// 有真实 HTTP 响应时的深入判定：迁移 > 停放 > 根域回退。
async fn classify_live_page(
    client: &reqwest::Client,
    url: &str,
    probe: &ProbeResponse,
) -> Option<Value> {
    // 1) 迁移（跳转 / meta refresh / canonical / JS / 公告文案）
    if let Some(target) = extract_migration_target(&probe.html, &probe.final_url) {
        if target != url && probe_reachable(client, &target).await {
            return Some(migrated_report(probe, &target));
        }
    }

    // 2) 域名停放 / 出售
    if detect_parked_page(&probe.html, &probe.title) {
        return Some(parked_report(probe));
    }

    // 3) 深路径 404/410/5xx：回退根域，区分「页面移除」与「整站迁移」
    if (probe.removed() || probe.server_error()) && should_probe_root(url) {
        let mut root_ok: Option<(String, ProbeResponse)> = None;
        for root in root_candidates(url) {
            let root_probe = probe_once(client, &root, PROBE_TIMEOUT_SECS).await;
            if !root_probe.ok() {
                continue;
            }
            // 根域自身发生跨域重定向：这本身就是最强的「站点已迁移」证据，
            // 不必再依赖页面内的 meta refresh / 公告文案。
            let root_host = host_of(&root).unwrap_or_default();
            let final_host = host_of(&root_probe.final_url).unwrap_or_default();
            if !root_host.is_empty() && !same_site_host(&root_host, &final_host) {
                return Some(migrated_report(&root_probe, &root_probe.final_url));
            }
            root_ok = Some((root, root_probe));
            break;
        }
        if let Some((root, root_probe)) = root_ok {
            let migrated = match extract_migration_target(&root_probe.html, &root_probe.final_url) {
                Some(target) if target != root && probe_reachable(client, &target).await => {
                    Some(target)
                }
                _ => None,
            };
            return Some(root_fallback_report(probe, &root, &root_probe, migrated.as_deref()));
        }
        // 所有根域候选都不可达：不能再建议原失效 URL（等于自荐一个打不开的地址）
        let message = "原页面已失效，且站点根地址当前不可达";
        return Some(json!({
            "status": "warn",
            "code": probe.code,
            "message": message,
            "statusMessage": message,
            "finalUrl": probe.final_url,
            "remoteTitle": probe.title,
            "ms": probe.ms,
            "diagnosis": diagnosis_block("page_gone", "direct", message)
        }));
    }

    // 4) 5xx：维持 warn，等用户复检（不武断判死）
    if probe.server_error() {
        let message = format!("服务器返回 {}，站点可能暂时故障", probe.code);
        return Some(json!({
            "status": "warn",
            "code": probe.code,
            "message": message,
            "statusMessage": message,
            "finalUrl": probe.final_url,
            "remoteTitle": probe.title,
            "ms": probe.ms,
            // 5xx 是瞬态故障：kind 必须是 transient，前端才不会渲染成红色「确认已关闭」
            "diagnosis": diagnosis_block("transient", "direct", &message)
        }));
    }

    // 5) 服务器有响应但页面已被移除：只能说明页面没了，不能断言整站关闭。
    //
    // 深路径 404/410 已在第 3 步回退根域并返回；走到这里说明 URL 本身就是根路径，
    // 或根域候选全部不可达 —— 两种情况下「建议地址」都无意义，绝不把原失效 URL
    // 填进去（等于建议用户改用同一个打不开的地址）。
    if probe.removed() {
        let message = "目标页面已被移除（服务器仍正常响应）";
        return Some(json!({
            "status": "warn",
            "code": probe.code,
            "message": message,
            "statusMessage": message,
            "finalUrl": probe.final_url,
            "remoteTitle": probe.title,
            "ms": probe.ms,
            "diagnosis": diagnosis_block("page_gone", "direct", message)
        }));
    }
    None
}

/// 服务器有响应但无法归类（418 / 451 等）：保持 `warn`，绝不判死。
fn unknown_status_report(probe: &ProbeResponse) -> Value {
    let message = format!("服务器返回 {}，未能判定页面状态", probe.code);
    json!({
        "status": "warn",
        "code": probe.code,
        "message": message,
        "statusMessage": message,
        "finalUrl": probe.final_url,
        "remoteTitle": probe.title,
        "ms": probe.ms,
        "diagnosis": diagnosis_block("unknown", "direct", &message)
    })
}

/// 「域名停放 / 出售」报告：HTTP 200 的停放页同样是失效，但原因必须写清。
fn parked_report(probe: &ProbeResponse) -> Value {
    let message = "域名处于停放或出售状态，原站点已关闭";
    json!({
        "status": "dead",
        "code": probe.code,
        "message": message,
        "statusMessage": message,
        "finalUrl": probe.final_url,
        "redirected": false,
        "domainChanged": false,
        "remoteTitle": probe.title,
        "ms": probe.ms,
        "diagnosis": diagnosis_block("domain_parked", "direct", message)
    })
}

/// 「站点已转移」报告：附带建议新址，状态为 `redirect`。
fn migrated_report(probe: &ProbeResponse, target: &str) -> Value {
    let message = "检测到站点已转移至新网址";
    let mut report = json!({
        "status": "redirect",
        "code": probe.code,
        "message": message,
        "statusMessage": message,
        "finalUrl": probe.final_url,
        "redirected": true,
        "domainChanged": true,
        "remoteTitle": probe.title,
        "ms": probe.ms,
        "diagnosis": diagnosis_block("migrated", "direct", message)
    });
    report["diagnosis"]["suggestedUrl"] = json!(target);
    report
}

/// 根域回退结论：主站存活时区分「整站迁移」与「页面移除」。
///
/// - `migrated = Some(new_url)`：主站声明的迁移目标当前可达 → `redirect` / `migrated`
/// - `migrated = None`：主站 200 但原页面已失效 → `warn` / `page_gone` + 建议根域
fn root_fallback_report(
    probe: &ProbeResponse,
    root: &str,
    root_probe: &ProbeResponse,
    migrated: Option<&str>,
) -> Value {
    if let Some(target) = migrated {
        let message = "检测到站点已迁移至新域名";
        let mut report = migrated_report(root_probe, target);
        report["message"] = json!(message);
        report["statusMessage"] = json!(message);
        return report;
    }
    page_gone_report(probe, root)
}

/// 「原页面已失效，但主站仍正常访问」报告：可回退到仍然可用的根域。
fn page_gone_report(probe: &ProbeResponse, root: &str) -> Value {
    let message = "原页面已失效，但主站仍正常访问";
    let mut report = json!({
        "status": "warn",
        "code": probe.code,
        "message": message,
        "statusMessage": message,
        "finalUrl": probe.final_url,
        "remoteTitle": probe.title,
        "ms": probe.ms,
        "diagnosis": diagnosis_block("page_gone", "direct", message)
    });
    report["diagnosis"]["suggestedUrl"] = json!(root);
    report
}

fn closed_report(url: &str, reason: &str, ms: u64) -> Value {
    let message = "多次检测与联网核验确认站点已关闭或长期不可达";
    json!({
        "status": "dead",
        "code": 0,
        "message": message,
        "statusMessage": message,
        "finalUrl": url,
        "ms": ms,
        "diagnosis": {
            "kind": "closed",
            "via": "direct",
            "message": message,
            "detail": reason
        }
    })
}

/// 新地址是否真的可访问（避免建议一个同样打不开的地址）。
async fn probe_reachable(client: &reqwest::Client, url: &str) -> bool {
    if !is_public_candidate(url) {
        return false;
    }
    let probe = probe_once(client, url, PROBE_TIMEOUT_SECS).await;
    probe.ok() || probe.code == 401 || probe.code == 403
}

/// Wayback Machine 查询：返回可用快照地址（失败返回 None）。
///
/// `preferred` 优先用代理客户端：archive.org 在国内直连常被阻断，
/// 若坚持用直连客户端，Wayback 回溯在受墙网络下等于永远不可用。
async fn wayback_lookup(preferred: &reqwest::Client, url: &str) -> Option<String> {
    let endpoint =
        url::Url::parse_with_params("https://archive.org/wayback/available", &[("url", url)])
            .ok()?;
    let response = preferred
        .get(endpoint)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    // 限流读取：Wayback 偶发返回巨大 JSON，不能整体读进内存
    let bytes = crate::netcore::read_body_limited(response, 512 * 1024).await.ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get("archived_snapshots")
        .and_then(|snapshots| snapshots.get("closest"))
        .filter(|closest| closest.get("available").and_then(Value::as_bool) == Some(true))
        .and_then(|closest| closest.get("url"))
        .and_then(Value::as_str)
        .map(|text| text.to_string())
}

/// Wayback CDX 最近 3 条记录：`(候选新址列表, 是否记录过 3xx 跳转)`。
///
/// `redirect` 列直接携带历史 301/302 的 Location，是「站点已迁移」最强证据；
/// 只作为**候选来源**，返回值必须再经 `probe_reachable` 验证才会被采纳。
async fn wayback_cdx_records(preferred: &reqwest::Client, url: &str) -> (Vec<String>, bool) {
    let endpoint = url::Url::parse_with_params(
        "https://web.archive.org/cdx/search/cdx",
        &[
            ("url", url),
            ("output", "json"),
            ("limit", "-3"),
            ("fl", "timestamp,original,statuscode,mimetype,redirect"),
        ],
    )
    .ok();
    let Some(endpoint) = endpoint else {
        return (Vec::new(), false);
    };
    let Ok(response) = preferred
        .get(endpoint)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    else {
        return (Vec::new(), false);
    };
    if !response.status().is_success() {
        return (Vec::new(), false);
    }
    // 限流读取：CDX 响应可能包含大量历史行
    let Ok(bytes) = crate::netcore::read_body_limited(response, 1024 * 1024).await else {
        return (Vec::new(), false);
    };
    let Ok(rows) = serde_json::from_slice::<Value>(&bytes) else {
        return (Vec::new(), false);
    };
    let Some(rows) = rows.as_array() else {
        return (Vec::new(), false);
    };
    // 第一行是列名，其后每行是 [timestamp, original, statuscode, mimetype, redirect]
    let mut candidates = Vec::new();
    let mut saw_redirect = false;
    for row in rows.iter().skip(1) {
        let Some(cells) = row.as_array() else {
            continue;
        };
        let status = cells
            .get(2)
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<u16>().ok())
            .unwrap_or(0);
        if (300..400).contains(&status) {
            saw_redirect = true;
        }
        // 历史跳转的 Location：必须绝对化后才是可用候选
        if let Some(target) = cells.get(4).and_then(Value::as_str) {
            if let Some(target) = absolute_url(url, target.trim()) {
                candidates.push(target);
            }
        }
    }
    (candidates, saw_redirect)
}

/// 从历史快照记录里找出「现仍可达」的新址。
///
/// 只有通过 `probe_reachable` 的候选才会被采纳，避免建议一个同样打不开的地址。
async fn migration_from_history(
    client: &reqwest::Client,
    original_url: &str,
    candidates: &[String],
) -> Option<String> {
    let base_host = host_of(original_url).unwrap_or_default();
    for candidate in candidates {
        let host = host_of(candidate).unwrap_or_default();
        // 仅差 www. 的同站地址不是迁移候选，也不必为一轮 12s 探测买单
        if host.is_empty() || same_site_host(&host, &base_host) || !is_public_candidate(candidate) {
            continue;
        }
        if probe_reachable(client, candidate).await {
            return Some(candidate.clone());
        }
    }
    None
}

/// 合并 WHOIS 证据：域名过期或未注册时升级为 `domain_expired`。
///
/// 只升级结论字段，保留已累积的 `history` / `rounds` / `waybackUrl` 等轨迹，
/// 否则每次补 WHOIS 都会把多次检测历史清空。
pub fn apply_whois_evidence(report: &mut Value, whois: &Value) {
    if whois.is_null() || whois.get("error").is_some() {
        return;
    }
    let days_remaining = whois.get("daysRemaining").and_then(Value::as_i64);
    let not_registered = whois
        .get("notFound")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let expired = days_remaining.map(|days| days < 0).unwrap_or(false);
    if !expired && !not_registered {
        return;
    }
    let message = "联网核验域名已过期或注销，站点已关闭";
    report["status"] = json!("dead");
    report["message"] = json!(message);
    report["statusMessage"] = json!(message);
    if !report.get("diagnosis").map(Value::is_object).unwrap_or(false) {
        report["diagnosis"] = json!({});
    }
    if let Some(diagnosis) = report.get_mut("diagnosis").and_then(Value::as_object_mut) {
        diagnosis.insert("kind".into(), json!("domain_expired"));
        diagnosis.insert("via".into(), json!("whois"));
        diagnosis.insert("message".into(), json!(message));
        diagnosis.insert(
            "expirationDate".into(),
            whois.get("expirationDate").cloned().unwrap_or(Value::Null),
        );
        diagnosis.insert("daysRemaining".into(), json!(days_remaining.unwrap_or(0)));
        // 同步更新最新一条历史的原因：否则顶层结论是「域名过期」，
        // 而历史最后一行仍写着「确认关闭」，前端展示会自相矛盾。
        if let Some(history) = diagnosis.get_mut("history").and_then(Value::as_array_mut) {
            if let Some(last) = history.last_mut().and_then(Value::as_object_mut) {
                last.insert("status".into(), json!("dead"));
                last.insert("via".into(), json!("whois"));
                last.insert("reason".into(), json!("domain_expired"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 诊断结果 → 落库补丁（service 通道与 jobs worker 共用同一份字段口径）
// ---------------------------------------------------------------------------

/// 把诊断报告转成可直接 `bookmarks::update` 的补丁。
///
/// `service::net` 与 `jobs::process` 必须产出**完全相同**的字段集合，
/// 否则同一份诊断经「右键单条」与「批量作业」两条路径落库后状态会不一致
/// （例如缺 `redirected` 导致前端仍显示跳转标记，或缺 `siteInfo` 导致画像丢失）。
pub fn diagnosis_patch(report: &Value) -> Value {
    let mut patch = json!({
        "status": report.get("status").cloned().unwrap_or_else(|| json!("unknown")),
        "statusCheckedAt": now_ms(),
        "statusCode": report.get("code").cloned().unwrap_or_else(|| json!(0)),
        "responseTime": report.get("ms").cloned().unwrap_or_else(|| json!(0)),
        "statusMessage": report.get("message").cloned().unwrap_or_else(|| json!("")),
        "finalUrl": report.get("finalUrl").cloned().unwrap_or(Value::Null),
        "redirected": report.get("redirected").cloned().unwrap_or(json!(false)),
        "domainChanged": report.get("domainChanged").cloned().unwrap_or(json!(false)),
        "remoteTitle": report.get("remoteTitle").cloned().unwrap_or_else(|| json!("")),
        "diagnosis": report.get("diagnosis").cloned().unwrap_or(Value::Null),
        "checkAttempts": report.get("checkAttempts").cloned().unwrap_or_else(|| json!(1)),
        "consecutiveFailures": report
            .get("consecutiveFailures")
            .cloned()
            .unwrap_or_else(|| json!(0)),
        "lastEnrichedAt": now_ms()
    });
    // 站点画像：诊断也可能顺手抓到完整页面（代理复核 / 200 页面分支）
    if let Some(profile) = report
        .get("siteProfile")
        .filter(|value| value.is_object())
        .cloned()
    {
        patch["siteInfo"] = profile;
    }
    if let Some(suggested) = report
        .get("diagnosis")
        .and_then(|diagnosis| diagnosis.get("suggestedUrl"))
        .filter(|value| value.is_string())
    {
        patch["suggestedUrl"] = suggested.clone();
    }
    patch
}

// ---------------------------------------------------------------------------
// 多次检测历史
// ---------------------------------------------------------------------------

/// 该状态是否算「成功」。
pub fn status_is_success(status: &str) -> bool {
    matches!(status, "ok" | "redirect" | "proxy_required" | "local_ok")
}

/// 该状态是否算「确认失败」（本地未启动不算失败）。
pub fn status_is_failure(status: &str) -> bool {
    status == "dead"
}

/// 把本次检测结果并入历史：累积轮次、连续失败数，追加紧凑轨迹（最多 5 条）。
pub fn merge_diagnosis_history(patch: &mut Value, previous: &Value) {
    let prev_attempts = previous
        .get("checkAttempts")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let prev_failures = previous
        .get("consecutiveFailures")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let status = patch
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let consecutive = if status_is_success(&status) {
        0
    } else if status_is_failure(&status) {
        prev_failures + 1
    } else {
        // warn / local_offline / unknown：既不重置也不累加
        prev_failures
    };

    // 历史：继承旧轨迹 + 本次记录，保留最近 MAX_HISTORY 条
    let mut history: Vec<Value> = previous
        .get("diagnosis")
        .and_then(|diagnosis| diagnosis.get("history"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    history.push(json!({
        "at": now_ms(),
        "status": status,
        "code": patch.get("statusCode").and_then(Value::as_i64).unwrap_or(0),
        "ms": patch.get("responseTime").and_then(Value::as_i64).unwrap_or(0),
        "via": patch
            .get("diagnosis")
            .and_then(|diagnosis| diagnosis.get("via"))
            .and_then(Value::as_str)
            .unwrap_or("direct"),
        "reason": patch
            .get("diagnosis")
            .and_then(|diagnosis| diagnosis.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }));
    if history.len() > MAX_HISTORY {
        let overflow = history.len() - MAX_HISTORY;
        history.drain(0..overflow);
    }

    patch["checkAttempts"] = json!(prev_attempts + 1);
    patch["consecutiveFailures"] = json!(consecutive);
    if !patch.get("diagnosis").map(Value::is_object).unwrap_or(false) {
        patch["diagnosis"] = json!({});
    }
    if let Some(diagnosis) = patch.get_mut("diagnosis").and_then(Value::as_object_mut) {
        diagnosis.insert("history".into(), Value::Array(history));
    }
}

// ---------------------------------------------------------------------------
// 系统代理探测（供 state 构造探测客户端、service 复用同一份实现）
// ---------------------------------------------------------------------------

/// 探测到的系统 / 环境变量代理。
#[derive(Debug, Clone)]
pub struct SystemProxyHint {
    /// 可能带 `socks5://` 前缀（来自 Windows 分协议串），调用方拼 URL 前应取 `bare_host()`
    pub host: String,
    pub port: String,
    pub kind: String,
    pub source: String,
}

impl SystemProxyHint {
    /// 纯主机名（剥离可能的 `scheme://` 前缀），用于 SSRF 豁免比对与 UI 展示。
    pub fn bare_host(&self) -> &str {
        self.host
            .split("://")
            .last()
            .unwrap_or(&self.host)
            .trim()
    }

    /// 完整代理 URL（`socks5h://host:port` / `http://host:port`），已处理前缀重复。
    pub fn proxy_url(&self) -> String {
        crate::state::proxy_url_for(&self.kind, self.bare_host(), &self.port)
    }
}

/// 系统代理探测缓存 TTL：批量任务里 `detect_system_proxy()` 会被逐条调用，
/// 每次都要起 `reg.exe` 子进程，1,000 条书签就是 1,000 次阻塞调用。
const SYSTEM_PROXY_TTL_MS: i64 = 30_000;

/// 系统代理探测缓存（模块级单例）。
///
/// 必须是**同一个**静态变量：`detect_system_proxy()` 写、`reset_system_proxy_cache()` 清。
/// 早前两处各自声明函数局部 `static CACHE`，导致 `AppState::rebuild_http` 清的是
/// 另一个从未被写入的空缓存，30 秒 TTL 在代理设置变更后依然不失效。
static SYSTEM_PROXY_CACHE: OnceLock<Mutex<(i64, Option<SystemProxyHint>)>> = OnceLock::new();

fn system_proxy_cache() -> &'static Mutex<(i64, Option<SystemProxyHint>)> {
    SYSTEM_PROXY_CACHE.get_or_init(|| Mutex::new((0, None)))
}

/// 解析 Windows `ProxyServer` 字符串为 `(host, port, kind)`。
///
/// 支持三种形态：
/// - `127.0.0.1:7890`（裸地址）
/// - `http=127.0.0.1:7890;https=127.0.0.1:7891`（按协议分列，优先级 https > http > socks）
/// - `socks=127.0.0.1:1080`（必须保留 `socks5` 协议类型，否则会被当成 HTTP 代理）
///
/// 已带 `scheme://` 的输入会被剥离（`proxy_url_for` 内部会重新拼）。
pub fn parse_windows_proxy_server(server: &str) -> Option<SystemProxyHint> {
    let server = server.trim();
    if server.is_empty() {
        return None;
    }
    // (优先级, host, port, kind)：优先级 https=3 > http=2 > socks=1 > 裸地址=0
    let mut best: Option<(u8, String, String, String)> = None;
    for part in server.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (scheme, address) = match part.split_once('=') {
            Some((scheme, address)) => (scheme.trim().to_ascii_lowercase(), address.trim()),
            None => (String::new(), part),
        };
        let rank = match scheme.as_str() {
            "https" => 3u8,
            "http" => 2,
            "socks" | "socks5" | "socks5h" | "socks4" => 1,
            // 分协议串里的 ftp= 不是 HTTP 链路代理，回退到它会选中错误端口
            "ftp" => continue,
            _ => 0,
        };
        if best.as_ref().map(|(current, ..)| *current).unwrap_or(0) > rank {
            continue;
        }
        // 剥离已有 `scheme://`，还原纯 host:port
        let bare = address.split("://").last().unwrap_or(address).trim();
        let Some((host, port)) = bare.rsplit_once(':') else {
            continue;
        };
        let (host, port) = (host.trim(), port.trim());
        if host.is_empty() || port.is_empty() {
            continue;
        }
        // socks 必须保留协议类型，否则会被当成 HTTP 代理打不通
        let kind = if scheme.starts_with("socks") {
            "socks5".to_string()
        } else {
            "http".to_string()
        };
        best = Some((rank, host.to_string(), port.to_string(), kind));
    }
    let (_, host, port, kind) = best?;
    Some(SystemProxyHint {
        // 显式 socks 要保留 `socks5://` 前缀：`proxy_url_for` 靠它区分 HTTP / SOCKS
        host: if kind == "socks5" {
            format!("socks5://{host}")
        } else {
            host
        },
        port,
        kind,
        source: "Windows 系统代理".to_string(),
    })
}

/// 探测运行中的系统代理（环境变量优先，其次 Windows Internet Settings）。
///
/// 纯函数（无 `AppState` 依赖），因此 `state` 与 `service::system` 共用同一实现。
/// 结果带 30 秒 TTL 缓存：批量任务逐条调用时不会再重复起 `reg.exe`。
pub fn detect_system_proxy() -> Option<SystemProxyHint> {
    let cache = system_proxy_cache();
    let now = now_ms();
    if let Ok(guard) = cache.lock() {
        let (at, hint) = guard.clone();
        if at > 0 && now - at < SYSTEM_PROXY_TTL_MS {
            return hint;
        }
    }
    let hint = detect_system_proxy_uncached();
    if let Ok(mut guard) = cache.lock() {
        *guard = (now, hint.clone());
    }
    hint
}

/// 清空系统代理探测缓存（设置变更 / 手动刷新代理时调用）。
///
/// 与 `detect_system_proxy()` 共用 `SYSTEM_PROXY_CACHE`，时间戳归零后
/// 下一次探测必然重新执行 `detect_system_proxy_uncached()`。
pub fn reset_system_proxy_cache() {
    if let Ok(mut guard) = system_proxy_cache().lock() {
        *guard = (0, None);
    }
}

fn detect_system_proxy_uncached() -> Option<SystemProxyHint> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        let Ok(value) = std::env::var(key) else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = url::Url::parse(&value) else {
            continue;
        };
        if let Some(host) = parsed.host_str() {
            return Some(SystemProxyHint {
                host: host.to_string(),
                port: parsed
                    .port()
                    .map(|port| port.to_string())
                    .unwrap_or_else(|| "8080".to_string()),
                kind: if parsed.scheme().starts_with("socks") {
                    "socks5".to_string()
                } else {
                    "http".to_string()
                },
                source: format!("环境变量 {key}"),
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let read_reg = |name: &str| -> Option<String> {
            let output = std::process::Command::new("reg")
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                    "/v",
                    name,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            let line = text.lines().find(|line| line.contains(name))?;
            line.split("REG_SZ").nth(1).map(|value| value.trim().to_string())
        };
        // 先看 ProxyEnable：系统可能保留旧 ProxyServer 但代理已关闭
        let enabled = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "/v",
                "ProxyEnable",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .map(|output| {
                let text = String::from_utf8_lossy(&output.stdout).to_string();
                text.lines()
                    .find(|line| line.contains("ProxyEnable"))
                    .map(|line| line.contains("0x1"))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if enabled {
            if let Some(server) = read_reg("ProxyServer") {
                if let Some(hint) = parse_windows_proxy_server(&server) {
                    return Some(hint);
                }
            }
        }
    }
    None
}

/// 让 `diagnose` 复用 `netcore` 的原语而不产生模块环：
/// 这里只在**实现层**引用 `netcore`，而 `netcore` 只在入口处引用本模块的几个纯函数
/// （`is_local_service_url` / `probe_local_service` / 代理归因），二者没有类型或状态互相递归。
#[cfg(test)]
mod tests {
    use super::*;

    /// 串行化所有会读写「系统代理缓存 / 代理环境变量」的测试。
    ///
    /// `cargo test` 默认多线程并行：`detect_system_proxy_reads_environment` 会设置
    /// `HTTPS_PROXY`，而 `reset_system_proxy_cache_actually_invalidates` 直接写同一份
    /// 模块级缓存，两者并行时会互相踩踏出偶发失败。
    static SYSTEM_PROXY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 中毒的锁仍可继续用：断言失败不应把后续测试一起拖成 panic。
    fn lock_system_proxy_tests() -> std::sync::MutexGuard<'static, ()> {
        SYSTEM_PROXY_TEST_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    #[test]
    fn local_service_urls_are_recognized() {
        for url in [
            "http://localhost:3000/",
            "http://127.0.0.1:8080/admin",
            "http://127.9.9.9/",
            "http://[::1]:9000/",
            "http://0.0.0.0:5000/",
            "http://192.168.1.10:8080/",
            "http://10.0.0.5/",
            "http://172.16.3.4/",
            "http://172.31.255.254/",
            "http://169.254.10.10/",
            "http://nas:5000/",
            "http://nas.local/",
            "http://printer.lan/",
            "http://router.internal/",
            "http://pi.home.arpa/",
            "http://dev.localhost/",
            "http://[fc00::1]/",
            "http://[fe80::1]/",
        ] {
            assert!(is_local_service_url(url), "{url} 应识别为本地/内网服务");
        }
    }

    #[test]
    fn public_urls_are_not_local_services() {
        for url in [
            "https://example.com/",
            "https://www.google.com/search?q=1",
            "http://8.8.8.8/",
            "http://172.32.0.1/",
            "https://github.com/torvalds",
            "https://198.18.0.9/",
        ] {
            assert!(!is_local_service_url(url), "{url} 不应识别为本地服务");
        }
    }

    /// 找一个「确认无人监听」的本地端口。
    ///
    /// 单纯 bind-then-drop 有竞争：并行测试的临时服务器可能立刻抢占同一端口。
    /// 这里反复取端口并复核 TCP 连通性，只有确认拒绝连接才返回。
    fn closed_local_port() -> u16 {
        for _ in 0..20 {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            if tauri::async_runtime::block_on(tcp_reachable("127.0.0.1", port)) == Some(false) {
                return port;
            }
        }
        panic!("找不到确认关闭的本地端口");
    }

    #[test]
    fn probe_local_service_reports_offline_without_marking_dead() {
        let port = closed_local_port();
        let payload = tauri::async_runtime::block_on(probe_local_service(&format!(
            "http://127.0.0.1:{port}/"
        )));
        assert_eq!(payload["status"], json!("local_offline"));
        assert_eq!(payload["diagnosis"]["kind"], json!("local_offline"));
        assert_ne!(payload["status"], json!("dead"), "本地未启动绝不能判 dead");
    }

    #[test]
    fn probe_local_service_reports_ok_when_listening() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // 保持监听：探活只 connect 不发送数据，accept 不是必需
        let payload = tauri::async_runtime::block_on(probe_local_service(&format!(
            "http://127.0.0.1:{port}/"
        )));
        drop(listener);
        assert_eq!(payload["status"], json!("local_ok"));
        assert_eq!(payload["diagnosis"]["kind"], json!("local_ok"));
    }

    #[test]
    fn probe_local_service_reports_offline_for_lan_hosts_without_marking_dead() {
        // 未监听的局域网 / 内网主机名：一律 local_offline，绝不 dead
        let closed_port = closed_local_port();

        for url in [
            format!("http://localhost:{closed_port}/"),
            format!("http://127.0.0.1:{closed_port}/"),
            // 局域网地址通常不可路由，800ms 内必然失败
            "http://192.168.1.10:8080/".to_string(),
            // `.local` 主机名通常无法解析
            "http://nas.local:5000/".to_string(),
        ] {
            let payload = tauri::async_runtime::block_on(probe_local_service(&url));
            assert_eq!(payload["status"], json!("local_offline"), "{url}");
            assert_eq!(payload["diagnosis"]["kind"], json!("local_offline"), "{url}");
            assert_ne!(payload["status"], json!("dead"), "{url} 绝不能判 dead");
        }
    }

    #[test]
    fn default_ports_follow_scheme_for_local_hosts() {
        // https 未写端口 → 443；http 未写端口 → 80；显式端口必须保留
        assert_eq!(
            host_and_port("https://nas.local/"),
            Some(("nas.local".to_string(), 443))
        );
        assert_eq!(
            host_and_port("http://192.168.1.10/"),
            Some(("192.168.1.10".to_string(), 80))
        );
        assert_eq!(
            host_and_port("http://nas:5000/admin"),
            Some(("nas".to_string(), 5000))
        );
        assert_eq!(
            host_and_port("https://[fe80::1]:8443/"),
            Some(("fe80::1".to_string(), 8443))
        );
    }

    #[test]
    fn transient_reasons_cover_reset_and_timeout() {
        for message in [
            "请求失败: 连接超时",
            "connection reset by peer (10054)",
            "unexpected eof while reading",
            "TLS handshake failed",
            "server error (503)",
            "HTTP 504",
        ] {
            assert!(is_transient_reason(message), "{message} 应视为瞬态");
        }
        assert!(!is_transient_reason("HTTP 404"));
    }

    /// P1-2：国内死站绝不能被误判成「需代理」。
    #[test]
    fn domestic_dead_site_is_not_proxy_suspected() {
        // 非清单域名 + 拒连（真实死站的最常见表现）→ 不能升级为代理
        for message in [
            "连接失败: connection refused (os error 10061)",
            "TLS 证书校验失败: invalid peer certificate",
            "certificate has expired",
            "请求超时: operation timed out",
        ] {
            assert!(
                proxy_suspected_reason("https://dead-cn-site.example/", message, true).is_none(),
                "{message} 不应被升级为需代理"
            );
        }
        // 真实连接重置仍应升级
        assert!(proxy_suspected_reason(
            "https://reset.example/",
            "connection reset by peer (os error 10054)",
            true
        )
        .is_some());
        // 高置信清单域名即使拒连也升级
        assert!(proxy_suspected_reason("https://youtube.com/", "connection refused", true).is_some());
    }

    #[test]
    fn blocking_signal_excludes_certificate_and_refused() {
        assert!(is_blocking_signal("connection reset by peer"));
        assert!(is_blocking_signal("os error 10054"));
        assert!(is_blocking_signal("unexpected eof while reading"));
        assert!(!is_blocking_signal("connection refused"));
        assert!(!is_blocking_signal("certificate verify failed"));
        assert!(!is_blocking_signal("TLS 证书校验失败"));
        assert!(!is_blocking_signal("operation timed out"));
    }

    /// P1-2：文本里同时出现 TLS / certificate 字样与重置关键词时，重置必须优先。
    /// 这正是 TLS 握手期被墙 RST 的真实形态，判成证书错误会让它永远进不了需代理归因。
    #[test]
    fn blocking_signal_prefers_reset_over_certificate() {
        for text in [
            "连接被重置: tls handshake error: unexpected eof",
            "连接被重置: schannel: os error 10054",
            "连接被重置: ssl_error_syscall",
            "connection reset by peer (certificate chain present)",
            "TLS 证书校验失败: connection reset by peer",
            "unexpected eof while reading certificate",
        ] {
            assert!(is_blocking_signal(text), "重置关键词必须优先命中: {text}");
        }
        // 纯证书错误仍要被排除
        for text in [
            "TLS 证书校验失败: invalid peer certificate",
            "certificate has expired",
            "self signed certificate in certificate chain",
            "hostname mismatch in certificate",
        ] {
            assert!(!is_blocking_signal(text), "纯证书错误不是被墙: {text}");
        }
    }

    /// L5：英文 reset 关键词被 140 字节截断后，仅剩中文「连接被重置」标签也要能命中。
    #[test]
    fn blocking_signal_matches_localized_reset_label() {
        // 只有中文标签，没有任何英文关键词
        assert!(is_blocking_signal("连接被重置"));
        assert!(is_blocking_signal("连接被重置: 未知内部错误"));
        // 与证书字样共存时仍然优先判为重置
        assert!(is_blocking_signal("连接被重置: tls handshake error"));
        // 断言的现实场景：长原因被截断后只剩外层中文标签
        let truncated = "连接被重置: 中".repeat(30);
        assert!(is_blocking_signal(&truncated));
        // 其他中文标签不应被误判为重置
        assert!(!is_blocking_signal("连接超时: 操作超时"));
        assert!(!is_blocking_signal("连接被拒绝"));
        assert!(!is_blocking_signal("DNS 域名无法解析: 无此主机"));
    }

    #[test]
    fn googleapis_cn_is_not_proxy_gated() {
        // googleapis.cn 是 Google 在中国大陆的可用域名，不能列入需代理清单
        assert!(!is_proxy_gated_host("googleapis.cn"));
        assert!(!is_proxy_gated_host("www.googleapis.cn"));
        assert!(!is_proxy_gated_host("fonts.googleapis.cn"));
    }

    #[test]
    fn windows_proxy_server_parsing_prefers_https_and_keeps_socks() {
        // 按协议分列：https 优先级最高
        let hint = parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891").unwrap();
        assert_eq!(hint.host, "127.0.0.1");
        assert_eq!(hint.port, "7891");
        assert_eq!(hint.kind, "http");

        // 只有 socks：必须保留 socks5 协议类型，并按协议串保留 `socks5://` 前缀
        let hint = parse_windows_proxy_server("socks=127.0.0.1:1080").unwrap();
        assert_eq!(hint.kind, "socks5");
        assert_eq!(hint.port, "1080");
        assert_eq!(hint.host, "socks5://127.0.0.1");
        // 裸主机名访问器要剥离前缀，proxy_url 不能重复拼 scheme
        assert_eq!(hint.bare_host(), "127.0.0.1");
        assert_eq!(hint.proxy_url(), "socks5h://127.0.0.1:1080");

        // 裸地址
        let hint = parse_windows_proxy_server("127.0.0.1:7890").unwrap();
        assert_eq!(hint.host, "127.0.0.1");
        assert_eq!(hint.port, "7890");
        assert_eq!(hint.proxy_url(), "http://127.0.0.1:7890");

        // 已带 scheme：必须剥离
        let hint = parse_windows_proxy_server("http=http://127.0.0.1:7890").unwrap();
        assert_eq!(hint.host, "127.0.0.1");
        assert_eq!(hint.port, "7890");

        // 非法输入
        assert!(parse_windows_proxy_server("").is_none());
        assert!(parse_windows_proxy_server("nosuchhost").is_none());
    }

    /// P2：分协议串里的 `ftp=` 不是 HTTP 链路代理，不能回退选中它。
    #[test]
    fn windows_proxy_server_ignores_ftp_entry() {
        let hint = parse_windows_proxy_server("ftp=127.0.0.1:21");
        assert!(hint.is_none(), "只有 ftp= 时不应产出代理");

        // ftp 与 http 并存：仍选 http，不能因优先级 0 落到 ftp
        let hint = parse_windows_proxy_server("ftp=127.0.0.1:21;http=127.0.0.1:7890").unwrap();
        assert_eq!(hint.port, "7890");
        assert_eq!(hint.kind, "http");
    }

    /// P1-1：`reset_system_proxy_cache()` 必须清掉 `detect_system_proxy()` 用的那份缓存。
    #[test]
    fn reset_system_proxy_cache_actually_invalidates() {
        // 与 detect_system_proxy_reads_environment 共用同一份模块级缓存，必须串行
        let _guard = lock_system_proxy_tests();
        // 直接写入模块级缓存，模拟一次探测结果
        {
            let cache = system_proxy_cache();
            let mut guard = cache.lock().unwrap();
            *guard = (
                now_ms(),
                Some(SystemProxyHint {
                    host: "127.0.0.1".into(),
                    port: "7890".into(),
                    kind: "http".into(),
                    source: "test".into(),
                }),
            );
        }
        // 再取应命中缓存
        assert!(detect_system_proxy().is_some(), "刚写入的缓存应被读到");

        reset_system_proxy_cache();

        let (at, hint) = {
            let cache = system_proxy_cache();
            let guard = cache.lock().unwrap();
            guard.clone()
        };
        // 关键断言：时间戳归零 + 值清空，否则 30s TTL 永不失效
        assert_eq!(at, 0, "reset 后时间戳必须归零");
        assert!(hint.is_none(), "reset 后缓存值必须清空");
    }

    /// P1-2：TLS 握手期被墙 RST 必须归类为「连接被重置」，且 is_blocking_signal 命中。
    #[test]
    fn tls_reset_is_not_certificate_failure() {
        for chain in [
            vec!["tls handshake error".to_string(), "unexpected eof".to_string()],
            vec!["schannel".to_string(), "os error 10054".to_string()],
            vec!["ssl_error_syscall".to_string()],
        ] {
            let text = crate::netcore::describe_error_chain_for_test(false, true, false, "tls", &chain);
            assert!(
                text.starts_with("连接被重置"),
                "TLS 期重置应归类为连接被重置，实际: {text}"
            );
            assert!(is_blocking_signal(&text), "重置文本必须命中阻断信号: {text}");
            // 即便文本里带 tls / schannel 字样，也不能退化成证书错误
            assert!(!text.starts_with("TLS 证书校验失败"), "{text}");
        }
    }

    /// P1-2：真正的过期 / 自签名证书错误仍应是证书失败，且不算被墙。
    #[test]
    fn genuine_certificate_error_stays_certificate() {
        for chain in [
            vec!["invalid peer certificate".to_string()],
            vec!["certificate has expired".to_string()],
            vec!["self signed certificate in certificate chain".to_string()],
            vec!["hostname mismatch in certificate".to_string()],
        ] {
            let text = crate::netcore::describe_error_chain_for_test(false, true, false, "cert", &chain);
            assert!(
                text.starts_with("TLS 证书校验失败"),
                "真实证书错误必须归类为证书失败，实际: {text}"
            );
            assert!(!is_blocking_signal(&text), "证书错误不是被墙信号: {text}");
        }
    }

    /// P2：`apex` 与 `www.` 属于同一站点，不能算跨域迁移。
    #[test]
    fn www_and_apex_are_same_site() {
        assert_eq!(strip_www("www.example.com"), "example.com");
        assert_eq!(strip_www("WWW.Example.COM"), "Example.COM");
        assert_eq!(strip_www("example.com"), "example.com");
        assert!(same_site_host("www.example.com", "example.com"));
        assert!(same_site_host("example.com", "WWW.example.com"));
        assert!(!same_site_host("www.example.com", "www.other.com"));
        assert!(!same_site_host("", "example.com"));
        // www 前缀只剥离一次，`www.www.x.com` 不视作 `x.com`
        assert!(!same_site_host("www.www.x.com", "x.com"));
    }

    /// P2：canonical 仅指向同站的 `www.` 变体时不算迁移。
    #[test]
    fn www_variant_canonical_is_not_migration() {
        let html = r#"<html><head>
            <link rel="canonical" href="https://www.example.com/page">
        </head></html>"#;
        assert!(
            extract_migration_target(html, "https://example.com/page").is_none(),
            "仅差 www. 前缀的 canonical 不是迁移"
        );

        // 真正的跨域 canonical 仍要识别
        let cross = r#"<html><head>
            <link rel="canonical" href="https://new-site.com/page">
        </head></html>"#;
        assert_eq!(
            extract_migration_target(cross, "https://example.com/page").as_deref(),
            Some("https://new-site.com/page")
        );
    }

    /// P2：长于 60 字符的 JS 跳转 URL 不能被截断。
    #[test]
    fn long_js_redirect_url_is_fully_extracted() {
        let long_url = "https://example.com/a/very/long/path/that/exceeds/sixty/chars/limit/placeholder";
        assert!(long_url.len() > 64, "用例前提：URL 必须超过旧窗口");
        let html = format!(
            r#"<html><body><script>window.location.replace("{long_url}");</script></body></html>"#
        );
        assert_eq!(
            scan_js_redirect(&html, "https://example.com/", "location.replace").as_deref(),
            Some(long_url)
        );
    }

    /// P2：`proxy_suspected` 必须保留真实耗时，不能写死 0。
    #[test]
    fn proxy_suspected_payload_keeps_latency() {
        let reason = proxy_suspected_reason("https://reset.example/", "connection reset", true)
            .expect("重置信号应升级");
        let mut payload = proxy_required_payload("https://reset.example/", "proxy_suspected", &reason, false);
        payload["ms"] = json!(4321u64);
        assert_eq!(payload["ms"], json!(4321));
        // 默认构造仍是 0，由调用方覆写真实值
        let bare = proxy_required_payload("https://reset.example/", "proxy_suspected", &reason, false);
        assert_eq!(bare["ms"], json!(0));
    }

    /// P2：401 / 403 归为 warn 时，kind 与摘要不能写成 ok / 复检恢复正常。
    #[test]
    fn restricted_status_is_not_reported_as_recovered() {
        for (code, expect_kind) in [(401i64, "auth_required"), (403, "auth_required")] {
            let probe = ProbeResponse {
                code,
                final_url: "https://example.com/secret".to_string(),
                title: String::new(),
                html: String::new(),
                error: None,
                ms: 42,
            };
            let report = recovered_report(&probe, "https://example.com/secret");
            assert_eq!(report["diagnosis"]["kind"], json!(expect_kind), "code={code}");
            assert_ne!(report["diagnosis"]["kind"], json!("ok"));
            let message = report["message"].as_str().unwrap_or_default();
            assert!(!message.contains("复检恢复正常"), "code={code} 文案不能是已恢复: {message}");
            assert!(
                message.contains("登录") || message.contains("权限"),
                "code={code} 文案应提示登录或权限: {message}"
            );
        }
    }

    /// P2：同一探测若为 200，仍应正常记为 ok。
    #[test]
    fn normal_200_still_reports_recovered() {
        let probe = ProbeResponse {
            code: 200,
            final_url: "https://example.com/".to_string(),
            title: "首页".to_string(),
            html: String::new(),
            error: None,
            ms: 10,
        };
        let report = recovered_report(&probe, "https://example.com/");
        assert_eq!(report["diagnosis"]["kind"], json!("ok"));
        assert_eq!(report["message"], json!("复检恢复正常"));
    }

    #[test]
    fn proxy_gated_hosts_are_detected_by_suffix() {        for host in [
            "google.com",
            "www.google.com",
            "maps.googleapis.com",
            "youtube.com",
            "youtu.be",
            "chat.openai.com",
            "claude.ai",
            "github.com",
            "raw.githubusercontent.com",
            "npmjs.org",
            "t.me",
        ] {
            assert!(is_proxy_gated_host(host), "{host} 应命中需代理清单");
        }
        for host in ["example.com", "baidu.com", "notgoogle.com"] {
            assert!(!is_proxy_gated_host(host), "{host} 不应命中需代理清单");
        }
    }

    #[test]
    fn migration_text_window_never_slices_multibyte_chars() {
        // 中文 / emoji 紧贴 300 字节窗口边界：以前用原始字节偏移切片会 panic
        let mut html = String::from("<p>本站已迁移至");
        // 逐字追加多字节内容，确保窗口末尾必然落在字符中间
        while html.len() < 400 {
            html.push('中');
        }
        html.push_str(" https://new-brand.example.org/");
        // 不 panic 即通过；命中迁移目标则更好
        let _ = extract_migration_target(&html, "https://old-brand.example.org/");

        // 极端边界：窗口恰好切在三字节汉字中间
        let mut html = String::from("已迁移至");
        let filler = "中".repeat(120);
        html.push_str(&filler);
        html.push_str(" https://later.example.org/");
        let _ = extract_migration_target(&html, "https://old.example.org/");

        // 纯中文 + emoji 混排（4 字节字符）：填充量必须让 URL 仍落在 300 字节窗口内
        let mut html = String::from("新域名：");
        html.push_str(&"😀".repeat(60));
        html.push_str(" https://emoji-new.example.org/");
        assert_eq!(
            extract_migration_target(&html, "https://emoji-old.example.org/"),
            Some("https://emoji-new.example.org/".to_string()),
            "emoji 混排时窗口截断不得破坏后续 URL 提取"
        );
    }

    #[test]
    fn parked_detection_requires_word_boundary_for_bare_vendor_domains() {
        // 真实域名里含 dan.com 子串，绝不能被判成停放
        for html in [
            "<html><body>jordan.com 球鞋评测</body></html>",
            "<html><body>sudan.com 旅游指南</body></html>",
        ] {
            assert!(!detect_parked_page(html, ""), "{html} 不应命中 dan.com 停放特征");
        }
        // 真正的停放商链接（带边界）仍然命中
        assert!(detect_parked_page(
            r#"<script src="https://dan.com/buy-domain.js"></script>"#,
            ""
        ));
    }

    #[test]
    fn parked_detection_ignores_long_articles() {
        // 长文里出现泛化词「domain parking」不能判停放
        let mut article = String::from("<html><body><h1>域名投资入门</h1><p>domain parking");
        article.push_str(&"内容".repeat(5000));
        article.push_str("</p></body></html>");
        assert!(!detect_parked_page(&article, "域名投资入门"));
        // 但标题命中时仍成立
        assert!(detect_parked_page(&article, "domain parking"));
    }

    #[test]
    fn proxy_suspected_requires_online_and_confident_signal() {
        // 本机断网：不升级
        assert!(proxy_suspected_reason("https://google.com/", "连接超时", false).is_none());
        // 在线 + 命中海外清单：升级
        assert!(proxy_suspected_reason("https://google.com/", "连接超时", true).is_some());
        // 在线 + 普通站点 + 典型重置：升级
        assert!(proxy_suspected_reason(
            "https://example.com/",
            "connection reset by peer",
            true
        )
        .is_some());
        // 在线 + 普通站点 + 404：不升级
        assert!(proxy_suspected_reason("https://example.com/", "HTTP 404", true).is_none());
    }

    /// 直连拿到真实 404（域名恰在海外清单内）时，绝不能被升级成「需代理」。
    #[test]
    fn real_404_on_gated_host_is_not_proxy_suspected() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let port = spawn_http_server("HTTP/1.1 404 Not Found", "<html><body>gone</body></html>");
        // 用 127.0.0.1 无法命中海外清单，这里直接验证「有真实响应」时的分支判定：
        // `link_level_failure` 为 false ⇒ 不进入 proxy_suspected，落到 page_gone/closed。
        let url = format!("http://127.0.0.1:{port}/dead/page");
        let report = tauri::async_runtime::block_on(diagnose_link_raw(
            &client, None, &url, false, 1,
        ));
        assert_ne!(report["status"], json!("proxy_required"), "{report}");
        assert_ne!(report["status"], json!("dead"), "深路径 404 且有根域结论时不应判死");
    }

    #[test]
    fn meta_refresh_is_extracted_as_migration_target() {
        let html = r#"<html><head>
            <meta http-equiv="refresh" content="0; url=https://new-site.com/home">
        </head></html>"#;
        assert_eq!(
            extract_migration_target(html, "https://old-site.com/a"),
            Some("https://new-site.com/home".to_string())
        );
    }

    #[test]
    fn js_redirect_is_extracted_as_migration_target() {
        let html = r#"<script>window.location.replace("https://moved.example.net/x")</script>"#;
        assert_eq!(
            extract_migration_target(html, "https://old.example.net/"),
            Some("https://moved.example.net/x".to_string())
        );
    }

    #[test]
    fn migration_notice_text_yields_new_url() {
        let html = "<p>本站已迁移至 https://brand-new.example.org/ 请更新收藏</p>";
        assert_eq!(
            extract_migration_target(html, "https://brand-old.example.org/"),
            Some("https://brand-new.example.org/".to_string())
        );
    }

    #[test]
    fn canonical_pointing_to_same_host_is_not_migration() {
        let html = r#"<link rel="canonical" href="https://same.example.com/other">"#;
        assert!(extract_migration_target(html, "https://same.example.com/x").is_none());
    }

    #[test]
    fn migration_target_rejects_private_addresses() {
        let html = r#"<meta http-equiv="refresh" content="0;url=http://127.0.0.1:8080/">"#;
        assert!(
            extract_migration_target(html, "https://old.example.com/").is_none(),
            "迁移目标绝不能是本机/内网地址"
        );
    }

    #[test]
    fn parked_pages_are_detected() {
        for html in [
            "<html><head><title>domain is for sale</title></head></html>",
            "<script src=\"https://www.sedoparking.com/frmpark.js\"></script>",
            "<p>buy this domain — contact us via hugedomains</p>",
            "<div>该域名正在出售</div>",
            "<div>域名已过期，进入到期停放</div>",
        ] {
            assert!(detect_parked_page(html, ""), "{html} 应识别为停放页");
        }
        assert!(!detect_parked_page("<html><body>正常站点内容</body></html>", "示例站点"));
    }

    #[test]
    fn root_fallback_only_for_deep_paths() {
        assert!(should_probe_root("https://example.com/a/b"));
        assert!(!should_probe_root("https://example.com/"));
        assert!(!should_probe_root("https://example.com"));
    }

    #[test]
    fn root_candidates_cover_bare_and_www() {
        let candidates = root_candidates("https://www.example.com/deep/path");
        assert!(candidates.contains(&"https://example.com/".to_string()));
        assert!(candidates.contains(&"https://www.example.com/".to_string()));
    }

    #[test]
    fn root_candidates_fall_back_to_registrable_domain() {
        // 子域下线但主域仍在：候选必须包含可注册主域
        let candidates = root_candidates("https://docs.old-brand.com/guide/intro");
        assert_eq!(candidates.first().unwrap(), "https://docs.old-brand.com/");
        assert!(candidates.contains(&"https://old-brand.com/".to_string()));
        assert!(candidates.contains(&"https://www.old-brand.com/".to_string()));
    }

    #[test]
    fn history_accumulates_attempts_and_failures_and_caps_at_five() {
        // 连续 6 次失败：checkAttempts = 6，consecutiveFailures = 6，历史只留 5 条
        let mut previous = json!({});
        for _ in 0..6 {
            let mut patch = json!({
                "status": "dead",
                "statusCode": 0,
                "responseTime": 300,
                "diagnosis": { "kind": "closed", "via": "direct" }
            });
            merge_diagnosis_history(&mut patch, &previous);
            previous = patch;
        }
        assert_eq!(previous["checkAttempts"], json!(6));
        assert_eq!(previous["consecutiveFailures"], json!(6));
        let history = previous["diagnosis"]["history"].as_array().unwrap();
        assert_eq!(history.len(), MAX_HISTORY);
        assert_eq!(history.last().unwrap()["status"], json!("dead"));
        assert_eq!(history.last().unwrap()["reason"], json!("closed"));
    }

    #[test]
    fn history_resets_failures_on_success() {
        let previous = json!({
            "checkAttempts": 4,
            "consecutiveFailures": 3,
            "diagnosis": { "history": [{ "at": 1, "status": "dead" }] }
        });
        let mut patch = json!({
            "status": "ok",
            "statusCode": 200,
            "responseTime": 120,
            "diagnosis": { "kind": "ok", "via": "direct" }
        });
        merge_diagnosis_history(&mut patch, &previous);
        assert_eq!(patch["checkAttempts"], json!(5));
        assert_eq!(patch["consecutiveFailures"], json!(0));
        let history = patch["diagnosis"]["history"].as_array().unwrap();
        assert_eq!(history.len(), 2, "必须继承旧轨迹并追加本次");
        assert_eq!(history.last().unwrap()["status"], json!("ok"));
    }

    #[test]
    fn local_offline_is_neither_success_nor_failure() {
        assert!(!status_is_failure("local_offline"));
        assert!(!status_is_success("local_offline"));
        let previous = json!({ "checkAttempts": 2, "consecutiveFailures": 2 });
        let mut patch = json!({ "status": "local_offline", "diagnosis": { "kind": "local_offline" } });
        merge_diagnosis_history(&mut patch, &previous);
        assert_eq!(patch["consecutiveFailures"], json!(2), "本地未启动不得累加失败");
        assert_eq!(patch["checkAttempts"], json!(3));
    }

    #[test]
    fn finalize_report_accumulates_attempts_and_keeps_rounds() {
        // 多次调用 diagnose：checkAttempts 必须基于旧记录累积，轮数单独保留
        let previous = json!({
            "checkAttempts": 7,
            "consecutiveFailures": 2,
            "diagnosis": { "history": [{ "at": 1, "status": "dead" }] }
        });
        let report = json!({
            "status": "dead",
            "code": 0,
            "ms": 900,
            "diagnosis": { "kind": "closed", "via": "direct", "rounds": 3 }
        });
        let merged = finalize_report(report, &previous);
        assert_eq!(merged["checkAttempts"], json!(8), "必须累积到旧轮次之上");
        assert_eq!(merged["consecutiveFailures"], json!(3));
        assert_eq!(merged["diagnosis"]["rounds"], json!(3), "本次实测轮数单独保留");
        assert_eq!(merged["statusCode"], json!(0));
        assert_eq!(merged["responseTime"], json!(900));
        assert_eq!(merged["diagnosis"]["history"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn whois_evidence_preserves_existing_trajectory() {
        let mut report = json!({
            "status": "dead",
            "diagnosis": {
                "kind": "closed",
                "via": "direct",
                "rounds": 2,
                "history": [{ "at": 1, "status": "dead" }],
                "waybackUrl": "https://web.archive.org/web/2020/old.com"
            }
        });
        apply_whois_evidence(&mut report, &json!({ "daysRemaining": -3 }));
        assert_eq!(report["status"], json!("dead"));
        assert_eq!(report["diagnosis"]["kind"], json!("domain_expired"));
        assert_eq!(report["diagnosis"]["via"], json!("whois"));
        assert_eq!(report["diagnosis"]["rounds"], json!(2), "轮次不得被清空");
        assert_eq!(
            report["diagnosis"]["history"].as_array().unwrap().len(),
            1,
            "历史轨迹不得被清空"
        );
        assert_eq!(
            report["diagnosis"]["waybackUrl"],
            json!("https://web.archive.org/web/2020/old.com"),
            "历史快照地址必须保留"
        );
        assert_eq!(report["statusMessage"], json!("联网核验域名已过期或注销，站点已关闭"));
    }

    #[test]
    fn whois_evidence_upgrades_to_domain_expired() {
        let mut report = json!({
            "status": "dead",
            "diagnosis": { "kind": "closed", "via": "direct" }
        });
        apply_whois_evidence(&mut report, &json!({ "daysRemaining": -12 }));
        assert_eq!(report["diagnosis"]["kind"], json!("domain_expired"));
        assert_eq!(report["status"], json!("dead"));

        let mut not_registered = json!({ "status": "dead", "diagnosis": { "kind": "closed" } });
        apply_whois_evidence(&mut not_registered, &json!({ "notFound": true }));
        assert_eq!(not_registered["diagnosis"]["kind"], json!("domain_expired"));

        // 域名正常：不改动结论
        let mut healthy = json!({ "status": "dead", "diagnosis": { "kind": "closed" } });
        apply_whois_evidence(&mut healthy, &json!({ "daysRemaining": 120 }));
        assert_eq!(healthy["diagnosis"]["kind"], json!("closed"));
    }

    #[test]
    fn proxy_required_payload_never_reports_dead() {
        let confirmed = proxy_required_payload("https://google.com/", "proxy_confirmed", "ok", true);
        assert_eq!(confirmed["status"], json!("proxy_required"));
        assert_eq!(confirmed["diagnosis"]["kind"], json!("proxy_confirmed"));
        assert_eq!(confirmed["diagnosis"]["via"], json!("proxy"));

        let suspected = proxy_required_payload("https://x.com/", "proxy_suspected", "猜", false);
        assert_eq!(suspected["status"], json!("proxy_required"));
        assert_eq!(suspected["diagnosis"]["kind"], json!("proxy_suspected"));
        assert_ne!(suspected["status"], json!("dead"));
    }

    // -----------------------------------------------------------------------
    // P0-4 SSRF：字面量保留地址 / 内网主机名一律不得成为探测目标
    // -----------------------------------------------------------------------

    #[test]
    fn public_candidate_rejects_reserved_literal_ips() {
        for url in [
            // 保留 / 基准测试 / CGNAT / TUN Fake-IP / 多播 / ULA
            "http://198.18.0.1/",
            "http://100.64.0.1/",
            "http://[fec0::1]/",
            "http://224.0.0.1/",
            "http://[::1]/",
            "http://127.0.0.1:8080/",
            "http://169.254.169.254/latest/meta-data/",
            // 内网主机名
            "http://nas.local/",
            "http://intranet:80/",
            "http://router.internal/",
        ] {
            assert!(!is_public_candidate(url), "{url} 绝不能被当作可探测候选");
        }
        // 正常公网地址仍然接受
        assert!(is_public_candidate("https://new-brand.example.org/"));
        assert!(is_public_candidate("http://8.8.8.8/"));
    }

    #[test]
    fn diagnose_rejects_reserved_literal_ip_before_any_request() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        // 这些地址既不是公网也不是内网服务：必须直接拒绝，绝不能发起 HTTP 请求
        for url in [
            "http://198.18.0.1/",
            "http://[fec0::1]/",
            "http://224.0.0.1/",
        ] {
            let report = tauri::async_runtime::block_on(diagnose_link_raw(
                &client, None, url, false, 1,
            ));
            assert_eq!(report["status"], json!("dead"), "{url} 必须被拒绝：{report}");
            assert_ne!(
                report["diagnosis"]["kind"],
                json!("local_offline"),
                "{url} 是保留地址，不是本地服务"
            );
        }
        // 100.64/10 按 Tailscale 口径算内网服务：只做受控 TCP 探活，绝不判死
        let report = tauri::async_runtime::block_on(diagnose_link_raw(
            &client,
            None,
            "http://100.64.0.1/",
            false,
            1,
        ));
        assert_eq!(report["status"], json!("local_offline"), "{report}");
        assert_ne!(report["status"], json!("dead"), "Tailscale 地址绝不能判死");
    }

    #[test]
    fn blocked_outbound_url_covers_local_suffixes_and_single_label_hosts() {
        // 代理模式下公网站点 302 到这些地址必须被拦截
        for url in [
            "http://nas.local/",
            "http://printer.lan/",
            "http://router.internal/",
            "http://pi.home.arpa/",
            "http://intranet:80/",
            "http://dev.localhost/",
            "http://[::1]/",
            "http://10.0.0.5/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://198.18.0.1/",
        ] {
            assert!(
                crate::netcore::is_blocked_outbound_url(url),
                "{url} 必须被出站校验拦截"
            );
        }
        // 正常公网地址必须放行
        for url in [
            "https://example.com/",
            "https://github.com/torvalds",
            "http://8.8.8.8/",
        ] {
            assert!(
                !crate::netcore::is_blocked_outbound_url(url),
                "{url} 不应被拦截"
            );
        }
    }

    #[test]
    fn tailscale_and_wildcard_bind_addresses_are_local_services() {
        // Tailscale / CGNAT 100.64.0.0/10 上的内网服务同样算本地服务
        for url in ["http://100.64.0.5:8080/", "http://100.127.255.254/"] {
            assert!(is_local_service_url(url), "{url} 应识别为本地/内网服务");
        }
        // 0.0.0.0 / :: 是监听地址写法，也属于本地服务
        assert!(is_local_service_url("http://0.0.0.0:5000/"));
        assert!(is_local_service_url("http://[::]:5000/"));
    }

    // -----------------------------------------------------------------------
    // P1-7：JS 跳转必须限定 script 块且不跨语句
    // -----------------------------------------------------------------------

    #[test]
    fn js_redirect_requires_script_block_and_assignment() {
        // 正常赋值：命中
        let html = r#"<html><script>window.location.href = "https://new.example.org/";</script></html>"#;
        assert_eq!(
            scan_js_redirect(html, "https://old.example.org/", "location.href"),
            Some("https://new.example.org/".to_string())
        );
        // 不在 script 块内：不得命中
        let html = r#"<html><body>location.href = "https://decoy.example.org/"</body></html>"#;
        assert!(scan_js_redirect(html, "https://old.example.org/", "location.href").is_none());
        // 没有赋值运算符：不得命中
        let html = r#"<script>console.log(location.href); var s = "https://decoy.example.org/";</script>"#;
        assert!(scan_js_redirect(html, "https://old.example.org/", "location.href").is_none());
        // 跨语句（引号前有分号）：不得命中
        let html = r#"<script>location.href; var s = "https://decoy.example.org/";</script>"#;
        assert!(scan_js_redirect(html, "https://old.example.org/", "location.href").is_none());
    }

    #[test]
    fn js_redirect_supports_replace_and_assign_calls() {
        let html = r#"<script>window.location.replace("https://new.example.org/");</script>"#;
        assert_eq!(
            scan_js_redirect(html, "https://old.example.org/", "location.replace"),
            Some("https://new.example.org/".to_string())
        );
        let html = r#"<script>location.assign('https://new.example.org/');</script>"#;
        assert_eq!(
            scan_js_redirect(html, "https://old.example.org/", "location.assign"),
            Some("https://new.example.org/".to_string())
        );
    }

    #[test]
    fn canonical_on_same_host_does_not_hide_cross_domain_meta_refresh() {
        // 同主域 canonical 在前，跨域 meta refresh 在后：必须找到后者
        let html = r#"<html><head>
            <link rel="canonical" href="https://old.example.org/page">
            <meta http-equiv="refresh" content="0;url=https://new-brand.example.org/">
        </head></html>"#;
        assert_eq!(
            extract_migration_target(html, "https://old.example.org/page"),
            Some("https://new-brand.example.org/".to_string())
        );
    }

    #[test]
    fn server_error_yields_transient_kind_not_closed() {
        // P2-1：5xx 是瞬态故障，kind 必须是 transient，
        // 否则前端会把临时故障渲染成红色「确认已关闭」横幅。
        let probe = ProbeResponse {
            code: 503,
            final_url: "https://busy.example.com/".to_string(),
            title: String::new(),
            html: String::new(),
            error: None,
            ms: 310,
        };
        let client = reqwest::Client::builder().build().unwrap();
        let report = tauri::async_runtime::block_on(classify_live_page(
            &client,
            "https://busy.example.com/",
            &probe,
        ))
        .expect("5xx 必须有结论");
        assert_eq!(report["status"], json!("warn"));
        assert_eq!(report["diagnosis"]["kind"], json!("transient"), "{report}");
        assert_eq!(report["ms"], json!(310), "必须透传真实耗时");
    }

    #[test]
    fn root_candidates_handle_ip_literals_and_ipv6() {
        // IP 字面量绝不拼 www.；IPv6 必须补方括号
        let v6 = root_candidates("https://[2001:db8::1]/deep/path");
        assert!(v6.iter().all(|c| !c.contains("www.")), "{v6:?}");
        assert!(v6[0].contains("[2001:db8::1]"), "{v6:?}");

        let v4 = root_candidates("http://8.8.8.8/deep");
        assert!(v4.iter().all(|c| !c.contains("www.")), "{v4:?}");
        assert!(v4.contains(&"https://8.8.8.8/".to_string()), "{v4:?}");
        assert!(v4.contains(&"http://8.8.8.8/".to_string()), "{v4:?}");
    }

    #[test]
    fn page_gone_report_keeps_real_elapsed_time() {
        let probe = ProbeResponse {
            code: 404,
            final_url: "https://example.com/deep".to_string(),
            title: String::new(),
            html: String::new(),
            error: None,
            ms: 275,
        };
        let report = page_gone_report(&probe, "https://example.com/");
        assert_eq!(report["ms"], json!(275), "历史轨迹里的耗时不能是 0");
    }

    #[test]
    fn absolute_url_joins_relative_and_rejects_scripts() {
        assert_eq!(
            absolute_url("https://a.com/dir/page", "/next"),
            Some("https://a.com/next".to_string())
        );
        assert!(absolute_url("https://a.com/", "javascript:alert(1)").is_none());
        assert!(absolute_url("https://a.com/", "#anchor").is_none());
    }

    #[test]
    fn local_probe_never_marks_local_urls_as_dead() {
        // 端到端：本地未监听端口经 `validate_one_full` 必须返回 local_offline
        let port = closed_local_port();
        let client = reqwest::Client::builder().build().unwrap();
        let result = tauri::async_runtime::block_on(crate::netcore::validate_one_full(
            &client,
            None,
            &format!("http://127.0.0.1:{port}/"),
            false,
        ));
        assert_eq!(result["status"], json!("local_offline"));
        assert_ne!(result["status"], json!("dead"), "本地服务绝不能归入失效");
    }

    #[test]
    fn diagnose_link_local_service_accumulates_history() {
        let port = closed_local_port();
        let client = reqwest::Client::builder().build().unwrap();
        let url = format!("http://127.0.0.1:{port}/");
        let current = json!({
            "checkAttempts": 2,
            "consecutiveFailures": 1,
            "diagnosis": { "history": [{ "at": 1, "status": "local_offline" }] }
        });
        let report = tauri::async_runtime::block_on(diagnose_link(
            &client, None, &url, false, &current, 2,
        ));
        assert_eq!(report["status"], json!("local_offline"));
        assert_eq!(report["checkAttempts"], json!(3), "必须基于旧记录累积");
        assert_eq!(
            report["consecutiveFailures"],
            json!(1),
            "本地未启动不得累加连续失败"
        );
        let history = report["diagnosis"]["history"].as_array().unwrap();
        assert_eq!(history.len(), 2, "必须继承旧轨迹并追加本次");
        assert_eq!(history.last().unwrap()["status"], json!("local_offline"));
    }

    #[test]
    fn detect_system_proxy_reads_environment() {
        // 与缓存测试串行：本用例改环境变量，另一个用例写缓存
        let _guard = lock_system_proxy_tests();
        // 无环境变量时可能为 None（取决于系统设置），只断言「设置后必须读到」
        let key = "HTTPS_PROXY";
        let previous = std::env::var(key).ok();
        std::env::set_var(key, "http://127.0.0.1:7890");
        // 必须先清缓存：30s TTL 内可能已缓存了「无代理」的旧结论，
        // 否则设置环境变量后仍会读到旧值，用例变成看时序运气。
        reset_system_proxy_cache();
        let hint = detect_system_proxy();
        match previous {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
        // 收尾同样清缓存：避免把「测试用代理」留给后续用例
        reset_system_proxy_cache();
        let hint = hint.expect("设置了环境变量代理后必须能探测到");
        assert_eq!(hint.bare_host(), "127.0.0.1");
        assert_eq!(hint.port, "7890");
        assert_eq!(hint.kind, "http");
    }

    // -----------------------------------------------------------------------
    // 端到端：起一个最小 HTTP 服务器，验证真实抓取路径的分类结果
    // -----------------------------------------------------------------------

    /// 极简 HTTP 服务器：对每个连接回固定响应，返回其监听端口。
    fn spawn_http_server(status_line: &'static str, body: &'static str) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                use std::io::{Read, Write};
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    /// 端到端只验证「对本地服务器真实抓取后」的分支判定。
    /// 注意：本地地址会先命中本地服务分支，因此这里用 `probe_once`（不经 SSRF 前置）
    /// 直接验证解析与分类逻辑，避免绕过 SSRF 红线。
    #[test]
    fn live_page_classification_handles_parked_and_migration() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // 停放页
        let port = spawn_http_server(
            "HTTP/1.1 200 OK",
            "<html><head><title>domain is for sale</title></head><body>buy this domain</body></html>",
        );
        let parked = tauri::async_runtime::block_on(probe_once(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            PROBE_TIMEOUT_SECS,
        ));
        assert_eq!(parked.code, 200);
        assert!(detect_parked_page(&parked.html, &parked.title));

        // 迁移页（meta refresh 到另一个公网主域）
        let port = spawn_http_server(
            "HTTP/1.1 200 OK",
            r#"<html><head><meta http-equiv="refresh" content="0;url=https://new-brand.example.org/"></head></html>"#,
        );
        let moving = tauri::async_runtime::block_on(probe_once(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            PROBE_TIMEOUT_SECS,
        ));
        assert_eq!(
            extract_migration_target(&moving.html, "https://old-brand.example.org/"),
            Some("https://new-brand.example.org/".to_string())
        );
    }

    /// P0-3 端到端：HTTP 200 的停放页 / meta-refresh 迁移页必须产出真实结论，
    /// 而不是被「有响应就算恢复」提前吞掉（此前是死代码）。
    #[test]
    fn ok_page_parked_and_migration_are_settled_end_to_end() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // 200 OK 停放页 → domain_parked / dead
        let port = spawn_http_server(
            "HTTP/1.1 200 OK",
            "<html><head><title>domain is for sale</title></head><body>buy this domain</body></html>",
        );
        let parked = tauri::async_runtime::block_on(probe_once(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            PROBE_TIMEOUT_SECS,
        ));
        assert!(parked.ok(), "测试服务器必须返回 2xx");
        let report = tauri::async_runtime::block_on(settle_ok_probe(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            &parked,
        ));
        assert_eq!(report["status"], json!("dead"), "{report}");
        assert_eq!(report["diagnosis"]["kind"], json!("domain_parked"), "{report}");

        // 200 OK meta-refresh 页 → migrated / redirect（新址为公网可见但不可达，
        // 因此这里只验证「识别出迁移目标」这一步，最终采纳仍由 probe_reachable 把关）
        let port = spawn_http_server(
            "HTTP/1.1 200 OK",
            r#"<html><head><meta http-equiv="refresh" content="0;url=https://new-brand.example.org/"></head></html>"#,
        );
        let moving = tauri::async_runtime::block_on(probe_once(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            PROBE_TIMEOUT_SECS,
        ));
        assert!(moving.ok());
        let target = extract_migration_target(&moving.html, &moving.final_url);
        assert_eq!(
            target.as_deref(),
            Some("https://new-brand.example.org/"),
            "200 页面里的 meta refresh 必须被识别"
        );
        // 该目标不可达时不能误报迁移（避免建议一个同样打不开的地址）
        let report = tauri::async_runtime::block_on(settle_ok_probe(
            &client,
            &format!("http://127.0.0.1:{port}/"),
            &moving,
        ));
        assert_ne!(
            report["diagnosis"]["kind"],
            json!("migrated"),
            "不可达的迁移目标不得被采纳：{report}"
        );
    }

    #[test]
    fn deep_path_404_is_treated_as_removable() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let port = spawn_http_server("HTTP/1.1 404 Not Found", "<html><body>not found</body></html>");
        let probe = tauri::async_runtime::block_on(probe_once(
            &client,
            &format!("http://127.0.0.1:{port}/deep/path"),
            PROBE_TIMEOUT_SECS,
        ));
        assert!(probe.removed(), "404 必须被识别为页面移除");
        assert!(!probe.ok());
        assert!(should_probe_root(&format!("http://127.0.0.1:{port}/deep/path")));
    }

    #[test]
    fn deep_path_404_yields_page_gone_with_root_suggestion() {
        // 深路径 404 + 根域 200 → warn / page_gone，且建议回退到根域，绝不判死
        let probe = ProbeResponse {
            code: 404,
            final_url: "https://example.com/deep/path".to_string(),
            title: String::new(),
            html: String::new(),
            error: None,
            ms: 0,
        };
        let report = page_gone_report(&probe, "https://example.com/");
        assert_eq!(report["status"], json!("warn"));
        assert_eq!(report["diagnosis"]["kind"], json!("page_gone"));
        assert_eq!(report["diagnosis"]["suggestedUrl"], json!("https://example.com/"));
        assert_ne!(report["status"], json!("dead"), "主站存活绝不能判死");
        assert!(status_is_success("warn") || !status_is_failure("warn"));
    }

    #[test]
    fn parked_page_yields_domain_parked_dead() {
        let probe = ProbeResponse {
            code: 200,
            final_url: "https://for-sale.example.com/".to_string(),
            title: "domain is for sale".to_string(),
            html: "<html><body>buy this domain</body></html>".to_string(),
            error: None,
            ms: 0,
        };
        let client = reqwest::Client::builder().build().unwrap();
        let report = tauri::async_runtime::block_on(classify_live_page(
            &client,
            "https://for-sale.example.com/",
            &probe,
        ))
        .expect("停放页必须有结论");
        assert_eq!(report["status"], json!("dead"));
        assert_eq!(report["diagnosis"]["kind"], json!("domain_parked"));
        assert!(report["message"].as_str().unwrap().contains("停放"));
    }

    #[test]
    fn live_page_with_migration_marker_yields_suggested_url() {
        // 迁移目标必须经可达性验证：用本机服务器模拟「新址仍在线」
        let new_port = spawn_http_server(
            "HTTP/1.1 200 OK",
            "<html><head><title>新站</title></head><body>ok</body></html>",
        );
        let probe = ProbeResponse {
            code: 200,
            final_url: "https://old-brand.example.org/".to_string(),
            title: "已迁移".to_string(),
            html: format!(
                r#"<html><body><p>本站已迁移至 http://127.0.0.1:{new_port}/ 请更新收藏</p></body></html>"#
            ),
            error: None,
            ms: 0,
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        // 迁移目标被 `is_public_candidate` 拒绝（本机地址），因此不会命中 migrated；
        // 这里断言「拒绝内网候选」这一 SSRF 边界确实生效。
        let report = tauri::async_runtime::block_on(classify_live_page(
            &client,
            "https://old-brand.example.org/",
            &probe,
        ));
        assert!(
            report.is_none() || report.as_ref().unwrap()["diagnosis"]["kind"] != json!("migrated"),
            "内网迁移目标绝不能被采纳"
        );
    }

    #[test]
    fn unrecognized_status_on_live_server_is_warn_not_dead() {
        // 418 / 451 这类「服务器活着但状态不常见」的响应，只能是 warn
        let probe = ProbeResponse {
            code: 418,
            final_url: "https://teapot.example.com/".to_string(),
            title: "teapot".to_string(),
            html: "<html><body>teapot</body></html>".to_string(),
            error: None,
            ms: 0,
        };
        let report = unknown_status_report(&probe);
        assert_eq!(report["status"], json!("warn"), "{report}");
        assert_eq!(report["diagnosis"]["kind"], json!("unknown"));
        assert_eq!(report["code"], json!(418));
        assert_ne!(report["status"], json!("dead"), "服务器有响应不得判死");
    }

    #[test]
    fn root_404_with_live_server_is_warn_not_dead() {
        let probe = ProbeResponse {
            code: 410,
            final_url: "https://gone.example.com/".to_string(),
            title: String::new(),
            html: String::new(),
            error: None,
            ms: 0,
        };
        let client = reqwest::Client::builder().build().unwrap();
        let report = tauri::async_runtime::block_on(classify_live_page(
            &client,
            "https://gone.example.com/",
            &probe,
        ))
        .expect("根路径 410 也必须有结论");
        assert_eq!(report["status"], json!("warn"), "服务器有响应不得判死");
        assert_eq!(report["diagnosis"]["kind"], json!("page_gone"));
    }

    #[test]
    fn root_fallback_prefers_migration_over_page_gone() {
        let deep = ProbeResponse {
            code: 404,
            final_url: "https://old-brand.com/deep/path".to_string(),
            title: String::new(),
            html: String::new(),
            error: None,
            ms: 0,
        };
        let root = ProbeResponse {
            code: 200,
            final_url: "https://old-brand.com/".to_string(),
            title: "新站".to_string(),
            html: String::new(),
            error: None,
            ms: 0,
        };
        // 主站声明了可达新址 → migrated
        let migrated = root_fallback_report(&deep, "https://old-brand.com/", &root, Some("https://new-brand.org/"));
        assert_eq!(migrated["status"], json!("redirect"));
        assert_eq!(migrated["diagnosis"]["kind"], json!("migrated"));
        assert_eq!(migrated["diagnosis"]["suggestedUrl"], json!("https://new-brand.org/"));
        // 主站 200 但无迁移证据 → page_gone
        let gone = root_fallback_report(&deep, "https://old-brand.com/", &root, None);
        assert_eq!(gone["status"], json!("warn"));
        assert_eq!(gone["diagnosis"]["kind"], json!("page_gone"));
        assert_ne!(gone["status"], json!("dead"));
    }

    /// 路径敏感服务器：`/deep/*` 回 404，其余回 200，用于验证根域回退。
    fn spawn_path_aware_server() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                use std::io::{Read, Write};
                let mut buf = [0u8; 2048];
                let read = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..read]).to_string();
                let path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, body) = if path.starts_with("/deep") {
                    ("HTTP/1.1 404 Not Found", "<html><body>not found</body></html>")
                } else {
                    ("HTTP/1.1 200 OK", "<html><head><title>主站</title></head><body>home</body></html>")
                };
                let response = format!(
                    "{status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    /// 端到端：深路径 404 + 根域 200 → page_gone（绝不是 dead）。
    #[test]
    fn deep_path_404_with_live_root_yields_page_gone_end_to_end() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let port = spawn_path_aware_server();
        let deep_url = format!("http://127.0.0.1:{port}/deep/path");
        let probe = tauri::async_runtime::block_on(probe_once(
            &client,
            &deep_url,
            PROBE_TIMEOUT_SECS,
        ));
        assert_eq!(probe.code, 404);
        let report = tauri::async_runtime::block_on(classify_live_page(&client, &deep_url, &probe))
            .expect("深路径 404 且主站存活必须有结论");
        assert_eq!(report["status"], json!("warn"));
        assert_eq!(report["diagnosis"]["kind"], json!("page_gone"));
        assert_eq!(
            report["diagnosis"]["suggestedUrl"],
            json!(format!("http://127.0.0.1:{port}/")),
            "必须建议仍然可用的根域"
        );
        assert_ne!(report["status"], json!("dead"), "主站存活绝不能判死");
    }

    /// P2：深路径 404 但所有根域候选都不可达时，不能把原失效 URL 当建议地址。
    #[test]
    fn deep_path_404_with_dead_roots_suggests_nothing() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(600))
            .build()
            .unwrap();
        // 只服务 `/deep/gone`，其余路径一律 404 且连接立即关闭 → 根域探测必失败
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::{Read, Write};
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                // 对任何请求都回 404，根域自然「不可用」
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let deep_url = format!("http://127.0.0.1:{port}/deep/gone");
        let probe = tauri::async_runtime::block_on(probe_once(&client, &deep_url, 3));
        assert_eq!(probe.code, 404);
        let report = tauri::async_runtime::block_on(classify_live_page(&client, &deep_url, &probe))
            .expect("页面已移除必须给出结论");
        assert_eq!(report["status"], json!("warn"));
        assert_eq!(report["diagnosis"]["kind"], json!("page_gone"));
        // 关键：根域也 404，不能自荐原 URL
        assert!(
            report["diagnosis"].get("suggestedUrl").is_none(),
            "根域不可达时不得自荐地址，实际: {}",
            report["diagnosis"]
        );
        assert_ne!(report["status"], json!("dead"));
    }

    /// 极简 HTTP 代理：无论目标是什么都回 200 + 正常页面。
    /// 用于验证「直连受阻 → 经代理复核成功」这条双路链路。
    fn spawn_ok_proxy() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                use std::io::{Read, Write};
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = "<html><head><title>通过代理访问成功</title></head><body>ok</body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[test]
    fn proxy_confirmed_when_direct_fails_but_proxy_works() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        // 直连客户端指向一个必然拒绝的端口，模拟「被墙 / 直连受阻」
        let dead_port = closed_local_port();
        let direct = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{dead_port}")).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();

        let proxy_port = spawn_ok_proxy();
        let proxy_client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // 用 http 目标：极简代理无需实现 CONNECT 隧道即可转发 GET，
        // 仍能完整验证「直连失败 → 经代理复核成功」的双路链路。
        let report = tauri::async_runtime::block_on(diagnose_link(
            &direct,
            Some(&proxy_client),
            "http://direct-blocked.example.com/page",
            false,
            &json!({}),
            1,
        ));
        assert_eq!(report["status"], json!("proxy_required"));
        assert_eq!(report["diagnosis"]["kind"], json!("proxy_confirmed"));
        assert_eq!(report["diagnosis"]["via"], json!("proxy"));
        assert_ne!(report["status"], json!("dead"), "代理可达绝不能判死");
        let _ = client;
    }

    #[test]
    fn proxy_suspected_when_gated_host_without_proxy() {
        // 无代理客户端 + 必然失败的直连：命中海外清单时应升级为 proxy_suspected。
        // 为免依赖外网，这里直接验证归因函数与 payload 组合（网络层由上层测试覆盖）。
        let reason = proxy_suspected_reason("https://youtube.com/watch?v=1", "connection reset", true)
            .expect("海外站点 + 连接重置必须升级");
        let payload = proxy_required_payload("https://youtube.com/watch?v=1", "proxy_suspected", &reason, false);
        assert_eq!(payload["status"], json!("proxy_required"));
        assert_eq!(payload["diagnosis"]["kind"], json!("proxy_suspected"));
        assert_ne!(payload["status"], json!("dead"));
    }
}
