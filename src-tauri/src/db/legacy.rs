//! 旧 JSON 数据的一次性迁移。
//!
//! 迁移是**幂等**的：每个文件导入成功后立即改名成 `*.migrated-<时间戳>`，
//! 因此重复启动不会重复导入；也保留了原始文件，用户随时可以回退。
//!
//! 失败不影响启动：单个文件损坏只跳过该文件并保留原样，绝不让应用起不来。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{bookmarks, categories, kv, Db};

const MARKER: &str = ".sqlite-migrated";
/// 明确声明「该库没有、也不要默认分类」的 KV 标记（仅环境库使用）。
pub const NO_DEFAULT_CATEGORIES_KEY: &str = "env:no-default-categories";

fn skip_default_categories(db: &Db) -> bool {
    kv::get(db, NO_DEFAULT_CATEGORIES_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// 启动时调用：按需导入旧 JSON。
pub fn import_if_needed(db: &Db) -> Result<(), String> {
    let dir = db.dir().to_path_buf();
    let marker = dir.join(MARKER);
    if marker.exists() {
        // 已迁移过：只需保证默认分类存在（用户可能清空过分类）
        if skip_default_categories(db) {
            return Ok(());
        }
        return categories::seed_defaults_if_empty(db);
    }

    let mut migrated_any = false;

    // 1) 分类（先导入，书签的外键才有得引用）
    let cat_path = dir.join("categories.json");
    let valid_categories = if let Some(Value::Array(items)) = read_json(&cat_path) {
        let mut ids: HashSet<String> = HashSet::new();
        for item in &items {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                ids.insert(id.to_string());
            }
        }
        // 父分类缺失会让外键失败 → 降级为根节点
        let sanitized: Vec<Value> = items
            .iter()
            .map(|item| {
                let mut item = item.clone();
                if let Some(map) = item.as_object_mut() {
                    let dangling = map
                        .get("parentId")
                        .and_then(|v| v.as_str())
                        .map(|parent| !ids.contains(parent))
                        .unwrap_or(false);
                    if dangling {
                        map.insert("parentId".into(), Value::Null);
                    }
                }
                item
            })
            .collect();
        if !sanitized.is_empty() {
            match categories::replace_all(db, &sanitized) {
                Ok(()) => {
                    migrated_any = true;
                    rename_migrated(&cat_path);
                }
                Err(err) => eprintln!("[migrate] 导入分类失败: {err}"),
            }
        }
        ids
    } else {
        HashSet::new()
    };

    if !skip_default_categories(db) {
        categories::seed_defaults_if_empty(db)?;
    }

    // 2) 书签
    let bm_path = dir.join("bookmarks.json");
    if let Some(Value::Array(items)) = read_json(&bm_path) {
        let valid: HashSet<String> = if valid_categories.is_empty() {
            categories::list(db)?
                .iter()
                .filter_map(|c| c.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .collect()
        } else {
            valid_categories
        };
        let sanitized: Vec<Value> = items
            .iter()
            .map(|item| {
                let mut item = item.clone();
                if let Some(map) = item.as_object_mut() {
                    for key in ["categoryId", "manualCategoryId", "autoCategorySuggested"] {
                        let dangling = map
                            .get(key)
                            .and_then(|v| v.as_str())
                            .map(|id| !valid.contains(id))
                            .unwrap_or(false);
                        if dangling {
                            map.insert(key.into(), Value::Null);
                        }
                    }
                }
                item
            })
            .collect();

        // 按规范化 URL 去重（忽略协议、www、末尾斜杠、追踪参数），
        // 重复项合并标签/备注等字段，避免旧数据里的同站重复条目污染新库。
        let mut unique: Vec<Value> = Vec::with_capacity(sanitized.len());
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut dropped = 0usize;
        for item in sanitized {
            let url = item
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if url.is_empty() {
                unique.push(item);
                continue;
            }
            let key = crate::service::importer::canonical_url(&url);
            if let Some(&index) = seen.get(&key) {
                merge_duplicate(&mut unique[index], &item);
                dropped += 1;
            } else {
                seen.insert(key, unique.len());
                unique.push(item);
            }
        }
        if dropped > 0 {
            eprintln!("[migrate] 已合并 {dropped} 条重复 URL 书签");
        }
        let sanitized = unique;
        let total = sanitized.len();
        match db.with_tx(|tx| {
            let mut count = 0usize;
            for item in &sanitized {
                match bookmarks::upsert_tx(tx, item) {
                    Ok(_) => count += 1,
                    Err(err) => eprintln!("[migrate] 跳过一条书签: {err}"),
                }
            }
            Ok(count)
        }) {
            Ok(count) => {
                eprintln!("[migrate] 已导入 {count}/{total} 条书签");
                migrated_any = true;
                rename_migrated(&bm_path);
            }
            Err(err) => eprintln!("[migrate] 导入书签失败: {err}"),
        }
    }

    // 3) 设置（原样保存，读取时再补默认值）
    let settings_path = dir.join("settings.json");
    if let Some(value) = read_json(&settings_path) {
        if value.is_object() {
            // 自定义数据目录的指针必须落到默认目录，否则 settings.json 被改名后
            // 下次启动会丢失 dataDir 配置，直接退回默认目录。
            if let Some(custom) = value.get("dataDir").and_then(|v| v.as_str()) {
                let custom = custom.trim();
                if !custom.is_empty() && Path::new(custom).exists() {
                    let default = crate::paths::default_dir();
                    if dir != default {
                        let _ = std::fs::create_dir_all(&default);
                        let _ = std::fs::write(default.join("datadir.txt"), custom.as_bytes());
                    }
                }
            }
            match kv::set(db, kv::SETTINGS_KEY, &value) {
                Ok(()) => {
                    migrated_any = true;
                    rename_migrated(&settings_path);
                }
                Err(err) => eprintln!("[migrate] 导入设置失败: {err}"),
            }
        }
    }

    // 4) 快照
    let snap_path = dir.join("snapshots.json");
    if let Some(Value::Array(items)) = read_json(&snap_path) {
        let result = db.with_tx(|tx| {
            for item in &items {
                let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO snapshots(id, name, kind, count, mapping, created_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        id,
                        item.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        item.get("kind").and_then(|v| v.as_str()).unwrap_or("manual"),
                        item.get("count").and_then(|v| v.as_i64()).unwrap_or(0),
                        serde_json::to_string(item.get("mapping").unwrap_or(&Value::Null))
                            .unwrap_or_else(|_| "{}".into()),
                        item.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0),
                    ],
                )
                .map_err(|e| format!("导入快照失败: {e}"))?;
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                migrated_any = true;
                rename_migrated(&snap_path);
            }
            Err(err) => eprintln!("[migrate] {err}"),
        }
    }

    // 5) 分类环境
    let env_path = dir.join("category-environments.json");
    if let Some(value) = read_json(&env_path) {
        if value.is_object() {
            match kv::set(db, "category-environments", &value) {
                Ok(()) => {
                    migrated_any = true;
                    rename_migrated(&env_path);
                }
                Err(err) => eprintln!("[migrate] 导入分类环境失败: {err}"),
            }
        }
    }

    if migrated_any {
        let _ = std::fs::write(&marker, b"1");
        // 迁移报告：前端可据此提示备份位置（只写一次）
        let _ = kv::set(
            db,
            "legacy:migrated",
            &serde_json::json!({
                "at": crate::db::kv::now_millis(),
                "dataDir": dir.to_string_lossy(),
                "backup": "*.json.bak"
            }),
        );
    }
    Ok(())
}

/// 合并两条同 URL 书签：保留先出现记录的 id，其余字段做无损并集。
fn merge_duplicate(target: &mut Value, incoming: &Value) {
    let Some(t) = target.as_object_mut() else {
        return;
    };
    let Some(i) = incoming.as_object() else {
        return;
    };

    // 标签并集
    let mut tags: Vec<String> = t
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(list) = i.get("tags").and_then(|v| v.as_array()) {
        for tag in list {
            if let Some(text) = tag.as_str() {
                if !tags.iter().any(|t| t == text) {
                    tags.push(text.to_string());
                }
            }
        }
    }
    t.insert("tags".into(), json!(tags));

    // 文本字段取更长的一份
    for key in ["title", "description", "notes"] {
        let current = t.get(key).and_then(|v| v.as_str()).unwrap_or("").len();
        let candidate = i.get(key).and_then(|v| v.as_str()).unwrap_or("");
        if candidate.len() > current {
            t.insert(key.into(), json!(candidate));
        }
    }

    // 布尔取或
    for key in ["pinned", "manualSet"] {
        let merged = t.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
            || i.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        if merged {
            t.insert(key.into(), json!(true));
        }
    }

    // 打开次数取大，添加时间取更早
    let count = t
        .get("openCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(i.get("openCount").and_then(|v| v.as_i64()).unwrap_or(0));
    if count > 0 {
        t.insert("openCount".into(), json!(count));
    }
    if let (Some(a), Some(b)) = (
        t.get("addedAt").and_then(|v| v.as_i64()),
        i.get("addedAt").and_then(|v| v.as_i64()),
    ) {
        t.insert("addedAt".into(), json!(a.min(b)));
    }

    // 分类 / 阅读状态：保留已有，缺失时用另一份补
    for key in ["categoryId", "readStatus"] {
        let missing = t
            .get(key)
            .map(|v| v.is_null() || v.as_str() == Some(""))
            .unwrap_or(true);
        if missing {
            if let Some(value) = i.get(key) {
                if !value.is_null() {
                    t.insert(key.into(), value.clone());
                }
            }
        }
    }

    // 健康状态：unknown 让位于已知状态
    let status_unknown = t
        .get("status")
        .and_then(|v| v.as_str())
        .map(|s| s.is_empty() || s == "unknown")
        .unwrap_or(true);
    if status_unknown {
        if let Some(value) = i.get("status") {
            if !value.is_null() {
                t.insert("status".into(), value.clone());
            }
        }
    }
}

fn read_json(path: &Path) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(&raw) {
        Ok(value) => Some(value),
        Err(err) => {
            eprintln!("[migrate] {} 解析失败，已跳过: {err}", path.display());
            None
        }
    }
}

fn rename_migrated(path: &Path) {
    // 先复制 `<file>.bak`，复制成功后才改名；复制失败则保留原文件，绝不删数据。
    let backup = PathBuf::from(format!("{}.bak", path.display()));
    if !backup.exists() {
        if let Err(err) = std::fs::copy(path, &backup) {
            eprintln!(
                "[migrate] 创建备份 {} 失败，保留原文件: {err}",
                backup.display()
            );
            return;
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let target = PathBuf::from(format!("{}.migrated-{stamp}", path.display()));
    if let Err(err) = std::fs::rename(path, &target) {
        eprintln!(
            "[migrate] 归档 {} 失败（备份已存在，不影响数据）: {err}",
            path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_and_creates_bak_files() {
        let dir = std::env::temp_dir().join(format!(
            "bm-legacy-{}-{}",
            std::process::id(),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("categories.json"),
            serde_json::to_string(&serde_json::json!([
                { "id": "cat-dev", "name": "开发", "parentId": null, "order": 0 }
            ]))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("bookmarks.json"),
            serde_json::to_string(&serde_json::json!([
                {
                    "id": "bm-1",
                    "url": "https://example.com/",
                    "title": "示例",
                    "categoryId": "cat-dev",
                    "manualCategoryId": "cat-dev",
                    "manualSet": true,
                    "pinned": true,
                    "notes": "我的备注",
                    "tags": ["旧标签"],
                    "status": "ok",
                    "addedAt": 100
                }
            ]))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_string(&serde_json::json!({ "theme": "dark" })).unwrap(),
        )
        .unwrap();

        let db = Db::open(&dir).unwrap();
        let list = bookmarks::list_all(&db).unwrap();
        let item = list
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b.get("id").and_then(|v| v.as_str()) == Some("bm-1"))
            .expect("迁移后应存在 bm-1");
        assert_eq!(item["pinned"], serde_json::json!(true));
        assert_eq!(item["notes"], serde_json::json!("我的备注"));
        assert_eq!(item["categoryId"], serde_json::json!("cat-dev"));
        assert_eq!(item["tags"], serde_json::json!(["旧标签"]));

        assert!(dir.join("bookmarks.json.bak").is_file());
        assert!(dir.join("categories.json.bak").is_file());
        assert!(dir.join("settings.json.bak").is_file());
        assert!(!dir.join("bookmarks.json").exists(), "迁移成功后原文件应改名归档");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migration_dedupes_same_canonical_url_and_merges_fields() {
        let dir = std::env::temp_dir().join(format!(
            "bm-legacy-dedupe-{}-{}",
            std::process::id(),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("categories.json"),
            serde_json::to_string(&serde_json::json!([
                { "id": "cat-dev", "name": "开发", "parentId": null, "order": 0 }
            ]))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("bookmarks.json"),
            serde_json::to_string(&serde_json::json!([
                {
                    "id": "bm-a",
                    "url": "https://example.com/page?utm_source=news",
                    "title": "第一份",
                    "categoryId": "cat-dev",
                    "tags": ["旧标签"],
                    "notes": "短备注",
                    "openCount": 2,
                    "addedAt": 200
                },
                {
                    "id": "bm-b",
                    "url": "https://www.example.com/page/",
                    "title": "第二份标题更长",
                    "categoryId": "cat-dev",
                    "tags": ["新标签", "旧标签"],
                    "notes": "这是一份更长的备注内容",
                    "pinned": true,
                    "openCount": 7,
                    "addedAt": 100
                }
            ]))
            .unwrap(),
        )
        .unwrap();

        let db = Db::open(&dir).unwrap();
        let list = bookmarks::list_all(&db).unwrap();
        let items = list.as_array().unwrap();
        assert_eq!(items.len(), 1, "规范化 URL 相同的书签必须合并为一条");
        let item = &items[0];
        assert_eq!(item["id"], serde_json::json!("bm-a"), "保留先出现的 id");
        assert_eq!(
            item["tags"],
            serde_json::json!(["旧标签", "新标签"]),
            "标签应取并集"
        );
        assert_eq!(item["notes"], serde_json::json!("这是一份更长的备注内容"));
        assert_eq!(item["title"], serde_json::json!("第二份标题更长"));
        assert_eq!(item["pinned"], serde_json::json!(true));
        assert_eq!(item["openCount"], serde_json::json!(7));
        assert_eq!(item["addedAt"], serde_json::json!(100));
        assert!(dir.join("bookmarks.json.bak").is_file());

        let _ = std::fs::remove_dir_all(dir);
    }
}
