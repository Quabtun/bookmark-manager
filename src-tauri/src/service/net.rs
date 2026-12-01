//! 网络类通道：链接校验、favicon、GeoIP、WHOIS、版本检查。
//!
//! 所有网络调用都是**异步 + 有超时**的，绝不阻塞 UI 线程；
//! 失败一律降级为业务错误对象，不让 invoke reject。

use std::time::Duration;

use serde_json::{json, Value};

use crate::db::{bookmarks, kv};
use crate::netcore;
use crate::state::AppState;

use super::{arg, as_error};

/// 原语从 `crate::netcore` 统一导出，保持既有调用点不变。
pub use crate::netcore::{
    lookup_geo_with, safe_media_path, validate_outbound_url,
};

fn read_as_data_url(path: &std::path::Path) -> Option<String> {
    netcore::read_cached_icon(path)
}

/// 共享托管 / 公共后缀平台：信任必须精确到完整 host，不能按可注册主域放宽。
fn shared_hosting_domain(host: &str) -> bool {
    [
        "github.io",
        "githubusercontent.com",
        "vercel.app",
        "netlify.app",
        "pages.dev",
        "web.app",
        "appspot.com",
        "blogspot.com",
        "wordpress.com",
        "azurewebsites.net",
    ]
    .iter()
    .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

/// 计算 `scope == "domain"` 时要写入白名单的条目：
/// 共享托管平台写完整 host，其余写可注册主域。
fn trust_domain_entry(host: &str) -> String {
    if shared_hosting_domain(host) {
        host.to_string()
    } else {
        netcore::registrable_domain(host)
    }
}

/// 取消信任时要删除的条目：所有与当前 host 精确相等或者是其子域的条目
/// （`sub.evil.xyz` 与 `evil.xyz` 一并清除），避免残留白名单继续放行。
/// 比较前统一剥离 `www.` 前缀，避免 `www.evil.xyz` 与 `evil.xyz` 互不识别而残留。
fn untrust_matches(entry: &str, host: &str) -> bool {
    let entry = entry.trim().trim_start_matches("*.").trim_end_matches('.');
    if entry.is_empty() || host.is_empty() {
        return false;
    }
    let entry = entry.strip_prefix("www.").unwrap_or(entry);
    let host = host.strip_prefix("www.").unwrap_or(host);
    host == entry || host.ends_with(&format!(".{entry}"))
}

// ---------------------------------------------------------------------------
// Favicon
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// GeoIP / WHOIS
// ---------------------------------------------------------------------------

/// Geo 查询：从 AppState 读取设置与 HTTP 客户端。
pub async fn lookup_geo(state: &AppState, url: &str) -> Value {
    let allow_online = state
        .root_db()
        .ok()
        .and_then(|db| kv::settings(&db).ok())
        .as_ref()
        .and_then(|settings| settings.get("geoip"))
        .and_then(|geoip| geoip.get("allowOnlineFallback"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let Ok(client) = state.http() else {
        return json!({ "url": url, "source": "none", "error": "HTTP 不可用" });
    };
    lookup_geo_with(&client, allow_online, url).await
}

/// WHOIS 查询：TCP 43（含 referral）→ RDAP 兜底，统一由 `netcore` 实现。
pub async fn lookup_whois(state: &AppState, url: &str) -> Value {
    let allow_online = state
        .root_db()
        .ok()
        .and_then(|db| kv::settings(&db).ok())
        .as_ref()
        .and_then(|settings| settings.get("whois"))
        .and_then(|whois| whois.get("onlineFallback"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let Ok(client) = state.http() else {
        return json!({ "url": url, "source": "none", "error": "HTTP 不可用" });
    };
    netcore::lookup_whois_with(&client, allow_online, url).await
}

/// 写库前裁剪：原始 WHOIS 文本不进入 SQLite（避免行体积膨胀）。
pub fn slim_whois(value: &Value) -> Value {
    let mut slim = value.clone();
    if let Some(map) = slim.as_object_mut() {
        map.remove("raw");
    }
    slim
}

// ---------------------------------------------------------------------------
// 版本检查
// ---------------------------------------------------------------------------

fn version_is_newer(remote: &str, local: &str) -> bool {
    // 解析成（主版本三段数字, 是否预发布）：`v1.2.3-beta.1` → ([1,2,3], true)
    let parse = |text: &str| -> (Vec<i64>, bool) {
        let trimmed = text.trim().trim_start_matches(['v', 'V']);
        let mut parts = trimmed.splitn(2, '-');
        let core = parts.next().unwrap_or("");
        let prerelease = parts.next().is_some();
        let numbers = core
            .split('.')
            .map(|part| part.parse::<i64>().unwrap_or(0))
            .collect();
        (numbers, prerelease)
    };
    let (remote_parts, remote_pre) = parse(remote);
    let (local_parts, local_pre) = parse(local);
    for index in 0..remote_parts.len().max(local_parts.len()) {
        let x = remote_parts.get(index).copied().unwrap_or(0);
        let y = local_parts.get(index).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    // 主版本完全相同：当前正式版、远端只是预发布 → 不视为更新；
    // 其余同版本情况（含双方预发布）同样不算更新。
    if !local_pre && remote_pre {
        return false;
    }
    false
}

async fn updater_check(state: &AppState, silent: bool) -> Result<Value, String> {
    let current = env!("CARGO_PKG_VERSION");
    let client = state.http()?;
    let response = client
        .get("https://api.github.com/repos/Quabtun/bookmark-manager-releases/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "bookmark-manager")
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    let body: Value = match response {
        Ok(resp) if resp.status().is_success() => {
            let bytes = match crate::netcore::read_body_limited(resp, 512 * 1024).await {
                Ok(bytes) => bytes,
                Err(err) => {
                    return Ok(json!({
                        "state": "error",
                        "message": err,
                        "currentVersion": current
                    }))
                }
            };
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(json) => json,
                Err(err) => {
                    return Ok(json!({
                        "state": "error",
                        "message": err.to_string(),
                        "currentVersion": current
                    }))
                }
            }
        }
        Ok(resp) => {
            return Ok(json!({
                "state": "error",
                "message": format!("GitHub API: HTTP {}", resp.status().as_u16()),
                "currentVersion": current
            }))
        }
        Err(err) => {
            return Ok(json!({
                "state": if silent { "idle" } else { "error" },
                "message": err.to_string(),
                "currentVersion": current
            }))
        }
    };
    let latest = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let available = !latest.is_empty() && version_is_newer(&latest, current);
    Ok(json!({
        "state": if available { "available" } else { "latest" },
        "currentVersion": current,
        "latestVersion": latest,
        "releaseUrl": body.get("html_url").and_then(|v| v.as_str()).unwrap_or(""),
        "notes": body.get("body").and_then(|v| v.as_str()).unwrap_or(""),
        "publishedAt": body.get("published_at").and_then(|v| v.as_str()).unwrap_or("")
    }))
}

// ---------------------------------------------------------------------------
// 通道分发
// ---------------------------------------------------------------------------

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "validate:one" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("");
            match state.http() {
                Ok(client) => {
                    // 代理双路复核：直连受阻时用一个探测客户端验证「是否需要代理」
                    let probe = state.probe_proxy_client();
                    let proxy_client = probe.as_ref().map(|(client, _)| client);
                    let proxy_enabled = probe.as_ref().map(|(_, flag)| *flag).unwrap_or(false);
                    Ok(
                        crate::netcore::validate_one_full(
                            &client,
                            proxy_client,
                            url,
                            proxy_enabled,
                        )
                        .await,
                    )
                }
                Err(err) => Err(err),
            }
        }
        "favicon:fetch" => match state.http() {
            Ok(client) => {
                let client = client.clone();
                let dir = state.data_dir().join("favicons");
                let url = arg(args, 0);
                let url = url.as_str().unwrap_or("");
                // 可选第 2 参数 force：强制刷新图标并原子替换旧缓存
                let force = args.get(1).and_then(|value| value.as_bool()).unwrap_or(false);
                Ok(match crate::netcore::fetch_favicon_with_html(
                    &client, &dir, url, url, None, force,
                )
                .await
                {
                    Some(name) => json!(name),
                    None => Value::Null,
                })
            }
            Err(err) => Err(err),
        },
        "favicon:path" => {
            let name = arg(args, 0);
            let name = name.as_str().unwrap_or("");
            if name.is_empty() {
                return Some(Ok(Value::Null));
            }
            let path = match safe_media_path(&state.data_dir(), "favicons", name) {
                Some(path) => path,
                None => return Some(Ok(Value::Null)),
            };
            Ok(match read_as_data_url(&path) {
                Some(url) => json!(url),
                None => Value::Null,
            })
        }
        "site:inspect" => {
            let raw_url = arg(args, 0);
            let url = raw_url.as_str().unwrap_or("").trim().to_string();
            if url.is_empty() {
                return Some(Ok(as_error("URL 为空")));
            }
            let id = arg(args, 1)
                .as_str()
                .map(|value| value.to_string())
                .filter(|value| !value.is_empty());
            // await 前锁定当前环境库 / env_id / 客户端，防止切环境后串写或误广播
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let env_id = state.active_env_id();
            let client = match state.http() {
                Ok(client) => client,
                Err(err) => return Some(Err(err)),
            };
            // 威胁情报过期时后台刷新；本次仍用当前快照，单次巡检 0 额外 HTML GET
            let threat_settings = state.threat_settings();
            // 隐私总开关关闭时跳过安全分析与后台情报拉取
            let security_enabled = threat_settings.analysis_enabled();
            if security_enabled && threat_settings.enable_local_feeds {
                state.threat_feeds.ensure_fresh_background(client.clone());
            }
            let feeds = if security_enabled && threat_settings.enable_local_feeds {
                Some(state.threat_feeds.snapshot())
            } else {
                None
            };
            let security = if security_enabled {
                Some(crate::threat::InspectSecurity {
                    feeds: feeds.as_deref(),
                    settings: &threat_settings,
                })
            } else {
                None
            };
            let settings = state
                .root_db()
                .ok()
                .and_then(|root| kv::settings(&root).ok())
                .unwrap_or(Value::Null);
            let allow_geo = settings
                .get("geoip")
                .and_then(|geoip| geoip.get("allowOnlineFallback"))
                .and_then(|value| value.as_bool())
                .unwrap_or(true);
            let allow_whois = settings
                .get("whois")
                .and_then(|whois| whois.get("onlineFallback"))
                .and_then(|value| value.as_bool())
                .unwrap_or(true);
            // 视口轻检只做状态 + 画像（可选关闭 Geo / WHOIS），选中秒检默认全开
            let options = arg(args, 2);
            let include_geo = allow_geo
                && options
                    .get("includeGeo")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(true);
            let include_whois = allow_whois
                && options
                    .get("includeWhois")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(true);
            let force_favicon = options
                .get("force")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let data_dir = state.data_dir();
            // 代理双路复核客户端：直连受阻时用于确认「是否需要代理」
            let probe = state.probe_proxy_client();
            let proxy_client = probe.as_ref().map(|(client, _)| client);
            let effective_proxy = probe.as_ref().map(|(_, flag)| *flag).unwrap_or(false);
            // 单次抓取：巡检内部复用 HTML 生成预览 / 图标，不再重复 GET
            let patch = crate::inspect::inspect_url(
                &client,
                proxy_client,
                &data_dir,
                &url,
                include_geo,
                include_whois,
                effective_proxy,
                force_favicon,
                security.as_ref(),
            )
            .await;
            let mut result = patch.clone();
            if let Some(id) = id.clone() {
                let current = db
                    .read()
                    .ok()
                    .and_then(|conn| bookmarks::get_by_id(&conn, &id).ok().flatten())
                    .unwrap_or_else(|| json!({}));
                let patch = crate::inspect::apply_context(patch, &current, &url);
                if let Err(err) = bookmarks::update(&db, &id, &patch) {
                    return Some(Ok(as_error(&format!("写入站点信息失败: {err}"))));
                }
                // 环境 / dataDir 已切换：只写回原库，绝不向新库广播旧结果
                let same_db = state
                    .db()
                    .ok()
                    .map(|current| std::sync::Arc::ptr_eq(&current, &db))
                    .unwrap_or(false);
                if state.active_env_id() == env_id && same_db {
                    let mut payload = patch.clone();
                    if let Some(map) = payload.as_object_mut() {
                        map.insert("id".into(), json!(id));
                    }
                    crate::events::emit(&state.app, "bm:site-inspected", payload);
                }
                result = patch;
            }
            if let Some(map) = result.as_object_mut() {
                map.insert("ok".into(), json!(true));
                map.insert("id".into(), json!(id));
            }
            Ok(result)
        }
        "link:diagnose" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("").trim().to_string();
            if url.is_empty() {
                return Some(Ok(as_error("URL 为空")));
            }
            let id = arg(args, 1)
                .as_str()
                .map(|value| value.to_string())
                .filter(|value| !value.is_empty());
            let options = arg(args, 2);
            // 轮次：默认 2，最高 3（每次调用都实测，不走冷却）
            let attempts = options
                .get("attempts")
                .and_then(Value::as_u64)
                .unwrap_or(crate::diagnose::DEFAULT_ATTEMPTS as u64)
                .clamp(1, crate::diagnose::MAX_ATTEMPTS as u64) as u32;
            let prefer_proxy = options
                .get("preferProxy")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            // await 前捕获环境库 / env_id，避免切环境后串写或误广播
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let env_id = state.active_env_id();
            let client = match state.http() {
                Ok(client) => client,
                Err(err) => return Some(Err(err)),
            };
            // 代理双路：只有用户未启用代理时才需要单独探测客户端
            let probe = if prefer_proxy && !state.proxy_enabled() {
                state.probe_proxy_client()
            } else {
                None
            };
            let (proxy_client, proxy_enabled) = match probe.as_ref() {
                Some((client, flag)) => (Some(client), *flag),
                None => (None, state.proxy_enabled()),
            };
            // 旧书签记录：用于累积检测轮次与历史轨迹
            let current = id
                .as_deref()
                .and_then(|bookmark_id| {
                    db.read().ok().and_then(|conn| {
                        bookmarks::get_by_id(&conn, bookmark_id).ok().flatten()
                    })
                })
                .unwrap_or_else(|| json!({}));
            let mut report = crate::diagnose::diagnose_link(
                &client,
                proxy_client,
                &url,
                proxy_enabled,
                &current,
                attempts,
            )
            .await;
            // 持续不可达时补 WHOIS 证据：域名过期 / 未注册直接升级为 domain_expired
            let status = report
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if status == "dead" {
                let allow_whois = state
                    .root_db()
                    .ok()
                    .and_then(|root| kv::settings(&root).ok())
                    .and_then(|settings| settings.get("whois").cloned())
                    .and_then(|whois| whois.get("onlineFallback").and_then(Value::as_bool))
                    .unwrap_or(true);
                if allow_whois {
                    let whois = crate::netcore::lookup_whois_with(&client, true, &url).await;
                    crate::diagnose::apply_whois_evidence(&mut report, &whois);
                }
            }
            if let Some(bookmark_id) = id.clone() {
                // 与 jobs worker 共用同一份补丁口径（字段集合完全一致）
                let patch = crate::diagnose::diagnosis_patch(&report);
                if let Err(err) = bookmarks::update(&db, &bookmark_id, &patch) {
                    return Some(Ok(as_error(&format!("写入诊断结果失败: {err}"))));
                }
                // 环境 / dataDir 隔离：只写回原库，绝不向新库广播旧结果
                let same_db = state
                    .db()
                    .ok()
                    .map(|current| std::sync::Arc::ptr_eq(&current, &db))
                    .unwrap_or(false);
                if state.active_env_id() == env_id && same_db {
                    let mut payload = patch.clone();
                    if let Some(map) = payload.as_object_mut() {
                        map.insert("id".into(), json!(bookmark_id));
                    }
                    crate::events::emit(&state.app, "bm:site-inspected", payload);
                }
                // 返回落库后的完整补丁（与 jobs 路径一致），前端可直接采用
                let mut out = patch.clone();
                if let Some(out_map) = out.as_object_mut() {
                    out_map.insert("ok".into(), json!(true));
                    out_map.insert("id".into(), json!(bookmark_id));
                }
                return Some(Ok(out));
            }
            if let Some(map) = report.as_object_mut() {
                map.insert("ok".into(), json!(true));
                map.insert("id".into(), json!(id));
            }
            Ok(report)
        }
        "geo:lookup" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("");
            // 在 await 前锁定当前环境的库：期间若切换环境，结果不能写进新库
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let geo = lookup_geo(state, url).await;
            let id = arg(args, 1).as_str().map(|s| s.to_string());
            if let Some(id) = id {
                if geo.get("error").is_none() {
                    let _ = bookmarks::update(&db, &id, &json!({ "geo": geo }));
                }
            }
            Ok(geo)
        }
        "whois:lookup" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("");
            // 同上：先捕获环境库，避免切环境后错写
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let whois = lookup_whois(state, url).await;
            let id = arg(args, 1).as_str().map(|s| s.to_string());
            if let Some(id) = id {
                if whois.get("error").is_none() {
                    let slim = slim_whois(&whois);
                    let _ = bookmarks::update(&db, &id, &json!({ "whois": slim }));
                }
            }
            Ok(whois)
        }
        "security:scan" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("").trim().to_string();
            if url.is_empty() {
                return Some(Ok(as_error("URL 为空")));
            }
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let env_id = state.active_env_id();
            let client = match state.http() {
                Ok(client) => client,
                Err(err) => return Some(Err(err)),
            };
            let id = args
                .get(1)
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|value| !value.is_empty());
            let threat_settings = state.threat_settings();
            // 隐私总开关关闭时跳过安全分析与后台情报拉取
            let security_enabled = threat_settings.analysis_enabled();
            if security_enabled && threat_settings.enable_local_feeds {
                state.threat_feeds.ensure_fresh_background(client.clone());
            }
            let feeds = if security_enabled && threat_settings.enable_local_feeds {
                Some(state.threat_feeds.snapshot())
            } else {
                None
            };
            let security = if security_enabled {
                Some(crate::threat::InspectSecurity {
                    feeds: feeds.as_deref(),
                    settings: &threat_settings,
                })
            } else {
                None
            };
            let cached_whois = id
                .as_deref()
                .and_then(|bookmark_id| {
                    db.read().ok().and_then(|conn| {
                        bookmarks::get_by_id(&conn, bookmark_id)
                            .ok()
                            .flatten()
                            .and_then(|item| item.get("whois").cloned())
                    })
                })
                .unwrap_or(Value::Null);
            let report = crate::inspect::scan_security(
                &client,
                &url,
                state.proxy_enabled(),
                security.as_ref(),
                Some(&cached_whois),
            )
            .await;
            // 隐私总开关关闭时不落库、不广播，保留书签已有安全报告（绝不清空历史证据）
            if report.is_null() {
                return Some(Ok(json!({
                    "ok": true,
                    "id": id,
                    "security": Value::Null,
                    "skipped": "security-disabled"
                })));
            }
            if let Some(id) = id.clone() {
                let current = db
                    .read()
                    .ok()
                    .and_then(|conn| bookmarks::get_by_id(&conn, &id).ok().flatten())
                    .unwrap_or_else(|| json!({}));
                let mut patch = json!({
                    "security": report,
                    "lastEnrichedAt": kv::now_millis()
                });
                crate::inspect::preserve_security_trust(&mut patch, &current);
                if let Err(err) = bookmarks::update(&db, &id, &patch) {
                    return Some(Ok(as_error(&format!("写入安全报告失败: {err}"))));
                }
                let same_db = state
                    .db()
                    .ok()
                    .map(|current| std::sync::Arc::ptr_eq(&current, &db))
                    .unwrap_or(false);
                if state.active_env_id() == env_id && same_db {
                    let mut payload = patch.clone();
                    if let Some(map) = payload.as_object_mut() {
                        map.insert("id".into(), json!(id));
                    }
                    crate::events::emit(&state.app, "bm:site-inspected", payload);
                }
                // 返回保留信任后的结果：否则手动复检会把 trusted 冲回 false
                let stored = patch.get("security").cloned().unwrap_or(report);
                return Some(Ok(json!({ "ok": true, "id": id, "security": stored })));
            }
            Ok(json!({ "ok": true, "id": Value::Null, "security": report }))
        }
        "security:syncFeeds" => {
            let client = match state.http() {
                Ok(client) => client,
                Err(err) => return Some(Err(err)),
            };
            Ok(state.threat_feeds.refresh(&client).await)
        }
        "security:feedStatus" => Ok(state.threat_feeds.status()),
        "security:trust" => {
            let id = arg(args, 0);
            let id = id.as_str().unwrap_or("");
            let trusted = args.get(1).and_then(Value::as_bool).unwrap_or(false);
            let scope = args
                .get(2)
                .and_then(|value| {
                    value.as_str().or_else(|| {
                        value.get("scope").and_then(Value::as_str)
                    })
                })
                .unwrap_or("bookmark");
            if id.is_empty() {
                return Some(Ok(as_error("缺少书签 ID")));
            }
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let current = {
                let conn = match db.read() {
                    Ok(conn) => conn,
                    Err(error) => {
                        return Some(Ok(as_error(&format!("数据库锁失败: {error}"))))
                    }
                };
                match bookmarks::get_by_id(&conn, id) {
                    Ok(Some(item)) => item,
                    Ok(None) => return Some(Ok(as_error("书签不存在"))),
                    Err(err) => return Some(Ok(as_error(&err))),
                }
            };
            let mut security = current
                .get("security")
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            // 域名级信任只写白名单，不在单条书签上写死 trusted，避免语义漂移
            if scope != "domain" {
                security["trusted"] = json!(trusted);
            }
            if let Err(err) = bookmarks::update(&db, id, &json!({ "security": security })) {
                return Some(Ok(as_error(&format!("更新信任状态失败: {err}"))));
            }
            if scope == "domain" {
                let host = url::Url::parse(
                    current.get("url").and_then(Value::as_str).unwrap_or(""),
                )
                .ok()
                .and_then(|parsed| netcore::normalized_host(&parsed))
                .unwrap_or_default();
                // 共享托管平台写入完整 host，绝不写公共后缀（否则信任一个博客放行整站）
                let domain = trust_domain_entry(&host);
                if !domain.is_empty() {
                    let root = match state.root_db() {
                        Ok(root) => root,
                        Err(err) => return Some(Err(err)),
                    };
                    let mut values = match kv::settings(&root) {
                        Ok(values) => values,
                        Err(err) => return Some(Ok(as_error(&err))),
                    };
                    let mut section = values
                        .get("security")
                        .filter(|value| value.is_object())
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let mut domains: Vec<String> = section
                        .get("trustedDomains")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(|item| item.trim().to_ascii_lowercase())
                                .filter(|item| !item.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    if trusted {
                        if !domains.iter().any(|item| item == &domain) {
                            domains.push(domain);
                        }
                    } else {
                        // 取消信任：移除所有匹配当前 host 的条目（含 sub.evil.xyz 这类子域白名单）
                        domains.retain(|item| !untrust_matches(item, &host));
                        // 同时恢复单书签 trusted，避免残留「已信任」状态
                        security["trusted"] = json!(false);
                        let _ = bookmarks::update(&db, id, &json!({ "security": security }));
                    }
                    section["trustedDomains"] = json!(domains);
                    values["security"] = section;
                    if let Err(err) = kv::save_settings(&root, &values) {
                        return Some(Ok(as_error(&format!("保存信任域名失败: {err}"))));
                    }
                }
            }
            Ok(json!({ "ok": true, "security": security }))
        }
        "updater:version" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "isPackaged": cfg!(not(debug_assertions)),
            "isPortable": false,
            "canAutoUpdate": false
        })),
        "updater:check" => {
            let silent = arg(args, 0).as_bool().unwrap_or(false);
            updater_check(state, silent).await
        }
        "updater:openReleases" => {
            const DEFAULT_RELEASES_URL: &str =
                "https://github.com/Quabtun/bookmark-manager-releases/releases";
            let requested = arg(args, 0);
            let raw = requested
                .as_str()
                .or_else(|| requested.get("releaseUrl").and_then(|v| v.as_str()));
            let url = raw
                .map(str::trim)
                .filter(|value| value.starts_with("https://github.com/"))
                .unwrap_or(DEFAULT_RELEASES_URL);
            match open::that(url) {
                Ok(()) => Ok(json!({ "ok": true, "url": url })),
                Err(err) => Ok(as_error(&format!("打开浏览器失败: {err}"))),
            }
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_blocks_loopback_private_and_metadata() {
        for url in [
            "http://127.0.0.1/",
            "http://10.0.0.8/internal",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/",
            "http://localhost:8080/",
            "file:///etc/passwd",
            "ftp://example.com/x",
        ] {
            assert!(
                validate_outbound_url(url, false).is_err(),
                "{url} 应被 SSRF 防护拦截"
            );
        }
        assert!(validate_outbound_url("https://example.com/", false).is_ok());
        assert!(validate_outbound_url("http://127.0.0.1/", true).is_ok());
        assert!(crate::netcore::is_blocked_outbound_url("http://169.254.169.254/"));
        assert!(!crate::netcore::is_blocked_outbound_url("https://www.youtube.com/embed/x"));
        assert!(!crate::netcore::is_blocked_outbound_url("https://example.com/"));
    }

    #[test]
    fn media_path_rejects_traversal_and_absolute_paths() {
        let dir = std::env::temp_dir().join(format!("bm-net-test-{}", std::process::id()));
        let favicons = dir.join("favicons");
        std::fs::create_dir_all(&favicons).unwrap();
        std::fs::write(favicons.join("abc123.png"), b"not-a-real-png").unwrap();

        assert!(safe_media_path(&dir, "favicons", "abc123.png").is_some());
        assert!(safe_media_path(&dir, "favicons", "../../bookmarks.db").is_none());
        assert!(safe_media_path(&dir, "favicons", "/etc/passwd").is_none());
        assert!(safe_media_path(&dir, "favicons", "..\\secret.png").is_none());
        assert!(safe_media_path(&dir, "favicons", "abc123.exe").is_none());
        assert!(safe_media_path(&dir, "favicons", "missing.png").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn svg_sanitizer_rejects_script_payloads() {
        assert!(crate::netcore::svg_bytes_are_safe(b"<svg><circle r='1'/></svg>"));
        assert!(!crate::netcore::svg_bytes_are_safe(b"<svg><script>alert(1)</script></svg>"));
        assert!(!crate::netcore::svg_bytes_are_safe(b"<svg onload='alert(1)'></svg>"));
        assert!(!crate::netcore::svg_bytes_are_safe(b"<svg><foreignObject></foreignObject></svg>"));
        assert!(!crate::netcore::svg_bytes_are_safe(b"<svg><a href='javascript:alert(1)'></a></svg>"));
    }

    #[test]
    fn trust_domain_entry_keeps_full_host_for_shared_platforms() {
        // 共享托管平台必须精确到完整 host，否则信任一个博客会放行整站
        assert_eq!(trust_domain_entry("myblog.github.io"), "myblog.github.io");
        assert_eq!(trust_domain_entry("app.vercel.app"), "app.vercel.app");
        assert_eq!(trust_domain_entry("docs.pages.dev"), "docs.pages.dev");
        // 普通站点收敛为可注册主域
        assert_eq!(trust_domain_entry("login.evil.xyz"), "evil.xyz");
        assert_eq!(trust_domain_entry("www.amazon.co.jp"), "amazon.co.jp");
    }

    #[test]
    fn untrust_matches_removes_subdomain_whitelist_entries() {
        // 取消 trust 时必须一并清掉子域白名单，否则残留条目继续放行
        assert!(untrust_matches("evil.xyz", "sub.evil.xyz"));
        assert!(untrust_matches("*.evil.xyz", "sub.evil.xyz"));
        assert!(untrust_matches("sub.evil.xyz", "sub.evil.xyz"));
        assert!(!untrust_matches("evil.xyz", "not-evil.xyz"));
        assert!(!untrust_matches("other.example", "sub.evil.xyz"));
        assert!(!untrust_matches("", "sub.evil.xyz"));
        // www. 前缀必须双向剥离，否则「取消信任」会失败一次
        assert!(untrust_matches("www.evil.xyz", "evil.xyz"));
        assert!(untrust_matches("evil.xyz", "www.evil.xyz"));
        assert!(untrust_matches("www.evil.xyz", "www.evil.xyz"));
    }
}
