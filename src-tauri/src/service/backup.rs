//! 备份：导出完整数据快照到 `backups/`，保留最近 30 份。
//!
//! 自动备份使用独立线程 + 可中断的轮询休眠，不使用 tokio 定时器，
//! 以免应用退出时残留任务。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, Db};
use crate::state::{AppState, BackupJob};
use crate::util::civil_from_days;

use super::{arg, as_error};

const PREFIX: &str = "bookmark-backup-";
const MAX_KEEP: usize = 30;

/// 按全局 `settings.backup` 决定是否（重新）启动自动备份。
/// 由装配层注册给 `AppState::set_backup_hook`，避免 state 直接依赖本模块。
pub fn restart_if_enabled(state: &AppState) {
    let Ok(root_db) = state.root_db() else {
        return;
    };
    let Ok(settings) = kv::settings(&root_db) else {
        return;
    };
    let Some(backup) = settings.get("backup") else {
        return;
    };
    if backup.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return;
    }
    let minutes = backup
        .get("intervalMinutes")
        .and_then(|v| v.as_i64())
        .unwrap_or(60);
    if let Err(err) = start(state, minutes) {
        eprintln!("[backup] 环境切换后重启备份失败: {err}");
    }
}

fn backup_dir(state: &AppState, custom: Option<&str>) -> PathBuf {
    // 自定义目录必须来自授权集合；使用规范化后的路径，杜绝大小写/符号链接差异
    let dir = custom
        .filter(|dir| !dir.trim().is_empty())
        .and_then(|dir| state.authorized_path(std::path::Path::new(dir)))
        .unwrap_or_else(|| state.data_dir().join("backups"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn timestamp() -> String {
    let millis = kv::now_millis();
    let secs = millis / 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}-{:02}-{:02}-{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn prune(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(PREFIX) || !name.ends_with(".json") {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.1));
    for (path, _) in files.into_iter().skip(MAX_KEEP) {
        let _ = std::fs::remove_file(path);
    }
}

/// 备份中剔除任何可复用的凭据/锁定口令。
fn sanitized_settings(db: &Db) -> Value {
    let mut settings = kv::settings(db).unwrap_or_else(|_| json!({}));
    if let Some(map) = settings.as_object_mut() {
        map.remove("lockPassword");
        map.remove("webdav");
        map.remove("dataDir");
        if let Some(proxy) = map.get_mut("proxy").and_then(|v| v.as_object_mut()) {
            proxy.insert("password".into(), json!(""));
            proxy.remove("passwordSealed");
        }
        // 云查 Key 同样是可复用凭据：密文一旦随备份导出即可被还原
        if let Some(security) = map.get_mut("security").and_then(|v| v.as_object_mut()) {
            security.remove("safeBrowsingKey");
            security.remove("virusTotalKey");
            security.remove("safeBrowsingKeySealed");
            security.remove("virusTotalKeySealed");
        }
    }
    settings
}

fn create(
    db: &Db,
    root_db: &Db,
    dir: &std::path::Path,
    env_id: &str,
    env_name: &str,
) -> Result<Value, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建备份目录失败: {e}"))?;
    let slug = if env_id.is_empty() { "default" } else { env_id };
    let filename = format!("{PREFIX}{slug}-{}.json", timestamp());
    let path = dir.join(&filename);
    let payload = json!({
        "version": 2,
        "exportedAt": kv::now_millis(),
        "envId": env_id,
        "envName": env_name,
        "bookmarks": bookmarks::list_all(db)?,
        "categories": categories::list(db)?,
        "settings": sanitized_settings(root_db)
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|e| format!("序列化备份失败: {e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("写入备份失败: {e}"))?;
    prune(dir);
    Ok(json!({ "path": path.to_string_lossy(), "filename": filename }))
}

fn list(state: &AppState, custom: Option<&str>) -> Value {
    let dir = backup_dir(state, custom);
    let mut files: Vec<Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(PREFIX) || !name.ends_with(".json") {
                continue;
            }
            let meta = entry.metadata().ok();
            files.push(json!({
                "filename": name,
                "path": entry.path().to_string_lossy(),
                "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
                "createdAt": meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            }));
        }
    }
    files.sort_by(|a, b| {
        b.get("createdAt")
            .and_then(|v| v.as_i64())
            .cmp(&a.get("createdAt").and_then(|v| v.as_i64()))
    });
    Value::Array(files)
}

fn active_env_name(state: &AppState, env_id: &str) -> String {
    crate::environments::read_registry(&state.root_dir())
        .and_then(|registry| registry.find(env_id).map(|meta| meta.name.clone()))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| env_id.to_string())
}

pub fn start(state: &AppState, minutes: i64) -> Result<(), String> {
    let root_db = state.root_db()?;
    let db = state.db()?;
    let env_id = state.active_env_id();
    let env_name = active_env_name(state, &env_id);
    // 读取用户配置的备份目录，但只接受已授权（含启动预登记）的路径
    let configured = kv::settings(&root_db)
        .ok()
        .and_then(|s| {
            s.get("backup")
                .and_then(|b| b.get("dir"))
                .and_then(|v| v.as_str())
                .map(|d| d.trim().to_string())
        })
        .filter(|d| !d.is_empty() && state.is_authorized(std::path::Path::new(d)));
    let dir = backup_dir(state, configured.as_deref());
    // 幂等：间隔与目标目录都没变才跳过；任一项变化都必须重启线程
    if let Ok(guard) = state.backup.lock() {
        if let Some(job) = guard.as_ref() {
            if job.interval_minutes == minutes && job.dir == dir {
                return Ok(());
            }
        }
    }
    state.stop_backup();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let job_dir = dir.clone();
    let interval = Duration::from_secs((minutes.max(1) as u64) * 60);
    let handle = std::thread::spawn(move || {
        // 启动即备份一次，随后按间隔执行
        let _ = create(&db, &root_db, &dir, &env_id, &env_name);
        let mut last = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if flag.load(Ordering::Relaxed) {
                break;
            }
            if last.elapsed() >= interval {
                last = Instant::now();
                let _ = create(&db, &root_db, &dir, &env_id, &env_name);
            }
        }
    });
    if let Ok(mut guard) = state.backup.lock() {
        *guard = Some(BackupJob {
            stop,
            handle,
            interval_minutes: minutes,
            dir: job_dir,
        });
    }
    Ok(())
}

pub fn dispatch(state: &AppState, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let result = match channel {
        "backup:create" => {
            let custom = arg(args, 0).as_str().map(|s| s.to_string());
            if let Some(dir) = custom.as_deref().filter(|d| !d.trim().is_empty()) {
                if !state.is_authorized(std::path::Path::new(dir)) {
                    return Some(Ok(as_error("备份目录未授权，请使用设置中的目录选择器")));
                }
            }
            match (state.db(), state.root_db()) {
                (Ok(db), Ok(root_db)) => {
                    let dir = backup_dir(state, custom.as_deref());
                    let env_id = state.active_env_id();
                    let env_name = active_env_name(state, &env_id);
                    create(&db, &root_db, &dir, &env_id, &env_name)
                }
                (Err(err), _) | (_, Err(err)) => Err(err),
            }
        }
        "backup:list" => {
            let custom = arg(args, 0).as_str().map(|s| s.to_string());
            if let Some(dir) = custom.as_deref().filter(|d| !d.trim().is_empty()) {
                if !state.is_authorized(std::path::Path::new(dir)) {
                    return Some(Ok(as_error("备份目录未授权，请使用设置中的目录选择器")));
                }
            }
            Ok(list(state, custom.as_deref()))
        }
        "backup:start" => {
            let minutes = arg(args, 0).as_i64().unwrap_or(60);
            match start(state, minutes) {
                Ok(()) => Ok(json!({ "ok": true, "intervalMinutes": minutes })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "backup:stop" => {
            state.stop_backup();
            Ok(json!({ "ok": true }))
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::sanitized_settings;
    use crate::db::{kv, Db};
    use serde_json::json;

    #[test]
    fn sanitized_settings_strip_all_reusable_credentials() {
        // 回归 S-FIX 3.4：备份绝不能导出云查密钥的密文或明文
        let dir = std::env::temp_dir().join(format!(
            "bm-backup-sanitize-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        kv::save_settings(
            &db,
            &json!({
                "lockPassword": "hashed",
                "dataDir": "D:/other",
                "proxy": { "enabled": true, "password": "plain", "passwordSealed": "sealed" },
                "security": {
                    "enabled": true,
                    "safeBrowsingKey": "sb-plain",
                    "virusTotalKey": "vt-plain",
                    "safeBrowsingKeySealed": "sb-sealed",
                    "virusTotalKeySealed": "vt-sealed",
                    "trustedDomains": ["example.com"]
                }
            }),
        )
        .unwrap();

        let out = sanitized_settings(&db);
        assert!(out.get("lockPassword").is_none());
        assert!(out.get("dataDir").is_none());
        assert_eq!(out["proxy"]["password"], json!(""));
        assert!(out["proxy"].get("passwordSealed").is_none());
        let security = &out["security"];
        assert!(security.get("safeBrowsingKey").is_none());
        assert!(security.get("virusTotalKey").is_none());
        assert!(security.get("safeBrowsingKeySealed").is_none());
        assert!(security.get("virusTotalKeySealed").is_none());
        // 非凭据字段必须保留，否则备份恢复后设置丢失
        assert_eq!(security["enabled"], json!(true));
        assert_eq!(security["trustedDomains"], json!(["example.com"]));
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("sb-sealed"));
        assert!(!text.contains("vt-sealed"));

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
