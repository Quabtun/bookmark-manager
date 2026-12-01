//! 单条作业处理器：favicon / preview / validate / geo。
//!
//! 所有处理器都是纯异步函数，输入 `JobContext`（数据库、HTTP 客户端、缓存目录）
//! 与 `JobItem`，返回 `Outcome`。它们不接触 UI，也不在主线程执行。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{json, Value};

use crate::db::bookmarks;
use crate::db::kv;
use crate::db::Db;
use crate::events;
use crate::netcore as net;
use crate::preview;
use crate::jobs::store::JobItem;

#[derive(Clone)]
pub struct JobContext {
    pub kind: String,
    /// 当前环境库：任务结果写回这里。
    pub db: Arc<Db>,
    /// 全局主库：代理、GeoIP/WHOIS 在线兜底等全局设置只从这里读取。
    pub settings_db: Arc<Db>,
    /// HTTP 客户端：可能因代理 / 隐私设置变更被整体替换，
    /// 因此用 `RwLock` 包裹，`job:resume` 时能就地刷新，暂停期间改的设置立即生效。
    pub client: Arc<RwLock<reqwest::Client>>,
    pub data_dir: PathBuf,
    pub app: tauri::AppHandle,
    /// 本地离线威胁情报库（跨环境共享）。
    pub threat_feeds: Arc<crate::threat::ThreatFeedStore>,
    /// 安全设置（云检测开关、已解封 Key、信任域名）：同样可被 resume 刷新。
    pub threat_settings: Arc<RwLock<Arc<crate::threat::ThreatSettings>>>,
    /// 环境切换后置位：worker 必须在写库 / 派发事件前检查，避免污染新环境。
    pub detach: Arc<AtomicBool>,
    /// 系统代理探测客户端缓存（仅未启用应用内代理时使用）。
    /// 外层 `Some` 表示「已探测过」，内层 `None` 是负缓存（确认无代理）。
    pub probe_proxy: Arc<std::sync::Mutex<Option<Option<reqwest::Client>>>>,
}

impl JobContext {
    pub fn detached(&self) -> bool {
        self.detach.load(Ordering::Acquire)
    }

    /// 当前 HTTP 客户端快照（克隆廉价：`reqwest::Client` 内部是 Arc）。
    pub fn client(&self) -> reqwest::Client {
        self.client
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| reqwest::Client::new())
    }

    /// 当前安全设置快照。
    pub fn threat_settings(&self) -> Arc<crate::threat::ThreatSettings> {
        self.threat_settings
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| Arc::new(crate::threat::ThreatSettings::default()))
    }

    /// 暂停恢复后刷新代理客户端与安全设置：暂停期间改的配置必须立刻生效。
    pub fn refresh(&self, client: reqwest::Client, settings: Arc<crate::threat::ThreatSettings>) {
        if let Ok(mut guard) = self.client.write() {
            *guard = client;
        }
        if let Ok(mut guard) = self.threat_settings.write() {
            *guard = settings;
        }
        // 代理 / 系统设置可能已变：清空探测缓存，避免继续用旧代理（含负缓存）
        if let Ok(mut guard) = self.probe_proxy.lock() {
            *guard = None;
        }
    }

    /// 系统 / 环境变量代理探测客户端：仅在用户未启用代理时有意义。
    ///
    /// 缓存为 `Option<Option<Client>>`，支持**负缓存**：确认无系统代理时记住 `None`，
    /// 否则 1,000 条任务会重复探测 1,000 次注册表 / 环境变量。
    pub fn probe_proxy_client(&self) -> Option<reqwest::Client> {
        if self.proxy_enabled() {
            return None;
        }
        if let Ok(guard) = self.probe_proxy.lock() {
            if let Some(cached) = guard.as_ref() {
                return cached.clone();
            }
        }
        let built = crate::diagnose::detect_system_proxy().and_then(|hint| {
            // 统一由 hint 拼 URL：`host` 可能自带 `socks5://`，外部再拼会重复
            let addr = hint.proxy_url();
            if addr.is_empty() {
                return None;
            }
            // 与 `state` 共用同一构造：三条 SSRF 红线只有一份实现
            crate::netcore::build_proxy_probe_client(&addr, hint.bare_host())
        });
        if let Ok(mut guard) = self.probe_proxy.lock() {
            *guard = Some(built.clone());
        }
        built
    }

    /// 当前是否启用了非空代理（用于跳过直连 DNS 预检）。
    fn proxy_enabled(&self) -> bool {
        kv::settings(&self.settings_db)
            .ok()
            .as_ref()
            .and_then(|settings| settings.get("proxy"))
            .map(|proxy| {
                proxy
                    .get("enabled")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false)
                    && !proxy
                        .get("host")
                        .and_then(|value| value.as_str())
                        .unwrap_or("")
                        .trim()
                        .is_empty()
            })
            .unwrap_or(false)
    }
}

pub enum Outcome {
    Done(Value),
    Skipped(String),
    Failed(String),
}

/// 处理器返回的结构化日志：由 `JobRuntime::finish_item` 统一写入
/// 内存环形缓冲、`job:log` 事件与 `job_logs` 持久化表。
pub struct ProcessLog {
    pub level: &'static str,
    pub message: String,
}

/// 单条处理结果：`log` 非空时不再追加通用的「{url} 失败：{error}」行。
pub struct ProcessResult {
    pub outcome: Outcome,
    pub log: Option<ProcessLog>,
}

impl ProcessResult {
    pub(crate) fn plain(outcome: Outcome) -> Self {
        Self { outcome, log: None }
    }

    fn logged(outcome: Outcome, level: &'static str, message: String) -> Self {
        Self {
            outcome,
            log: Some(ProcessLog { level, message }),
        }
    }
}

pub async fn process_item(ctx: &JobContext, item: &JobItem) -> ProcessResult {
    if item.url.trim().is_empty() {
        return ProcessResult::plain(Outcome::Skipped("空 URL".to_string()));
    }
    match ctx.kind.as_str() {
        // 巡检自带结构化逐条日志，必须走统一日志通道
        "inspect" => process_inspect(ctx, item).await,
        "favicon" => ProcessResult::plain(process_favicon(ctx, item).await),
        "preview" => ProcessResult::plain(process_preview(ctx, item).await),
        "validate" => ProcessResult::plain(process_validate(ctx, item).await),
        "geo" => ProcessResult::plain(process_geo(ctx, item).await),
        "whois" => ProcessResult::plain(process_whois(ctx, item).await),
        "security" => process_security(ctx, item).await,
        "diagnose" => process_diagnose(ctx, item).await,
        other => ProcessResult::plain(Outcome::Failed(format!("未知任务类型: {other}"))),
    }
}

async fn process_favicon(ctx: &JobContext, item: &JobItem) -> Outcome {
    let dir = ctx.data_dir.join("favicons");
    match net::fetch_favicon(&ctx.client(), &dir, &item.url).await {
        Some(file) => {
            if ctx.detached() {
                return Outcome::Skipped("环境已切换".to_string());
            }
            if let Some(id) = &item.bookmark_id {
                let patch = json!({ "favicon": file, "lastEnrichedAt": kv::now_millis() });
                if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
                    return Outcome::Failed(format!("写入图标失败: {err}"));
                }
                events::emit(
                    &ctx.app,
                    "bm:favicon-updated",
                    json!({ "id": id, "favicon": file }),
                );
            }
            Outcome::Done(json!({ "favicon": file }))
        }        None => Outcome::Failed("未找到可用图标".to_string()),
    }
}

async fn process_preview(ctx: &JobContext, item: &JobItem) -> Outcome {
    match preview::fetch_preview(&ctx.client(), &ctx.data_dir, &item.url).await {
        Ok(meta) => {
            if ctx.detached() {
                return Outcome::Skipped("环境已切换".to_string());
            }
            if let Some(id) = &item.bookmark_id {
                let mut patch = json!({ "lastEnrichedAt": kv::now_millis() });
                // 深度合并：已有 siteInfo 时补齐画像 / 图片宽高 / fit，而不是整块覆盖或丢弃
                crate::inspect::merge_preview(&mut patch, &meta);
                if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
                    return Outcome::Failed(format!("写入预览失败: {err}"));
                }
                // description 的条件写入放到 DB 写事务内完成，避免先读后写过期的 TOCTOU
                let description = meta
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !description.trim().is_empty() {
                    if let Err(err) =
                        bookmarks::update_description_if_empty(&ctx.db, id, &description)
                    {
                        return Outcome::Failed(format!("写入预览失败: {err}"));
                    }
                }
                // 已挂载卡片实时刷新封面，无需等任务结束
                events::emit(
                    &ctx.app,
                    "bm:preview-updated",
                    json!({
                        "id": id,
                        "url": item.url,
                        "previewHash": meta.get("hash").cloned().unwrap_or(Value::Null),
                        "title": meta.get("title").cloned().unwrap_or(Value::Null),
                        "description": meta.get("description").cloned().unwrap_or(Value::Null)
                    }),
                );
            }
            Outcome::Done(meta)
        }
        Err(err) => Outcome::Failed(err),
    }
}

/// 当前标题是否只是 URL / 空值（这类标题允许被远端标题覆盖提示）。
fn title_is_url(title: &str, url: &str) -> bool {
    let title = title.trim();
    if title.is_empty() {
        return true;
    }
    title.eq_ignore_ascii_case(url)
        || title
            .trim_end_matches('/')
            .eq_ignore_ascii_case(url.trim_end_matches('/'))
}

async fn process_validate(ctx: &JobContext, item: &JobItem) -> Outcome {
    let proxy_enabled = kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|settings| settings.get("proxy"))
        .map(|proxy| {
            proxy.get("enabled").and_then(|value| value.as_bool()).unwrap_or(false)
                && !proxy
                    .get("host")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .trim()
                    .is_empty()
        })
        .unwrap_or(false);
    let result = net::validate_one_full(
        &ctx.client(),
        ctx.probe_proxy_client().as_ref(),
        &item.url,
        proxy_enabled,
    )
    .await;
    if ctx.detached() {
        return Outcome::Skipped("环境已切换".to_string());
    }
    if let Some(id) = &item.bookmark_id {
        let current = ctx
            .db
            .read()
            .ok()
            .and_then(|conn| bookmarks::get_by_id(&conn, id).ok().flatten())
            .unwrap_or_else(|| json!({}));
        let current_title = current
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let remote_title = result
            .get("remoteTitle")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let title_changed = !title_is_url(&current_title, &item.url)
            && net::titles_differ(&current_title, &remote_title);
        let mut patch = json!({
            "status": result.get("status").cloned().unwrap_or_else(|| json!("unknown")),
            "statusCheckedAt": kv::now_millis(),
            "statusCode": result.get("code").cloned().unwrap_or_else(|| json!(0)),
            "responseTime": result.get("ms").cloned().unwrap_or_else(|| json!(0)),
            "statusMessage": result.get("message").cloned().unwrap_or_else(|| json!("")),
            "finalUrl": result.get("finalUrl").cloned().unwrap_or(Value::Null),
            "redirected": result.get("redirected").cloned().unwrap_or(Value::Bool(false)),
            "domainChanged": result.get("domainChanged").cloned().unwrap_or(Value::Bool(false)),
            "remoteTitle": remote_title,
            "titleChanged": title_changed,
            "serverHeader": result.get("serverHeader").cloned().unwrap_or_else(|| json!("")),
            "remoteIp": result.get("remoteIp").cloned().unwrap_or_else(|| json!("")),
            "lastEnrichedAt": kv::now_millis()
        });
        // 诊断结论（本地未启动 / 需代理 / 迁移）随体检结果一并落库
        if let Some(diagnosis) = result.get("diagnosis") {
            patch["diagnosis"] = diagnosis.clone();
        }
        // 多次检测轨迹：轮次 / 连续失败 / 最近 5 条历史（本地未启动不计失败）
        crate::diagnose::merge_diagnosis_history(&mut patch, &current);
        // validate 也返回站点画像：合并进现有 siteInfo，不再静默丢弃
        if let Some(profile) = result.get("siteProfile").filter(|value| value.is_object()) {
            let mut site = current
                .get("siteInfo")
                .cloned()
                .filter(|value| value.is_object())
                .unwrap_or_else(|| json!({}));
            if let (Some(target), Some(source)) = (site.as_object_mut(), profile.as_object()) {
                for (key, value) in source {
                    target.insert(key.clone(), value.clone());
                }
            }
            patch["siteInfo"] = site;
        }
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return Outcome::Failed(format!("写入体检结果失败: {err}"));
        }
        // 单条校验完成即推送，卡片 / Inspector 可实时看到官方跳转与 Server 信息
        let mut payload = patch.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("id".into(), json!(id));
        }
        events::emit(&ctx.app, "bm:validate-updated", payload);
    }
    Outcome::Done(result)
}

async fn process_geo(ctx: &JobContext, item: &JobItem) -> Outcome {
    let allow_online = kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|s| s.get("geoip"))
        .and_then(|g| g.get("allowOnlineFallback"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let geo = net::lookup_geo_with(&ctx.client(), allow_online, &item.url).await;
    if geo.get("error").and_then(|v| v.as_str()).is_some() {
        return Outcome::Failed(
            geo.get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("位置解析失败")
                .to_string(),
        );
    }
    if ctx.detached() {
        return Outcome::Skipped("环境已切换".to_string());
    }
    if let Some(id) = &item.bookmark_id {
        let patch = json!({ "geo": geo, "lastEnrichedAt": kv::now_millis() });
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return Outcome::Failed(format!("写入位置失败: {err}"));
        }
        events::emit(
            &ctx.app,
            "bm:geo-updated",
            json!({ "id": id, "geo": geo }),
        );
    }
    Outcome::Done(geo)
}

async fn process_whois(ctx: &JobContext, item: &JobItem) -> Outcome {
    let allow_online = kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|settings| settings.get("whois"))
        .and_then(|whois| whois.get("onlineFallback"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let whois = net::lookup_whois_with(&ctx.client(), allow_online, &item.url).await;
    if whois.get("error").and_then(|value| value.as_str()).is_some() {
        return Outcome::Failed(
            whois
                .get("error")
                .and_then(|value| value.as_str())
                .unwrap_or("WHOIS 查询失败")
                .to_string(),
        );
    }
    if ctx.detached() {
        return Outcome::Skipped("环境已切换".to_string());
    }
    if let Some(id) = &item.bookmark_id {
        // raw 文本不落库，避免每条书签多出数 KB
        let mut slim = whois.clone();
        if let Some(map) = slim.as_object_mut() {
            map.remove("raw");
        }
        let patch = json!({ "whois": slim, "lastEnrichedAt": kv::now_millis() });
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return Outcome::Failed(format!("写入 WHOIS 失败: {err}"));
        }
        events::emit(
            &ctx.app,
            "bm:whois-updated",
            json!({ "id": id, "whois": slim }),
        );
    }
    Outcome::Done(whois)
}

/// 全维巡检：HTTP 体检 + 站点画像 + Geo + WHOIS + 图标 + 预览，一次写回并广播。
async fn process_inspect(ctx: &JobContext, item: &JobItem) -> ProcessResult {
    let allow_geo = kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|settings| settings.get("geoip"))
        .and_then(|geoip| geoip.get("allowOnlineFallback"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let allow_whois = kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|settings| settings.get("whois"))
        .and_then(|whois| whois.get("onlineFallback"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);

    let proxy_enabled = proxy_enabled_from_settings(ctx);
    let settings = ctx.threat_settings();
    let client = ctx.client();

    // 隐私总开关关闭时既不刷新情报，也不做安全分析
    let security_enabled = settings.analysis_enabled();
    if security_enabled && settings.enable_local_feeds {
        ctx.threat_feeds.ensure_fresh_background(client.clone());
    }
    let feeds = if security_enabled && settings.enable_local_feeds {
        Some(ctx.threat_feeds.snapshot())
    } else {
        None
    };
    let security = if security_enabled {
        Some(crate::threat::InspectSecurity {
            feeds: feeds.as_deref(),
            settings: settings.as_ref(),
        })
    } else {
        None
    };

    // 巡检内部已完成单次 HTML 抓取 + 预览 + 图标复用，不再额外抓页面
    let probe = ctx.probe_proxy_client();
    let patch = crate::inspect::inspect_url(
        &client,
        probe.as_ref(),
        &ctx.data_dir,
        &item.url,
        allow_geo,
        allow_whois,
        proxy_enabled,
        false,
        security.as_ref(),
    )
    .await;

    // 网络返回后立即检查 detach：环境已切换则不再写旧库 / 广播 / 记日志
    if ctx.detached() {
        return ProcessResult::plain(Outcome::Skipped("环境已切换".to_string()));
    }
    let patch = if let Some(id) = &item.bookmark_id {
        let current = ctx
            .db
            .read()
            .ok()
            .and_then(|conn| bookmarks::get_by_id(&conn, id).ok().flatten())
            .unwrap_or_else(|| json!({}));
        crate::inspect::apply_context(patch, &current, &item.url)
    } else {
        patch
    };

    if let Some(id) = &item.bookmark_id {
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return ProcessResult::plain(Outcome::Failed(format!("写入站点信息失败: {err}")));
        }
        let mut payload = patch.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("id".into(), json!(id));
        }
        events::emit(&ctx.app, "bm:site-inspected", payload);
    }

    // 每条巡检都写结构化日志：987 条任务的日志抽屉不再只有首尾两行
    let security_log = patch
        .get("security")
        .map(|security| summarize_security(&item.url, security));
    let risky_security = security_log
        .as_ref()
        .filter(|(level, _)| *level == "error" || *level == "warn")
        .cloned();
    let (level, message) = if let Some(risk) = risky_security {
        risk
    } else {
        let (level, message) = summarize_inspect_result(&item.url, &patch);
        // 安全结论为 safe 时在状态日志后补一个清晰的安全标记
        let safe = patch
            .get("security")
            .and_then(|security| security.get("level"))
            .and_then(Value::as_str)
            .map(|value| value == "safe")
            .unwrap_or(false);
        if safe {
            (level, format!("{message} · 安全"))
        } else {
            (level, message)
        }
    };
    let status = patch.get("status").and_then(|value| value.as_str()).unwrap_or("unknown");
    let code = patch.get("statusCode").and_then(|value| value.as_i64()).unwrap_or(0);
    if status == "dead" || code >= 400 {
        // 结构化日志由 finish_item 统一写入，失败计数也不再追加重复的通用错误行
        return ProcessResult::logged(Outcome::Failed(message.clone()), level, message);
    }
    ProcessResult::logged(
        Outcome::Done(json!({
            "status": patch.get("status").cloned().unwrap_or(Value::Null),
            "siteInfo": patch.get("siteInfo").cloned().unwrap_or(Value::Null),
            "security": patch.get("security").cloned().unwrap_or(Value::Null)
        })),
        level,
        message,
    )
}

/// 安全任务：只抓一次页面做安全分析，不重复预览 / 图标 / Geo / WHOIS。
async fn process_security(ctx: &JobContext, item: &JobItem) -> ProcessResult {
    let settings = ctx.threat_settings();
    let client = ctx.client();
    let security_enabled = settings.analysis_enabled();
    if security_enabled && settings.enable_local_feeds {
        ctx.threat_feeds.ensure_fresh_background(client.clone());
    }
    let feeds = if security_enabled && settings.enable_local_feeds {
        Some(ctx.threat_feeds.snapshot())
    } else {
        None
    };
    let security = if security_enabled {
        Some(crate::threat::InspectSecurity {
            feeds: feeds.as_deref(),
            settings: settings.as_ref(),
        })
    } else {
        None
    };
    // 复用书签已缓存的 WHOIS：新注册域名检测仍生效，且不再二次联网查询
    let cached_whois = item
        .bookmark_id
        .as_ref()
        .and_then(|id| {
            ctx.db.read().ok().and_then(|conn| {
                bookmarks::get_by_id(&conn, id)
                    .ok()
                    .flatten()
                    .and_then(|current| current.get("whois").cloned())
            })
        })
        .unwrap_or(Value::Null);
    let report = crate::inspect::scan_security(
        &client,
        &item.url,
        proxy_enabled_from_settings(ctx),
        security.as_ref(),
        Some(&cached_whois),
    )
    .await;

    if ctx.detached() {
        return ProcessResult::plain(Outcome::Skipped("环境已切换".to_string()));
    }
    // 隐私总开关关闭：跳过写入与广播，保留书签已有安全报告
    if report.is_null() {
        return ProcessResult::plain(Outcome::Skipped("安全检测已关闭".to_string()));
    }
    if let Some(id) = &item.bookmark_id {
        let current = ctx
            .db
            .read()
            .ok()
            .and_then(|conn| bookmarks::get_by_id(&conn, id).ok().flatten())
            .unwrap_or_else(|| json!({}));
        let mut patch = json!({
            "security": report,
            "lastEnrichedAt": kv::now_millis()
        });
        crate::inspect::preserve_security_trust(&mut patch, &current);
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return ProcessResult::plain(Outcome::Failed(format!("写入安全报告失败: {err}")));
        }
        let mut payload = patch.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("id".into(), json!(id));
        }
        events::emit(&ctx.app, "bm:site-inspected", payload);
    }

    let (level, message) = summarize_security(&item.url, &report);
    ProcessResult::logged(
        Outcome::Done(json!({ "security": report })),
        level,
        message,
    )
}

/// 批量联网深度诊断：对失效 / 异常 / 需代理书签执行多轮联网核验并落库。
async fn process_diagnose(ctx: &JobContext, item: &JobItem) -> ProcessResult {
    let client = ctx.client();
    let probe = ctx.probe_proxy_client();
    let proxy_enabled = proxy_enabled_from_settings(ctx);
    let current = item
        .bookmark_id
        .as_ref()
        .and_then(|id| {
            ctx.db.read().ok().and_then(|conn| {
                bookmarks::get_by_id(&conn, id).ok().flatten()
            })
        })
        .unwrap_or_else(|| json!({}));
    let mut report = crate::diagnose::diagnose_link(
        &client,
        probe.as_ref(),
        &item.url,
        proxy_enabled,
        &current,
        crate::diagnose::DEFAULT_ATTEMPTS,
    )
    .await;

    // 持续不可达时补 WHOIS 证据，区分「域名过期」与「确认关闭」
    let status = report
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if status == "dead" {
        // 必须遵守 settings.whois.onlineFallback：用户关掉在线兜底时不能偷偷联外网
        let allow_whois = kv::settings(&ctx.settings_db)
            .ok()
            .and_then(|settings| settings.get("whois").cloned())
            .and_then(|whois| whois.get("onlineFallback").and_then(Value::as_bool))
            .unwrap_or(true);
        if allow_whois {
            let whois = crate::netcore::lookup_whois_with(&client, true, &item.url).await;
            crate::diagnose::apply_whois_evidence(&mut report, &whois);
        }
    }

    if ctx.detached() {
        return ProcessResult::plain(Outcome::Skipped("环境已切换".to_string()));
    }

    if let Some(id) = &item.bookmark_id {
        // 与 `link:diagnose` 通道共用同一份补丁口径，保证两条路径落库字段一致
        let patch = crate::diagnose::diagnosis_patch(&report);
        if let Err(err) = bookmarks::update(&ctx.db, id, &patch) {
            return ProcessResult::plain(Outcome::Failed(format!("写入诊断结果失败: {err}")));
        }
        let mut payload = patch.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("id".into(), json!(id));
        }
        events::emit(&ctx.app, "bm:site-inspected", payload);
    }

    let (level, message) = summarize_diagnosis(&item.url, &report);
    ProcessResult::logged(
        Outcome::Done(json!({ "diagnosis": report.get("diagnosis").cloned() })),
        level,
        message,
    )
}

/// 诊断日志：结构化前缀让批量任务日志一眼可读。
fn summarize_diagnosis(url: &str, report: &Value) -> (&'static str, String) {
    let host = url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|value| value.to_string()))
        .unwrap_or_else(|| url.chars().take(60).collect());
    let status = report.get("status").and_then(Value::as_str).unwrap_or("");
    let kind = report
        .get("diagnosis")
        .and_then(|diagnosis| diagnosis.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let suggested = report
        .get("diagnosis")
        .and_then(|diagnosis| diagnosis.get("suggestedUrl"))
        .and_then(Value::as_str)
        .unwrap_or("");
    match (status, kind) {
        ("local_ok", _) => ("info", format!("🏠 [本地运行中] {host}")),
        ("local_offline", _) => ("warn", format!("🏠 [本地未启动] {host}（不计入失效）")),
        ("proxy_required", "proxy_confirmed") => {
            ("info", format!("🌐 [需代理] {host}（经代理验证可访问）"))
        }
        ("proxy_required", _) => ("info", format!("🌐 [需代理] {host}（疑似，建议开启代理复测）")),
        ("redirect", _) => (
            "info",
            format!("↪️ [已转移 → {suggested}] {host}"),
        ),
        ("warn", "page_gone") => (
            "warn",
            format!("⚠️ [主站存活] {host} 原页面已失效"),
        ),
        ("warn", _) => (
            "warn",
            format!(
                "⚠️ [站点异常] {host} · {}",
                report
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("响应异常")
            ),
        ),
        ("dead", "domain_expired") => ("error", format!("✕ [确认关闭 · 域名过期] {host}")),
        ("dead", "domain_parked") => ("error", format!("✕ [确认关闭 · 域名停放] {host}")),
        ("dead", _) => ("error", format!("✕ [确认关闭] {host}")),
        ("ok", _) => ("info", format!("✓ [复检恢复正常] {host}")),
        _ => ("info", format!("· [诊断完成] {host}")),
    }
}

fn proxy_enabled_from_settings(ctx: &JobContext) -> bool {
    kv::settings(&ctx.settings_db)
        .ok()
        .as_ref()
        .and_then(|settings| settings.get("proxy"))
        .map(|proxy| {
            proxy.get("enabled").and_then(|value| value.as_bool()).unwrap_or(false)
                && !proxy
                    .get("host")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .trim()
                    .is_empty()
        })
        .unwrap_or(false)
}

/// 安全报告日志：`🛡️ [高危/钓鱼] evil.xyz (score 85 · 摘要)`。
fn summarize_security(url: &str, security: &Value) -> (&'static str, String) {
    let host = url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|value| value.to_string()))
        .unwrap_or_else(|| url.chars().take(60).collect());
    let level = security
        .get("level")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let score = security
        .get("score")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let summary = security
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("");
    let note = [
        "疑似钓鱼网站：",
        "存在恶意下载风险：",
        "存在恶意行为风险：",
        "存在安全疑点：",
        "恶意网址：",
        "云端威胁情报：",
    ]
    .iter()
    .find_map(|prefix| summary.strip_prefix(prefix))
    .unwrap_or(summary);
    let categories = security
        .get("categories")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_category = |name: &str| {
        categories
            .iter()
            .any(|value| value.as_str().map(|item| item == name).unwrap_or(false))
    };
    match level {
        "danger" => {
            let label = if has_category("phishing") || summary.contains("钓鱼") {
                "高危/钓鱼"
            } else if has_category("malware")
                || summary.contains("病毒")
                || summary.contains("恶意软件")
                || summary.contains("下载")
                || summary.contains("URLhaus")
                || summary.contains("VirusTotal")
            {
                "高危/病毒"
            } else {
                "高危/行为"
            };
            (
                "error",
                format!("🛡️ [{label}] {host} (score {score} · {note})"),
            )
        }
        "caution" => (
            "warn",
            format!("⚠ [疑点] {host} (score {score} · {note})"),
        ),
        "safe" => ("info", format!("✓ [安全] {host}")),
        _ => ("info", format!("? [未分析] {host}")),
    }
}

/// 单条巡检日志：`✓ [200] host (477ms · AI 应用 · 中国 北京)` /
/// `⚠ [403] host (Forbidden)` / `✕ [超时] host (5004ms · 连接超时)`。
fn summarize_inspect_result(url: &str, patch: &Value) -> (&'static str, String) {
    let status = patch.get("status").and_then(|value| value.as_str()).unwrap_or("unknown");
    let code = patch.get("statusCode").and_then(|value| value.as_i64()).unwrap_or(0);
    let ms = patch.get("responseTime").and_then(|value| value.as_i64()).unwrap_or(0);
    let note = patch
        .get("statusMessage")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let host = url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|value| value.to_string()))
        .unwrap_or_else(|| url.chars().take(60).collect());
    let site_type = patch
        .get("siteInfo")
        .and_then(|info| info.get("siteType"))
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let country = patch
        .get("geo")
        .and_then(|geo| geo.get("country"))
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let city = patch
        .get("geo")
        .and_then(|geo| geo.get("city").or_else(|| geo.get("region")))
        .and_then(|value| value.as_str())
        .unwrap_or("");
    if status == "dead" {
        return ("error", format!("✕ [超时/失败] {host} ({ms}ms · {note})"));
    }
    // 本地未启动 / 需代理都不属于失效：日志必须给出明确分类，而不是 `✓ [0]`
    match status {
        "local_ok" => return ("info", format!("🏠 [本地运行中] {host}")),
        "local_offline" => return ("warn", format!("🏠 [本地未启动] {host}（不计入失效）")),
        "proxy_required" => {
            let confirmed = patch
                .get("diagnosis")
                .and_then(|diagnosis| diagnosis.get("kind"))
                .and_then(|value| value.as_str())
                .map(|kind| kind == "proxy_confirmed")
                .unwrap_or(false);
            let suffix = if confirmed {
                "（经代理验证可访问）"
            } else {
                "（疑似，建议开启代理复测）"
            };
            return ("info", format!("🌐 [需代理] {host}{suffix}"));
        }
        _ => {}
    }
    if code >= 400 {
        let level = if code >= 500 { "error" } else { "warn" };
        let mark = if code >= 500 { "✕" } else { "⚠" };
        return (level, format!("{mark} [{code}] {host} ({note})"));
    }
    let mut parts = vec![format!("{ms}ms")];
    if !site_type.is_empty() {
        parts.push(site_type.to_string());
    }
    let place = [country, city]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !place.is_empty() {
        parts.push(place);
    }
    (
        "info",
        format!("✓ [{code}] {host} ({})", parts.join(" · ")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_log_lines_are_structured() {
        let ok = json!({
            "status": "ok", "statusCode": 200, "responseTime": 477,
            "siteInfo": { "siteType": "AI 应用" },
            "geo": { "country": "中国", "city": "北京" }
        });
        let (level, message) = summarize_inspect_result("https://klingai.com/", &ok);
        assert_eq!(level, "info");
        assert!(message.contains("✓ [200]"));
        assert!(message.contains("AI 应用"));
        assert!(message.contains("中国 北京"));

        let forbidden = json!({
            "status": "warn", "statusCode": 403, "responseTime": 120,
            "statusMessage": "HTTP 403"
        });
        let (level, message) = summarize_inspect_result("https://example.com/", &forbidden);
        assert_eq!(level, "warn");
        assert!(message.starts_with("⚠ [403]"));

        let dead = json!({
            "status": "dead", "statusCode": 0, "responseTime": 5004,
            "statusMessage": "连接超时: operation timed out"
        });
        let (level, message) = summarize_inspect_result("https://dead.example/", &dead);
        assert_eq!(level, "error");
        assert!(message.contains("✕ [超时/失败]"));
        assert!(message.contains("连接超时"));
    }
}
