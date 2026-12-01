//! 分类映射快照（自动分类前存档 / 手动存档）。
//!
//! 快照只保存 `bookmarkId → categoryId` 的映射，不复制整份书签，
//! 因此 50 个快照也只占几百 KB。

use rusqlite::params;
use serde_json::{json, Value};

use super::kv::now_millis;
use super::Db;
use crate::util::civil_from_days;

/// 快照上限（与旧实现一致）。
const MAX_SNAPSHOTS: usize = 50;

pub fn list(db: &Db) -> Result<Value, String> {
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, kind, count, mapping, created_at
               FROM snapshots ORDER BY created_at DESC",
        )
        .map_err(|e| format!("读取快照失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let mapping: String = row.get(4)?;
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "count": row.get::<_, i64>(3)?,
                "mapping": serde_json::from_str::<Value>(&mapping).unwrap_or_else(|_| json!({})),
                "createdAt": row.get::<_, i64>(5)?
            }))
        })
        .map_err(|e| format!("读取快照失败: {e}"))?;
    Ok(Value::Array(rows.flatten().collect()))
}

/// 创建快照：入参 `bookmarks` 为完整书签数组。
pub fn create(db: &Db, bookmarks: &[Value], name: &str, kind: &str) -> Result<Value, String> {
    if bookmarks.is_empty() {
        return Err("没有书签数据可保存".to_string());
    }
    let mut mapping = serde_json::Map::new();
    let mut count = 0usize;
    for item in bookmarks {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let category = item
            .get("categoryId")
            .and_then(|v| v.as_str())
            .unwrap_or("cat-other");
        mapping.insert(id.to_string(), json!(category));
        count += 1;
    }
    if count == 0 {
        return Err("没有有效的书签数据可保存到快照".to_string());
    }
    let now = now_millis();
    let id = format!("snap-{now}-{}", short_rand());
    let display_name = if name.trim().is_empty() {
        if kind == "auto" {
            format!("自动分类前 {}", format_time(now))
        } else {
            format!("手动存档 {}", format_time(now))
        }
    } else {
        name.to_string()
    };
    let mapping_text =
        serde_json::to_string(&Value::Object(mapping)).map_err(|e| format!("序列化快照失败: {e}"))?;

    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO snapshots(id, name, kind, count, mapping, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, display_name, kind, count as i64, mapping_text, now],
        )
        .map_err(|e| format!("写入快照失败: {e}"))?;
        // 只保留最近 N 个
        tx.execute(
            "DELETE FROM snapshots WHERE id NOT IN (
                SELECT id FROM snapshots ORDER BY created_at DESC LIMIT ?1
             )",
            params![MAX_SNAPSHOTS as i64],
        )
        .map_err(|e| format!("清理旧快照失败: {e}"))?;
        Ok(())
    })?;

    Ok(json!({
        "id": id,
        "name": display_name,
        "kind": kind,
        "count": count,
        "createdAt": now
    }))
}

/// 恢复快照：只改 `categoryId`，返回受影响条数。
pub fn restore(db: &Db, snapshot_id: &str) -> Result<Value, String> {
    let mapping_text: Option<String> = {
        let conn = db.read()?;
        conn.query_row(
            "SELECT mapping FROM snapshots WHERE id = ?1",
            params![snapshot_id],
            |row| row.get(0),
        )
        .ok()
    };
    let Some(text) = mapping_text else {
        return Ok(json!({ "restored": 0 }));
    };
    let mapping: serde_json::Map<String, Value> =
        serde_json::from_str(&text).unwrap_or_default();
    if mapping.is_empty() {
        return Ok(json!({ "restored": 0 }));
    }
    let now = now_millis();
    let restored = db.with_tx(|tx| {
        // 子查询保证分类已不存在时自动降级为 NULL，避免外键失败整批回滚
        let mut stmt = tx
            .prepare(
                "UPDATE bookmarks
                    SET category_id = (SELECT id FROM categories WHERE id = ?1),
                        updated_at = ?2
                  WHERE id = ?3",
            )
            .map_err(|e| format!("准备恢复语句失败: {e}"))?;
        let mut changed = 0usize;
        for (bookmark_id, category) in &mapping {
            let category = category.as_str().filter(|s| !s.is_empty());
            changed += stmt
                .execute(params![category, now, bookmark_id])
                .map_err(|e| format!("恢复快照失败: {e}"))?;
        }
        Ok(changed)
    })?;
    Ok(json!({ "restored": restored }))
}

pub fn delete(db: &Db, id: &str) -> Result<bool, String> {
    let changed = db.with_tx(|tx| {
        tx.execute("DELETE FROM snapshots WHERE id = ?1", params![id])
            .map_err(|e| format!("删除快照失败: {e}"))
    })?;
    Ok(changed > 0)
}

fn short_rand() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{:x}", nanos % 0xFFFF)
}

fn format_time(millis: i64) -> String {
    // 轻量格式化：只用于快照默认名，避免为一行字符串引入 chrono。
    let secs = millis / 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        month,
        day,
        rem / 3600,
        (rem % 3600) / 60
    )
}

