//! 后台作业调度器。
//!
//! 结构：
//! - `JobManager`：任务注册表 + 全局并发信号量（最多 8 个网络请求同时在途）；
//! - `JobRuntime`：单个任务的状态、计数、日志环形缓冲、暂停/取消标志；
//! - `run_job`：监督协程，按并发上限派生 item 任务，逐条落库并节流上报进度。
//!
//! 与 UI 的关系：所有网络与磁盘 IO 都在 tokio 工作线程执行，
//! 前端只通过 `job:update` / `job:log` 事件与 `job:*` 通道交互。

pub mod process;
pub mod store;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use crate::db::{bookmarks, kv, Db};
use process::{JobContext, Outcome, ProcessResult};
use store::{JobItem, JobRow};

/// 全局网络并发上限（多任务合计）。
const GLOBAL_CONCURRENCY: usize = 8;
/// 单任务条目上限。
const MAX_ITEMS: usize = 50_000;
/// 进度事件节流间隔。
const EMIT_INTERVAL: Duration = Duration::from_millis(120);
/// 内存日志上限（DB 另保留最近 100 条）。
const MAX_LOGS: usize = 300;
/// 日志消息长度上限：与 SQLite 落库截断保持一致（字符数）。
const MAX_LOG_CHARS: usize = 600;

/// 统一截断日志消息：内存 / 事件 / SQLite 三处长度一致，前端合并去重不产生重复行。
fn truncate_log_message(message: &str) -> String {
    if message.chars().count() <= MAX_LOG_CHARS {
        return message.to_string();
    }
    message.chars().take(MAX_LOG_CHARS).collect()
}

pub struct JobManager {
    app: AppHandle,
    global: Arc<Semaphore>,
    runtimes: Arc<Mutex<HashMap<String, Arc<JobRuntime>>>>,
}

struct JobRuntime {
    id: String,
    ctx: JobContext,
    app: AppHandle,
    concurrency: usize,
    total: u64,
    done: AtomicU64,
    failed: AtomicU64,
    skipped: AtomicU64,
    status: Mutex<String>,
    pause: AtomicBool,
    cancel: AtomicBool,
    /// 环境切换时置位：暂停后主动退出运行时（任务断点已落库，切回后可重建）。
    /// 与 `JobContext` 共享同一个标志，worker 在写库/广播前必须检查。
    detach: Arc<AtomicBool>,
    /// 专门用于唤醒 `run_job` 的 detach 通知（与暂停通知分离，避免误判）。
    detach_notify: Notify,
    /// 监督协程句柄：切环境时直接 abort；`JoinSet` 随协程丢弃会立刻中止全部 worker，
    /// 从而释放旧环境的 `Arc<Db>`（Windows 删除环境目录不再被句柄锁住）。
    supervisor: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    current: Mutex<String>,
    logs: Mutex<VecDeque<Value>>,
    last_emit: Mutex<Instant>,
    created_at: i64,
    notify: Notify,
    global: Arc<Semaphore>,
}

impl JobManager {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            global: Arc::new(Semaphore::new(GLOBAL_CONCURRENCY)),
            runtimes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        db: Arc<Db>,
        spec: &Value,
        data_dir: std::path::PathBuf,
        settings_db: Arc<Db>,
        client: reqwest::Client,
        threat_feeds: Arc<crate::threat::ThreatFeedStore>,
        threat_settings: Arc<crate::threat::ThreatSettings>,
    ) -> Result<Value, String> {
        let kind = spec.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        if ![
            "favicon",
            "preview",
            "validate",
            "geo",
            "whois",
            "inspect",
            "security",
            "diagnose",
        ]
        .contains(&kind)
        {
            return Err(format!("未知任务类型: {kind}"));
        }
        // 安全检测已在设置中关闭时直接拒绝：绝不创建一个 100% 跳过
        // 然后弹「绿色完成」的空任务，让用户误以为扫描真的跑过了。
        if kind == "security" && !threat_settings.enabled {
            return Err("站点安全检测已在设置中关闭，请先开启".to_string());
        }
        let concurrency = spec
            .get("concurrency")
            .and_then(|v| v.as_i64())
            .unwrap_or(6)
            .clamp(1, 10) as usize;
        let items = collect_items(&db, spec)?;
        let id = crate::util::gen_id("job");
        store::create(&db, &id, kind, concurrency as i64, &items)?;

        let runtime = Arc::new(JobRuntime::new(
            self.app.clone(),
            client,
            self.global.clone(),
            db,
            id.clone(),
            kind.to_string(),
            concurrency,
            items.len() as u64,
            0,
            0,
            0,
            kv::now_millis(),
            data_dir,
            settings_db,
            threat_feeds,
            threat_settings,
        ));
        self.runtimes
            .lock()
            .map_err(|e| format!("任务表锁失败: {e}"))?
            .insert(id.clone(), runtime.clone());
        let snapshot = runtime.snapshot();
        let pending = items;
        // 完成后从注册表移除，释放 Arc<Db> 与日志缓冲，避免长跑进程泄漏
        let runtimes = self.runtimes.clone();
        let task_runtime = runtime.clone();
        let job_id = id.clone();
        let handle = tauri::async_runtime::spawn(async move {
            run_job(task_runtime, pending).await;
            if let Ok(mut map) = runtimes.lock() {
                map.remove(&job_id);
            }
        });
        runtime.set_supervisor(handle);
        Ok(snapshot)
    }

    pub fn pause(&self, db: &Db, id: &str) -> Result<Value, String> {
        if let Some(runtime) = self.get_runtime(id) {
            // 终态不可再改，避免把 completed/canceled/failed 覆写成 paused
            if is_terminal(&runtime.status()) {
                return Err("任务已结束".to_string());
            }
            runtime.pause.store(true, Ordering::Release);
            runtime.set_status("paused");
            let _ = store::set_status(db, id, "paused");
            runtime.emit_update();
            return Ok(runtime.snapshot());
        }
        if let Some(row) = store::get(db, id)? {
            if is_terminal(&row.status) {
                return Err("任务已结束".to_string());
            }
        }
        store::set_status(db, id, "paused")?;
        Ok(json!({ "id": id, "status": "paused" }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        &self,
        db: Arc<Db>,
        id: &str,
        data_dir: std::path::PathBuf,
        settings_db: Arc<Db>,
        client: reqwest::Client,
        threat_feeds: Arc<crate::threat::ThreatFeedStore>,
        threat_settings: Arc<crate::threat::ThreatSettings>,
    ) -> Result<Value, String> {
        // 检查与占位在同一把锁内完成，防止并发 resume 重复 spawn
        let mut runtimes = self
            .runtimes
            .lock()
            .map_err(|e| format!("任务表锁失败: {e}"))?;
        if let Some(runtime) = runtimes.get(id) {
            if is_terminal(&runtime.status()) {
                return Err("任务已结束".to_string());
            }
            // 安全检测已被关闭时不允许恢复：否则任务会 100% 跳过却显示「已完成」
            if runtime.ctx.kind == "security" && !threat_settings.enabled {
                return Err("站点安全检测已在设置中关闭，请先开启".to_string());
            }
            // 暂停期间可能改过代理 / 安全设置：恢复时必须刷新上下文，
            // 否则任务会继续用旧的代理客户端与旧的安全开关跑完。
            runtime.ctx.refresh(client, threat_settings);
            runtime.pause.store(false, Ordering::Release);
            runtime.set_status("running");
            // 内存态 resume 必须同步落库，否则重启/列表刷新会显示 paused
            store::set_status(&db, id, "running")?;
            runtime.notify.notify_waiters();
            runtime.emit_update();
            return Ok(runtime.snapshot());
        }

        let row = store::get(&db, id)?.ok_or_else(|| "任务不存在".to_string())?;
        if is_terminal(&row.status) {
            return Err("任务已结束".to_string());
        }
        // 落库恢复同样要守开关：禁用安全检测后重启的 security 任务不得复活
        if row.kind == "security" && !threat_settings.enabled {
            return Err("站点安全检测已在设置中关闭，请先开启".to_string());
        }
        let pending = store::pending_items(&db, id)?;
        if pending.is_empty() {
            store::save_counts(&db, id, "completed", row.done, row.failed, row.skipped)?;
            return Ok(row_snapshot(&row, "completed"));
        }
        store::set_status(&db, id, "running")?;
        let runtime = Arc::new(JobRuntime::from_row(
            self.app.clone(),
            client,
            self.global.clone(),
            db,
            row,
            data_dir,
            settings_db,
            threat_feeds,
            threat_settings,
        ));
        runtime.set_status("running");
        runtimes.insert(id.to_string(), runtime.clone());
        drop(runtimes);
        let snapshot = runtime.snapshot();
        let runtimes = self.runtimes.clone();
        let job_id = id.to_string();
        let task_runtime = runtime.clone();
        let handle = tauri::async_runtime::spawn(async move {
            run_job(task_runtime, pending).await;
            if let Ok(mut map) = runtimes.lock() {
                map.remove(&job_id);
            }
        });
        runtime.set_supervisor(handle);
        runtime.emit_update();
        Ok(snapshot)
    }

    pub fn cancel(&self, db: &Db, id: &str) -> Result<Value, String> {
        if let Some(runtime) = self.get_runtime(id) {
            if is_terminal(&runtime.status()) {
                return Err("任务已结束".to_string());
            }
            runtime.cancel.store(true, Ordering::Release);
            runtime.pause.store(false, Ordering::Release);
            runtime.set_status("canceled");
            runtime.notify.notify_waiters();
            runtime.emit_update();
            return Ok(runtime.snapshot());
        }
        if let Some(row) = store::get(db, id)? {
            if is_terminal(&row.status) {
                return Err("任务已结束".to_string());
            }
        }
        store::cancel_pending(db, id)?;
        store::set_status(db, id, "canceled")?;
        Ok(json!({ "id": id, "status": "canceled" }))
    }

    pub fn list(&self, db: &Db) -> Result<Value, String> {
        // 只收敛「上次进程遗留」的 running，绝不能篡改当前活跃任务
        let active: Vec<String> = self
            .runtimes
            .lock()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        store::pause_running_except(db, &active)?;
        Ok(Value::Array(store::list(db, 30)?))
    }

    /// 环境热切换前调用：暂停当前环境中所有仍在运行的任务，
    /// 防止旧环境后台任务继续向前端广播事件。
    pub fn pause_all_active(&self, db: &Db) {
        let Ok(mut runtimes) = self.runtimes.lock() else {
            return;
        };
        let db_path = db.path().to_path_buf();
        let mut detached: Vec<String> = Vec::new();
        for runtime in runtimes.values() {
            if runtime.ctx.db.path() != db_path {
                continue;
            }
            if is_terminal(&runtime.status()) {
                continue;
            }
            runtime.pause.store(true, Ordering::Release);
            runtime.set_status("paused");
            let _ = store::set_status(db, &runtime.id, "paused");
            runtime.emit_update();
            // 运行时退出后释放数据库句柄；断点已在 tasks 表里，切回环境时可 resume 重建。
            runtime.detach.store(true, Ordering::Release);
            runtime.notify.notify_waiters();
            runtime.detach_notify.notify_waiters();
            // 关键：直接中止监督协程，JoinSet 丢弃时立刻取消在途 worker（不再等待网络超时）
            runtime.abort_supervisor();
            detached.push(runtime.id.clone());
        }
        for id in detached {
            runtimes.remove(&id);
        }
    }

    pub fn clear(&self, db: &Db) -> Result<Value, String> {
        let removed = store::clear_finished(db)?;
        if let Ok(mut runtimes) = self.runtimes.lock() {
            runtimes.retain(|_, rt| {
                !matches!(rt.status().as_str(), "completed" | "canceled" | "failed")
            });
        }
        Ok(json!({ "removed": removed }))
    }

    fn get_runtime(&self, id: &str) -> Option<Arc<JobRuntime>> {
        self.runtimes
            .lock()
            .ok()
            .and_then(|map| map.get(id).cloned())
    }

    /// 读取任务日志：持久化历史 + 当前内存增量。
    /// 以 `(ts, level, message)` 去重后按 `ts` 升序返回，绝不把旧日志追加到最新记录之后。
    pub fn logs(&self, db: &Db, id: &str) -> Result<Value, String> {
        let mut items = store::logs(db, id)?;
        if let Some(runtime) = self.get_runtime(id) {
            items = merge_log_entries(items, runtime.logs_snapshot());
        }
        if items.len() > MAX_LOGS {
            items.drain(0..items.len() - MAX_LOGS);
        }
        Ok(Value::Array(items))
    }
}

/// 合并持久化历史与内存增量：按 `(ts, level, message)` 去重并按 ts 升序，
/// 同毫秒保持 DB → 内存的稳定顺序。`ts` 由 `JobRuntime::log` 单点生成，三处一致。
fn merge_log_entries(db_logs: Vec<Value>, memory: Vec<Value>) -> Vec<Value> {
    if memory.is_empty() {
        return db_logs;
    }
    let mut items = db_logs;
    items.extend(memory);
    items.sort_by_key(|entry| entry.get("ts").and_then(Value::as_i64).unwrap_or(0));
    let mut seen = HashSet::new();
    items.retain(|entry| {
        let ts = entry.get("ts").and_then(Value::as_i64).unwrap_or(0);
        let level = entry.get("level").and_then(Value::as_str).unwrap_or("");
        let message = entry.get("message").and_then(Value::as_str).unwrap_or("");
        seen.insert((ts, level.to_string(), message.to_string()))
    });
    items
}

impl JobRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        app: AppHandle,
        client: reqwest::Client,
        global: Arc<Semaphore>,
        db: Arc<Db>,
        id: String,
        kind: String,
        concurrency: usize,
        total: u64,
        done: u64,
        failed: u64,
        skipped: u64,
        created_at: i64,
        data_dir: std::path::PathBuf,
        settings_db: Arc<Db>,
        threat_feeds: Arc<crate::threat::ThreatFeedStore>,
        threat_settings: Arc<crate::threat::ThreatSettings>,
    ) -> Self {
        let detach = Arc::new(AtomicBool::new(false));
        Self {
            id,
            ctx: JobContext {
                kind,
                db,
                settings_db,
                client: Arc::new(std::sync::RwLock::new(client)),
                data_dir,
                app: app.clone(),
                threat_feeds,
                threat_settings: Arc::new(std::sync::RwLock::new(threat_settings)),
                detach: detach.clone(),
                probe_proxy: Arc::new(std::sync::Mutex::new(None)),
            },
            app,
            concurrency,
            total,
            done: AtomicU64::new(done),
            failed: AtomicU64::new(failed),
            skipped: AtomicU64::new(skipped),
            status: Mutex::new("pending".to_string()),
            pause: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            detach,
            detach_notify: Notify::new(),
            supervisor: Mutex::new(None),
            current: Mutex::new(String::new()),
            logs: Mutex::new(VecDeque::new()),
            last_emit: Mutex::new(Instant::now() - EMIT_INTERVAL),
            created_at,
            notify: Notify::new(),
            global,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn from_row(
        app: AppHandle,
        client: reqwest::Client,
        global: Arc<Semaphore>,
        db: Arc<Db>,
        row: JobRow,
        data_dir: std::path::PathBuf,
        settings_db: Arc<Db>,
        threat_feeds: Arc<crate::threat::ThreatFeedStore>,
        threat_settings: Arc<crate::threat::ThreatSettings>,
    ) -> Self {
        Self::new(
            app,
            client,
            global,
            db,
            row.id,
            row.kind,
            row.concurrency.max(1) as usize,
            row.total.max(0) as u64,
            row.done.max(0) as u64,
            row.failed.max(0) as u64,
            row.skipped.max(0) as u64,
            row.created_at,
            data_dir,
            settings_db,
            threat_feeds,
            threat_settings,
        )
    }

    fn status(&self) -> String {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "unknown".to_string())
    }

    fn set_status(&self, status: &str) {
        if let Ok(mut current) = self.status.lock() {
            *current = status.to_string();
        }
    }

    fn set_supervisor(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        if let Ok(mut slot) = self.supervisor.lock() {
            *slot = Some(handle);
        }
    }

    /// 中止监督协程：`JoinSet` 随之丢弃，在途 worker 立即被取消并释放旧库句柄。
    fn abort_supervisor(&self) {
        if let Ok(mut slot) = self.supervisor.lock() {
            if let Some(handle) = slot.take() {
                handle.abort();
            }
        }
    }

    fn snapshot(&self) -> Value {
        let done = self.done.load(Ordering::Relaxed);
        let failed = self.failed.load(Ordering::Relaxed);
        let skipped = self.skipped.load(Ordering::Relaxed);
        let percent = if self.total > 0 {
            ((done + failed + skipped) as f64 / self.total as f64 * 100.0).round()
        } else {
            0.0
        };
        json!({
            "id": self.id.clone(),
            "kind": self.ctx.kind.clone(),
            "status": self.status(),
            "total": self.total,
            "done": done,
            "failed": failed,
            "skipped": skipped,
            "concurrency": self.concurrency,
            "percent": percent,
            "currentUrl": self.current.lock().map(|s| s.clone()).unwrap_or_default(),
            "createdAt": self.created_at,
            "updatedAt": kv::now_millis()
        })
    }

    fn emit_update(&self) {
        crate::events::emit(&self.app, "job:update", self.snapshot());
    }

    fn emit_throttled(&self) {
        let should_emit = match self.last_emit.lock() {
            Ok(mut last) => {
                if last.elapsed() < EMIT_INTERVAL {
                    false
                } else {
                    *last = Instant::now();
                    true
                }
            }
            Err(_) => false,
        };
        if should_emit {
            self.emit_update();
        }
    }

    fn log(&self, level: &str, message: String) {
        // 单一时间戳：内存、事件与持久化三处完全一致，前端合并去重不再错位
        let ts = kv::now_millis();
        // 在入口即按 600 字符截断：保证内存、事件与 SQLite 三处长度完全一致，
        // 否则前端按 message 合并时会因截断差异产生重复行。
        let message = truncate_log_message(&message);
        let entry = json!({
            "jobId": self.id,
            "ts": ts,
            "level": level,
            "message": message
        });
        if let Ok(mut logs) = self.logs.lock() {
            logs.push_back(entry.clone());
            while logs.len() > MAX_LOGS {
                logs.pop_front();
            }
        }
        // 持久化最近 100 条：重启恢复的 paused / done 任务仍能看到真实历史
        let _ = store::append_log_at(&self.ctx.db, &self.id, ts, level, &message);
        crate::events::emit(&self.app, "job:log", entry);
    }

    fn logs_snapshot(&self) -> Vec<Value> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn persist_counts(&self) {
        let status = if self.cancel.load(Ordering::Acquire) {
            "canceled"
        } else if self.pause.load(Ordering::Acquire) {
            "paused"
        } else {
            "running"
        };
        let _ = store::save_counts(
            &self.ctx.db,
            &self.id,
            status,
            self.done.load(Ordering::Relaxed) as i64,
            self.failed.load(Ordering::Relaxed) as i64,
            self.skipped.load(Ordering::Relaxed) as i64,
        );
    }

    fn finish_item(&self, key: &str, url: &str, result: ProcessResult) {
        // 环境已切走：结果不得写入旧库，也不得再向新环境广播事件
        if self.detach.load(Ordering::Acquire) {
            return;
        }
        let ProcessResult { outcome, log } = result;
        let (status, result) = match outcome {
            Outcome::Done(value) => {
                self.done.fetch_add(1, Ordering::Relaxed);
                ("done", Some(value))
            }
            Outcome::Skipped(reason) => {
                self.skipped.fetch_add(1, Ordering::Relaxed);
                ("skipped", Some(json!({ "reason": reason })))
            }
            Outcome::Failed(error) => {
                self.failed.fetch_add(1, Ordering::Relaxed);
                // 处理器已给出结构化日志时不再追加通用错误行，避免双写与拼接污染
                if log.is_none() {
                    self.log("error", format!("{url} 失败：{error}"));
                }
                ("failed", Some(json!({ "error": error })))
            }
        };
        if let Some(entry) = log {
            self.log(entry.level, entry.message);
        }
        let _ = store::set_item(&self.ctx.db, &self.id, key, status, result.as_ref());
        self.persist_counts();
        self.emit_throttled();
    }

    /// worker 协程 panic / 被取消：必须显式计入失败并落日志，
    /// 否则任务会永远卡在 running（旧实现直接丢弃 JoinError）。
    ///
    /// `key` 为该 worker 正在处理的书签项：必须落库为 `failed`，
    /// 否则该条在 `job_items` 里会永远停在 `pending`，断点续跑时会重复处理。
    fn fail_worker(&self, key: Option<&str>, error: &tokio::task::JoinError) {
        if self.detach.load(Ordering::Acquire) {
            return;
        }
        self.failed.fetch_add(1, Ordering::Relaxed);
        let reason = if error.is_panic() {
            "处理协程异常退出（panic）"
        } else {
            "处理协程被取消"
        };
        self.log("error", format!("{reason}: {error}"));
        if let Some(key) = key {
            let payload = json!({ "error": reason });
            let _ = store::set_item(&self.ctx.db, &self.id, key, "failed", Some(&payload));
        }
        self.persist_counts();
        self.emit_throttled();
    }
}

fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "canceled" | "failed")
}

/// 暂停等待：先注册 `notified()` 许可再复查原子标志，彻底消除 Lost Wakeup。
/// 即使 resume/cancel 恰好发生在两次检查之间，`notify_waiters()` 的许可也不会丢。
async fn wait_while_paused(
    pause: &AtomicBool,
    cancel: &AtomicBool,
    detach: &AtomicBool,
    notify: &Notify,
) {
    loop {
        if !pause.load(Ordering::Acquire)
            || cancel.load(Ordering::Acquire)
            || detach.load(Ordering::Acquire)
        {
            return;
        }
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !pause.load(Ordering::Acquire)
            || cancel.load(Ordering::Acquire)
            || detach.load(Ordering::Acquire)
        {
            return;
        }
        notified.await;
    }
}

/// worker 完成事件的载荷：`(书签项 key, url, 处理结果)`。
type WorkerOutcome = (String, String, ProcessResult);
/// `JoinSet` 的 `join_next_with_id` 返回：`(task_id, 处理结果)`。
type WorkerJoinResult = Result<(tokio::task::Id, WorkerOutcome), tokio::task::JoinError>;

enum JobStep {
    Detached,
    /// `(task_id, 结果)`：task id 用于把 panic / 取消的 worker 映射回它的书签项
    Progress(Option<WorkerJoinResult>),
}

/// 与 `select!` 等价的等待：detach 通知先到就立刻返回，否则等待下一个 worker 结果。
/// 手动竞速是为了在未启用 tokio `macros` feature 的 `--locked` 依赖集下，
/// 依然能在切环境瞬间唤醒监督协程并 `abort_all()`。
async fn next_job_step(
    join: &mut JoinSet<(String, String, ProcessResult)>,
    detach: &AtomicBool,
    detach_notify: &Notify,
) -> JobStep {
    use std::future::Future;
    use std::task::Poll;
    let mut notified = std::pin::pin!(detach_notify.notified());
    notified.as_mut().enable();
    // 注册许可后复查，消除「置位发生在注册之前」的 Lost Wakeup
    if detach.load(Ordering::Acquire) {
        return JobStep::Detached;
    }
    let mut next = std::pin::pin!(join.join_next_with_id());
    std::future::poll_fn(move |cx| {
        if notified.as_mut().poll(cx).is_ready() || detach.load(Ordering::Acquire) {
            return Poll::Ready(JobStep::Detached);
        }
        match next.as_mut().poll(cx) {
            Poll::Ready(result) => Poll::Ready(JobStep::Progress(result)),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

async fn run_job(runtime: Arc<JobRuntime>, items: Vec<JobItem>) {
    if runtime.detach.load(Ordering::Acquire) {
        return;
    }
    runtime.set_status("running");
    runtime.emit_update();
    runtime.log(
        "info",
        format!(
            "开始处理 {} 项，并发 {}",
            items.len(),
            runtime.concurrency
        ),
    );

    let mut queue: VecDeque<JobItem> = items.into();
    let mut join: JoinSet<(String, String, ProcessResult)> = JoinSet::new();
    // 在途任务 → 该书签项 key：worker panic / 被取消时才能把对应 job_item 落为 failed，
    // 否则该条会永远停在 pending，断点续跑时被重复处理。
    let mut inflight: HashMap<tokio::task::Id, String> = HashMap::new();

    loop {
        if runtime.detach.load(Ordering::Acquire) {
            // 环境已切走：立即中止在途 worker 并等待其释放 Arc<Db>（Windows 删目录不再被句柄锁住）
            join.abort_all();
            while join.join_next().await.is_some() {}
            return;
        }
        if runtime.cancel.load(Ordering::Acquire) {
            break;
        }
        if runtime.pause.load(Ordering::Acquire) {
            runtime.set_status("paused");
            runtime.emit_update();
            wait_while_paused(&runtime.pause, &runtime.cancel, &runtime.detach, &runtime.notify)
                .await;
            if runtime.detach.load(Ordering::Acquire) {
                join.abort_all();
                while join.join_next().await.is_some() {}
                return;
            }
            if runtime.cancel.load(Ordering::Acquire) {
                break;
            }
            runtime.set_status("running");
            runtime.emit_update();
            continue;
        }

        while join.len() < runtime.concurrency {
            let Some(item) = queue.pop_front() else {
                break;
            };
            if let Ok(mut current) = runtime.current.lock() {
                *current = item.url.clone();
            }
            let worker = runtime.clone();
            let key = item.item_key.clone();
            let handle = join.spawn(async move {
                let permit = worker.global.clone().acquire_owned().await.ok();
                let outcome = process::process_item(&worker.ctx, &item).await;
                drop(permit);
                (item.item_key, item.url, outcome)
            });
            inflight.insert(handle.id(), key);
        }

        if join.is_empty() {
            if queue.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        }

        // 环境切换时 detach 通知会立刻唤醒这里并中止全部 worker；
        // finish_item 内部还会再次检查 detach，避免旧环境事件泄漏。
        match next_job_step(&mut join, &runtime.detach, &runtime.detach_notify).await {
            JobStep::Detached => {
                join.abort_all();
                while join.join_next().await.is_some() {}
                return;
            }
            JobStep::Progress(Some(Ok((id, (key, url, outcome))))) => {
                inflight.remove(&id);
                runtime.finish_item(&key, &url, outcome)
            }
            JobStep::Progress(Some(Err(error))) => {
                // `join_next_with_id` 的 JoinError 自带 task id，可直接映射
                let key = inflight.remove(&error.id());
                runtime.fail_worker(key.as_deref(), &error)
            }
            JobStep::Progress(None) => {}
        }
    }

    while !join.is_empty() {
        match next_job_step(&mut join, &runtime.detach, &runtime.detach_notify).await {
            JobStep::Detached => {
                join.abort_all();
                while join.join_next().await.is_some() {}
                return;
            }
            JobStep::Progress(Some(Ok((id, (key, url, outcome))))) => {
                inflight.remove(&id);
                runtime.finish_item(&key, &url, outcome)
            }
            JobStep::Progress(Some(Err(error))) => {
                let key = inflight.remove(&error.id());
                runtime.fail_worker(key.as_deref(), &error)
            }
            JobStep::Progress(None) => {}
        }
    }

    if runtime.detach.load(Ordering::Acquire) {
        return;
    }

    let final_status = if runtime.cancel.load(Ordering::Acquire) {
        for item in queue.drain(..) {
            let _ = store::set_item(&runtime.ctx.db, &runtime.id, &item.item_key, "canceled", None);
        }
        runtime.log("warn", "任务已取消".to_string());
        "canceled"
    } else {
        "completed"
    };
    runtime.set_status(final_status);
    let snapshot = runtime.snapshot();
    let _ = store::save_counts(
        &runtime.ctx.db,
        &runtime.id,
        final_status,
        snapshot["done"].as_i64().unwrap_or(0),
        snapshot["failed"].as_i64().unwrap_or(0),
        snapshot["skipped"].as_i64().unwrap_or(0),
    );
    if final_status == "completed" {
        runtime.log(
            "info",
            format!(
                "任务完成：成功 {}，失败 {}，跳过 {}",
                snapshot["done"], snapshot["failed"], snapshot["skipped"]
            ),
        );
    }
    runtime.emit_update();
    crate::events::emit(&runtime.app, "job:finished", snapshot);
}

fn collect_items(db: &Db, spec: &Value) -> Result<Vec<JobItem>, String> {
    let mut out: Vec<JobItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let bookmark_ids: Vec<String> = spec
        .get("bookmarkIds")
        .or_else(|| spec.get("ids"))
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    if !bookmark_ids.is_empty() {
        let conn = db.read()?;
        for id in bookmark_ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(item) = bookmarks::get_by_id(&conn, &id)? {
                let url = item
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if url.is_empty() {
                    continue;
                }
                out.push(JobItem {
                    item_key: id.clone(),
                    bookmark_id: Some(id),
                    url,
                });
            }
        }
    } else if let Some(urls) = spec.get("urls").and_then(|v| v.as_array()) {
        for (index, raw) in urls.iter().filter_map(|v| v.as_str()).enumerate() {
            let url = raw.trim();
            if url.is_empty() {
                continue;
            }
            let key = format!("url-{index}");
            if !seen.insert(key.clone()) {
                continue;
            }
            out.push(JobItem {
                item_key: key,
                bookmark_id: None,
                url: url.to_string(),
            });
        }
    } else if spec.get("all").and_then(|v| v.as_bool()).unwrap_or(false) {
        let all = bookmarks::list_all(db)?;
        for item in all.as_array().cloned().unwrap_or_default() {
            if item.get("recycled").and_then(|v| v.as_bool()).unwrap_or(false)
                || item.get("archived").and_then(|v| v.as_bool()).unwrap_or(false)
            {
                continue;
            }
            let id = item
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let url = item
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() || url.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            out.push(JobItem {
                item_key: id.clone(),
                bookmark_id: Some(id),
                url,
            });
        }
    }

    if out.len() > MAX_ITEMS {
        return Err(format!("单次任务不能超过 {MAX_ITEMS} 条"));
    }
    if out.is_empty() {
        return Err("没有可处理的条目".to_string());
    }
    Ok(out)
}

fn row_snapshot(row: &JobRow, status: &str) -> Value {
    let percent = if row.total > 0 {
        ((row.done + row.failed + row.skipped) as f64 / row.total as f64 * 100.0).round()
    } else {
        0.0
    };
    json!({
        "id": row.id.clone(),
        "kind": row.kind.clone(),
        "status": status,
        "total": row.total,
        "done": row.done,
        "failed": row.failed,
        "skipped": row.skipped,
        "concurrency": row.concurrency,
        "percent": percent,
        "currentUrl": "",
        "createdAt": row.created_at,
        "updatedAt": row.updated_at,
        "error": row.error.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_message_is_truncated_before_persist() {
        // 内存 / 事件 / SQLite 三处必须长度一致，否则前端按 message 合并会出重复行
        let short = "短消息";
        assert_eq!(truncate_log_message(short), short);

        let long: String = "长".repeat(MAX_LOG_CHARS + 200);
        let cut = truncate_log_message(&long);
        assert_eq!(cut.chars().count(), MAX_LOG_CHARS);
        assert!(long.starts_with(&cut));

        // 多字节字符不能被截成半个字符
        let mixed: String = "🛡️a".repeat(1000);
        let cut = truncate_log_message(&mixed);
        assert_eq!(cut.chars().count(), MAX_LOG_CHARS);
        assert!(mixed.starts_with(&cut));
    }

    #[test]
    fn resume_wakes_paused_waiter_without_lost_wakeup() {
        tauri::async_runtime::block_on(async {
            let pause = Arc::new(AtomicBool::new(true));
            let cancel = Arc::new(AtomicBool::new(false));
            let detach = Arc::new(AtomicBool::new(false));
            let notify = Arc::new(Notify::new());
            let (p, c, d, n) = (pause.clone(), cancel.clone(), detach.clone(), notify.clone());
            let waiter = tokio::spawn(async move {
                wait_while_paused(&p, &c, &d, &n).await;
            });
            // 立即恢复：即使唤醒发生在 waiter 注册许可之前也不能丢
            pause.store(false, Ordering::Relaxed);
            notify.notify_waiters();
            tokio::time::timeout(Duration::from_secs(2), waiter)
                .await
                .expect("resume 唤醒丢失（死锁）")
                .expect("等待任务异常退出");
        });
    }

    #[test]
    fn cancel_wakes_paused_waiter() {
        tauri::async_runtime::block_on(async {
            let pause = Arc::new(AtomicBool::new(true));
            let cancel = Arc::new(AtomicBool::new(false));
            let detach = Arc::new(AtomicBool::new(false));
            let notify = Arc::new(Notify::new());
            let (p, c, d, n) = (pause.clone(), cancel.clone(), detach.clone(), notify.clone());
            let waiter = tokio::spawn(async move {
                wait_while_paused(&p, &c, &d, &n).await;
            });
            cancel.store(true, Ordering::Relaxed);
            notify.notify_waiters();
            tokio::time::timeout(Duration::from_secs(2), waiter)
                .await
                .expect("cancel 唤醒丢失（死锁）")
                .expect("等待任务异常退出");
        });
    }

    #[test]
    fn next_job_step_wakes_on_detach_without_waiting_for_worker() {
        tauri::async_runtime::block_on(async {
            let mut join: JoinSet<(String, String, ProcessResult)> = JoinSet::new();
            join.spawn(async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                (
                    "k".to_string(),
                    "https://example.com".to_string(),
                    process::ProcessResult::plain(process::Outcome::Skipped("x".to_string())),
                )
            });
            let detach = Arc::new(AtomicBool::new(false));
            let notify = Arc::new(Notify::new());
            let (flag, signal) = (detach.clone(), notify.clone());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                flag.store(true, Ordering::Release);
                signal.notify_waiters();
            });
            let step = tokio::time::timeout(
                Duration::from_secs(2),
                next_job_step(&mut join, &detach, &notify),
            )
            .await
            .expect("detach 未被及时唤醒（在途 worker 会继续占用旧库）");
            assert!(matches!(step, JobStep::Detached));
            join.abort_all();
            while join.join_next().await.is_some() {}
        });
    }

    /// P2-5：worker 被 panic / 取消时必须把对应 `job_items` 落为 failed。
    #[test]
    fn join_error_carries_task_id_for_item_failure_marking() {
        tauri::async_runtime::block_on(async {
            let mut join: JoinSet<(String, String, ProcessResult)> = JoinSet::new();
            // 故意 panic，模拟 worker 异常退出
            join.spawn(async move {
                panic!("worker boom");
            });
            let detach = Arc::new(AtomicBool::new(false));
            let notify = Arc::new(Notify::new());
            let step = next_job_step(&mut join, &detach, &notify).await;
            match step {
                JobStep::Progress(Some(Err(error))) => {
                    assert!(error.is_panic());
                    // `join_next_with_id` 的 JoinError 自带 task id：
                    // fail_worker 靠它反查书签项 key，否则该项会永远停在 pending
                    let _id: tokio::task::Id = error.id();
                }
                other => match other {
                    JobStep::Detached => panic!("收到 Detached，应为 JoinError"),
                    JobStep::Progress(None) => panic!("收到空 Progress，应为 JoinError"),
                    JobStep::Progress(Some(Ok(_))) => panic!("收到成功结果，应为 JoinError"),
                    JobStep::Progress(Some(Err(_))) => unreachable!(),
                },
            }
            while join.join_next().await.is_some() {}
        });
    }

    #[test]
    fn terminal_statuses_are_recognized() {        assert!(is_terminal("completed"));
        assert!(is_terminal("canceled"));
        assert!(is_terminal("failed"));
        assert!(!is_terminal("running"));
        assert!(!is_terminal("paused"));
        assert!(!is_terminal("pending"));
    }

    #[test]
    fn log_merge_is_time_ordered_and_deduplicated() {
        let db_logs = vec![
            json!({ "ts": 100, "level": "info", "message": "A" }),
            json!({ "ts": 200, "level": "error", "message": "B" }),
        ];
        let memory = vec![
            json!({ "ts": 200, "level": "error", "message": "B" }),
            json!({ "ts": 150, "level": "info", "message": "C" }),
            json!({ "ts": 300, "level": "info", "message": "D" }),
        ];
        let merged = merge_log_entries(db_logs, memory);
        let messages: Vec<&str> = merged
            .iter()
            .filter_map(|entry| entry.get("message").and_then(Value::as_str))
            .collect();
        // 旧日志必须按时间插入，而不是追加到最新记录之后
        assert_eq!(messages, vec!["A", "C", "B", "D"]);
        assert_eq!(merged.len(), 4, "同一 (ts, level, message) 只能出现一次");
    }
}
