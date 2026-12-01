//! 全维站点巡检：单次 HTML 抓取 → 状态 / 站点画像 / 预览 / Geo / WHOIS / 图标。
//!
//! 放在 crate 根层，供 service 通道与 jobs worker 共用，
//! 避免 `service -> jobs` 与 `jobs -> service` 形成模块环。
//! 同一 URL 在一次巡检中只做一次 HTML GET，预览图与图标复用该 HTML。

use std::path::Path;

use serde_json::{json, Value};

use crate::db::kv;
use crate::netcore;
use crate::preview;

/// 单页抓取结果：状态、原始 HTML 与响应头指纹。
struct PageSnapshot {
    validate: Value,
    html: String,
    final_url: String,
    content_type: String,
    headers: Value,
}

/// 并发执行一次全维巡检，返回可直接落库的补丁（不含 id / titleChanged）。
/// 并发执行一次全维巡检，返回可直接落库的补丁（不含 id / titleChanged）。
/// `proxy_client` 用于「直连受阻 → 经代理复核」双路验证（None 表示无可用代理）。
#[allow(clippy::too_many_arguments)]
pub async fn inspect_url(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    data_dir: &Path,
    url: &str,
    allow_geo: bool,
    allow_whois: bool,
    proxy_enabled: bool,
    force_favicon: bool,
    security: Option<&crate::threat::InspectSecurity<'_>>,
) -> Value {
    let page = fetch_page_full(client, proxy_client, url, proxy_enabled).await;

    // 本地 / 内网服务与「直连受阻需代理」站点：**绝不**派生 Geo / WHOIS / 预览 / 图标 /
    // 云安全查询。否则：
    // - 本地主机名（`http://nas:5000`）会被发到外部 GeoIP / WHOIS / Google favicon 服务，
    //   造成内网拓扑外泄；
    // - 不可达域名会串行等待 32s（WHOIS + 预览 + 图标各自超时）。
    let status = page
        .validate
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("");
    let is_local = crate::diagnose::is_local_service_url(url)
        || matches!(status, "local_ok" | "local_offline");
    if is_local {
        // 本地服务连站点画像都没有意义：只回状态本身
        return compose_patch(&page.validate, &Value::Null, &Value::Null, None, url);
    }
    let proxy_blocked = status == "proxy_required";
    let (c_geo, c_whois, c_preview, c_icon) = (
        client.clone(),
        client.clone(),
        client.clone(),
        client.clone(),
    );
    let (u_geo, u_whois, u_preview, u_icon) = (
        url.to_string(),
        url.to_string(),
        url.to_string(),
        url.to_string(),
    );
    let data_for_preview = data_dir.to_path_buf();
    let icon_dir = data_dir.join("favicons");
    let html_for_preview = page.html.clone();
    let html_for_icon = page.html.clone();
    let final_for_preview = page.final_url.clone();
    let final_for_icon = page.final_url.clone();
    let content_for_preview = page.content_type.clone();
    let headers_for_preview = page.headers.clone();

    let geo_task = tauri::async_runtime::spawn(async move {
        if allow_geo {
            netcore::lookup_geo_with(&c_geo, true, &u_geo).await
        } else {
            Value::Null
        }
    });
    let whois_task = tauri::async_runtime::spawn(async move {
        if allow_whois {
            netcore::lookup_whois_with(&c_whois, true, &u_whois).await
        } else {
            Value::Null
        }
    });
    // 预览与图标都复用本次已下载的 HTML，避免重复 GET 同一页面
    let preview_task = tauri::async_runtime::spawn(async move {
        if html_for_preview.trim().is_empty() {
            return None;
        }
        preview::finalize_preview(
            &c_preview,
            &data_for_preview,
            &u_preview,
            &html_for_preview,
            &final_for_preview,
            &content_for_preview,
            &headers_for_preview,
        )
        .await
        .ok()
    });
    let icon_task = tauri::async_runtime::spawn(async move {
        // 直连受阻的站点：图标也只能走直连，必然再等满超时且注定失败
        if proxy_blocked {
            return None;
        }
        let html = if html_for_icon.trim().is_empty() {
            None
        } else {
            Some(html_for_icon.as_str())
        };
        netcore::fetch_favicon_with_html(
            &c_icon,
            &icon_dir,
            &u_icon,
            &final_for_icon,
            html,
            force_favicon,
        )
        .await
    });

    let geo = geo_task.await.ok().unwrap_or(Value::Null);
    let whois = whois_task.await.ok().unwrap_or(Value::Null);
    let preview_meta = preview_task.await.ok().flatten();
    let favicon = icon_task.await.ok().flatten();

    let mut patch = compose_patch(&page.validate, &geo, &whois, favicon, url);
    if let Some(meta) = preview_meta.as_ref() {
        merge_preview(&mut patch, meta);
    }
    if let Some(security) = security {
        // 直连受阻站点：云端安全查询同样会失败并拖长等待，只保留本地启发式
        if security.settings.analysis_enabled() && !proxy_blocked {
            let report = build_security_report(client, url, &page, &whois, security).await;
            patch["security"] = report;
        }
    }
    patch
}

/// 轻量安全扫描：只抓一次页面并做安全分析，不解锁预览 / 图标 / Geo / WHOIS。
/// `cached_whois` 复用书签已缓存的 WHOIS（新注册域名检测仍可用），避免二次查询。
pub async fn scan_security(
    client: &reqwest::Client,
    url: &str,
    proxy_enabled: bool,
    security: Option<&crate::threat::InspectSecurity<'_>>,
    cached_whois: Option<&Value>,
) -> Value {
    let Some(security) = security else {
        return Value::Null;
    };
    if !security.settings.analysis_enabled() {
        return Value::Null;
    }
    // 本地 / 内网服务：安全扫描会做云检测与云端情报查询，
    // 把内网主机名发出去等于泄露拓扑，直接不扫（本地也没这种风险场景）。
    if crate::diagnose::is_local_service_url(url) {
        return Value::Null;
    }
    let page = fetch_page(client, url, proxy_enabled).await;
    let whois = cached_whois.cloned().unwrap_or(Value::Null);
    build_security_report(client, url, &page, &whois, security).await
}

/// 组装 `security` 报告：本地启发式 + 离线情报库 + 可选云端复核。
async fn build_security_report(
    client: &reqwest::Client,
    original_url: &str,
    page: &PageSnapshot,
    whois: &Value,
    security: &crate::threat::InspectSecurity<'_>,
) -> Value {
    let final_url = if page.final_url.trim().is_empty() {
        original_url
    } else {
        page.final_url.as_str()
    };
    let status_code = page
        .validate
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let status_message = page
        .validate
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("");
    let remote_title = page
        .validate
        .get("remoteTitle")
        .and_then(Value::as_str)
        .unwrap_or("");
    let site_name = {
        // 优先 og:site_name（品牌仿冒最常声明在这里），回退远端标题 / 域名
        let og_name = netcore::extract_meta(&page.html, &["og:site_name"])
            .map(|value| netcore::decode_entities(value.trim()))
            .unwrap_or_default();
        if !og_name.trim().is_empty() {
            og_name
        } else if !remote_title.trim().is_empty() {
            remote_title.to_string()
        } else {
            url::Url::parse(final_url)
                .ok()
                .and_then(|parsed| netcore::normalized_host(&parsed))
                .unwrap_or_default()
        }
    };
    let input = crate::threat::AnalyzeInput {
        original_url,
        final_url,
        status_code,
        status_message,
        redirected: page
            .validate
            .get("redirected")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        domain_changed: page
            .validate
            .get("domainChanged")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        content_type: &page.content_type,
        headers: &page.headers,
        html: &page.html,
        remote_title,
        site_name: &site_name,
        whois,
        feeds: security.feeds,
        trusted_domains: &security.settings.trusted_domains,
    };
    let mut report = crate::threat::analyze_site(&input);
    if security.settings.cloud_ready() {
        // 绝不把局域网 / 本机地址发给 Google 或 VirusTotal
        let host = url::Url::parse(final_url)
            .ok()
            .and_then(|parsed| netcore::normalized_host(&parsed))
            .unwrap_or_default();
        // 页面抓取被 SSRF 防护拦下（内网 / 本机 / 代理主机）时不再上送云端：
        // 目标本身就没有可信到的公网页面，上送只会泄露探测意图。
        let blocked = status_code == 0
            && (status_message.contains("内网")
                || status_message.contains("本机")
                || status_message.contains("阻止"));
        let safe_to_send = !blocked
            && !host.is_empty()
            && !crate::threat::is_local_host(&host)
            && netcore::validate_outbound_url(final_url, false).is_ok();
        if safe_to_send {
            // 按各云服务开关显式门控：关闭的服务绝不发送请求，即使 Key 仍在库里
            let safe_browsing_key = if security.settings.enable_safe_browsing {
                security.settings.safe_browsing_key.as_str()
            } else {
                ""
            };
            let virus_total_key = if security.settings.enable_virus_total {
                security.settings.virus_total_key.as_str()
            } else {
                ""
            };
            if !safe_browsing_key.is_empty() || !virus_total_key.is_empty() {
                let signals = crate::threat::check_cloud_intel(
                    client,
                    final_url,
                    safe_browsing_key,
                    virus_total_key,
                )
                .await;
                if !signals.is_empty() {
                    report = crate::threat::apply_cloud_signals(&report, signals);
                }
            }
        }
    }
    report
}

/// 失败快照：保留真实耗时，避免前端把失败项显示成 0ms。
fn dead_page(url: &str, message: String, ms: u64) -> PageSnapshot {
    PageSnapshot {
        validate: json!({
            "status": "dead",
            "code": 0,
            "message": message,
            "statusMessage": message,
            "finalUrl": url,
            "ms": ms,
        }),
        html: String::new(),
        final_url: url.to_string(),
        content_type: String::new(),
        headers: json!({}),
    }
}

/// 把 `validate` 结果包成快照（本地未启动 / 需代理等非抓取结论共用）。
fn snapshot_from_validate(url: &str, validate: Value) -> PageSnapshot {
    PageSnapshot {
        final_url: validate
            .get("finalUrl")
            .and_then(Value::as_str)
            .unwrap_or(url)
            .to_string(),
        validate,
        html: String::new(),
        content_type: String::new(),
        headers: json!({}),
    }
}

/// 单次页面请求（GET，失败回退 HEAD 以兼容只允许 HEAD 的站点）。
async fn send_page_request(
    client: &reqwest::Client,
    url: &str,
) -> Result<reqwest::Response, String> {
    match client
        .get(url)
        .header("User-Agent", netcore::UA)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(response) => Ok(response),
        Err(get_err) => match client
            .head(url)
            .header("User-Agent", netcore::UA)
            .timeout(std::time::Duration::from_secs(12))
            .send()
            .await
        {
            Ok(response) => Ok(response),
            Err(head_err) => {
                let get_message = netcore::describe_request_error(&get_err);
                let head_message = netcore::describe_request_error(&head_err);
                Err(if get_message.contains("请求失败") && !head_message.contains("请求失败") {
                    head_message
                } else {
                    get_message
                })
            }
        },
    }
}

/// 单次 GET：状态 / 最终地址 / 响应头指纹 / HTML 前缀 / 站点画像。
async fn fetch_page(client: &reqwest::Client, url: &str, proxy_enabled: bool) -> PageSnapshot {
    fetch_page_full(client, None, url, proxy_enabled).await
}

/// 带代理双路复核的抓取：本地服务与「需代理」都不会被误判成失效。
async fn fetch_page_full(
    client: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    url: &str,
    proxy_enabled: bool,
) -> PageSnapshot {
    let dead = |message: String| dead_page(url, message, 0);
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return dead("invalid URL".to_string());
    }
    // 本地 / 内网服务：只做受控端口探活，绝不判 dead
    if crate::diagnose::is_local_service_url(url) {
        return snapshot_from_validate(url, crate::diagnose::probe_local_service(url).await);
    }
    if let Err(err) = netcore::validate_outbound_url(url, false) {
        return dead(err);
    }
    // 统一走 `normalized_host`：IPv6 字面量 URL 的 host_str 会带方括号，
    // 直接拿去 DNS 解析必然失败，导致 IPv6 站点预检永远报「无法解析」。
    let Some(host) = url::Url::parse(url)
        .ok()
        .and_then(|parsed| netcore::normalized_host(&parsed))
    else {
        return dead("invalid URL".to_string());
    };
    let mut dns_ip = String::new();
    if !proxy_enabled {
        let lookup = netcore::run_blocking({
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
            // DNS 解析失败属于「直连受阻」信号，交给统一的失败归因：
            // 能经代理验证 → proxy_confirmed；命中海外清单 → proxy_suspected；绝不直接判死。
            let validate = netcore::unreachable_payload(
                client,
                proxy_client,
                url,
                proxy_enabled,
                "DNS: 域名无法解析",
                std::time::Instant::now(),
            )
            .await;
            return snapshot_from_validate(url, validate);
        }
        // TUN 代理下解析结果是 Fake-IP，不参与展示，但也不能据此判定为内网
        if let Some(ip) = lookup
            .into_iter()
            .find(|ip| !netcore::is_blocked_ip(*ip) && !netcore::is_tun_fake_ip(*ip))
        {
            dns_ip = ip.to_string();
        }
    }

    let started = std::time::Instant::now();
    // 瞬态抖动自动重试：超时 / 重置 / 429 / 502 / 503 / 504 退避 600ms 重试一次
    let mut last_message = String::new();
    let mut response_opt = None;
    for attempt in 0..2u32 {
        match send_page_request(client, url).await {
            Ok(response) => {
                let status = response.status().as_u16();
                if matches!(status, 429 | 502 | 503 | 504) && attempt == 0 {
                    last_message = format!("HTTP {status}");
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                    continue;
                }
                response_opt = Some(response);
                break;
            }
            Err(message) => {
                last_message = message;
                if attempt == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                }
            }
        }
    }
    let Some(response) = response_opt else {
        // 抓取已失败：直接复用统一的失败归因（代理双路 + 阻断特征），
        // 不再重复调用 `validate_one_full` —— 那会叠加 2 轮 DNS + GET，
        // 死链场景下把整体等待拉长到 85s 级。
        let validate = netcore::unreachable_payload(
            client,
            proxy_client,
            url,
            proxy_enabled,
            &last_message,
            started,
        )
        .await;
        return snapshot_from_validate(url, validate);
    };

    let code = response.status().as_u16() as i64;
    let final_url = response.url().to_string();
    let headers = netcore::header_fingerprint(response.headers());
    let server_header = headers
        .get("display")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let remote_ip = response
        .remote_addr()
        .map(|addr| addr.ip())
        .filter(|ip| !netcore::is_blocked_ip(*ip))
        .map(|ip| ip.to_string())
        .or_else(|| {
            if netcore::is_public_ip_str(&dns_ip) {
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
        .to_string();
    let is_html = content_type.is_empty()
        || content_type.to_ascii_lowercase().contains("text/html")
        || content_type
            .to_ascii_lowercase()
            .contains("application/xhtml+xml");
    let mut html = String::new();
    if is_html {
        if let Ok(bytes) = netcore::read_body_prefix(response, 512 * 1024).await {
            html = netcore::decode_html(&bytes, &content_type);
        }
    }
    let remote_title = netcore::extract_title(&html)
        .map(|title| netcore::decode_entities(title.trim()))
        .unwrap_or_default();
    let site_profile = netcore::site_profile_with_headers(&html, &final_url, &headers, &remote_title);
    let (status, redirected, domain_changed, message) =
        netcore::classify_validation(url, &final_url, code as u16);
    PageSnapshot {
        validate: json!({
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
            "headerFingerprint": headers.clone(),
            "ms": started.elapsed().as_millis() as u64
        }),
        html,
        final_url,
        content_type,
        headers,
    }
}

/// 把巡检各分项合并成书签补丁；失败项（含 `error`）不会覆盖已有数据。
pub fn compose_patch(
    validate: &Value,
    geo: &Value,
    whois: &Value,
    favicon: Option<String>,
    requested_url: &str,
) -> Value {
    let final_url = validate
        .get("finalUrl")
        .and_then(|v| v.as_str())
        .unwrap_or(requested_url);
    let remote_title = validate
        .get("remoteTitle")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut site = validate
        .get("siteProfile")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| netcore::site_profile("", final_url, "", remote_title));
    // 站点名兜底：远端标题优于纯域名
    if let Some(map) = site.as_object_mut() {
        let empty = map
            .get("siteName")
            .and_then(|v| v.as_str())
            .map(|text| text.trim().is_empty())
            .unwrap_or(true);
        if empty {
            let host = url::Url::parse(final_url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(|value| value.to_string()))
                .unwrap_or_default();
            map.insert("siteName".into(), json!(host));
        }
    }
    // 远端 IP：代理模式下 remote_addr 是本机代理地址，必须过滤；回退公网 dnsIp / geo.ip
    let raw_ip = validate
        .get("remoteIp")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let dns_ip = validate
        .get("dnsIp")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let geo_ip = geo.get("ip").and_then(|v| v.as_str()).unwrap_or("");
    let pick_public = |candidate: &str| -> Option<String> {
        let candidate = candidate.trim();
        if netcore::is_public_ip_str(candidate) {
            Some(candidate.to_string())
        } else {
            None
        }
    };
    let remote_ip = pick_public(raw_ip)
        .or_else(|| pick_public(dns_ip))
        .or_else(|| pick_public(geo_ip))
        .unwrap_or_default();
    let now = kv::now_millis();
    let mut patch = json!({
        "status": validate.get("status").cloned().unwrap_or_else(|| json!("unknown")),
        "statusCheckedAt": now,
        "statusCode": validate.get("code").cloned().unwrap_or_else(|| json!(0)),
        "responseTime": validate.get("ms").cloned().unwrap_or_else(|| json!(0)),
        "statusMessage": validate.get("message").cloned().unwrap_or_else(|| json!("")),
        "finalUrl": final_url,
        "redirected": validate.get("redirected").cloned().unwrap_or(json!(false)),
        "domainChanged": validate.get("domainChanged").cloned().unwrap_or(json!(false)),
        "remoteTitle": remote_title,
        "serverHeader": validate.get("serverHeader").cloned().unwrap_or_else(|| json!("")),
        "remoteIp": remote_ip,
        "siteInfo": site,
        "lastEnrichedAt": now
    });
    if !geo.is_null() && geo.get("error").is_none() {
        patch["geo"] = geo.clone();
    }
    if !whois.is_null() && whois.get("error").is_none() {
        let mut slim = whois.clone();
        if let Some(map) = slim.as_object_mut() {
            map.remove("raw");
        }
        patch["whois"] = slim;
    }
    if let Some(file) = favicon {
        patch["favicon"] = json!(file);
    }
    // 诊断结论（本地未启动 / 需代理 / 迁移 / 停放 / 关闭）必须原样落库，
    // 否则前端只能看到「dead」而无法区分到底是哪种失效。
    if let Some(diagnosis) = validate.get("diagnosis").filter(|value| value.is_object()) {
        patch["diagnosis"] = diagnosis.clone();
    }
    patch
}

/// 合并预览抓取结果：previewHash / 站点名 / 摘要 / 图片尺寸与 fit。
/// 预览来自 500KB HTML，画像通常比校验阶段（256KB）更完整，必须字段级补全。
pub fn merge_preview(patch: &mut Value, meta: &Value) {
    if let Some(hash) = meta.get("hash") {
        patch["previewHash"] = hash.clone();
    }
    if let Some(width) = meta.get("imageWidth").and_then(|v| v.as_u64()) {
        if width > 0 {
            patch["previewMeta"] = json!({
                "width": width,
                "height": meta.get("imageHeight").and_then(|v| v.as_u64()).unwrap_or(0),
                "fit": meta.get("imageFit").and_then(|v| v.as_str()).unwrap_or("")
            });
        }
    }
    let Some(profile) = meta.get("profile").filter(|value| value.is_object()) else {
        return;
    };
    let Some(info) = patch.get_mut("siteInfo").and_then(|value| value.as_object_mut()) else {
        patch["siteInfo"] = profile.clone();
        return;
    };
    merge_profile_fields(info, profile);
    // 预览图片尺寸 / 裁切策略始终以预览结果为准
    for key in ["imageWidth", "imageHeight"] {
        if let Some(number) = meta.get(key).and_then(|value| value.as_u64()) {
            if number > 0 {
                info.insert(key.to_string(), json!(number));
            }
        }
    }
    if let Some(fit) = meta
        .get("imageFit")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
    {
        info.insert("imageFit".into(), json!(fit));
    }
}

fn merge_profile_fields(target: &mut serde_json::Map<String, Value>, source: &Value) {
    let Some(source_map) = source.as_object() else {
        return;
    };
    for key in [
        "siteName",
        "siteType",
        "summary",
        "themeColor",
        "lang",
        "author",
        "generator",
        "cdn",
        "rssUrl",
        "canonicalUrl",
        "ogType",
        "imageFit",
    ] {
        let current = target
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let incoming = source_map
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if incoming.is_empty() {
            continue;
        }
        let take = if current.is_empty() {
            true
        } else if key == "siteType" {
            // 预览来自更大的 HTML 前缀：非「网站」且更具体时覆盖
            current == "网站" && incoming != "网站"
        } else if key == "summary" {
            incoming.chars().count() > current.chars().count()
        } else if key == "siteName" {
            // 当前只是域名兜底时，真实站点名优先；否则取更完整的
            (current.contains('.') && !incoming.contains('.'))
                || incoming.chars().count() > current.chars().count()
        } else {
            false
        };
        if take {
            target.insert(key.to_string(), json!(incoming));
        }
    }
    for key in ["capabilities", "keywords", "techStack", "jsonLdTypes"] {
        let Some(items) = source_map.get(key).and_then(|value| value.as_array()) else {
            continue;
        };
        let mut merged: Vec<Value> = target
            .get(key)
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        for item in items {
            let Some(text) = item.as_str() else {
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if !merged.iter().any(|existing| {
                existing
                    .as_str()
                    .map(|value| value.eq_ignore_ascii_case(text))
                    .unwrap_or(false)
            }) {
                merged.push(json!(text));
            }
        }
        target.insert(key.to_string(), Value::Array(merged));
    }
    for key in ["imageWidth", "imageHeight"] {
        if let Some(number) = source_map.get(key).and_then(|value| value.as_u64()) {
            if number > 0 {
                target.insert(key.to_string(), json!(number));
            }
        }
    }
}

/// 用户已信任的单条书签：后续巡检 / 安全扫描不得覆盖 trusted 标记。
pub fn preserve_security_trust(patch: &mut Value, current: &Value) {
    let trusted = current
        .get("security")
        .and_then(|security| security.get("trusted"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !trusted {
        return;
    }
    if let Some(security) = patch.get_mut("security").and_then(Value::as_object_mut) {
        security.insert("trusted".into(), json!(true));
    }
}

/// 结合当前书签上下文计算 titleChanged，并在描述为空时用画像摘要回填。
pub fn apply_context(mut patch: Value, current: &Value, url: &str) -> Value {
    preserve_security_trust(&mut patch, current);
    // 多次检测轨迹：轮次 / 连续失败 / 最近 5 条历史（本地未启动不计失败）
    crate::diagnose::merge_diagnosis_history(&mut patch, current);
    let current_title = current
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let remote_title = patch
        .get("remoteTitle")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let title_changed = !title_is_url(current_title, url)
        && netcore::titles_differ(current_title, remote_title);
    patch["titleChanged"] = json!(title_changed);
    let description_empty = current
        .get("description")
        .and_then(|v| v.as_str())
        .map(|text| text.trim().is_empty())
        .unwrap_or(true);
    if description_empty {
        let summary = patch
            .get("siteInfo")
            .and_then(|info| info.get("summary"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !summary.is_empty() {
            patch["description"] = json!(summary);
        }
    }
    patch
}

fn title_is_url(title: &str, url: &str) -> bool {    let title = title.trim();
    if title.is_empty() {
        return true;
    }
    title.eq_ignore_ascii_case(url)
        || title
            .trim_end_matches('/')
            .eq_ignore_ascii_case(url.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(title: &str, description: &str) -> Value {
        json!({ "title": title, "description": description })
    }

    #[test]
    fn compose_patch_keeps_site_profile_and_skips_errors() {
        let validate = json!({
            "status": "ok",
            "code": 200,
            "ms": 123,
            "message": "ok",
            "finalUrl": "https://example.com/",
            "redirected": false,
            "domainChanged": false,
            "remoteTitle": "示例站点",
            "serverHeader": "nginx",
            "remoteIp": "1.2.3.4",
            "siteProfile": {
                "siteName": "示例站点",
                "siteType": "网站",
                "summary": "一个示例站点",
                "themeColor": "#0ea5e9",
                "keywords": ["示例"],
                "capabilities": ["HTTPS 加密"],
                "techStack": ["Nginx"],
                "cdn": "",
                "rssUrl": ""
            }
        });
        let patch = compose_patch(
            &validate,
            &json!({ "error": "geo failed" }),
            &json!({ "registrar": "Example Inc", "raw": "long text" }),
            Some("abc.png".to_string()),
            "https://example.com/",
        );
        assert!(patch.get("geo").is_none(), "失败项不得覆盖旧值");
        assert!(patch["whois"].get("raw").is_none());
        assert_eq!(patch["favicon"], json!("abc.png"));
        assert_eq!(patch["siteInfo"]["themeColor"], json!("#0ea5e9"));
        assert_eq!(patch["remoteIp"], json!("1.2.3.4"));
    }

    #[test]
    fn compose_patch_filters_loopback_and_prefers_geo_ip() {
        let validate = json!({
            "status": "ok",
            "code": 200,
            "ms": 10,
            "message": "ok",
            "finalUrl": "https://example.com/",
            "remoteIp": "127.0.0.1",
            "dnsIp": "198.18.0.5",
            "siteProfile": { "siteName": "Example", "siteType": "网站" }
        });
        let patch = compose_patch(
            &validate,
            &json!({ "ip": "8.8.8.8", "country": "美国" }),
            &Value::Null,
            None,
            "https://example.com/",
        );
        assert_eq!(patch["remoteIp"], json!("8.8.8.8"));

        let patch = compose_patch(
            &json!({
                "status": "ok",
                "code": 200,
                "finalUrl": "https://example.com/",
                "remoteIp": "127.0.0.1",
                "siteProfile": { "siteName": "Example" }
            }),
            &json!({ "ip": "192.168.1.2" }),
            &Value::Null,
            None,
            "https://example.com/",
        );
        assert_eq!(patch["remoteIp"], json!(""));
    }

    #[test]
    fn apply_context_sets_title_changed_and_fills_empty_description() {
        let patch = json!({
            "remoteTitle": "新标题",
            "siteInfo": { "summary": "站点摘要" }
        });
        let merged = apply_context(patch, &current("旧标题", ""), "https://example.com/");
        assert_eq!(merged["titleChanged"], json!(true));
        assert_eq!(merged["description"], json!("站点摘要"));

        let patch = json!({ "remoteTitle": "新标题", "siteInfo": { "summary": "站点摘要" } });
        let merged = apply_context(patch, &current("用户写的摘要", "已存在"), "https://example.com/");
        assert!(merged.get("description").is_none(), "不得覆盖用户描述");
    }

    #[test]
    fn apply_context_accumulates_diagnosis_history() {
        // 巡检落库同样必须累积检测轨迹：轮次 +1、成功归零连续失败、历史最多 5 条
        let current = json!({
            "checkAttempts": 3,
            "consecutiveFailures": 2,
            "diagnosis": { "history": [{ "at": 1, "status": "dead" }] }
        });
        let patch = json!({
            "status": "ok",
            "statusCode": 200,
            "responseTime": 88,
            "diagnosis": { "kind": "ok", "via": "direct" }
        });
        let merged = apply_context(patch, &current, "https://example.com/");
        assert_eq!(merged["checkAttempts"], json!(4));
        assert_eq!(merged["consecutiveFailures"], json!(0), "成功必须归零");
        let history = merged["diagnosis"]["history"].as_array().unwrap();
        assert_eq!(history.len(), 2, "继承旧轨迹并追加本次");
        assert_eq!(history.last().unwrap()["status"], json!("ok"));
    }

    #[test]
    fn apply_context_marks_local_offline_without_failure() {
        // 本地未启动落库：state 精准、不计入连续失败
        let current = json!({ "checkAttempts": 1, "consecutiveFailures": 2 });
        let patch = json!({
            "status": "local_offline",
            "statusCode": 0,
            "responseTime": 0,
            "diagnosis": { "kind": "local_offline", "via": "local" }
        });
        let merged = apply_context(patch, &current, "http://192.168.1.10:8080/");
        assert_eq!(merged["status"], json!("local_offline"));
        assert_ne!(merged["status"], json!("dead"));
        assert_eq!(merged["consecutiveFailures"], json!(2), "本地未启动不得累加失败");
        assert_eq!(merged["checkAttempts"], json!(2));
    }

    #[test]
    fn apply_context_preserves_user_trusted_security_mark() {
        let patch = json!({
            "remoteTitle": "新标题",
            "security": { "level": "danger", "score": 80, "trusted": false }
        });
        let current = json!({ "security": { "trusted": true } });
        let merged = apply_context(patch, &current, "https://example.com/");
        assert_eq!(merged["security"]["trusted"], json!(true));
        // 原始等级 / 分数 / 信号保留，UI 按 trusted 降噪
        assert_eq!(merged["security"]["level"], json!("danger"));
        assert_eq!(merged["security"]["score"], json!(80));
    }

    #[test]
    fn local_service_inspection_short_circuits_external_lookups() {
        // P1-4：本地 / 内网服务绝不能派生 Geo / WHOIS / 预览 / 图标 / 云安全查询，
        // 既防内网主机名外泄，也避免 32s 串行超时。
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(300))
            .build()
            .unwrap();
        let dir = std::env::temp_dir();
        let patch = tauri::async_runtime::block_on(inspect_url(
            &client,
            None,
            &dir,
            "http://nas.local:5000/",
            true,
            true,
            false,
            false,
            None,
        ));
        assert!(
            matches!(patch["status"].as_str(), Some("local_ok") | Some("local_offline")),
            "本地主机必须走本地探活分支：{patch}"
        );
        assert_ne!(patch["status"], json!("dead"), "本地服务绝不能判死");
        // 不得携带任何外泄型字段
        assert!(patch.get("geo").is_none(), "不得查询 Geo：{patch}");
        assert!(patch.get("whois").is_none(), "不得查询 WHOIS：{patch}");
        assert!(patch.get("favicon").is_none(), "不得抓取远程图标：{patch}");
        assert!(patch.get("security").is_none(), "不得做云安全查询：{patch}");
    }

    #[test]
    fn security_scan_skips_local_service_urls() {
        // `security:scan` 同样不得把内网主机名送去云端情报查询
        let client = reqwest::Client::builder().build().unwrap();
        let settings = crate::threat::ThreatSettings::default();
        let security = crate::threat::InspectSecurity {
            feeds: None,
            settings: &settings,
        };
        let report = tauri::async_runtime::block_on(scan_security(
            &client,
            "http://intranet:8080/admin",
            false,
            Some(&security),
            None,
        ));
        assert!(report.is_null(), "本地服务不应产出安全报告");
    }

    #[test]
    fn security_scan_returns_report_after_trust_preserved() {
        // `security:scan` 必须返回 preserve 之后的结果，
        // 否则检视栏手动复检会把 trusted: true 冲回 false。
        let fresh_report = json!({
            "level": "danger",
            "score": 90,
            "trusted": false,
            "analyzed": true
        });
        let current = json!({ "security": { "trusted": true } });
        let mut patch = json!({
            "security": fresh_report,
            "lastEnrichedAt": 1_800_000_000_000i64
        });
        preserve_security_trust(&mut patch, &current);
        let stored = patch["security"].clone();
        assert_eq!(stored["trusted"], json!(true), "返回给前端的必须是保留信任后的报告");
        assert_eq!(stored["level"], json!("danger"));
        assert_eq!(stored["score"], json!(90));

        // 未信任的书签保持 trusted: false
        let mut patch = json!({ "security": json!({ "level": "safe", "trusted": false }) });
        preserve_security_trust(&mut patch, &json!({ "security": { "trusted": false } }));
        assert_eq!(patch["security"]["trusted"], json!(false));
    }

    #[test]
    fn merge_preview_deeply_completes_site_profile() {
        let mut patch = json!({
            "siteInfo": {
                "siteName": "example.com",
                "siteType": "网站",
                "summary": "",
                "capabilities": ["HTTPS 加密"],
                "techStack": ["Nginx"],
                "themeColor": ""
            }
        });
        merge_preview(
            &mut patch,
            &json!({
                "hash": "h1",
                "imageWidth": 1200,
                "imageHeight": 630,
                "imageFit": "cover",
                "profile": {
                    "siteName": "可灵 AI",
                    "siteType": "AI 应用",
                    "summary": "新一代 AI 创意生产力平台",
                    "themeColor": "#2563eb",
                    "capabilities": ["支持 RSS 订阅"],
                    "techStack": ["Vite"],
                    "keywords": ["AI"],
                    "cdn": "Cloudflare"
                }
            }),
        );
        assert_eq!(patch["previewHash"], json!("h1"));
        assert_eq!(patch["siteInfo"]["siteType"], json!("AI 应用"));
        assert_eq!(patch["siteInfo"]["themeColor"], json!("#2563eb"));
        assert_eq!(patch["siteInfo"]["siteName"], json!("可灵 AI"));
        assert_eq!(patch["siteInfo"]["capabilities"], json!(["HTTPS 加密", "支持 RSS 订阅"]));
        assert_eq!(patch["siteInfo"]["techStack"], json!(["Nginx", "Vite"]));
        assert_eq!(patch["siteInfo"]["imageFit"], json!("cover"));
        assert_eq!(patch["previewMeta"]["width"], json!(1200));
    }
}
