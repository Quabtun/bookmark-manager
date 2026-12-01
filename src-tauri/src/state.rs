//! 全局运行时状态：数据库、数据目录、HTTP 客户端、后台任务。
//!
//! 冷启动原则：`new()` 只做**本地必需**的工作（定位目录 + 打开 SQLite），
//! 不做任何网络请求、不等待子进程、不 sleep。HTTP 客户端懒加载，
//! 避免在首屏之前初始化 TLS。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde_json::Value;
use tauri::AppHandle;

use crate::db::Db;
use crate::jobs::JobManager;
use crate::paths::DataPaths;

pub struct AppState {
    pub app: AppHandle,
    default_dir: PathBuf,
    /// 当前数据根目录：`environments.json`、媒体缓存、备份与全局密钥都放这里。
    root_dir: RwLock<PathBuf>,
    /// 全局主库（default 环境）：设置、凭证、代理配置的单一事实源。
    root_db: RwLock<Arc<Db>>,
    /// 当前活跃环境 ID（default 或 `envs/<id>`）。
    active_env_id: RwLock<String>,
    /// 当前活跃环境的数据库句柄。
    db: RwLock<Arc<Db>>,
    /// 串行化环境热切换与数据目录切换，避免两个切换流程交错。
    switch_lock: Mutex<()>,
    /// 严格出站客户端（拒绝内网/本机，供校验、抓取、更新检查使用）
    http: Arc<Mutex<Option<reqwest::Client>>>,
    /// 允许私网出站客户端（仅 WebDAV 显式开启 allowPrivateNetwork 时使用）
    http_private: Mutex<Option<reqwest::Client>>,
    /// 代理探测客户端缓存：用于「直连受阻 → 经代理复核」双路验证。
    /// 键为代理地址，用户改代理后自然失效，无需额外失效逻辑。
    probe_proxy: Mutex<Option<(String, reqwest::Client)>>,
    pub backup: Mutex<Option<BackupJob>>,
    /// 备份重启回调：由装配层注入，避免 `state` 反向依赖 `service::backup` 形成模块环。
    backup_hook: Mutex<Option<fn(&AppState)>>,
    pub jobs: Arc<JobManager>,
    /// 本地离线威胁情报库（跨环境共享，冷启动只读本地快照）。
    pub threat_feeds: Arc<crate::threat::ThreatFeedStore>,
    /// 进程启动时刻（Unix 毫秒），用于计算端到端冷启动耗时
    boot_epoch_ms: i64,
    /// 宿主阶段耗时（毫秒，相对进程启动）：setup 开始 / 数据层就绪 / 窗口构建完成
    phase_ms: [AtomicI64; 3],
    /// 最近一次前端上报的启动指标
    boot_metrics: Mutex<Option<Value>>,
    /// 首屏书签渲染完成：导航内耗时（ms）+ 渲染条数 + 是否命中内存预读
    first_render: Mutex<Option<(f64, i64, bool)>>,
    /// 会话级「文件选择器授权路径」：只允许读写用户亲自挑选过的路径。
    /// 启动时会自动预登记 settings 中已持久化的合法路径（工作区/备份目录等）。
    authorized: Mutex<HashSet<PathBuf>>,
}

pub struct BackupJob {
    pub stop: Arc<AtomicBool>,
    pub handle: std::thread::JoinHandle<()>,
    pub interval_minutes: i64,
    pub dir: PathBuf,
}

/// 按代理类型构造 reqwest 代理 URL；`socks5` 统一用 `socks5h` 让代理端解析 DNS。
/// 正确处理裸 IPv6、已带端口、带 scheme 未带端口等边界。
pub(crate) fn proxy_url_for(kind: &str, host: &str, port: &str) -> String {
    let raw = host.trim();
    if raw.is_empty() {
        return String::new();
    }
    let port = port.trim();
    let (scheme, rest) = match raw.split_once("://") {
        Some((declared, rest)) => {
            let lower = declared.trim().to_ascii_lowercase();
            let scheme = if lower == "socks5" || lower == "socks5h" {
                "socks5h".to_string()
            } else {
                lower
            };
            (format!("{scheme}://"), rest.trim())
        }
        None => {
            let scheme = match kind.trim().to_ascii_lowercase().as_str() {
                "https" => "https",
                "socks5" | "socks5h" => "socks5h",
                _ => "http",
            };
            (format!("{scheme}://"), raw)
        }
    };
    format!("{scheme}{}", proxy_authority(rest, port))
}

/// authority 是否已经带端口（`[::1]:1080` / `host:8080`）。
fn proxy_authority_has_port(authority: &str) -> bool {
    if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']')
            .map(|(_, tail)| tail.starts_with(':'))
            .unwrap_or(false)
    } else {
        // 多于一个冒号视为裸 IPv6，本身不含端口
        authority.matches(':').count() == 1
    }
}

/// 规范化 host 段：裸 IPv6 自动加方括号，缺端口时补全，已有端口不重复拼。
/// 先剥离尾部 `/` 与 `userinfo@`，否则 `user:pass@host/` 这类输入会被误判成 IPv6。
fn proxy_authority(rest: &str, port: &str) -> String {
    let rest = rest.trim();
    let rest = rest.split('/').next().unwrap_or(rest).trim();
    let rest = match rest.rsplit_once('@') {
        Some((_, tail)) => tail.trim(),
        None => rest,
    };
    if rest.is_empty() {
        return String::new();
    }
    if rest.starts_with('[') {
        if proxy_authority_has_port(rest) || port.is_empty() {
            return rest.to_string();
        }
        return format!("{rest}:{port}");
    }
    if rest.matches(':').count() >= 2 {
        // 裸 IPv6（如 ::1）
        return if port.is_empty() {
            format!("[{rest}]")
        } else {
            format!("[{rest}]:{port}")
        };
    }
    if rest.contains(':') || port.is_empty() {
        rest.to_string()
    } else {
        format!("{rest}:{port}")
    }
}

/// 构造代理并决定 DNS 豁免：仅当 `Proxy::all` 成功后才允许豁免代理主机，
/// 避免代理地址写错退回直连时仍残留内网主机白名单。
fn proxy_setup(
    addr: &str,
    host: &str,
    user: &str,
    password: &str,
) -> (Option<reqwest::Proxy>, Vec<String>) {
    match reqwest::Proxy::all(addr) {
        Ok(mut cfg) => {
            // HTTP(S) 与 SOCKS5 代理统一应用 Basic Auth（reqwest 通过 userinfo 交给协议层）
            if !user.is_empty() {
                cfg = cfg.basic_auth(user, password);
            }
            let hosts = if host.is_empty() {
                Vec::new()
            } else {
                vec![host.to_string()]
            };
            (Some(cfg), hosts)
        }
        Err(err) => {
            eprintln!("[http] 代理地址无效 {addr}: {err}");
            (None, Vec::new())
        }
    }
}

/// 重定向目标是否指向代理主机（SSRF 绕过防线）。
/// 归一化逻辑集中在 `netcore::redirect_hits_proxy_host`，此处保留薄封装以复用既有单测。
fn redirect_hits_proxy_host(target: &str, proxy_host: &str) -> bool {
    crate::netcore::redirect_hits_proxy_host(target, proxy_host)
}

/// 从设置里移除 `dataDir`：恢复默认目录时必须同步清空，
/// 否则前端内存里残留的旧值会在下次 `settings:save` 时把目录切回去。
fn clear_stored_data_dir(db: &crate::db::Db) {
    let Ok(mut settings) = crate::db::kv::settings(db) else {
        return;
    };
    let Some(map) = settings.as_object_mut() else {
        return;
    };
    if map.remove("dataDir").is_none() {
        return;
    }
    let _ = crate::db::kv::save_settings(db, &settings);
}

impl AppState {
    /// 打开数据库（冷启动关键路径，只做本地 IO）。
    pub fn new(app: AppHandle, boot_epoch_ms: i64) -> Result<Self, String> {
        let paths = DataPaths::resolve();
        let root_dir = paths.current;
        // 威胁情报缓存跨环境共享：冷启动只读本地 snapshot.json，绝不发起网络请求
        let threat_feeds = Arc::new(crate::threat::ThreatFeedStore::load(
            root_dir.join("threat_feeds"),
        ));
        let root_db = Arc::new(Db::open(&root_dir)?);
        // 启动即锁定：任何入口读到的库都不允许保险箱保持解锁态
        crate::service::vault::ensure_locked_on_open(&root_db, &root_dir);
        // 上次进程遗留的 running 任务在这里一次性收敛为 paused（此时尚无活跃 runtime）
        if let Err(err) = crate::jobs::store::pause_running(&root_db) {
            eprintln!("[jobs] 收敛遗留任务失败: {err}");
        }

        let mut registry = crate::environments::load_or_init(&root_dir, &root_db)?;
        let mut active_env_id = registry.current_env_id.clone();
        let active_db = match crate::environments::resolve_env_db(&root_dir, &root_db, &active_env_id) {
            Ok(db) => db,
            Err(err) => {
                eprintln!("[env] 打开活跃环境 {active_env_id} 失败，回退 default: {err}");
                active_env_id = crate::environments::DEFAULT_ENV_ID.to_string();
                registry.current_env_id = active_env_id.clone();
                let _ = registry.save(&root_dir);
                root_db.clone()
            }
        };
        if active_env_id != crate::environments::DEFAULT_ENV_ID {
            crate::service::vault::ensure_locked_on_open(&active_db, &root_dir);
            if let Err(err) = crate::jobs::store::pause_running(&active_db) {
                eprintln!("[jobs] 收敛环境遗留任务失败: {err}");
            }
        }

        let http: Arc<Mutex<Option<reqwest::Client>>> = Arc::new(Mutex::new(None));
        let jobs = Arc::new(JobManager::new(app.clone()));
        let state = Self {
            app,
            default_dir: paths.default,
            root_dir: RwLock::new(root_dir),
            root_db: RwLock::new(root_db),
            active_env_id: RwLock::new(active_env_id),
            db: RwLock::new(active_db),
            switch_lock: Mutex::new(()),
            http,
            http_private: Mutex::new(None),
            probe_proxy: Mutex::new(None),
            backup: Mutex::new(None),
            backup_hook: Mutex::new(None),
            jobs,
            threat_feeds,
            boot_epoch_ms,
            phase_ms: [AtomicI64::new(-1), AtomicI64::new(-1), AtomicI64::new(-1)],
            boot_metrics: Mutex::new(None),
            first_render: Mutex::new(None),
            authorized: Mutex::new(HashSet::new()),
        };
        // 把已持久化的工作区/备份/浏览器/MMDB 路径重新登记，避免重启后授权丢失
        if let Ok(db) = state.root_db() {
            state.register_configured_paths(&db);
        }
        state.restart_backup_if_enabled();
        Ok(state)
    }

    /// 已持久化路径预登记：default_dir、当前 dataDir、workspaces、backup.dir、
    /// defaultBrowser.path、GeoIP 自定义 MMDB。重启后这些路径仍然可用。
    fn register_configured_paths(&self, db: &Db) {
        self.authorize_path(&self.default_dir);
        self.authorize_path(&self.data_dir());
        let Ok(settings) = crate::db::kv::settings(db) else {
            return;
        };
        if let Some(dir) = settings.get("dataDir").and_then(|v| v.as_str()) {
            if !dir.trim().is_empty() {
                self.authorize_path(Path::new(dir.trim()));
            }
        }
        if let Some(dir) = settings
            .get("backup")
            .and_then(|b| b.get("dir"))
            .and_then(|v| v.as_str())
        {
            if !dir.trim().is_empty() {
                self.authorize_path(Path::new(dir.trim()));
            }
        }
        if let Some(list) = settings.get("workspaces").and_then(|v| v.as_array()) {
            for workspace in list {
                if let Some(dir) = workspace.get("dir").and_then(|v| v.as_str()) {
                    if !dir.trim().is_empty() {
                        self.authorize_path(Path::new(dir.trim()));
                    }
                }
            }
        }
        if let Some(path) = settings
            .get("defaultBrowser")
            .and_then(|b| b.get("path"))
            .and_then(|v| v.as_str())
        {
            if !path.trim().is_empty() && Path::new(path.trim()).is_file() {
                self.authorize_path(Path::new(path.trim()));
            }
        }
        if let Some(geoip) = settings.get("geoip") {
            for key in ["cityMmdbPath", "asnMmdbPath"] {
                if let Some(path) = geoip.get(key).and_then(|v| v.as_str()) {
                    if !path.trim().is_empty() && Path::new(path.trim()).exists() {
                        self.authorize_path(Path::new(path.trim()));
                    }
                }
            }
        }
    }

    /// 规范化目标路径：已存在则 canonicalize；新建文件则规范化父目录后拼接文件名。
    fn canonical_target(path: &Path) -> Option<PathBuf> {
        if let Ok(canon) = path.canonicalize() {
            return Some(canon);
        }
        let parent = path.parent()?;
        let name = path.file_name()?;
        let canon_parent = parent.canonicalize().ok()?;
        Some(canon_parent.join(name))
    }

    /// 记录用户通过系统文件对话框亲自选择过的路径。
    pub fn authorize_path(&self, path: &Path) {
        if let Some(canon) = Self::canonical_target(path) {
            if let Ok(mut set) = self.authorized.lock() {
                if set.len() >= 256 {
                    set.clear();
                }
                set.insert(canon);
            }
        }
    }

    /// 仅当路径来自本次会话选择器或启动时预登记的持久化配置时才允许读写。
    pub fn is_authorized(&self, path: &Path) -> bool {
        let Some(canon) = Self::canonical_target(path) else {
            return false;
        };
        self.authorized
            .lock()
            .map(|set| set.contains(&canon))
            .unwrap_or(false)
    }

    /// 校验并返回规范化路径；调用方后续文件操作必须使用该返回值。
    pub fn authorized_path(&self, path: &Path) -> Option<PathBuf> {
        let canon = Self::canonical_target(path)?;
        self.authorized
            .lock()
            .ok()
            .filter(|set| set.contains(&canon))
            .map(|_| canon)
    }

    /// 记录宿主阶段耗时（毫秒，相对进程启动）。仅诊断用，写入在首帧之后。
    pub fn mark_phase(&self, stage: usize, elapsed_ms: i64) {
        if let Some(slot) = self.phase_ms.get(stage) {
            slot.store(elapsed_ms, Ordering::Relaxed);
        }
    }

    fn phases(&self) -> Value {
        serde_json::json!({
            "setupStartMs": self.phase_ms[0].load(Ordering::Relaxed),
            "dataReadyMs": self.phase_ms[1].load(Ordering::Relaxed),
            "windowBuiltMs": self.phase_ms[2].load(Ordering::Relaxed)
        })
    }

    /// 记录前端上报的启动指标（进程启动 → WebView 导航 → 首帧/挂载）。
    ///
    /// 落盘一份 `boot-metrics.json`，便于在无控制台的 release 构建里事后核验；
    /// 该写入发生在首帧之后，不在冷启动关键路径上。
    pub fn record_boot(&self, nav_start_ms: f64, mount_ms: f64, first_paint_ms: Option<f64>) -> Value {
        let window_ms = nav_start_ms - self.boot_epoch_ms as f64;
        let mount_total_ms = window_ms + mount_ms;
        let paint_total_ms = first_paint_ms.map(|paint| window_ms + paint);
        let mut metrics = serde_json::json!({
            "bootEpochMs": self.boot_epoch_ms,
            "navStartMs": nav_start_ms,
            "windowMs": window_ms,
            "host": self.phases(),
            "firstPaintMs": first_paint_ms,
            "firstPaintTotalMs": paint_total_ms,
            "mountMs": mount_ms,
            "mountTotalMs": mount_total_ms,
            "at": crate::db::kv::now_millis()
        });
        self.merge_first_render(&mut metrics);
        if let Ok(mut guard) = self.boot_metrics.lock() {
            *guard = Some(metrics.clone());
        }
        if let Ok(text) = serde_json::to_string_pretty(&metrics) {
            let _ = std::fs::write(self.data_dir().join("boot-metrics.json"), text);
        }
        metrics
    }

    /// 首屏书签渲染完成上报（导航开始 → 第 N 条书签进入 DOM 的时间）。
    pub fn record_render(&self, render_ms: f64, count: i64, bootstrapped: bool) -> Value {
        if let Ok(mut guard) = self.first_render.lock() {
            *guard = Some((render_ms, count, bootstrapped));
        }
        // 单次持锁完成「读旧指标 → 合并 → 写回」，避免读改写竞态
        let Ok(mut guard) = self.boot_metrics.lock() else {
            return serde_json::json!({ "bootEpochMs": self.boot_epoch_ms });
        };
        let mut metrics = guard
            .clone()
            .unwrap_or_else(|| serde_json::json!({ "bootEpochMs": self.boot_epoch_ms }));
        let window_ms = metrics
            .get("windowMs")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        if let Some(map) = metrics.as_object_mut() {
            map.insert("renderMs".into(), serde_json::json!(render_ms));
            map.insert("renderedCount".into(), serde_json::json!(count));
            map.insert("bootstrapped".into(), serde_json::json!(bootstrapped));
            map.insert("renderTotalMs".into(), serde_json::json!(window_ms + render_ms));
        }
        *guard = Some(metrics.clone());
        drop(guard);
        if let Ok(text) = serde_json::to_string_pretty(&metrics) {
            let _ = std::fs::write(self.data_dir().join("boot-metrics.json"), text);
        }
        metrics
    }

    fn merge_first_render(&self, metrics: &mut Value) {
        let Some((render_ms, count, bootstrapped)) =
            self.first_render.lock().ok().and_then(|guard| *guard)
        else {
            return;
        };
        let window_ms = metrics
            .get("windowMs")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        if let Some(map) = metrics.as_object_mut() {
            map.insert("renderMs".into(), serde_json::json!(render_ms));
            map.insert("renderedCount".into(), serde_json::json!(count));
            map.insert("bootstrapped".into(), serde_json::json!(bootstrapped));
            map.insert("renderTotalMs".into(), serde_json::json!(window_ms + render_ms));
        }
    }

    pub fn db(&self) -> Result<Arc<Db>, String> {
        self.db
            .read()
            .map(|guard| guard.clone())
            .map_err(|e| format!("数据库锁失败: {e}"))
    }

    /// 全局主库：设置、凭证与代理配置的唯一事实源。
    pub fn root_db(&self) -> Result<Arc<Db>, String> {
        self.root_db
            .read()
            .map(|guard| guard.clone())
            .map_err(|e| format!("主库锁失败: {e}"))
    }

    pub fn root_dir(&self) -> PathBuf {
        self.root_dir
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| self.default_dir.clone())
    }

    /// 兼容旧调用点：数据目录语义已收敛为 root_dir。
    pub fn data_dir(&self) -> PathBuf {
        self.root_dir()
    }

    pub fn default_dir(&self) -> PathBuf {
        self.default_dir.clone()
    }

    pub fn active_env_id(&self) -> String {
        self.active_env_id
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| crate::environments::DEFAULT_ENV_ID.to_string())
    }

    /// 安全设置快照：云 Key 只在内存明文存在，回传前端的一律是掩码。
    pub fn threat_settings(&self) -> crate::threat::ThreatSettings {
        let Ok(db) = self.root_db() else {
            return crate::threat::ThreatSettings::default();
        };
        let Ok(settings) = crate::db::kv::settings(&db) else {
            return crate::threat::ThreatSettings::default();
        };
        let security = settings.get("security").unwrap_or(&Value::Null);
        let mut threat = crate::threat::ThreatSettings::from_value(security);
        // 隐私总开关关闭时绝不解封任何云 Key；单项开关各自独立控制
        if threat.enabled {
            if threat.enable_safe_browsing {
                threat.safe_browsing_key =
                    self.unseal_security_key(security, "safeBrowsingKeySealed");
            }
            if threat.enable_virus_total {
                threat.virus_total_key =
                    self.unseal_security_key(security, "virusTotalKeySealed");
            }
        }
        threat
    }

    fn unseal_security_key(&self, security: &Value, field: &str) -> String {
        security
            .get(field)
            .and_then(Value::as_str)
            .filter(|sealed| !sealed.is_empty())
            .and_then(|sealed| {
                crate::service::security::unseal(&self.root_dir(), sealed).ok()
            })
            .unwrap_or_default()
    }

    pub fn env_dir(&self, env_id: &str) -> Result<PathBuf, String> {
        crate::environments::env_dir(&self.root_dir(), env_id)
    }

    /// 原子替换根目录 / 主库 / 活跃环境 / 活跃库：先拿齐四把写锁再一起赋值。
    fn install_parts(
        &self,
        root_dir: PathBuf,
        root_db: Arc<Db>,
        env_id: String,
        db: Arc<Db>,
    ) -> Result<(), String> {
        let mut root_guard = self
            .root_dir
            .write()
            .map_err(|e| format!("数据目录锁失败: {e}"))?;
        let mut root_db_guard = self
            .root_db
            .write()
            .map_err(|e| format!("主库锁失败: {e}"))?;
        let mut env_guard = self
            .active_env_id
            .write()
            .map_err(|e| format!("环境指针锁失败: {e}"))?;
        let mut db_guard = self
            .db
            .write()
            .map_err(|e| format!("数据库锁失败: {e}"))?;
        let feed_dir = root_dir.join("threat_feeds");
        *root_guard = root_dir;
        *root_db_guard = root_db;
        *env_guard = env_id;
        *db_guard = db;
        drop(db_guard);
        drop(env_guard);
        drop(root_db_guard);
        drop(root_guard);
        // 数据根目录变化时重新指向新的 threat_feeds/（仍只读本地缓存）
        self.threat_feeds.rebase(feed_dir);
        Ok(())
    }

    /// 热切换当前活跃环境：暂停旧环境后台任务，打开目标库并原子替换指针。
    pub fn switch_environment(&self, env_id: &str) -> Result<(), String> {
        if env_id == self.active_env_id() {
            return Ok(());
        }
        let _switch = self
            .switch_lock
            .lock()
            .map_err(|e| format!("环境切换锁失败: {e}"))?;
        if env_id == self.active_env_id() {
            return Ok(());
        }
        let root = self.root_dir();
        let root_db = self.root_db()?;
        let registry = crate::environments::read_registry(&root)
            .ok_or_else(|| "环境注册表不存在".to_string())?;
        if registry.find(env_id).is_none() {
            return Err("环境不存在".to_string());
        }
        // 旧环境的后台任务必须先停，否则会把已切走的环境事件继续推给前端
        if let Ok(old_db) = self.db() {
            self.jobs.pause_all_active(&old_db);
            let _ = crate::jobs::store::pause_running(&old_db);
            // 切离旧环境时恢复保险箱锁定态，避免旧库保持明文解锁被导出/镜像
            crate::service::vault::ensure_locked_on_open(&old_db, &root);
        }
        let target_db = crate::environments::resolve_env_db(&root, &root_db, env_id)?;
        crate::service::vault::ensure_locked_on_open(&target_db, &root);
        let _ = crate::jobs::store::pause_running(&target_db);
        self.install_parts(root, root_db, env_id.to_string(), target_db)?;
        self.restart_backup_if_enabled();
        Ok(())
    }

    /// 切换数据目录：先在目标目录真实初始化 SQLite，成功后才写入 datadir.txt。
    ///
    /// 顺序不能反：若先写指针、再发现目录只读，下一次启动会直接指向不可用目录而砖机。
    pub fn switch_data_dir(&self, dir: &str) -> Result<Value, String> {
        self.stop_backup();
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err("数据目录路径为空".to_string());
        }
        let previous_root = self.root_dir();
        // 第一步：验证目录可写且 SQLite 能打开（此时 datadir.txt 尚未被修改）
        let result = self.install_root(PathBuf::from(trimmed))?;
        // 第二步：确认可用后再落盘指针；失败则回切原根，避免下次启动砖机
        if let Err(err) = crate::paths::set_data_dir(trimmed, &self.default_dir) {
            let _ = self.install_root(previous_root);
            return Err(err);
        }
        Ok(result)
    }

    /// 恢复默认数据目录。
    pub fn reset_data_dir(&self) -> Result<Value, String> {
        self.stop_backup();
        // 先清掉当前库里残留的 dataDir：否则前端下次 settings:save 带回旧值，
        // 会立刻把数据目录切回去，「恢复默认」形同失效。
        if let Ok(db) = self.root_db() {
            clear_stored_data_dir(&db);
        }
        crate::paths::reset_data_dir(&self.default_dir)?;
        let result = self.install_root(self.default_dir.clone())?;
        // 默认库也可能带着旧 dataDir（曾从自定义目录切回），安装后再清一次
        if let Ok(db) = self.root_db() {
            clear_stored_data_dir(&db);
        }
        Ok(result)
    }

    fn install_root(&self, root: PathBuf) -> Result<Value, String> {
        let _switch = self
            .switch_lock
            .lock()
            .map_err(|e| format!("数据目录切换锁失败: {e}"))?;
        // 旧根目录的后台任务先停，避免切换后仍向前端广播旧环境事件
        if let Ok(old_db) = self.db() {
            self.jobs.pause_all_active(&old_db);
            let _ = crate::jobs::store::pause_running(&old_db);
        }
        let root_db = Arc::new(Db::open(&root)?);
        crate::service::vault::ensure_locked_on_open(&root_db, &root);
        let _ = crate::jobs::store::pause_running(&root_db);
        let mut registry = crate::environments::load_or_init(&root, &root_db)?;
        let mut active_env_id = registry.current_env_id.clone();
        let active_db = match crate::environments::resolve_env_db(&root, &root_db, &active_env_id) {
            Ok(db) => db,
            Err(err) => {
                eprintln!("[env] 新根目录下活跃环境 {active_env_id} 不可用，回退 default: {err}");
                active_env_id = crate::environments::DEFAULT_ENV_ID.to_string();
                registry.current_env_id = active_env_id.clone();
                let _ = registry.save(&root);
                root_db.clone()
            }
        };
        if active_env_id != crate::environments::DEFAULT_ENV_ID {
            crate::service::vault::ensure_locked_on_open(&active_db, &root);
            let _ = crate::jobs::store::pause_running(&active_db);
        }
        self.install_parts(root.clone(), root_db.clone(), active_env_id, active_db)?;
        self.rebuild_http();
        self.register_configured_paths(&root_db);
        self.restart_backup_if_enabled();
        Ok(serde_json::json!({
            "ok": true,
            "path": root.to_string_lossy(),
            "default": self.default_dir.to_string_lossy()
        }))
    }

    /// 环境 / 数据目录切换后按全局 settings.backup 重新启动备份线程（备份当前活跃环境）。
    /// 实际备份逻辑由 service 层通过 `set_backup_hook` 注入。
    fn restart_backup_if_enabled(&self) {
        self.stop_backup();
        let hook = self
            .backup_hook
            .lock()
            .ok()
            .and_then(|guard| *guard);
        let Some(hook) = hook else {
            return;
        };
        hook(self);
    }

    /// 装配层注入备份重启回调（打破 state ↔ service::backup 的双向引用）。
    pub fn set_backup_hook(&self, hook: fn(&AppState)) {
        if let Ok(mut guard) = self.backup_hook.lock() {
            *guard = Some(hook);
        }
    }

    /// HTTP 客户端（按当前 settings.proxy 构建，settings:save 后调用 rebuild_http）。
    pub fn http(&self) -> Result<reqwest::Client, String> {
        self.http_with(false)
    }

    /// 当前是否启用了非空代理（用于跳过直连 DNS 预检）。
    pub fn proxy_enabled(&self) -> bool {
        let Ok(db) = self.root_db() else {
            return false;
        };
        let Ok(settings) = crate::db::kv::settings(&db) else {
            return false;
        };
        let Some(proxy) = settings.get("proxy") else {
            return false;
        };
        let enabled = proxy
            .get("enabled")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let host = proxy
            .get("host")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim();
        enabled && !host.is_empty()
    }

    /// 获取出站客户端；`allow_private=true` 仅用于用户显式允许私网的工具（WebDAV）。
    pub fn http_with(&self, allow_private: bool) -> Result<reqwest::Client, String> {
        let cache = if allow_private {
            &self.http_private
        } else {
            &self.http
        };
        if let Ok(guard) = cache.lock() {
            if let Some(client) = guard.as_ref() {
                return Ok(client.clone());
            }
        }
        let client = self.build_http(allow_private)?;
        if let Ok(mut guard) = cache.lock() {
            *guard = Some(client.clone());
        }
        Ok(client)
    }

    /// 设置变更后丢弃旧客户端，下次请求按新代理配置重建。
    pub fn rebuild_http(&self) {
        if let Ok(mut guard) = self.http.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.http_private.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.probe_proxy.lock() {
            *guard = None;
        }
        // 系统代理探测同样有 30s TTL 缓存：用户刚改了系统代理时不能继续用旧结论
        crate::diagnose::reset_system_proxy_cache();
    }

    /// 代理探测客户端：优先用用户配置的代理；未配置时自动探测运行中的系统 / 环境变量代理。
    ///
    /// 用于「直连受阻 → 经代理复核」双路验证。返回 `(client, proxy_enabled)`：
    /// - `proxy_enabled=true` 表示这就是用户当前生效的代理（不需要再做双路对比）；
    /// - `false` 表示这是一个自动探测到的本机代理，仅用于验证用途。
    ///
    /// 无可用代理时返回 `None`（调用方降级为「网络阻断特征识别」）。
    pub fn probe_proxy_client(&self) -> Option<(reqwest::Client, bool)> {
        // 1) 用户已在设置中启用代理：客户端本身就走代理，直接复用
        if self.proxy_enabled() {
            return self.http().ok().map(|client| (client, true));
        }
        // 2) 自动探测系统代理（环境变量 / Windows Internet Settings，带 30s TTL 缓存）
        let hint = crate::diagnose::detect_system_proxy()?;
        // 统一由 hint 拼 URL：`host` 可能自带 `socks5://`，外部再拼会重复
        let addr = hint.proxy_url();
        if addr.is_empty() {
            return None;
        }
        if let Ok(guard) = self.probe_proxy.lock() {
            if let Some((cached_addr, client)) = guard.as_ref() {
                if cached_addr == &addr {
                    return Some((client.clone(), false));
                }
            }
        }
        // 与 jobs 共用同一构造：三条 SSRF 红线（本机/内网/代理主机）只有一份实现
        let client = crate::netcore::build_proxy_probe_client(&addr, hint.bare_host())?;
        if let Ok(mut guard) = self.probe_proxy.lock() {
            *guard = Some((addr, client.clone()));
        }
        Some((client, false))
    }

    fn build_http(&self, allow_private: bool) -> Result<reqwest::Client, String> {
        // 先读取代理配置：解析器需要放行用户显式填写的代理主机（仅代理连接本身）
        let mut proxy_url: Option<String> = None;
        let mut proxy_host = String::new();
        let mut proxy_user = String::new();
        let mut proxy_password = String::new();
        if let Ok(db) = self.root_db() {
            if let Ok(settings) = crate::db::kv::settings(&db) {
                if let Some(proxy) = settings.get("proxy") {
                    let enabled = proxy
                        .get("enabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let host = proxy
                        .get("host")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if enabled && !host.is_empty() {
                        let port = match proxy.get("port") {
                            Some(serde_json::Value::Number(number)) => number.to_string(),
                            Some(serde_json::Value::String(text)) => text.trim().to_string(),
                            _ => String::new(),
                        };
                        let kind = proxy
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("http")
                            .to_ascii_lowercase();
                        let addr = proxy_url_for(&kind, host, &port);
                        proxy_host = crate::netcore::proxy_host_name(&addr);
                        proxy_url = Some(addr);
                        proxy_user = proxy
                            .get("username")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        proxy_password = proxy
                            .get("passwordSealed")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .and_then(|sealed| {
                                crate::service::security::unseal(&self.root_dir(), sealed).ok()
                            })
                            .or_else(|| {
                                proxy
                                    .get("password")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(|s| s.to_string())
                            })
                            .unwrap_or_default();
                    }
                }
            }
        }
        let mut allow_hosts: Vec<String> = Vec::new();
        let mut proxy_config = None;
        if let Some(addr) = proxy_url.as_deref() {
            let (config, hosts) = proxy_setup(addr, &proxy_host, &proxy_user, &proxy_password);
            allow_hosts = hosts;
            proxy_config = config;
        }
        let redirect_proxy_host = proxy_host.clone();
        let mut builder = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error(crate::netcore::blocked_redirect_error());
                }
                // 被拦截的重定向必须返回错误而非 stop()，否则调用方会误判为成功响应
                if !allow_private && crate::netcore::is_blocked_outbound_url(attempt.url().as_str()) {
                    return attempt.error(crate::netcore::blocked_redirect_error());
                }
                // 堵住目标站点把 Location 指向局域网代理主机名的 SSRF 绕过。
                // 与 SafeResolver 严格对齐：统一剥离尾点与 IPv6 方括号后再比较。
                if !allow_private {
                    if let Some(host) = attempt.url().host_str() {
                        if redirect_hits_proxy_host(host, &redirect_proxy_host) {
                            return attempt.error(crate::netcore::blocked_redirect_error());
                        }
                    }
                }
                attempt.follow()
            }))
            .dns_resolver(crate::netcore::safe_dns_resolver_with_hosts(
                allow_private,
                &allow_hosts,
            ))
            .user_agent(crate::netcore::UA);
        if let Some(cfg) = proxy_config {
            builder = builder.proxy(cfg);
        } else {
            // 应用内未启用代理时必须显式禁用系统代理：
            // 否则 reqwest 会隐式走系统 localhost 代理，而该主机不在 allow_hosts 中，
            // 会被 SafeResolver 拦截，导致国内 Clash / 系统代理环境下所有请求全失败。
            builder = builder.no_proxy();
        }
        builder
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
    }

    /// 停止后台备份线程（退出/重配时调用）。
    pub fn stop_backup(&self) {
        if let Ok(mut guard) = self.backup.lock() {
            if let Some(job) = guard.take() {
                job.stop.store(true, Ordering::Relaxed);
                let _ = job.handle.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{proxy_setup, proxy_url_for, redirect_hits_proxy_host};

    #[test]
    fn proxy_url_uses_declared_scheme_and_socks5h() {
        assert_eq!(
            proxy_url_for("http", "127.0.0.1", "7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            proxy_url_for("https", "proxy.example.com", "443"),
            "https://proxy.example.com:443"
        );
        assert_eq!(
            proxy_url_for("socks5", "127.0.0.1", "1080"),
            "socks5h://127.0.0.1:1080",
            "socks5 必须升级为 socks5h，让代理端解析 DNS"
        );
        assert_eq!(
            proxy_url_for("http", "http://custom:8080", ""),
            "http://custom:8080",
            "host 已自带协议时不得重复拼接"
        );
        assert_eq!(proxy_url_for("http", "", "8080"), "");
    }

    #[test]
    fn proxy_url_handles_ipv6_and_port_boundaries() {
        // 裸 IPv6 自动加方括号并补端口
        assert_eq!(proxy_url_for("http", "::1", "1080"), "http://[::1]:1080");
        // 已带方括号但缺端口
        assert_eq!(proxy_url_for("http", "[::1]", "1080"), "http://[::1]:1080");
        // 已带端口不重复拼
        assert_eq!(
            proxy_url_for("http", "127.0.0.1:7890", "1080"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            proxy_url_for("http", "[::1]:9999", "1080"),
            "http://[::1]:9999"
        );
        // 带 scheme 未带端口时补全；scheme 内写 socks5 同样规范化为 socks5h
        assert_eq!(
            proxy_url_for("http", "http://custom", "8080"),
            "http://custom:8080"
        );
        assert_eq!(
            proxy_url_for("http", "socks5://127.0.0.1", "1080"),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            proxy_url_for("socks5", "proxy.example.com", ""),
            "socks5h://proxy.example.com"
        );
    }

    #[test]
    fn redirect_proxy_host_comparison_blocks_trailing_dot_and_ipv6() {
        // 尾随点不能绕过 SSRF 拦截
        assert!(redirect_hits_proxy_host("proxy.local.", "proxy.local"));
        assert!(redirect_hits_proxy_host("proxy.local", "proxy.local."));
        assert!(redirect_hits_proxy_host("PROXY.Local", "proxy.local"));
        // IPv6 方括号口径一致
        assert!(redirect_hits_proxy_host("[::1]", "::1"));
        assert!(redirect_hits_proxy_host("::1", "[::1]"));
        // 不同主机不得误拦
        assert!(!redirect_hits_proxy_host("evil.example", "proxy.local"));
        // 未配置代理时不拦截任何目标
        assert!(!redirect_hits_proxy_host("proxy.local", ""));
    }

    #[test]
    fn proxy_authority_strips_userinfo_and_trailing_slash() {
        // `user:pass@host/` 不能被当成裸 IPv6
        assert_eq!(
            proxy_url_for("http", "user:pass@127.0.0.1/", "7890"),
            "http://127.0.0.1:7890"
        );
        // 末尾斜杠不得破坏端口补全
        assert_eq!(
            proxy_url_for("http", "proxy.example.com/", "8080"),
            "http://proxy.example.com:8080"
        );
        // 方括号 IPv6 + userinfo 仍正确
        assert_eq!(
            proxy_url_for("http", "u:p@[::1]:1080/", ""),
            "http://[::1]:1080"
        );
    }

    #[test]
    fn proxy_setup_applies_socks_auth_and_only_then_allows_host() {
        // SOCKS5 也必须走 basic_auth（reqwest 以 URL userinfo 交给协议层）
        let (config, hosts) = proxy_setup("socks5h://127.0.0.1:1080", "127.0.0.1", "user", "pass");
        assert!(config.is_some(), "带认证的 SOCKS5 代理必须构造成功");
        assert_eq!(hosts, vec!["127.0.0.1".to_string()]);

        // 代理地址无效时不得残留 DNS 豁免
        let (invalid, hosts) = proxy_setup("", "proxy.local", "user", "pass");
        assert!(invalid.is_none());
        assert!(hosts.is_empty(), "非法代理地址不能留下内网主机豁免");
    }
}
