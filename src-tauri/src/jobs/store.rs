//! 作业持久化：任务头 + 逐条断点。
//!
//! 设计要点：
//! - 每个 item 完成即落库，任务被暂停/取消/进程退出后都能从 `pending` 继续；
//! - 计数与状态同表保存，重启后无需重算；
//! - 只持久化结构化数据，日志留在内存环形缓冲，避免数据库膨胀。

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::db::kv::now_millis;
use crate::db::Db;

#[derive(Clone, Debug)]
pub struct JobItem {
    pub item_key: String,
    pub bookmark_id: Option<String>,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct JobRow {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub total: i64,
    pub done: i64,
    pub failed: i64,
    pub skipped: i64,
    pub concurrency: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub error: Option<String>,
}

pub fn create(db: &Db, id: &str, kind: &str, concurrency: i64, items: &[JobItem]) -> Result<(), String> {
    let now = now_millis();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO jobs(id, kind, status, total, concurrency, created_at, updated_at)
             VALUES(?1, ?2, 'pending', ?3, ?4, ?5, ?5)",
            params![id, kind, items.len() as i64, concurrency, now],
        )
        .map_err(|e| format!("创建任务失败: {e}"))?;
        let mut stmt = tx
            .prepare(
                "INSERT OR IGNORE INTO job_items(job_id, item_key, bookmark_id, url, status, updated_at)
                 VALUES(?1, ?2, ?3, ?4, 'pending', ?5)",
            )
            .map_err(|e| format!("准备任务条目语句失败: {e}"))?;
        for item in items {
            stmt.execute(params![id, item.item_key, item.bookmark_id, item.url, now])
                .map_err(|e| format!("写入任务条目失败: {e}"))?;
        }
        Ok(())
    })
}

pub fn get(db: &Db, id: &str) -> Result<Option<JobRow>, String> {
    let conn = db.read()?;
    let row = conn
        .query_row(
            "SELECT id, kind, status, total, done, failed, skipped, concurrency,
                    created_at, updated_at, error
               FROM jobs WHERE id = ?1",
            params![id],
            |row| {
                Ok(JobRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    status: row.get(2)?,
                    total: row.get(3)?,
                    done: row.get(4)?,
                    failed: row.get(5)?,
                    skipped: row.get(6)?,
                    concurrency: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    error: row.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("读取任务失败: {e}"))?;
    Ok(row)
}

pub fn pending_items(db: &Db, id: &str) -> Result<Vec<JobItem>, String> {
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT item_key, bookmark_id, url FROM job_items
              WHERE job_id = ?1 AND status = 'pending' ORDER BY rowid",
        )
        .map_err(|e| format!("读取待处理条目失败: {e}"))?;
    let rows = stmt
        .query_map(params![id], |row| {
            Ok(JobItem {
                item_key: row.get(0)?,
                bookmark_id: row.get(1)?,
                url: row.get(2)?,
            })
        })
        .map_err(|e| format!("读取待处理条目失败: {e}"))?;
    Ok(rows.flatten().collect())
}

pub fn set_item(
    db: &Db,
    job_id: &str,
    item_key: &str,
    status: &str,
    result: Option<&Value>,
) -> Result<(), String> {
    let result_text = result.map(|v| v.to_string());
    let conn = db.write()?;
    conn.execute(
        "UPDATE job_items
            SET status = ?1, result = ?2, attempts = attempts + 1, updated_at = ?3
          WHERE job_id = ?4 AND item_key = ?5",
        params![status, result_text, now_millis(), job_id, item_key],
    )
    .map_err(|e| format!("更新任务条目失败: {e}"))?;
    Ok(())
}

pub fn save_counts(
    db: &Db,
    id: &str,
    status: &str,
    done: i64,
    failed: i64,
    skipped: i64,
) -> Result<(), String> {
    let conn = db.write()?;
    conn.execute(
        "UPDATE jobs SET status = ?1, done = ?2, failed = ?3, skipped = ?4, updated_at = ?5
          WHERE id = ?6",
        params![status, done, failed, skipped, now_millis(), id],
    )
    .map_err(|e| format!("更新任务进度失败: {e}"))?;
    Ok(())
}

pub fn set_status(db: &Db, id: &str, status: &str) -> Result<(), String> {
    let conn = db.write()?;
    conn.execute(
        "UPDATE jobs SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now_millis(), id],
    )
    .map_err(|e| format!("更新任务状态失败: {e}"))?;
    Ok(())
}

/// 使用调用方给定的时间戳落库，保证内存日志 / 事件 / SQLite 三处时间完全一致；
/// 追加后裁剪到最近 100 条（持久化，重启后仍可查看）。
pub fn append_log_at(
    db: &Db,
    job_id: &str,
    ts: i64,
    level: &str,
    message: &str,
) -> Result<(), String> {
    db.with_tx(|tx| {
        let seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM job_logs WHERE job_id = ?1",
                params![job_id],
                |row| row.get(0),
            )
            .unwrap_or(1);
        tx.execute(
            "INSERT INTO job_logs(job_id, seq, ts, level, message) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![job_id, seq, ts, level, truncate(message, 600)],
        )
        .map_err(|e| format!("写入任务日志失败: {e}"))?;
        // 只保留最近 100 条，避免数据库无限膨胀
        tx.execute(
            "DELETE FROM job_logs
              WHERE job_id = ?1 AND seq <= ?2",
            params![job_id, seq - 100],
        )
        .map_err(|e| format!("裁剪任务日志失败: {e}"))?;
        Ok(())
    })
}

/// 读取任务历史日志（内存不可用 / 重启恢复时使用）。
pub fn logs(db: &Db, job_id: &str) -> Result<Vec<Value>, String> {
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT seq, ts, level, message FROM job_logs
              WHERE job_id = ?1 ORDER BY seq ASC",
        )
        .map_err(|e| format!("读取任务日志失败: {e}"))?;
    let rows = stmt
        .query_map(params![job_id], |row| {
            Ok(json!({
                "jobId": job_id,
                "seq": row.get::<_, i64>(0)?,
                "ts": row.get::<_, i64>(1)?,
                "level": row.get::<_, String>(2)?,
                "message": row.get::<_, String>(3)?
            }))
        })
        .map_err(|e| format!("读取任务日志失败: {e}"))?;
    Ok(rows.flatten().collect())
}

fn truncate(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

pub fn cancel_pending(db: &Db, id: &str) -> Result<(), String> {
    let conn = db.write()?;
    conn.execute(
        "UPDATE job_items SET status = 'canceled', updated_at = ?1
          WHERE job_id = ?2 AND status IN ('pending', 'running')",
        params![now_millis(), id],
    )
    .map_err(|e| format!("取消失败: {e}"))?;
    Ok(())
}

/// 启动/列表时把「上次进程遗留的 running」收敛为 paused，避免出现幽灵运行态。
pub fn pause_running(db: &Db) -> Result<(), String> {
    let conn = db.write()?;
    conn.execute(
        "UPDATE jobs SET status = 'paused', updated_at = ?1 WHERE status = 'running'",
        params![now_millis()],
    )
    .map_err(|e| format!("收敛任务状态失败: {e}"))?;
    Ok(())
}

/// 只收敛不在 `active` 中的 running；当前进程真正在跑的任务绝不能被改写。
pub fn pause_running_except(db: &Db, active: &[String]) -> Result<(), String> {
    if active.is_empty() {
        return pause_running(db);
    }
    let placeholders = vec!["?"; active.len()].join(",");
    let mut values: Vec<rusqlite::types::Value> =
        Vec::with_capacity(active.len() + 1);
    values.push(rusqlite::types::Value::Integer(now_millis()));
    values.extend(
        active
            .iter()
            .map(|id| rusqlite::types::Value::Text(id.clone())),
    );
    let conn = db.write()?;
    conn.execute(
        &format!(
            "UPDATE jobs SET status = 'paused', updated_at = ?1
              WHERE status = 'running' AND id NOT IN ({placeholders})"
        ),
        rusqlite::params_from_iter(values.iter()),
    )
    .map_err(|e| format!("收敛任务状态失败: {e}"))?;
    Ok(())
}

pub fn list(db: &Db, limit: i64) -> Result<Vec<Value>, String> {
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, status, total, done, failed, skipped, concurrency,
                    created_at, updated_at, error
               FROM jobs ORDER BY created_at DESC LIMIT ?1",
        )
        .map_err(|e| format!("读取任务列表失败: {e}"))?;
    let rows = stmt
        .query_map(params![limit], |row| {
            let total: i64 = row.get(3)?;
            let done: i64 = row.get(4)?;
            let failed: i64 = row.get(5)?;
            let skipped: i64 = row.get(6)?;
            let percent = if total > 0 {
                ((done + failed + skipped) as f64 / total as f64 * 100.0).round()
            } else {
                0.0
            };
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "kind": row.get::<_, String>(1)?,
                "status": row.get::<_, String>(2)?,
                "total": total,
                "done": done,
                "failed": failed,
                "skipped": skipped,
                "concurrency": row.get::<_, i64>(7)?,
                "percent": percent,
                "currentUrl": "",
                "createdAt": row.get::<_, i64>(8)?,
                "updatedAt": row.get::<_, i64>(9)?,
                "error": row.get::<_, Option<String>>(10)?
            }))
        })
        .map_err(|e| format!("读取任务列表失败: {e}"))?;
    Ok(rows.flatten().collect())
}

pub fn clear_finished(db: &Db) -> Result<usize, String> {
    let conn = db.write()?;
    conn.execute(
        "DELETE FROM jobs WHERE status IN ('completed', 'canceled', 'failed')",
        [],
    )
    .map_err(|e| format!("清理任务失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_db(tag: &str) -> (Db, std::path::PathBuf) {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bm-jobs-{tag}-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        (db, dir)
    }

    fn items(n: usize) -> Vec<JobItem> {
        (0..n)
            .map(|i| JobItem {
                item_key: format!("bm-{i}"),
                bookmark_id: Some(format!("bm-{i}")),
                url: format!("https://e{i}.example.com"),
            })
            .collect()
    }

    #[test]
    fn job_create_and_checkpoint_roundtrip() {
        let (db, dir) = temp_db("roundtrip");
        create(&db, "job-1", "favicon", 6, &items(5)).unwrap();
        let row = get(&db, "job-1").unwrap().unwrap();
        assert_eq!(row.total, 5);
        assert_eq!(row.status, "pending");
        assert_eq!(pending_items(&db, "job-1").unwrap().len(), 5);

        set_item(&db, "job-1", "bm-0", "done", Some(&json!({"favicon": "a.png"}))).unwrap();
        set_item(&db, "job-1", "bm-1", "failed", None).unwrap();
        save_counts(&db, "job-1", "running", 1, 1, 0).unwrap();

        let pending = pending_items(&db, "job-1").unwrap();
        assert_eq!(pending.len(), 3, "已完成的条目不应重复调度");
        let row = get(&db, "job-1").unwrap().unwrap();
        assert_eq!((row.done, row.failed), (1, 1));

        // 断言逐条断点真的落库
        let conn = db.read().unwrap();
        let result: String = conn
            .query_row(
                "SELECT result FROM job_items WHERE job_id='job-1' AND item_key='bm-0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(result.contains("a.png"));
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pause_running_and_cancel_pending() {
        let (db, dir) = temp_db("states");
        create(&db, "job-2", "validate", 3, &items(3)).unwrap();
        set_status(&db, "job-2", "running").unwrap();
        pause_running(&db).unwrap();
        assert_eq!(get(&db, "job-2").unwrap().unwrap().status, "paused");

        cancel_pending(&db, "job-2").unwrap();
        assert_eq!(pending_items(&db, "job-2").unwrap().len(), 0);
        set_status(&db, "job-2", "canceled").unwrap();
        assert_eq!(clear_finished(&db).unwrap(), 1);
        assert!(get(&db, "job-2").unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pause_running_except_keeps_active_jobs() {
        let (db, dir) = temp_db("active");
        create(&db, "job-active", "favicon", 3, &items(2)).unwrap();
        create(&db, "job-stale", "preview", 3, &items(2)).unwrap();
        set_status(&db, "job-active", "running").unwrap();
        set_status(&db, "job-stale", "running").unwrap();

        pause_running_except(&db, &["job-active".to_string()]).unwrap();
        assert_eq!(get(&db, "job-active").unwrap().unwrap().status, "running");
        assert_eq!(get(&db, "job-stale").unwrap().unwrap().status, "paused");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn job_logs_persist_and_keep_latest_hundred() {
        let (db, dir) = temp_db("logs");
        create(&db, "job-logs", "inspect", 4, &items(1)).unwrap();
        for index in 0..105 {
            append_log_at(
                &db,
                "job-logs",
                index as i64,
                "info",
                &format!("第 {index} 条巡检日志"),
            )
            .unwrap();
        }
        let logs = logs(&db, "job-logs").unwrap();
        assert_eq!(logs.len(), 100, "只保留最近 100 条，避免数据库膨胀");
        assert!(logs
            .last()
            .and_then(|entry| entry.get("message"))
            .and_then(|value| value.as_str())
            .unwrap()
            .contains("104"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
