//! 标签关系表访问层。
//!
//! `tags` 存全局唯一的标签名，`bookmark_tags` 维护多对多关系。
//! 书签的标签变更统一走 `sync_for_bookmark`：先补齐 tags，再对账关联，
//! 保证「同一事务内主表、关联表、FTS 三者一致」。

use std::collections::HashMap;

use rusqlite::{params, Connection, Transaction};

use super::kv::now_millis;

/// 把标签数组规范化（去空、去重、保序）。
pub fn normalize(tags: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags {
        let name = tag.trim();
        if name.is_empty() {
            continue;
        }
        if seen.insert(name.to_string()) {
            out.push(name.to_string());
        }
    }
    out
}

/// 取（或创建）标签 id。
fn ensure_tag(tx: &Transaction<'_>, name: &str) -> Result<i64, String> {
    tx.execute(
        "INSERT INTO tags(name, created_at) VALUES(?1, ?2)
         ON CONFLICT(name) DO NOTHING",
        params![name, now_millis()],
    )
    .map_err(|e| format!("写入标签 {name} 失败: {e}"))?;
    tx.query_row("SELECT id FROM tags WHERE name = ?1", params![name], |row| row.get(0))
        .map_err(|e| format!("读取标签 {name} 失败: {e}"))
}

/// 同步一条书签的标签关联（幂等）。
pub fn sync_for_bookmark(
    tx: &Transaction<'_>,
    bookmark_id: &str,
    tags: &[String],
) -> Result<(), String> {
    let normalized = normalize(tags);
    let mut keep: Vec<i64> = Vec::with_capacity(normalized.len());
    for name in &normalized {
        keep.push(ensure_tag(tx, name)?);
    }

    // 删除不再需要的关联
    let existing: Vec<i64> = {
        let mut stmt = tx
            .prepare("SELECT tag_id FROM bookmark_tags WHERE bookmark_id = ?1")
            .map_err(|e| format!("读取标签关联失败: {e}"))?;
        let rows = stmt
            .query_map(params![bookmark_id], |row| row.get(0))
            .map_err(|e| format!("读取标签关联失败: {e}"))?;
        rows.filter_map(|r| r.ok()).collect()
    };
    for tag_id in existing {
        if !keep.contains(&tag_id) {
            tx.execute(
                "DELETE FROM bookmark_tags WHERE bookmark_id = ?1 AND tag_id = ?2",
                params![bookmark_id, tag_id],
            )
            .map_err(|e| format!("删除标签关联失败: {e}"))?;
        }
    }
    for tag_id in keep {
        tx.execute(
            "INSERT INTO bookmark_tags(bookmark_id, tag_id) VALUES(?1, ?2)
             ON CONFLICT(bookmark_id, tag_id) DO NOTHING",
            params![bookmark_id, tag_id],
        )
        .map_err(|e| format!("写入标签关联失败: {e}"))?;
    }
    Ok(())
}

/// 批量读取若干书签的标签（一次查询，避免 N+1）。
pub fn for_bookmarks(
    conn: &Connection,
    ids: &[String],
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    // SQLite 参数上限 32766，按 500 分批足够。
    for chunk in ids.chunks(500) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT bt.bookmark_id, t.name
               FROM bookmark_tags bt
               JOIN tags t ON t.id = bt.tag_id
              WHERE bt.bookmark_id IN ({placeholders})
              ORDER BY bt.rowid"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取标签失败: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("读取标签失败: {e}"))?;
        for row in rows.flatten() {
            out.entry(row.0).or_default().push(row.1);
        }
    }
    Ok(out)
}
