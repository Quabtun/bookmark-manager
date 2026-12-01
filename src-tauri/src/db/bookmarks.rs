//! 书签访问层：分页、幂等 upsert、批量移动、全文检索。
//!
//! 不变式：
//! - 任一写操作都在**单个事务**内同时更新 `bookmarks` / `bookmark_tags` / `bookmark_fts`，
//!   三者不会出现中间态；
//! - 前端传入的未知字段保存在 `extra`，读回时原样展开 —— 不做任何静默丢键；
//! - `upsert` 以 `id` 为主键，重复调用结果一致（幂等）。

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction};
use serde_json::{json, Map, Value};

use super::kv::now_millis;
use super::tags;
use super::Db;
use crate::pinyin;
use crate::util::js_truthy;

const COLS: &str = "id,url,title,description,icon,category_id,manual_category_id,manual_set,\
auto_category_suggested,notes,preview_hash,status,status_checked_at,geo,whois,open_count,\
last_opened_at,screenshot,recycled,recycled_at,read_status,archived,pinned,sort_order,\
created_at,added_at,updated_at,extra";

/// 已知字段（其余一律进 `extra`）。
const KNOWN_KEYS: [&str; 29] = [
    "id",
    "url",
    "title",
    "description",
    "favicon",
    "icon",
    "categoryId",
    "manualCategoryId",
    "manualSet",
    "autoCategorySuggested",
    "tags",
    "notes",
    "previewHash",
    "status",
    "statusCheckedAt",
    "geo",
    "whois",
    "openCount",
    "lastOpenedAt",
    "screenshot",
    "recycled",
    "recycledAt",
    "readStatus",
    "archived",
    "pinned",
    "order",
    "createdAt",
    "addedAt",
    "updatedAt",
];

/// `bm:update` / `bm:updateBatch` 的字段白名单。
/// statusCode / responseTime / 官方跳转与服务器信息统一落进 `extra` 保留。
const UPDATE_ALLOWED_FIELDS: [&str; 46] = [
    "url",
    "title",
    "description",
    "categoryId",
    "manualCategoryId",
    "manualSet",
    "autoCategorySuggested",
    "tags",
    "notes",
    "favicon",
    "previewHash",
    "previewMeta",
    "status",
    "statusCheckedAt",
    // 体检指标：不在 KNOWN_KEYS 中，会透明落进 extra
    "statusCode",
    "responseTime",
    "statusMessage",
    "finalUrl",
    "redirected",
    "domainChanged",
    "remoteTitle",
    "titleChanged",
    "serverHeader",
    "remoteIp",
    "lastEnrichedAt",
    // 富媒体元数据（GitHub star / 视频时长 / PDF 类型）
    "repoMeta",
    "videoDuration",
    "richKind",
    "geo",
    "whois",
    // 站点名片：类型 / 主题色 / 摘要 / 能力与关键词（透明落进 extra）
    "siteInfo",
    // 安全检测报告：等级 / 分数 / 信号 / 情报命中（透明落进 extra）
    "security",
    // 链接诊断：结论 / 建议新址 / 历史轨迹与多次检测计数（透明落进 extra）
    "diagnosis",
    "suggestedUrl",
    "checkAttempts",
    "consecutiveFailures",
    "pinned",
    "archived",
    "recycled",
    "recycledAt",
    "readStatus",
    "openCount",
    "lastOpenedAt",
    "addedAt",
    "order",
    "_isManual",
];

// ---------------------------------------------------------------------------
// 取值辅助
// ---------------------------------------------------------------------------

fn as_text(value: Option<&Value>) -> Option<String> {
    value.and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn as_i64(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::Bool(b)) => Some(if *b { 1 } else { 0 }),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

fn json_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Null) | None => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(other) => serde_json::to_string(other).ok(),
    }
}

fn parse_json_column(value: Option<String>) -> Value {
    match value {
        Some(text) if !text.trim().is_empty() => {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

fn is_valid_http_url(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https"),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// 行 → JSON
// ---------------------------------------------------------------------------

fn row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let extra: String = row.get(27)?;
    let mut out = match serde_json::from_str::<Value>(&extra) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    out.insert("id".into(), json!(row.get::<_, String>(0)?));
    out.insert("url".into(), json!(row.get::<_, String>(1)?));
    out.insert("title".into(), json!(row.get::<_, String>(2)?));
    out.insert("description".into(), json!(row.get::<_, String>(3)?));
    out.insert("favicon".into(), json!(row.get::<_, Option<String>>(4)?));
    out.insert("categoryId".into(), json!(row.get::<_, Option<String>>(5)?));
    out.insert(
        "manualCategoryId".into(),
        json!(row.get::<_, Option<String>>(6)?),
    );
    out.insert("manualSet".into(), json!(row.get::<_, i64>(7)? != 0));
    out.insert(
        "autoCategorySuggested".into(),
        json!(row.get::<_, Option<String>>(8)?),
    );
    out.insert("notes".into(), json!(row.get::<_, String>(9)?));
    out.insert("previewHash".into(), json!(row.get::<_, Option<String>>(10)?));
    out.insert("status".into(), json!(row.get::<_, String>(11)?));
    out.insert(
        "statusCheckedAt".into(),
        json!(row.get::<_, Option<i64>>(12)?),
    );
    out.insert("geo".into(), parse_json_column(row.get::<_, Option<String>>(13)?));
    out.insert("whois".into(), parse_json_column(row.get::<_, Option<String>>(14)?));
    out.insert("openCount".into(), json!(row.get::<_, i64>(15)?));
    out.insert("lastOpenedAt".into(), json!(row.get::<_, Option<i64>>(16)?));
    out.insert("screenshot".into(), json!(row.get::<_, Option<String>>(17)?));
    out.insert("recycled".into(), json!(row.get::<_, i64>(18)? != 0));
    out.insert("recycledAt".into(), json!(row.get::<_, Option<String>>(19)?));
    out.insert("readStatus".into(), json!(row.get::<_, Option<String>>(20)?));
    out.insert("archived".into(), json!(row.get::<_, i64>(21)? != 0));
    out.insert("pinned".into(), json!(row.get::<_, i64>(22)? != 0));
    out.insert("order".into(), json!(row.get::<_, i64>(23)?));
    out.insert("createdAt".into(), json!(row.get::<_, i64>(24)?));
    out.insert("addedAt".into(), json!(row.get::<_, i64>(25)?));
    out.insert("updatedAt".into(), json!(row.get::<_, i64>(26)?));
    out.insert("tags".into(), json!([]));
    Ok(Value::Object(out))
}

/// 读取一批书签并补上标签。
fn hydrate(conn: &Connection, mut items: Vec<Value>) -> Result<Vec<Value>, String> {
    let ids: Vec<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    let mut tag_map = tags::for_bookmarks(conn, &ids)?;
    for item in items.iter_mut() {
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let (Some(id), Some(map)) = (id, item.as_object_mut()) {
            if let Some(list) = tag_map.remove(&id) {
                map.insert("tags".into(), json!(list));
            }
        }
    }
    Ok(items)
}

fn read_one(conn: &Connection, id: &str) -> Result<Option<Value>, String> {
    let sql = format!("SELECT {COLS} FROM bookmarks WHERE id = ?1");
    let row = conn
        .query_row(&sql, params![id], row_to_json)
        .optional()
        .map_err(|e| format!("读取书签失败: {e}"))?;
    match row {
        Some(item) => Ok(hydrate(conn, vec![item])?.into_iter().next()),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// 写入
// ---------------------------------------------------------------------------

/// 按 id 读取单条（含标签），供后台富化复用。
pub fn get_by_id(conn: &Connection, id: &str) -> Result<Option<Value>, String> {
    read_one(conn, id)
}

/// 同步 FTS 行（同一事务内）。
fn sync_fts(
    tx: &Transaction<'_>,
    id: &str,
    title: &str,
    url: &str,
    description: &str,
    notes: &str,
    tags: &[String],
) -> Result<(), String> {
    tx.execute("DELETE FROM bookmark_fts WHERE bookmark_id = ?1", params![id])
        .map_err(|e| format!("清理全文索引失败: {e}"))?;
    let tag_text = tags.join(" ");
    let py = pinyin::initials(&format!("{title} {url} {tag_text}"));
    tx.execute(
        "INSERT INTO bookmark_fts(bookmark_id, title, url, description, notes, tags, pinyin)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, title, url, description, notes, tag_text, py],
    )
    .map_err(|e| format!("更新全文索引失败: {e}"))?;
    Ok(())
}

/// 幂等 upsert（单事务）。
pub fn upsert_tx(tx: &Transaction<'_>, item: &Value) -> Result<String, String> {
    let map = item.as_object().ok_or_else(|| "书签必须是对象".to_string())?;
    let id = as_text(map.get("id")).unwrap_or_default();
    if id.trim().is_empty() {
        return Err("书签缺少 id".to_string());
    }
    let url = as_text(map.get("url")).unwrap_or_default();
    if !is_valid_http_url(&url) {
        return Err("无效的 URL，仅允许 http/https 协议".to_string());
    }
    let title = as_text(map.get("title")).unwrap_or_else(|| url.clone());
    let description = as_text(map.get("description")).unwrap_or_default();
    let notes = as_text(map.get("notes")).unwrap_or_default();
    let now = now_millis();
    let created = as_i64(map.get("createdAt")).unwrap_or(now);
    let added = as_i64(map.get("addedAt")).unwrap_or(created);
    let updated = as_i64(map.get("updatedAt")).unwrap_or(now);
    let tag_list: Vec<String> = match map.get("tags") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        _ => Vec::new(),
    };
    let icon = as_text(map.get("favicon")).or_else(|| as_text(map.get("icon")));

    // 未知字段整体保留
    let mut extra = Map::new();
    for (key, value) in map {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            extra.insert(key.clone(), value.clone());
        }
    }
    let extra_text = serde_json::to_string(&Value::Object(extra)).unwrap_or_else(|_| "{}".into());

    tx.execute(
        "INSERT INTO bookmarks
            (id, url, title, description, icon, category_id, manual_category_id, manual_set,
             auto_category_suggested, notes, preview_hash, status, status_checked_at, geo, whois,
             open_count, last_opened_at, screenshot, recycled, recycled_at, read_status, archived,
             pinned, sort_order, created_at, added_at, updated_at, extra)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,
                 ?22,?23,?24,?25,?26,?27,?28)
         ON CONFLICT(id) DO UPDATE SET
            url = excluded.url,
            title = excluded.title,
            description = excluded.description,
            icon = excluded.icon,
            category_id = excluded.category_id,
            manual_category_id = excluded.manual_category_id,
            manual_set = excluded.manual_set,
            auto_category_suggested = excluded.auto_category_suggested,
            notes = excluded.notes,
            preview_hash = excluded.preview_hash,
            status = excluded.status,
            status_checked_at = excluded.status_checked_at,
            geo = excluded.geo,
            whois = excluded.whois,
            open_count = excluded.open_count,
            last_opened_at = excluded.last_opened_at,
            screenshot = excluded.screenshot,
            recycled = excluded.recycled,
            recycled_at = excluded.recycled_at,
            read_status = excluded.read_status,
            archived = excluded.archived,
            pinned = excluded.pinned,
            sort_order = excluded.sort_order,
            created_at = CASE WHEN excluded.created_at > 0 THEN excluded.created_at ELSE bookmarks.created_at END,
            added_at = CASE WHEN excluded.added_at > 0 THEN excluded.added_at ELSE bookmarks.added_at END,
            updated_at = excluded.updated_at,
            extra = excluded.extra",
        params![
            id,
            url,
            title,
            description,
            icon,
            as_text(map.get("categoryId")),
            as_text(map.get("manualCategoryId")),
            if js_truthy(map.get("manualSet")) { 1 } else { 0 },
            as_text(map.get("autoCategorySuggested")),
            notes,
            as_text(map.get("previewHash")),
            as_text(map.get("status")).unwrap_or_else(|| "unknown".into()),
            as_i64(map.get("statusCheckedAt")),
            json_text(map.get("geo")),
            json_text(map.get("whois")),
            as_i64(map.get("openCount")).unwrap_or(0),
            as_i64(map.get("lastOpenedAt")),
            as_text(map.get("screenshot")),
            if js_truthy(map.get("recycled")) { 1 } else { 0 },
            as_text(map.get("recycledAt")),
            as_text(map.get("readStatus")),
            if js_truthy(map.get("archived")) { 1 } else { 0 },
            if js_truthy(map.get("pinned")) { 1 } else { 0 },
            as_i64(map.get("order")).unwrap_or(0),
            created,
            added,
            updated,
            extra_text,
        ],
    )
    .map_err(|e| format!("写入书签 {id} 失败: {e}"))?;

    tags::sync_for_bookmark(tx, &id, &tag_list)?;
    let normalized = tags::normalize(&tag_list);
    sync_fts(tx, &id, &title, &url, &description, &notes, &normalized)?;
    Ok(id)
}

/// 幂等 upsert，返回落库后的完整条目。
pub fn upsert(db: &Db, item: &Value) -> Result<Value, String> {
    let id = db.with_tx(|tx| upsert_tx(tx, item))?;
    let conn = db.read()?;
    read_one(&conn, &id)?
        .ok_or_else(|| "写入后回读书签失败".to_string())
}

/// 按白名单字段级更新；`categoryId` 变更且 `_isManual` 为真时同步 manual 字段。
pub fn update(db: &Db, id: &str, patch: &Value) -> Result<Option<Value>, String> {
    // 读-改-写必须在同一写事务内完成，避免并发写覆盖（TOCTOU 丢更新）
    db.with_tx(|tx| update_tx(tx, id, patch))
}

/// 仅当描述为空时写入：条件判断与更新在同一 SQL/事务内，避免先读后写竞态。
pub fn update_description_if_empty(db: &Db, id: &str, description: &str) -> Result<bool, String> {
    let now = now_millis();
    db.with_tx(|tx| {
        let changed = tx
            .execute(
                "UPDATE bookmarks SET description = ?2, updated_at = ?3
                  WHERE id = ?1 AND TRIM(description) = ''",
                params![id, description, now],
            )
            .map_err(|e| format!("写入描述失败: {e}"))?;
        if changed > 0 {
            // 描述参与全文检索：必须同步刷新 FTS，否则搜索结果仍是旧描述
            if let Some(item) = read_one(tx, id)? {
                let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let description = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let notes = item.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                let tag_list: Vec<String> = item
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                sync_fts(
                    tx,
                    id,
                    title,
                    url,
                    description,
                    notes,
                    &tags::normalize(&tag_list),
                )?;
            }
        }
        Ok(changed > 0)
    })
}

/// 事务内版本（供导入等复合写复用，避免嵌套事务死锁）。
pub(crate) fn update_tx(
    tx: &Transaction<'_>,
    id: &str,
    patch: &Value,
) -> Result<Option<Value>, String> {
    let patch_map = match patch {
        Value::Object(map) => map,
        _ => return Err("书签更新数据无效".to_string()),
    };
    if let Some(url) = patch_map.get("url") {
        let url = url.as_str().unwrap_or("");
        if !is_valid_http_url(url) {
            return Err("无效的 URL，仅允许 http/https 协议".to_string());
        }
    }
    let is_manual = js_truthy(patch_map.get("_isManual"));
    let has_category = patch_map.contains_key("categoryId");
    let Some(mut merged) = read_one(tx, id)? else {
        return Ok(None);
    };
    if let Some(target) = merged.as_object_mut() {
        for key in UPDATE_ALLOWED_FIELDS {
            if key == "_isManual" {
                continue;
            }
            if let Some(value) = patch_map.get(key) {
                target.insert(key.to_string(), value.clone());
            }
        }
        target.insert("updatedAt".into(), json!(now_millis()));
        if has_category && is_manual {
            let category = patch_map.get("categoryId").cloned().unwrap_or(Value::Null);
            target.insert("manualCategoryId".into(), category);
            target.insert("manualSet".into(), json!(true));
        }
    }
    upsert_tx(tx, &merged)?;
    read_one(tx, id)
}

/// 批量更新（单事务；读-改-写全程持锁）。
pub fn update_batch(db: &Db, items: &[Value]) -> Result<usize, String> {
    if items.len() > 5000 {
        return Err("单次批量更新不能超过 5000 条".to_string());
    }
    db.with_tx(|tx| {
        let mut count = 0usize;
        for entry in items {
            let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(data) = entry.get("data").and_then(|v| v.as_object()) else {
                continue;
            };
            let Some(mut existing) = read_one(tx, id)? else {
                continue;
            };
            if let Some(url) = data.get("url") {
                let url = url.as_str().unwrap_or("");
                if !is_valid_http_url(url) {
                    continue;
                }
            }
            let is_manual = js_truthy(data.get("_isManual"));
            let has_category = data.contains_key("categoryId");
            if let Some(target) = existing.as_object_mut() {
                for key in UPDATE_ALLOWED_FIELDS {
                    if key == "_isManual" {
                        continue;
                    }
                    if let Some(value) = data.get(key) {
                        target.insert(key.to_string(), value.clone());
                    }
                }
                target.insert("updatedAt".into(), json!(now_millis()));
                if has_category && is_manual {
                    let category = data.get("categoryId").cloned().unwrap_or(Value::Null);
                    target.insert("manualCategoryId".into(), category);
                    target.insert("manualSet".into(), json!(true));
                }
            }
            upsert_tx(tx, &existing)?;
            count += 1;
        }
        Ok(count)
    })
}

pub fn delete(db: &Db, id: &str) -> Result<bool, String> {
    let changed = db.with_tx(|tx| {
        tx.execute("DELETE FROM bookmark_fts WHERE bookmark_id = ?1", params![id])
            .map_err(|e| format!("清理全文索引失败: {e}"))?;
        tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", params![id])
            .map_err(|e| format!("清理正文索引失败: {e}"))?;
        tx.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])
            .map_err(|e| format!("删除书签失败: {e}"))
    })?;
    Ok(changed > 0)
}

pub fn delete_batch(db: &Db, ids: &[String]) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    // 单事务 + 500 条分块：既保证原子性，又不触碰 SQLite 变量数量上限
    db.with_tx(|tx| {
        let mut changed = 0usize;
        for chunk in ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let values: Vec<SqlValue> = chunk
                .iter()
                .map(|id| SqlValue::Text(id.clone()))
                .collect();
            tx.execute(
                &format!("DELETE FROM bookmark_fts WHERE bookmark_id IN ({placeholders})"),
                params_from_iter(values.iter()),
            )
            .map_err(|e| format!("清理全文索引失败: {e}"))?;
            tx.execute(
                &format!("DELETE FROM article_fts WHERE bookmark_id IN ({placeholders})"),
                params_from_iter(values.iter()),
            )
            .map_err(|e| format!("清理正文索引失败: {e}"))?;
            changed += tx
                .execute(
                    &format!("DELETE FROM bookmarks WHERE id IN ({placeholders})"),
                    params_from_iter(values.iter()),
                )
                .map_err(|e| format!("批量删除失败: {e}"))?;
        }
        Ok(changed)
    })
}

/// 批量软删除 / 恢复（`recycled` + `recycledAt`），单事务分块执行。
pub fn recycle_batch(db: &Db, ids: &[String], recycled: bool, at: Option<&str>) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    db.with_tx(|tx| {
        let now = now_millis();
        let mut changed = 0usize;
        for chunk in ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let mut values: Vec<SqlValue> = Vec::with_capacity(chunk.len() + 3);
            values.push(SqlValue::Integer(if recycled { 1 } else { 0 }));
            values.push(match at {
                Some(text) => SqlValue::Text(text.to_string()),
                None => SqlValue::Null,
            });
            values.push(SqlValue::Integer(now));
            values.extend(chunk.iter().map(|id| SqlValue::Text(id.clone())));
            let sql = format!(
                "UPDATE bookmarks SET recycled = ?1, recycled_at = ?2, updated_at = ?3 WHERE id IN ({placeholders})"
            );
            changed += tx
                .execute(&sql, params_from_iter(values.iter()))
                .map_err(|e| format!("更新回收站状态失败: {e}"))?;
        }
        Ok(changed)
    })
}

/// 清空回收站：删除所有 `recycled = 1` 的书签，同步清理 FTS 索引。
///
/// 单事务 + 500 条分片：与 `delete_batch` 同一套逻辑，
/// 既保证原子性，又不触碰 SQLite 变量数量上限。
pub fn empty_trash(db: &Db) -> Result<usize, String> {
    db.with_tx(|tx| {
        let ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM bookmarks WHERE recycled = 1")
                .map_err(|e| format!("读取回收站失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("读取回收站失败: {e}"))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if ids.is_empty() {
            return Ok(0);
        }
        let mut deleted = 0usize;
        for chunk in ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let values: Vec<SqlValue> = chunk
                .iter()
                .map(|id| SqlValue::Text(id.clone()))
                .collect();
            tx.execute(
                &format!("DELETE FROM bookmark_fts WHERE bookmark_id IN ({placeholders})"),
                params_from_iter(values.iter()),
            )
            .map_err(|e| format!("清理全文索引失败: {e}"))?;
            tx.execute(
                &format!("DELETE FROM article_fts WHERE bookmark_id IN ({placeholders})"),
                params_from_iter(values.iter()),
            )
            .map_err(|e| format!("清理正文索引失败: {e}"))?;
            deleted += tx
                .execute(
                    &format!("DELETE FROM bookmarks WHERE id IN ({placeholders})"),
                    params_from_iter(values.iter()),
                )
                .map_err(|e| format!("清空回收站失败: {e}"))?;
        }
        Ok(deleted)
    })
}

/// 排序权重批量写入。
pub fn reorder(db: &Db, orders: &[Value]) -> Result<usize, String> {
    let mut pairs: Vec<(String, i64)> = Vec::with_capacity(orders.len());
    for entry in orders {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
            let order = as_i64(entry.get("order")).unwrap_or(0);
            pairs.push((id.to_string(), order));
        }
    }
    if pairs.is_empty() {
        return Ok(0);
    }
    db.with_tx(|tx| {
        let mut stmt = tx
            .prepare("UPDATE bookmarks SET sort_order = ?1, updated_at = ?2 WHERE id = ?3")
            .map_err(|e| format!("准备排序语句失败: {e}"))?;
        let now = now_millis();
        let mut changed = 0;
        for (id, order) in &pairs {
            changed += stmt
                .execute(params![order, now, id])
                .map_err(|e| format!("更新排序失败: {e}"))?;
        }
        Ok(changed)
    })
}

/// 整表覆盖（`bm:save`）：upsert 全部 + 删除不在集合内的旧条目。
pub fn save_all(db: &Db, items: &[Value]) -> Result<usize, String> {
    if items.len() > 50_000 {
        return Err("书签数量超出上限".to_string());
    }
    let mut ids: HashSet<String> = HashSet::with_capacity(items.len());
    for item in items {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            ids.insert(id.to_string());
        }
    }
    db.with_tx(|tx| {
        for item in items {
            upsert_tx(tx, item)?;
        }
        let existing: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM bookmarks")
                .map_err(|e| format!("读取书签失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get(0))
                .map_err(|e| format!("读取书签失败: {e}"))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut removed = 0usize;
        for id in existing {
            if !ids.contains(&id) {
                tx.execute("DELETE FROM bookmark_fts WHERE bookmark_id = ?1", params![id])
                    .map_err(|e| format!("清理全文索引失败: {e}"))?;
                tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", params![id])
                    .map_err(|e| format!("清理正文索引失败: {e}"))?;
                tx.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])
                    .map_err(|e| format!("删除旧书签失败: {e}"))?;
                removed += 1;
            }
        }
        Ok(removed)
    })
}

// ---------------------------------------------------------------------------
// 读取
// ---------------------------------------------------------------------------

/// 全量列表（兼容 `bm:list`；首屏不应走这里，用 `list_paged`）。
pub fn list_all(db: &Db) -> Result<Value, String> {
    let conn = db.read()?;
    list_all_conn(&conn)
}

/// 在同一连接/事务内读取全量书签（保险箱等跨表事务复用）。
pub(crate) fn list_all_conn(conn: &Connection) -> Result<Value, String> {
    let sql = format!("SELECT {COLS} FROM bookmarks ORDER BY added_at ASC, id ASC");
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取书签失败: {e}"))?;
    let rows = stmt
        .query_map([], row_to_json)
        .map_err(|e| format!("读取书签失败: {e}"))?;
    let items: Vec<Value> = rows.filter_map(|r| r.ok()).collect();
    Ok(Value::Array(hydrate(conn, items)?))
}

fn scope_clause(scope: &str) -> &'static str {
    match scope {
        "recycled" => "recycled = 1",
        "archived" => "archived = 1",
        "all" => "1 = 1",
        _ => "recycled = 0 AND archived = 0",
    }
}

fn sort_clause(sort_by: &str, order: &str) -> String {
    let dir = if order.eq_ignore_ascii_case("asc") { "ASC" } else { "DESC" };
    let field = match sort_by {
        "title" => format!("title COLLATE NOCASE {dir}"),
        "url" => format!("url COLLATE NOCASE {dir}"),
        "status" => format!("status {dir}"),
        "frequency" => format!("open_count {dir}, last_opened_at {dir}"),
        "custom" => format!("sort_order {dir}"),
        _ => format!("added_at {dir}"),
    };
    format!("pinned DESC, {field}, id ASC")
}

/// 分页查询。`params` 接受前端传入的筛选对象（全部可选）。
pub fn list_paged(db: &Db, params: &Value) -> Result<Value, String> {
    let page = params.get("page").and_then(|v| v.as_i64()).unwrap_or(1).max(1);
    let page_size = params
        .get("pageSize")
        .and_then(|v| v.as_i64())
        .unwrap_or(60)
        .clamp(1, 500);
    let scope = params.get("scope").and_then(|v| v.as_str()).unwrap_or("active");
    let sort_by = params.get("sortBy").and_then(|v| v.as_str()).unwrap_or("addedAt");
    let order = params.get("sortOrder").and_then(|v| v.as_str()).unwrap_or("desc");

    let mut where_parts: Vec<String> = vec![scope_clause(scope).to_string()];
    let mut values: Vec<SqlValue> = Vec::new();

    if let Some(category) = params.get("categoryId").and_then(|v| v.as_str()) {
        if !category.is_empty() && category != "all" {
            if category == "unclassified" {
                where_parts.push("category_id IS NULL".to_string());
            } else if params
                .get("includeDescendants")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                // 递归 CTE 在库内展开子树，避免前端先拉全量分类再算 id 集合
                where_parts.push(
                    "category_id IN (
                        WITH RECURSIVE sub(id, depth) AS (
                            SELECT ?, 0
                            UNION ALL
                            SELECT c.id, sub.depth + 1
                              FROM categories c JOIN sub ON c.parent_id = sub.id
                             WHERE sub.depth < 32
                        ) SELECT id FROM sub
                    )"
                    .to_string(),
                );
                values.push(SqlValue::Text(category.to_string()));
            } else {
                where_parts.push("category_id = ?".to_string());
                values.push(SqlValue::Text(category.to_string()));
            }
        }
    }
    if let Some(status) = params.get("status").and_then(|v| v.as_str()) {
        if !status.is_empty() && status != "all" {
            where_parts.push("status = ?".to_string());
            values.push(SqlValue::Text(status.to_string()));
        }
    }
    if let Some(tag) = params.get("tag").and_then(|v| v.as_str()) {
        if !tag.is_empty() {
            where_parts.push(
                "id IN (SELECT bt.bookmark_id FROM bookmark_tags bt JOIN tags t ON t.id = bt.tag_id WHERE t.name = ?)"
                    .to_string(),
            );
            values.push(SqlValue::Text(tag.to_string()));
        }
    }
    if let Some(query) = params.get("query").and_then(|v| v.as_str()) {
        let q = query.trim();
        if !q.is_empty() {
            let like = format!(
                "%{}%",
                q.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            where_parts.push(
                "(title LIKE ? ESCAPE '\\' OR url LIKE ? ESCAPE '\\' OR description LIKE ? ESCAPE '\\' OR notes LIKE ? ESCAPE '\\')"
                    .to_string(),
            );
            for _ in 0..4 {
                values.push(SqlValue::Text(like.clone()));
            }
        }
    }

    let where_sql = where_parts.join(" AND ");
    let conn = db.read()?;
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM bookmarks WHERE {where_sql}"),
            params_from_iter(values.iter()),
            |row| row.get(0),
        )
        .map_err(|e| format!("统计书签数量失败: {e}"))?;

    let offset = (page - 1) * page_size;
    let sql = format!(
        "SELECT {COLS} FROM bookmarks WHERE {where_sql} ORDER BY {} LIMIT ? OFFSET ?",
        sort_clause(sort_by, order)
    );
    let mut list_values = values.clone();
    list_values.push(SqlValue::Integer(page_size));
    list_values.push(SqlValue::Integer(offset));
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取书签失败: {e}"))?;
    let rows = stmt
        .query_map(params_from_iter(list_values.iter()), row_to_json)
        .map_err(|e| format!("读取书签失败: {e}"))?;
    let items: Vec<Value> = rows.filter_map(|r| r.ok()).collect();
    let items = hydrate(&conn, items)?;

    Ok(json!({
        "items": items,
        "total": total,
        "page": page,
        "pageSize": page_size,
        "totalPages": if page_size > 0 { (total + page_size - 1) / page_size } else { 1 },
        "hasMore": offset + page_size < total
    }))
}

fn escape_fts(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

/// FTS5 全文检索（trigram：中文/英文都支持子串匹配）。
/// 查询长度 < 3 时 trigram 无法建 token，自动退化为 LIKE。
pub fn query_fts(db: &Db, params: &Value) -> Result<Value, String> {
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
    let limit = params.get("limit").and_then(|v| v.as_i64()).unwrap_or(60).clamp(1, 500);
    let offset = params.get("offset").and_then(|v| v.as_i64()).unwrap_or(0).max(0);
    if query.is_empty() {
        return Ok(json!({ "items": [], "total": 0, "query": query, "mode": "none" }));
    }
    let conn = db.read()?;
    let char_count = query.chars().count();

    if char_count >= 3 {
        let expr = escape_fts(query);
        // 标题/URL 索引与离线正文索引合并去重后计数，避免同一书签被算两次
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(DISTINCT b.id) FROM (
                     SELECT bookmark_id AS id FROM bookmark_fts WHERE bookmark_fts MATCH ?1
                     UNION ALL
                     SELECT bookmark_id AS id FROM article_fts WHERE article_fts MATCH ?1
                 ) hits
                 JOIN bookmarks b ON b.id = hits.id
                 WHERE b.recycled = 0 AND b.archived = 0",
                params![expr],
                |row| row.get(0),
            )
            .map_err(|e| format!("全文检索失败: {e}"))?;
        // 统一排序 + 分页：两个索引命中的书签一起参与全局 LIMIT/OFFSET
        let mut stmt = conn
            .prepare(
                "SELECT b.id FROM (
                     SELECT bookmark_id AS id, rank AS score FROM bookmark_fts WHERE bookmark_fts MATCH ?1
                     UNION ALL
                     SELECT bookmark_id AS id, rank AS score FROM article_fts WHERE article_fts MATCH ?1
                 ) hits
                 JOIN bookmarks b ON b.id = hits.id
                 WHERE b.recycled = 0 AND b.archived = 0
                 GROUP BY b.id
                 ORDER BY MIN(hits.score) ASC
                 LIMIT ?2 OFFSET ?3",
            )
            .map_err(|e| format!("全文检索失败: {e}"))?;
        let ids: Vec<String> = stmt
            .query_map(params![expr, limit, offset], |row| row.get::<_, String>(0))
            .map_err(|e| format!("全文检索失败: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        if ids.is_empty() {
            return Ok(json!({ "items": [], "total": total, "query": query, "mode": "fts" }));
        }
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT {COLS} FROM bookmarks WHERE id IN ({placeholders})");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("全文检索失败: {e}"))?;
        let rows = stmt
            .query_map(params_from_iter(ids.iter()), row_to_json)
            .map_err(|e| format!("全文检索失败: {e}"))?;
        let mut by_id: HashMap<String, Value> = HashMap::with_capacity(ids.len());
        for row in rows.flatten() {
            if let Some(id) = row.get("id").and_then(|v| v.as_str()) {
                by_id.insert(id.to_string(), row);
            }
        }
        // 恢复查询排序（SQL IN 不保证顺序）
        let ordered: Vec<Value> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
        let items = hydrate(&conn, ordered)?;
        return Ok(json!({
            "items": items,
            "total": total,
            "query": query,
            "mode": "fts"
        }));
    }

    // 短查询（1-2 个字）：LIKE 兜底，列表与计数共用同一组条件（含标签）
    let escaped = query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let like = format!("%{escaped}%");
    let condition = "title LIKE ?1 ESCAPE '\\'
                 OR url LIKE ?1 ESCAPE '\\'
                 OR description LIKE ?1 ESCAPE '\\'
                 OR notes LIKE ?1 ESCAPE '\\'
                 OR id IN (
                     SELECT bt.bookmark_id FROM bookmark_tags bt
                       JOIN tags t ON t.id = bt.tag_id
                      WHERE t.name LIKE ?1 ESCAPE '\\'
                 )";
    let total: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM bookmarks
                  WHERE ({condition}) AND recycled = 0 AND archived = 0"
            ),
            params![like],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let sql = format!(
        "SELECT {COLS} FROM bookmarks
          WHERE ({condition}) AND recycled = 0 AND archived = 0
          ORDER BY added_at DESC LIMIT ?2 OFFSET ?3"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("全文检索失败: {e}"))?;
    let rows = stmt
        .query_map(params![like, limit, offset], row_to_json)
        .map_err(|e| format!("全文检索失败: {e}"))?;
    let items: Vec<Value> = rows.filter_map(|r| r.ok()).collect();
    let items = hydrate(&conn, items)?;
    Ok(json!({ "items": items, "total": total, "query": query, "mode": "like" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_db(tag: &str) -> (Db, std::path::PathBuf) {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bm-sqlite-{tag}-{}-{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        let db = Db::open(&dir).expect("打开数据库失败");
        (db, dir)
    }

    fn sample(index: usize) -> Value {
        json!({
            "id": format!("bm-{index}"),
            "url": format!("https://example.com/{index}"),
            "title": format!("示例 {index}"),
            "description": "",
            "categoryId": "cat-dev",
            "manualCategoryId": "cat-dev",
            "manualSet": true,
            "tags": ["开源", "工具"],
            "notes": "",
            "favicon": null,
            "status": "unknown",
            "pinned": false,
            "archived": false,
            "recycled": false,
            "openCount": 0,
            "createdAt": 1_700_000_000_000i64 + index as i64,
            "addedAt": 1_700_000_000_000i64 + index as i64
        })
    }

    #[test]
    fn upsert_is_idempotent_and_paging_is_stable() {
        let (db, dir) = temp_db("upsert");
        for i in 0..120 {
            upsert(&db, &sample(i)).expect("写入失败");
        }
        // 重复 upsert 同一批数据：行数不变
        for i in 0..120 {
            upsert(&db, &sample(i)).expect("重复写入失败");
        }
        let page = list_paged(&db, &json!({ "page": 1, "pageSize": 20 })).expect("分页失败");
        assert_eq!(page["total"], json!(120));
        assert_eq!(page["items"].as_array().unwrap().len(), 20);
        assert_eq!(page["totalPages"], json!(6));

        // 修改后再次 upsert：字段更新、标签不重复
        let mut item = sample(0);
        item["title"] = json!("改名后的标题");
        upsert(&db, &item).expect("更新失败");
        let got = {
            let conn = db.read().unwrap();
            get_by_id(&conn, "bm-0").unwrap().unwrap()
        };
        assert_eq!(got["title"], json!("改名后的标题"));
        assert_eq!(got["tags"], json!(["开源", "工具"]));

        // 未知字段必须无损保留
        let mut extra = sample(1);
        extra["customField"] = json!({ "keep": true });
        upsert(&db, &extra).expect("写入未知字段失败");
        let got = {
            let conn = db.read().unwrap();
            get_by_id(&conn, "bm-1").unwrap().unwrap()
        };
        assert_eq!(got["customField"]["keep"], json!(true));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn description_backfill_syncs_full_text_index() {
        let (db, dir) = temp_db("desc-fts");
        upsert(&db, &sample(0)).expect("写入失败");
        assert!(update_description_if_empty(&db, "bm-0", "自动抓取的描述").expect("写入描述失败"));
        let indexed: String = {
            let conn = db.read().unwrap();
            conn.query_row(
                "SELECT description FROM bookmark_fts WHERE bookmark_id = ?1",
                ["bm-0"],
                |row| row.get(0),
            )
            .expect("读取 FTS 描述失败")
        };
        assert_eq!(indexed, "自动抓取的描述");
        // 已有描述不覆盖，且不应重复刷新索引
        assert!(!update_description_if_empty(&db, "bm-0", "第二次").expect("第二次写入失败"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fts_matches_chinese_and_pinyin() {
        let (db, dir) = temp_db("fts");
        let mut item = sample(0);
        item["title"] = json!("开源中国社区");
        item["url"] = json!("https://gitee.com/");
        upsert(&db, &item).expect("写入失败");

        // 中文子串（走 trigram）
        let hit = query_fts(&db, &json!({ "query": "开源中国" })).expect("检索失败");
        assert_eq!(hit["total"], json!(1));
        assert_eq!(hit["mode"], json!("fts"));

        // 拼音首字母
        let hit = query_fts(&db, &json!({ "query": "kyzg" })).expect("拼音检索失败");
        assert_eq!(hit["total"], json!(1));

        // 短查询自动退化为 LIKE
        let hit = query_fts(&db, &json!({ "query": "开源" })).expect("短查询失败");
        assert_eq!(hit["total"], json!(1));
        assert_eq!(hit["mode"], json!("like"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_move_and_save_all_keep_consistency() {
        let (db, dir) = temp_db("batch");
        for i in 0..10 {
            upsert(&db, &sample(i)).expect("写入失败");
        }
        let ids: Vec<String> = (0..5).map(|i| format!("bm-{i}")).collect();
        for id in &ids {
            update(&db, id, &json!({ "categoryId": "cat-tools", "_isManual": true }))
                .expect("批量移动失败");
        }
        let moved = {
            let conn = db.read().unwrap();
            get_by_id(&conn, "bm-0").unwrap().unwrap()
        };
        assert_eq!(moved["categoryId"], json!("cat-tools"));
        assert_eq!(moved["manualSet"], json!(true));

        // 整表保存：只保留 3 条，其余删除（含 FTS 清理）
        let kept: Vec<Value> = (0..3).map(sample).collect();
        save_all(&db, &kept).expect("整表保存失败");
        let page = list_paged(&db, &json!({ "page": 1, "pageSize": 60, "scope": "all" })).unwrap();
        assert_eq!(page["total"], json!(3));
        let fts = query_fts(&db, &json!({ "query": "示例" })).unwrap();
        assert_eq!(fts["total"], json!(3), "FTS 必须与主表同步");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_cascades_tags_and_fts() {
        let (db, dir) = temp_db("delete");
        upsert(&db, &sample(0)).expect("写入失败");
        delete(&db, "bm-0").expect("删除失败");
        let conn = db.read().unwrap();
        let tags_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmark_tags", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tags_left, 0);
        let fts_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmark_fts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fts_left, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 冷启动预算：重新打开含 60 条书签的库并取回首屏，必须低于 250ms。
    #[test]
    fn cold_open_and_first_page_under_250ms() {
        let (db, dir) = temp_db("cold-open");
        for i in 0..60 {
            upsert(&db, &sample(i)).expect("写入失败");
        }
        drop(db);

        let start = std::time::Instant::now();
        let db = Db::open(&dir).expect("冷启动打开失败");
        let page = list_paged(&db, &json!({ "page": 1, "pageSize": 60 })).expect("首屏读取失败");
        let elapsed = start.elapsed();
        assert_eq!(page["items"].as_array().map(|a| a.len()), Some(60));
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "冷启动 + 首屏 60 条耗时 {elapsed:?}，超过 250ms 预算"
        );
        eprintln!("[cold-start] open + first 60 = {elapsed:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 万级书签：分页、中文全文检索、拼音首字母检索都必须保持毫秒级。
    #[test]
    fn ten_thousand_scale_search_and_paging_are_fast() {
        let (db, dir) = temp_db("scale");
        let insert_start = std::time::Instant::now();
        db.with_tx(|tx| {
            for i in 0..10_000usize {
                let mut item = sample(i);
                if i == 4242 {
                    item["title"] = json!("开源中国社区 specialneedlemarker");
                }
                upsert_tx(tx, &item)?;
            }
            Ok(())
        })
        .expect("批量写入 1 万条失败");
        eprintln!("[scale] 写入 10000 条耗时 {:?}", insert_start.elapsed());

        let start = std::time::Instant::now();
        let page = list_paged(&db, &json!({ "page": 100, "pageSize": 60 })).expect("分页失败");
        let paging = start.elapsed();
        assert_eq!(page["total"], json!(10_000));
        assert_eq!(page["items"].as_array().unwrap().len(), 60);

        let start = std::time::Instant::now();
        let chinese = query_fts(&db, &json!({ "query": "开源中国" })).expect("中文检索失败");
        let chinese_ms = start.elapsed();
        assert_eq!(chinese["total"], json!(1), "中文子串必须命中唯一一条");

        let start = std::time::Instant::now();
        let pinyin_hit = query_fts(&db, &json!({ "query": "kyzg" })).expect("拼音检索失败");
        let pinyin_ms = start.elapsed();
        assert_eq!(pinyin_hit["total"], json!(1), "拼音首字母必须命中");

        let start = std::time::Instant::now();
        let ascii = query_fts(&db, &json!({ "query": "specialneedlemarker" })).expect("英文检索失败");
        let ascii_ms = start.elapsed();
        assert_eq!(ascii["total"], json!(1));

        eprintln!(
            "[scale] 分页 {:?} / 中文检索 {:?} / 拼音检索 {:?} / 英文检索 {:?}",
            paging, chinese_ms, pinyin_ms, ascii_ms
        );

        // 门槛按构建类型放宽：debug 下 SQLite 为 -O0，release 必须远低于 300ms
        let budget = if cfg!(debug_assertions) { 800 } else { 300 };
        for (label, elapsed) in [
            ("分页", paging),
            ("中文检索", chinese_ms),
            ("拼音检索", pinyin_ms),
            ("英文检索", ascii_ms),
        ] {
            assert!(
                elapsed.as_millis() < budget,
                "{label} 在万级数据下耗时 {elapsed:?}，超过 {budget}ms"
            );
        }

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 设置往返：未知键保留、默认键补齐、深一层合并只作用于约定的 4 个键。
    #[test]
    fn settings_roundtrip_preserves_unknown_keys() {
        let (db, dir) = temp_db("settings");
        crate::db::kv::save_settings(
            &db,
            &json!({
                "theme": "dark",
                "lockPassword": "secret",
                "organizer": { "layout": "grid" },
                "proxy": { "enabled": true }
            }),
        )
        .expect("写设置失败");
        let merged = crate::db::kv::settings(&db).expect("读设置失败");
        assert_eq!(merged["theme"], json!("dark"));
        assert_eq!(merged["lockPassword"], json!("secret"), "未知键必须保留");
        assert_eq!(merged["organizer"]["layout"], json!("grid"));
        assert_eq!(merged["proxy"]["enabled"], json!(true));
        assert_eq!(merged["proxy"]["type"], json!("http"), "深合并必须补默认键");
        assert_eq!(merged["previewCacheLimitMB"], json!(200));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 分类子树分页：递归 CTE 必须命中直接归属 + 所有后代。
    #[test]
    fn category_descendant_paging_uses_recursive_cte() {
        let (db, dir) = temp_db("descendants");
        crate::db::categories::replace_all(
            &db,
            &[
                json!({ "id": "root", "name": "根", "parentId": null, "order": 0 }),
                json!({ "id": "child", "name": "子", "parentId": "root", "order": 1 }),
                json!({ "id": "grand", "name": "孙", "parentId": "child", "order": 2 }),
                json!({ "id": "other", "name": "其它", "parentId": null, "order": 3 }),
            ],
        )
        .expect("写分类失败");
        for (index, category) in ["root", "child", "grand", "other"].iter().enumerate() {
            let mut item = sample(index);
            item["categoryId"] = json!(category);
            upsert(&db, &item).expect("写书签失败");
        }
        let direct = list_paged(&db, &json!({ "categoryId": "root", "pageSize": 10 })).unwrap();
        assert_eq!(direct["total"], json!(1), "不含后代时只应有 1 条");
        let subtree = list_paged(
            &db,
            &json!({ "categoryId": "root", "includeDescendants": true, "pageSize": 10 }),
        )
        .unwrap();
        assert_eq!(subtree["total"], json!(3), "递归 CTE 应命中根 + 子 + 孙");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 快照恢复：只改分类，且能完整还原到快照时刻的映射。
    #[test]
    fn snapshot_restore_brings_categories_back() {
        let (db, dir) = temp_db("snapshot");
        let mut items = Vec::new();
        for index in 0..3 {
            let mut item = sample(index);
            item["categoryId"] = json!("cat-dev");
            upsert(&db, &item).expect("写书签失败");
            items.push(item);
        }
        let snap = crate::db::snapshots::create(&db, &items, "测试快照", "manual").expect("建快照失败");
        let id = snap["id"].as_str().unwrap().to_string();

        let ids: Vec<String> = (0..3).map(|i| format!("bm-{i}")).collect();
        for id in &ids {
            update(&db, id, &json!({ "categoryId": "cat-tools", "_isManual": true }))
                .expect("批量移动失败");
        }
        let moved = {
            let conn = db.read().unwrap();
            get_by_id(&conn, "bm-0").unwrap().unwrap()
        };
        assert_eq!(moved["categoryId"], json!("cat-tools"));

        let restored = crate::db::snapshots::restore(&db, &id).expect("恢复快照失败");
        assert_eq!(restored["restored"], json!(3));
        let back = {
            let conn = db.read().unwrap();
            get_by_id(&conn, "bm-0").unwrap().unwrap()
        };
        assert_eq!(back["categoryId"], json!("cat-dev"), "快照恢复必须还原分类");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 手动改分类：`_isManual` 为真时同步 manualCategoryId / manualSet。
    #[test]
    fn update_with_manual_flag_sets_manual_fields() {
        let (db, dir) = temp_db("manual");
        let mut item = sample(0);
        item["manualCategoryId"] = json!("cat-dev");
        item["manualSet"] = json!(false);
        upsert(&db, &item).expect("写书签失败");

        let updated = update(
            &db,
            "bm-0",
            &json!({ "categoryId": "cat-tools", "_isManual": true }),
        )
        .expect("更新失败")
        .expect("书签不存在");
        assert_eq!(updated["categoryId"], json!("cat-tools"));
        assert_eq!(updated["manualCategoryId"], json!("cat-tools"));
        assert_eq!(updated["manualSet"], json!(true));

        // 非手动更新：只改 categoryId，不动 manual 字段
        let auto = update(&db, "bm-0", &json!({ "categoryId": "cat-news" }))
            .expect("更新失败")
            .expect("书签不存在");
        assert_eq!(auto["categoryId"], json!("cat-news"));
        assert_eq!(auto["manualCategoryId"], json!("cat-tools"));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 删除书签必须同时清理 article_fts，避免正文索引成为幽灵命中。
    #[test]
    fn delete_purges_article_fts() {
        let (db, dir) = temp_db("article-clean");
        upsert(&db, &sample(0)).expect("写书签失败");
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO article_fts(bookmark_id, title, content) VALUES('bm-0','示例','正文里的关键词')",
                [],
            )
            .unwrap();
        }
        assert!(delete(&db, "bm-0").expect("删除失败"));
        let left: i64 = {
            let conn = db.read().unwrap();
            conn.query_row("SELECT COUNT(*) FROM article_fts", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(left, 0, "删除书签后正文索引必须清空");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// B1：清空回收站只删 recycled 行，并同步清理 bookmark_fts / article_fts。
    #[test]
    fn empty_trash_purges_recycled_and_fts() {
        let (db, dir) = temp_db("empty-trash");
        for index in 0..3 {
            upsert(&db, &sample(index)).expect("写书签失败");
        }
        // bm-0 / bm-1 进回收站，bm-2 保持活跃
        recycle_batch(&db, &["bm-0".to_string(), "bm-1".to_string()], true, None)
            .expect("软删除失败");
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO article_fts(bookmark_id, title, content) VALUES('bm-0','示例','正文')",
                [],
            )
            .unwrap();
        }

        let deleted = empty_trash(&db).expect("清空回收站失败");
        assert_eq!(deleted, 2, "只应删除回收站中的两条");

        let remaining = list_all(&db).unwrap();
        let ids: Vec<String> = remaining
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        assert_eq!(ids, vec!["bm-2".to_string()], "活跃书签必须保留");

        let (bookmark_fts, article_fts): (i64, i64) = {
            let conn = db.read().unwrap();
            (
                conn.query_row("SELECT COUNT(*) FROM bookmark_fts WHERE bookmark_id IN ('bm-0','bm-1')", [], |r| r.get(0)).unwrap(),
                conn.query_row("SELECT COUNT(*) FROM article_fts", [], |r| r.get(0)).unwrap(),
            )
        };
        assert_eq!(bookmark_fts, 0, "回收站书签的全文索引必须清理");
        assert_eq!(article_fts, 0, "正文索引同样必须清理");

        // 再清一次：没有可删的，返回 0
        assert_eq!(empty_trash(&db).expect("二次清空失败"), 0);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// B1：`recycle_batch(false)` 是「还原」语义，必须清掉 recycled_at。
    #[test]
    fn recycle_batch_false_restores_bookmarks() {
        let (db, dir) = temp_db("restore-batch");
        upsert(&db, &sample(0)).expect("写书签失败");
        recycle_batch(&db, &["bm-0".to_string()], true, Some("2024-01-01T00:00:00.000Z"))
            .expect("软删除失败");
        let trashed = list_all(&db).unwrap();
        assert_eq!(trashed[0]["recycled"], json!(true));

        let changed = recycle_batch(&db, &["bm-0".to_string()], false, None).expect("还原失败");
        assert_eq!(changed, 1);
        let restored = list_all(&db).unwrap();
        assert_eq!(restored[0]["recycled"], json!(false), "还原后必须回到活跃列表");

        // 清空回收站不应误删已还原的书签
        assert_eq!(empty_trash(&db).expect("清空失败"), 0);
        assert_eq!(list_all(&db).unwrap().as_array().map(|a| a.len()), Some(1));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 短词 LIKE：计数与列表必须使用同一组条件（含标签）。
    #[test]
    fn short_query_counts_and_lists_tag_matches_consistently() {
        let (db, dir) = temp_db("short-like");
        upsert(&db, &sample(0)).expect("写书签失败");
        let result = query_fts(&db, &json!({ "query": "工具", "limit": 10, "offset": 0 }))
            .expect("短词查询失败");
        assert_eq!(result["mode"], json!("like"));
        assert_eq!(result["total"], json!(1), "标签命中必须计入总数");
        assert_eq!(
            result["items"].as_array().unwrap().len(),
            1,
            "标签命中必须出现在列表里"
        );
        let second = query_fts(&db, &json!({ "query": "工具", "limit": 10, "offset": 1 }))
            .expect("短词分页失败");
        assert_eq!(second["items"].as_array().unwrap().len(), 0);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// FTS：标题索引与正文索引命中同一书签时只计一次，offset 生效。
    #[test]
    fn fts_dedupes_article_hits_and_honors_offset() {
        let (db, dir) = temp_db("fts-dedupe");
        upsert(&db, &sample(0)).expect("写书签失败");
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO article_fts(bookmark_id, title, content) VALUES('bm-0','示例','example content')",
                [],
            )
            .unwrap();
        }
        let first = query_fts(&db, &json!({ "query": "example", "limit": 10, "offset": 0 }))
            .expect("FTS 查询失败");
        assert_eq!(first["total"], json!(1), "同一书签不得被双算");
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        let second = query_fts(&db, &json!({ "query": "example", "limit": 10, "offset": 1 }))
            .expect("FTS 分页失败");
        assert_eq!(second["items"].as_array().unwrap().len(), 0, "offset 必须生效");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn short_like_query_excludes_recycled_and_archived() {
        let (db, dir) = temp_db("short-scope");
        let active = sample(1);
        let mut recycled = sample(2);
        recycled["recycled"] = json!(true);
        let mut archived = sample(3);
        archived["archived"] = json!(true);
        save_all(&db, &[active, recycled, archived]).expect("写入书签失败");

        let result = query_fts(&db, &json!({ "query": "工具", "limit": 10, "offset": 0 }))
            .expect("短词查询失败");
        assert_eq!(result["total"], json!(1), "回收站/归档书签不得计入短词结果");
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], json!("bm-1"));

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
