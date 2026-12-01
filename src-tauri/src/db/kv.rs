//! 通用 KV 存储：设置、凭证、Cookie、分类环境、界面状态等文档型数据。
//!
//! 这些数据共同的特征是「整体读写、结构不定、体量小」，用 KV 表比强类型表
//! 更合适；真正需要检索的书签/分类/标签走独立关系表。

use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use super::defaults;
use super::Db;

/// 设置文档的 KV key。
pub const SETTINGS_KEY: &str = "settings";

pub fn get(db: &Db, key: &str) -> Result<Option<Value>, String> {
    let conn = db.read()?;
    let raw: Option<String> = conn
        .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |row| row.get(0))
        .optional()
        .map_err(|e| format!("读取 {key} 失败: {e}"))?;
    Ok(raw.and_then(|text| serde_json::from_str(&text).ok()))
}

pub fn set(db: &Db, key: &str, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|e| format!("序列化 {key} 失败: {e}"))?;
    let now = now_millis();
    let conn = db.write()?;
    conn.execute(
        "INSERT INTO kv(key, value, updated_at) VALUES(?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, text, now],
    )
    .map_err(|e| format!("写入 {key} 失败: {e}"))?;
    if key == SETTINGS_KEY {
        db.invalidate_settings();
    }
    Ok(())
}

/// 事务内写 KV（供保险箱等跨表复合写复用，与业务数据同生共死）。
pub fn set_tx(tx: &rusqlite::Transaction<'_>, key: &str, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|e| format!("序列化 {key} 失败: {e}"))?;
    tx.execute(
        "INSERT INTO kv(key, value, updated_at) VALUES(?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, text, now_millis()],
    )
    .map_err(|e| format!("写入 {key} 失败: {e}"))?;
    Ok(())
}

/// 读设置（默认值已补齐，带内存缓存）。
pub fn settings(db: &Db) -> Result<Value, String> {
    let generation = db.cache_generation();
    if let Ok(cache) = db.cache_read() {
        if let Some(value) = &cache.settings {
            return Ok(value.clone());
        }
    }
    let raw = get(db, SETTINGS_KEY)?.unwrap_or_else(|| Value::Object(Default::default()));
    let merged = defaults::merge_settings(raw);
    db.store_settings_if_fresh(merged.clone(), generation);
    Ok(merged)
}

/// 整体覆盖设置（原样落盘，读取时再补默认值 —— 与旧实现一致）。
pub fn save_settings(db: &Db, value: &Value) -> Result<(), String> {
    if !value.is_object() {
        return Err("设置数据格式无效".to_string());
    }
    set(db, SETTINGS_KEY, value)
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
