//! 分类树访问层（parent_id 自引用，支持任意层级）。
//!
//! 写操作要点：`cat:save` 语义是「整表覆盖」，但**绝不能**先 DELETE 再 INSERT——
//! `bookmarks.category_id` 是 `ON DELETE SET NULL`，那样会把所有书签的分类清空。
//! 正确做法是 upsert 增量 + 只删除本次确实缺失的分类。

use rusqlite::{params, Transaction};
use serde_json::{json, Map, Value};

use super::kv::now_millis;
use super::Db;

const KNOWN_KEYS: [&str; 11] = [
    "id",
    "name",
    "icon",
    "color",
    "parentId",
    "order",
    "tags",
    "manual",
    "origin",
    "createdAt",
    "updatedAt",
];

fn as_str(value: Option<&Value>) -> Option<String> {
    value.and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn as_i64(value: Option<&Value>, fallback: i64) -> i64 {
    match value {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(fallback),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        Some(Value::String(s)) => s.parse().unwrap_or(fallback),
        _ => fallback,
    }
}

fn tags_json(value: Option<&Value>) -> String {
    match value {
        Some(Value::Array(items)) => serde_json::to_string(items).unwrap_or_else(|_| "[]".into()),
        _ => "[]".to_string(),
    }
}

fn extra_json(item: &Map<String, Value>) -> String {
    let mut extra = Map::new();
    for (key, value) in item {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            extra.insert(key.clone(), value.clone());
        }
    }
    serde_json::to_string(&Value::Object(extra)).unwrap_or_else(|_| "{}".into())
}

/// 单条分类 upsert（供 `replace_all` 与 `upsert` 复用）。
pub fn upsert_tx(tx: &Transaction<'_>, item: &Value) -> Result<(), String> {
    let map = match item {
        Value::Object(map) => map,
        _ => return Err("分类条目必须是对象".to_string()),
    };
    let id = as_str(map.get("id")).unwrap_or_default();
    if id.trim().is_empty() {
        return Err("分类缺少 id".to_string());
    }
    if as_str(map.get("parentId")).as_deref() == Some(id.as_str()) {
        return Err(format!("分类 {id} 不能把自己设为父节点"));
    }
    let now = now_millis();
    let created = as_i64(map.get("createdAt"), now);
    tx.execute(
        "INSERT INTO categories
            (id, name, icon, color, parent_id, sort_order, tags, manual, origin, created_at, updated_at, extra)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            icon = excluded.icon,
            color = excluded.color,
            parent_id = excluded.parent_id,
            sort_order = excluded.sort_order,
            tags = excluded.tags,
            manual = excluded.manual,
            origin = excluded.origin,
            updated_at = excluded.updated_at,
            extra = excluded.extra",
        params![
            id,
            as_str(map.get("name")).unwrap_or_default(),
            as_str(map.get("icon")).unwrap_or_default(),
            as_str(map.get("color")).unwrap_or_default(),
            as_str(map.get("parentId")),
            as_i64(map.get("order"), 0),
            tags_json(map.get("tags")),
            as_i64(map.get("manual"), 0),
            as_str(map.get("origin")),
            created,
            now,
            extra_json(map),
        ],
    )
    .map_err(|e| format!("写入分类 {id} 失败: {e}"))?;
    Ok(())
}

/// 校验父子无环并按「父先于子」拓扑排序。
///
/// 成环会让书签查询的 `WITH RECURSIVE` 无限递归，必须在写入前拒绝；
/// 子先于父则会触发外键错误，因此统一按拓扑序落库。
fn ordered_by_parent(items: &[Value]) -> Result<Vec<Value>, String> {
    use std::collections::HashSet;
    let ids: HashSet<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    let parent_of = |id: &str| -> Option<String> {
        items
            .iter()
            .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(id))
            .and_then(|item| as_str(item.get("parentId")))
    };
    // 环检测：沿 parent 链上溯，遇到自身或超过深度上限即拒绝
    for item in items {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut cursor = as_str(item.get("parentId"));
        let mut depth = 0usize;
        while let Some(parent) = cursor {
            if parent == id {
                return Err(format!("分类 {id} 的父子关系形成环路"));
            }
            depth += 1;
            if depth > 64 {
                return Err("分类层级超过 64 层，疑似存在环路".to_string());
            }
            cursor = parent_of(&parent);
        }
    }

    let mut placed: HashSet<String> = HashSet::new();
    let mut out: Vec<Value> = Vec::with_capacity(items.len());
    while out.len() < items.len() {
        let mut progressed = false;
        for item in items {
            let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            if placed.contains(id) {
                continue;
            }
            let parent = as_str(item.get("parentId"));
            let ready = parent
                .as_deref()
                .map(|p| !ids.contains(p) || placed.contains(p))
                .unwrap_or(true);
            if ready {
                placed.insert(id.to_string());
                out.push(item.clone());
                progressed = true;
            }
        }
        if !progressed {
            return Err("分类父子关系存在环路，已拒绝写入".to_string());
        }
    }
    Ok(out)
}

/// 整表覆盖（事务内版本，供跨表复合写复用）。
pub fn replace_all_tx(tx: &Transaction<'_>, items: &[Value]) -> Result<(), String> {
    use std::collections::HashSet;
    let id_set: HashSet<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    // 旧数据/旧环境迁移可能带悬空 parentId：先降级为根节点，避免外键失败导致整个库无法启动。
    let normalized: Vec<Value> = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(map) = item.as_object_mut() {
                if let Some(parent) = map.get("parentId").and_then(|v| v.as_str()) {
                    if !id_set.contains(parent) {
                        map.insert("parentId".into(), Value::Null);
                    }
                }
            }
            item
        })
        .collect();
    for item in ordered_by_parent(&normalized)? {
        upsert_tx(tx, &item)?;
    }
    let existing: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT id FROM categories")
            .map_err(|e| format!("读取分类失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| format!("读取分类失败: {e}"))?;
        rows.filter_map(|r| r.ok()).collect()
    };
    for id in existing {
        if !id_set.contains(&id) {
            tx.execute("DELETE FROM categories WHERE id = ?1", params![id])
                .map_err(|e| format!("删除分类 {id} 失败: {e}"))?;
        }
    }
    Ok(())
}

/// 整表覆盖：upsert 增量 → 删除缺失项（保留仍存在的分类，避免书签分类被级联清空）。
pub fn replace_all(db: &Db, items: &[Value]) -> Result<(), String> {
    // with_tx 提交时已在写锁内统一失效缓存，无需锁外重复调用
    db.with_tx(|tx| replace_all_tx(tx, items))
}

fn row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let extra_text: String = row.get(11)?;
    let mut out = match serde_json::from_str::<Value>(&extra_text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    out.insert("id".into(), json!(row.get::<_, String>(0)?));
    out.insert("name".into(), json!(row.get::<_, String>(1)?));
    out.insert("icon".into(), json!(row.get::<_, String>(2)?));
    out.insert("color".into(), json!(row.get::<_, String>(3)?));
    out.insert("parentId".into(), json!(row.get::<_, Option<String>>(4)?));
    out.insert("order".into(), json!(row.get::<_, i64>(5)?));
    let tags: String = row.get(6)?;
    out.insert(
        "tags".into(),
        serde_json::from_str(&tags).unwrap_or_else(|_| json!([])),
    );
    out.insert("manual".into(), json!(row.get::<_, i64>(7)? != 0));
    out.insert("origin".into(), json!(row.get::<_, Option<String>>(8)?));
    out.insert("createdAt".into(), json!(row.get::<_, i64>(9)?));
    out.insert("updatedAt".into(), json!(row.get::<_, i64>(10)?));
    Ok(Value::Object(out))
}

/// 分类列表（缓存优先）。缓存是首屏性能的关键：树结构每次渲染都要读。
pub fn list(db: &Db) -> Result<Vec<Value>, String> {
    let generation = db.cache_generation();
    if let Ok(cache) = db.cache_read() {
        if let Some(items) = &cache.categories {
            return Ok(items.clone());
        }
    }
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, icon, color, parent_id, sort_order, tags, manual, origin,
                    created_at, updated_at, extra
               FROM categories
              ORDER BY sort_order ASC, name ASC",
        )
        .map_err(|e| format!("读取分类失败: {e}"))?;
    let rows = stmt
        .query_map([], row_to_json)
        .map_err(|e| format!("读取分类失败: {e}"))?;
    let items: Vec<Value> = rows.filter_map(|r| r.ok()).collect();
    // 代次不一致说明读期间发生过写，放弃回填（防止旧快照覆盖新缓存）
    db.store_categories_if_fresh(items.clone(), generation);
    Ok(items)
}

/// 首次启动时写入默认分类（仅当表为空）。
pub fn seed_defaults_if_empty(db: &Db) -> Result<(), String> {
    let count: i64 = {
        let conn = db.read()?;
        conn.query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0))
            .unwrap_or(0)
    };
    if count > 0 {
        return Ok(());
    }
    if let Value::Array(items) = super::defaults::categories() {
        replace_all(db, &items)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_db(tag: &str) -> (Db, std::path::PathBuf) {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bm-cats-{tag}-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        (Db::open(&dir).unwrap(), dir)
    }

    fn cat(id: &str, name: &str, parent: Option<&str>) -> Value {
        json!({
            "id": id,
            "name": name,
            "parentId": parent,
            "order": 0,
            "tags": []
        })
    }

    #[test]
    fn child_before_parent_is_reordered_safely() {
        let (db, dir) = temp_db("topo");
        // 故意把子节点放在父节点之前：外键要求父先落库
        replace_all(
            &db,
            &[
                cat("cat-child", "子", Some("cat-parent")),
                cat("cat-parent", "父", None),
            ],
        )
        .expect("拓扑排序后应成功");
        let list = list(&db).unwrap();
        let child = list.iter().find(|c| c["id"] == json!("cat-child")).unwrap();
        assert_eq!(child["parentId"], json!("cat-parent"));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parent_cycle_is_rejected_without_partial_write() {
        let (db, dir) = temp_db("cycle");
        let err = replace_all(
            &db,
            &[
                cat("cat-a", "A", Some("cat-b")),
                cat("cat-b", "B", Some("cat-a")),
            ],
        )
        .expect_err("成环必须被拒绝");
        assert!(err.contains("环路"), "错误信息应指出环路: {err}");
        let list = list(&db).unwrap();
        assert!(!list.iter().any(|c| c["id"] == json!("cat-a")));
        assert!(!list.iter().any(|c| c["id"] == json!("cat-b")));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn self_parent_is_rejected() {
        let (db, dir) = temp_db("self");
        let err = replace_all(&db, &[cat("cat-self", "自环", Some("cat-self"))])
            .expect_err("自环必须被拒绝");
        assert!(err.contains("环"), "{err}");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
