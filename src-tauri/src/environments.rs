//! 书签环境注册表与物理独立环境数据库。
//!
//! 模型：
//! - `root_dir/bookmarks.db` 永远是 `default` 环境，同时承载全局设置与凭证；
//! - 其他环境使用 `root_dir/envs/<env_id>/bookmarks.db`，书签/分类/标签/FTS/
//!   离线正文/快照/保险箱/任务断点完全独立；
//! - 媒体缓存（favicons/previews）与加密密钥固定放在 `root_dir`，跨环境共享。
//!
//! 本模块只做“纯数据 + 文件系统”的工作，不依赖 `AppState`，便于单元测试。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, Db};
use crate::util::gen_id;

pub const DEFAULT_ENV_ID: &str = "default";
const REGISTRY_FILE: &str = "environments.json";
const ENVS_DIR: &str = "envs";
const LEGACY_KEY: &str = "category-environments";
const LEGACY_BAK: &str = "category-environments:legacy-bak";
const VAULT_META_KEY: &str = "vault:meta";

const DEFAULT_COLOR: &str = "#2563eb";
const DEFAULT_ICON: &str = "layers";
const DEFAULT_NAME: &str = "默认环境";
const DEFAULT_DESC: &str = "主书签库";

// ---------------------------------------------------------------------------
// 注册表
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvMeta {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub migrated_from_legacy: bool,
}

fn default_color() -> String {
    DEFAULT_COLOR.to_string()
}

fn default_icon() -> String {
    DEFAULT_ICON.to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvRegistry {
    #[serde(default = "registry_version")]
    pub version: u32,
    #[serde(default = "default_env_id")]
    pub current_env_id: String,
    #[serde(default)]
    pub environments: Vec<EnvMeta>,
}

fn registry_version() -> u32 {
    2
}

fn default_env_id() -> String {
    DEFAULT_ENV_ID.to_string()
}

impl Default for EnvRegistry {
    fn default() -> Self {
        Self {
            version: 2,
            current_env_id: DEFAULT_ENV_ID.to_string(),
            environments: vec![default_meta()],
        }
    }
}

impl EnvRegistry {
    pub fn find(&self, id: &str) -> Option<&EnvMeta> {
        self.environments.iter().find(|env| env.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut EnvMeta> {
        self.environments.iter_mut().find(|env| env.id == id)
    }

    /// 原子写回注册表：先写 `.tmp` 再 rename，避免中途崩溃留下半份 JSON。
    pub fn save(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|e| format!("创建数据目录失败: {e}"))?;
        let target = root.join(REGISTRY_FILE);
        let tmp = root.join(format!("{REGISTRY_FILE}.tmp"));
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化环境注册表失败: {e}"))?;
        std::fs::write(&tmp, text).map_err(|e| format!("写入环境注册表失败: {e}"))?;
        std::fs::rename(&tmp, &target).map_err(|e| format!("替换环境注册表失败: {e}"))
    }
}

fn default_meta() -> EnvMeta {
    let now = kv::now_millis();
    EnvMeta {
        id: DEFAULT_ENV_ID.to_string(),
        name: DEFAULT_NAME.to_string(),
        color: DEFAULT_COLOR.to_string(),
        icon: DEFAULT_ICON.to_string(),
        description: DEFAULT_DESC.to_string(),
        created_at: now,
        last_used_at: now,
        migrated_from_legacy: false,
    }
}

/// 只读注册表（不触发迁移），供事件/备份等轻量场景使用。
pub fn read_registry(root: &Path) -> Option<EnvRegistry> {
    let text = std::fs::read_to_string(root.join(REGISTRY_FILE)).ok()?;
    serde_json::from_str::<EnvRegistry>(&text).ok()
}

fn ensure_default_meta(registry: &mut EnvRegistry) -> bool {
    if registry.find(DEFAULT_ENV_ID).is_some() {
        return false;
    }
    let mut meta = default_meta();
    if let Some(first) = registry.environments.first() {
        meta.created_at = first.created_at;
        meta.last_used_at = first.last_used_at;
    }
    registry.environments.insert(0, meta);
    true
}

/// 启动或首次访问时加载注册表；不存在则创建，并执行一次旧 KV 迁移。
pub fn load_or_init(root: &Path, root_db: &Db) -> Result<EnvRegistry, String> {
    let path = root.join(REGISTRY_FILE);
    let parsed = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<EnvRegistry>(&text).ok());
    let fresh = parsed.is_none();
    let mut registry = parsed.unwrap_or_default();
    if registry.environments.is_empty() {
        registry = EnvRegistry::default();
    }
    let mut changed = ensure_default_meta(&mut registry);
    // 防御被手工篡改的注册表：拒绝非法 ID 与重复项，避免任何路径穿越。
    let before = registry.environments.len();
    let mut seen: HashSet<String> = HashSet::new();
    registry.environments.retain(|meta| {
        let allowed = meta.id == DEFAULT_ENV_ID || is_safe_env_id(&meta.id);
        allowed && seen.insert(meta.id.clone())
    });
    if registry.environments.len() != before {
        changed = true;
    }
    if registry.find(DEFAULT_ENV_ID).is_none() {
        ensure_default_meta(&mut registry);
        changed = true;
    }
    // 新注册表或「迁移中断但尚未存档」时执行一次；已存档则绝不重复迁移。
    let legacy_pending = kv::get(root_db, LEGACY_KEY).ok().flatten().is_some()
        && kv::get(root_db, LEGACY_BAK).ok().flatten().is_none();
    if (fresh || legacy_pending) && migrate_legacy(root, root_db, &mut registry)? {
        changed = true;
    }
    let current_valid = registry.find(&registry.current_env_id).is_some();
    if !current_valid {
        registry.current_env_id = DEFAULT_ENV_ID.to_string();
        changed = true;
    }
    registry.version = 2;
    if changed || fresh {
        registry.save(root)?;
    }
    Ok(registry)
}

// ---------------------------------------------------------------------------
// 环境 ID / 目录安全
// ---------------------------------------------------------------------------

/// 环境 ID 仅允许 `[a-z0-9_-]`，禁止 `.` / `..` / 路径分隔符。
pub fn is_safe_env_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id != "."
        && id != ".."
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn new_env_id() -> String {
    gen_id("env")
}

pub fn env_dir(root: &Path, env_id: &str) -> Result<PathBuf, String> {
    if env_id == DEFAULT_ENV_ID {
        return Ok(root.to_path_buf());
    }
    if !is_safe_env_id(env_id) {
        return Err("环境 ID 非法".to_string());
    }
    Ok(root.join(ENVS_DIR).join(env_id))
}

/// 删除物理环境目录：只允许 `<root>/envs/<id>` 的直接子目录。
pub fn delete_env_dir(root: &Path, env_id: &str) -> Result<(), String> {
    if env_id == DEFAULT_ENV_ID {
        return Err("默认环境不可删除".to_string());
    }
    let target = env_dir(root, env_id)?;
    let env_root = root.join(ENVS_DIR);
    if !target.exists() {
        return Ok(());
    }
    let canon_root = env_root
        .canonicalize()
        .map_err(|e| format!("解析环境根目录失败: {e}"))?;
    let canon_target = target
        .canonicalize()
        .map_err(|e| format!("解析环境目录失败: {e}"))?;
    if canon_target.parent() != Some(canon_root.as_path()) {
        return Err("环境目录越界，拒绝删除".to_string());
    }
    // Windows 上 SQLite/WAL 句柄释放存在毫秒级延迟：ERROR_SHARING_VIOLATION 时短暂重试
    let mut last_error = String::new();
    for attempt in 0..5 {
        match std::fs::remove_dir_all(&canon_target) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_error = err.to_string();
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            }
        }
    }
    Err(format!("删除环境目录失败: {last_error}"))
}

/// 删除前的业务校验（纯函数，便于单元测试）。
pub fn ensure_deletable(registry: &EnvRegistry, active_env_id: &str, env_id: &str) -> Result<(), String> {
    if env_id == DEFAULT_ENV_ID {
        return Err("默认环境不可删除".to_string());
    }
    if !is_safe_env_id(env_id) {
        return Err("环境 ID 非法".to_string());
    }
    if registry.environments.len() <= 1 {
        return Err("至少保留一个环境".to_string());
    }
    if registry.find(env_id).is_none() {
        return Err("环境不存在".to_string());
    }
    if env_id == active_env_id || env_id == registry.current_env_id {
        return Err("不能删除当前活跃环境".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 打开 / 克隆 / 转移
// ---------------------------------------------------------------------------

/// 解析目标环境的 Db：default 直接复用传入的 root_db。
pub fn resolve_env_db(root: &Path, root_db: &std::sync::Arc<Db>, env_id: &str) -> Result<std::sync::Arc<Db>, String> {
    if env_id == DEFAULT_ENV_ID {
        return Ok(root_db.clone());
    }
    let dir = env_dir(root, env_id)?;
    if !dir.join("bookmarks.db").exists() {
        return Err("环境数据库不存在".to_string());
    }
    Ok(std::sync::Arc::new(Db::open(&dir)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateMode {
    Empty,
    Structure,
    Mirror,
}

impl CreateMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "empty" => Some(Self::Empty),
            "structure" => Some(Self::Structure),
            "mirror" => Some(Self::Mirror),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CreateSpec {
    pub name: String,
    pub color: String,
    pub icon: String,
    pub description: String,
    pub mode: CreateMode,
    pub with_default_categories: bool,
}

impl CreateSpec {
    pub fn normalized(name: &str, mode: CreateMode) -> Self {
        Self {
            name: name.trim().to_string(),
            color: DEFAULT_COLOR.to_string(),
            icon: DEFAULT_ICON.to_string(),
            description: String::new(),
            mode,
            with_default_categories: false,
        }
    }
}

pub fn valid_color(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return true;
    }
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// 创建物理独立环境库；`source` 仅在 structure / mirror 模式需要。
pub fn create_environment(root: &Path, spec: &CreateSpec, source: Option<&Db>) -> Result<EnvMeta, String> {
    let name = spec.name.trim();
    if name.is_empty() {
        return Err("环境名称不能为空".to_string());
    }
    if name.chars().count() > 120 {
        return Err("环境名称过长".to_string());
    }
    if !valid_color(&spec.color) {
        return Err("主题色格式无效".to_string());
    }
    if spec.mode != CreateMode::Empty && source.is_none() {
        return Err("缺少源环境".to_string());
    }

    let env_id = new_env_id();
    let dir = env_dir(root, &env_id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建环境目录失败: {e}"))?;
    let target = Db::open(&dir)?;

    match spec.mode {
        CreateMode::Empty => {
            if !spec.with_default_categories {
                categories::replace_all(&target, &[])?;
            }
        }
        CreateMode::Structure => {
            let source = source.ok_or_else(|| "缺少源环境".to_string())?;
            let cats = categories::list(source)?;
            categories::replace_all(&target, &cats)?;
        }
        CreateMode::Mirror => {
            let source = source.ok_or_else(|| "缺少源环境".to_string())?;
            mirror_from(source, &target)?;
        }
    }
    sync_empty_category_marker(&target)?;

    let now = kv::now_millis();
    Ok(EnvMeta {
        id: env_id,
        name: name.to_string(),
        color: if spec.color.trim().is_empty() {
            DEFAULT_COLOR.to_string()
        } else {
            spec.color.trim().to_string()
        },
        icon: if spec.icon.trim().is_empty() {
            DEFAULT_ICON.to_string()
        } else {
            spec.icon.trim().to_string()
        },
        description: spec.description.trim().to_string(),
        created_at: now,
        last_used_at: now,
        migrated_from_legacy: false,
    })
}

/// 保证「空分类」环境在下次打开时不会被自动补回 9 个默认分类。
fn sync_empty_category_marker(target: &Db) -> Result<(), String> {
    let key = crate::db::legacy::NO_DEFAULT_CATEGORIES_KEY;
    if categories::list(target)?.is_empty() {
        kv::set(target, key, &json!(true))
    } else {
        let conn = target.write()?;
        conn.execute("DELETE FROM kv WHERE key = ?1", params![key])
            .map_err(|e| format!("清理空分类标记失败: {e}"))?;
        drop(conn);
        target.invalidate_all_caches();
        Ok(())
    }
}

/// 完整镜像：分类树 + 书签（tags/状态/extra）+ 离线正文，并重建两套 FTS。
/// 保险箱密文不迁移，避免目标环境缺少密钥导致不可解密的数据残留。
fn mirror_from(source: &Db, target: &Db) -> Result<(), String> {
    let cats = categories::list(source)?;
    categories::replace_all(target, &cats)?;
    let all = bookmarks::list_all(source)?;
    let items = all.as_array().cloned().unwrap_or_default();
    if !items.is_empty() {
        bookmarks::save_all(target, &items)?;
    }
    let articles = article_rows(source, None)?;
    target.with_tx(|tx| {
        tx.execute("DELETE FROM article_contents", [])
            .map_err(|e| format!("清理目标正文失败: {e}"))?;
        tx.execute("DELETE FROM article_fts", [])
            .map_err(|e| format!("清理目标正文索引失败: {e}"))?;
        for article in &articles {
            insert_article_tx(tx, article)?;
        }
        Ok(())
    })
}

fn article_rows(source: &Db, ids: Option<&HashSet<String>>) -> Result<Vec<Value>, String> {
    let conn = source.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra
               FROM article_contents",
        )
        .map_err(|e| format!("读取离线正文失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "bookmark_id": row.get::<_, String>(0)?,
                "url": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "excerpt": row.get::<_, String>(3)?,
                "content": row.get::<_, String>(4)?,
                "word_count": row.get::<_, i64>(5)?,
                "fetched_at": row.get::<_, i64>(6)?,
                "extra": row.get::<_, String>(7)?,
            }))
        })
        .map_err(|e| format!("读取离线正文失败: {e}"))?;
    let mut out = Vec::new();
    for row in rows.flatten() {
        if let Some(ids) = ids {
            let keep = row
                .get("bookmark_id")
                .and_then(|v| v.as_str())
                .map(|id| ids.contains(id))
                .unwrap_or(false);
            if !keep {
                continue;
            }
        }
        out.push(row);
    }
    Ok(out)
}

fn article_for(source: &Db, bookmark_id: &str) -> Result<Option<Value>, String> {
    let conn = source.read()?;
    conn.query_row(
        "SELECT bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra
           FROM article_contents WHERE bookmark_id = ?1",
        params![bookmark_id],
        |row| {
            Ok(json!({
                "bookmark_id": row.get::<_, String>(0)?,
                "url": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "excerpt": row.get::<_, String>(3)?,
                "content": row.get::<_, String>(4)?,
                "word_count": row.get::<_, i64>(5)?,
                "fetched_at": row.get::<_, i64>(6)?,
                "extra": row.get::<_, String>(7)?,
            }))
        },
    )
    .optional()
    .map_err(|e| format!("读取离线正文失败: {e}"))
}

fn insert_article_tx(tx: &rusqlite::Transaction<'_>, article: &Value) -> Result<(), String> {
    let bookmark_id = article.get("bookmark_id").and_then(|v| v.as_str()).unwrap_or("");
    let title = article.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let content = article.get("content").and_then(|v| v.as_str()).unwrap_or("");
    if bookmark_id.is_empty() {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO article_contents(bookmark_id,url,title,excerpt,content,word_count,fetched_at,extra)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(bookmark_id) DO UPDATE SET
            url=excluded.url, title=excluded.title, excerpt=excluded.excerpt,
            content=excluded.content, word_count=excluded.word_count,
            fetched_at=excluded.fetched_at, extra=excluded.extra",
        params![
            bookmark_id,
            article.get("url").and_then(|v| v.as_str()).unwrap_or(""),
            title,
            article.get("excerpt").and_then(|v| v.as_str()).unwrap_or(""),
            content,
            article.get("word_count").and_then(|v| v.as_i64()).unwrap_or(0),
            article.get("fetched_at").and_then(|v| v.as_i64()).unwrap_or(0),
            article.get("extra").and_then(|v| v.as_str()).unwrap_or("{}"),
        ],
    )
    .map_err(|e| format!("写入离线正文失败: {e}"))?;
    tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", params![bookmark_id])
        .map_err(|e| format!("清理正文索引失败: {e}"))?;
    tx.execute(
        "INSERT INTO article_fts(bookmark_id,title,content) VALUES(?1,?2,?3)",
        params![bookmark_id, title, content],
    )
    .map_err(|e| format!("重建正文索引失败: {e}"))?;
    Ok(())
}

/// 跨环境复制 / 移动书签（含标签与离线正文）。
pub fn transfer_bookmarks(
    source: &Db,
    target: &Db,
    ids: &[String],
    mode: &str,
    target_category_id: Option<&str>,
) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    if mode != "copy" && mode != "move" {
        return Err("转移模式只能是 copy 或 move".to_string());
    }
    let mut selected: Vec<Value> = bookmarks::list_all(source)?
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|item| {
            item.get("id")
                .and_then(|v| v.as_str())
                .map(|id| ids.iter().any(|wanted| wanted == id))
                .unwrap_or(false)
        })
        .collect();
    if selected.is_empty() {
        return Ok(0);
    }

    let target_categories: HashSet<String> = categories::list(target)?
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    // 显式传入空字符串表示「强制未分类」；None 表示保留原分类（若目标存在）
    let force_uncategorized = target_category_id == Some("");
    let mut articles: HashMap<String, Value> = HashMap::new();
    for item in &selected {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if !id.is_empty() {
            if let Some(article) = article_for(source, id)? {
                articles.insert(id.to_string(), article);
            }
        }
    }
    for item in selected.iter_mut() {
        let Some(map) = item.as_object_mut() else {
            continue;
        };
        let original_category = map
            .get("categoryId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let desired = if force_uncategorized {
            None
        } else {
            target_category_id
                .map(|s| s.to_string())
                .or(original_category)
        };
        let category = desired.filter(|id| target_categories.contains(id));
        map.insert(
            "categoryId".into(),
            category.clone().map(|id| json!(id)).unwrap_or(Value::Null),
        );
        if force_uncategorized {
            map.insert("manualCategoryId".into(), Value::Null);
            map.insert("manualSet".into(), json!(false));
        } else if target_category_id.is_some() {
            map.insert(
                "manualCategoryId".into(),
                category.clone().map(|id| json!(id)).unwrap_or(Value::Null),
            );
            map.insert("manualSet".into(), json!(category.is_some()));
        } else if category.is_none() {
            map.insert("manualCategoryId".into(), Value::Null);
            map.insert("manualSet".into(), json!(false));
        } else {
            let manual = map
                .get("manualCategoryId")
                .and_then(|v| v.as_str())
                .filter(|id| target_categories.contains(*id))
                .map(|s| s.to_string());
            map.insert(
                "manualCategoryId".into(),
                manual.map(|id| json!(id)).unwrap_or(Value::Null),
            );
            if map.get("manualCategoryId") == Some(&Value::Null) {
                map.insert("manualSet".into(), json!(false));
            }
        }
    }

    let transferred = selected.len();
    target.with_tx(|tx| {
        for item in &selected {
            let original_id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if original_id.is_empty() {
                continue;
            }
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM bookmarks WHERE id = ?1)",
                    params![original_id],
                    |row| row.get(0),
                )
                .unwrap_or(false);
            let mut bookmark = item.clone();
            let target_id = if exists {
                let new_id = gen_id("bm");
                if let Some(map) = bookmark.as_object_mut() {
                    map.insert("id".into(), json!(new_id));
                }
                new_id
            } else {
                original_id.clone()
            };
            bookmarks::upsert_tx(tx, &bookmark)?;
            if let Some(article) = articles.get(&original_id) {
                let mut article = article.clone();
                if let Some(map) = article.as_object_mut() {
                    map.insert("bookmark_id".into(), json!(target_id));
                }
                insert_article_tx(tx, &article)?;
            }
        }
        Ok(())
    })?;

    if mode == "move" {
        bookmarks::delete_batch(source, ids)?;
    }
    Ok(transferred)
}

// ---------------------------------------------------------------------------
// 旧 KV 迁移
// ---------------------------------------------------------------------------

fn legacy_env_bookmarks(root_db: &Db, env: &Value) -> Result<Vec<Value>, String> {
    let Some(mappings) = env.get("bookmarkMappings").and_then(|v| v.as_object()) else {
        return Ok(Vec::new());
    };
    if mappings.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id: HashMap<String, Value> = HashMap::new();
    for item in bookmarks::list_all(root_db)?
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            by_id.insert(id.to_string(), item);
        }
    }
    let mut out = Vec::new();
    for (bookmark_id, mapping) in mappings {
        let Some(mut bookmark) = by_id.remove(bookmark_id) else {
            continue;
        };
        let (category, manual) = match mapping {
            Value::String(text) => (Some(text.clone()), false),
            Value::Object(map) => (
                map.get("categoryId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                map.get("manualSet").and_then(|v| v.as_bool()).unwrap_or(false),
            ),
            _ => continue,
        };
        let Some(category) = category else {
            continue;
        };
        if let Some(map) = bookmark.as_object_mut() {
            map.insert("categoryId".into(), json!(category.clone()));
            map.insert(
                "manualCategoryId".into(),
                if manual { json!(category) } else { Value::Null },
            );
            map.insert("manualSet".into(), json!(manual));
        }
        out.push(bookmark);
    }
    Ok(out)
}

/// 把旧 `kv["category-environments"]` 无损升级为独立环境库。
/// 返回是否执行了迁移；旧 KV 会改名存档，绝不重复迁移。
fn migrate_legacy(root: &Path, root_db: &Db, registry: &mut EnvRegistry) -> Result<bool, String> {
    let Some(doc) = kv::get(root_db, LEGACY_KEY).ok().flatten() else {
        return Ok(false);
    };
    let Some(legacy_envs) = doc.get("environments").and_then(|v| v.as_array()).cloned() else {
        return Ok(false);
    };
    let default_legacy_name = legacy_envs
        .iter()
        .find(|env| env.get("name").and_then(|v| v.as_str()) == Some(DEFAULT_NAME))
        .or_else(|| legacy_envs.first())
        .and_then(|env| env.get("name").and_then(|v| v.as_str()))
        .filter(|name| !name.trim().is_empty())
        .map(|s| s.to_string());
    if let Some(name) = default_legacy_name {
        if let Some(meta) = registry.find_mut(DEFAULT_ENV_ID) {
            meta.name = name;
        }
    }

    for (index, env) in legacy_envs.iter().enumerate() {
        let name = env
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let is_default = name == DEFAULT_NAME
            || env.get("id").and_then(|v| v.as_str()) == Some(DEFAULT_ENV_ID)
            || (index == 0
                && legacy_envs
                    .iter()
                    .all(|item| item.get("name").and_then(|v| v.as_str()) != Some(DEFAULT_NAME)));
        if is_default {
            continue;
        }
        let env_name = if name.is_empty() {
            format!("旧环境 {}", index + 1)
        } else {
            name
        };
        let new_id = new_env_id();
        let dir = env_dir(root, &new_id)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建旧环境目录失败: {e}"))?;
        let target = Db::open(&dir)?;
        if let Some(cats) = env.get("categories").and_then(|v| v.as_array()) {
            categories::replace_all(&target, cats)?;
        }
        sync_empty_category_marker(&target)?;
        let items = legacy_env_bookmarks(root_db, env)?;
        if !items.is_empty() {
            bookmarks::save_all(&target, &items)?;
            let ids: HashSet<String> = items
                .iter()
                .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .collect();
            let articles = article_rows(root_db, Some(&ids))?;
            target.with_tx(|tx| {
                for article in &articles {
                    insert_article_tx(tx, article)?;
                }
                Ok(())
            })?;
        }
        let now = kv::now_millis();
        registry.environments.push(EnvMeta {
            id: new_id,
            name: env_name,
            color: env
                .get("color")
                .and_then(|v| v.as_str())
                .filter(|value| valid_color(value))
                .map(|s| s.to_string())
                .unwrap_or_else(|| DEFAULT_COLOR.to_string()),
            icon: env
                .get("icon")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| DEFAULT_ICON.to_string()),
            description: env
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            created_at: env.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(now),
            last_used_at: now,
            migrated_from_legacy: true,
        });
    }

    kv::set(root_db, LEGACY_BAK, &doc)?;
    let conn = root_db.write()?;
    conn.execute("DELETE FROM kv WHERE key = ?1", params![LEGACY_KEY])
        .map_err(|e| format!("归档旧环境文档失败: {e}"))?;
    root_db.invalidate_all_caches();
    Ok(true)
}

// ---------------------------------------------------------------------------
// 统计
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvStats {
    pub bookmark_count: i64,
    pub category_count: i64,
    pub recycled_count: i64,
    pub db_size_bytes: u64,
    pub vault_locked: bool,
}

fn db_size(db_path: &Path) -> u64 {
    let mut total = std::fs::metadata(db_path).map(|meta| meta.len()).unwrap_or(0);
    for suffix in ["-wal", "-shm"] {
        let path = PathBuf::from(format!("{}{suffix}", db_path.display()));
        total += std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    }
    total
}

fn vault_locked_from_meta(value: Option<Value>) -> bool {
    value
        .and_then(|doc| {
            doc.get("locked")
                .and_then(|v| v.as_bool())
                .or_else(|| doc.get("enabled").and_then(|v| v.as_bool()).map(|_| false))
        })
        .unwrap_or(false)
}

pub fn stats_for_db(db: &Db) -> Result<EnvStats, String> {
    let (bookmark_count, category_count, recycled_count) = {
        let conn = db.read()?;
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |row| row.get(0)).unwrap_or(0) };
        (
            count("SELECT COUNT(*) FROM bookmarks"),
            count("SELECT COUNT(*) FROM categories"),
            count("SELECT COUNT(*) FROM bookmarks WHERE recycled = 1"),
        )
    };
    let vault_locked = vault_locked_from_meta(kv::get(db, VAULT_META_KEY).ok().flatten());
    Ok(EnvStats {
        bookmark_count,
        category_count,
        recycled_count,
        db_size_bytes: db_size(db.path()),
        vault_locked,
    })
}

fn stats_for_path(db_path: &Path) -> Option<EnvStats> {
    if !db_path.exists() {
        return Some(EnvStats::default());
    }
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    // 其他环境的库可能正被写事务短暂占用：最多等 500ms，避免读到假 0
    let _ = conn.busy_timeout(std::time::Duration::from_millis(500));
    let count = |sql: &str| -> Option<i64> {
        conn.query_row(sql, [], |row| row.get(0)).ok()
    };
    let vault_meta = conn
        .query_row("SELECT value FROM kv WHERE key = ?1", params![VAULT_META_KEY], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    Some(EnvStats {
        bookmark_count: count("SELECT COUNT(*) FROM bookmarks")?,
        category_count: count("SELECT COUNT(*) FROM categories")?,
        recycled_count: count("SELECT COUNT(*) FROM bookmarks WHERE recycled = 1")?,
        db_size_bytes: db_size(db_path),
        vault_locked: vault_locked_from_meta(vault_meta),
    })
}

fn stats_cache() -> &'static Mutex<HashMap<PathBuf, (u128, EnvStats)>> {
    static CELL: OnceLock<Mutex<HashMap<PathBuf, (u128, EnvStats)>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn path_signature(db_path: &Path) -> u128 {
    let mut signature = 0u128;
    for path in [
        db_path.to_path_buf(),
        PathBuf::from(format!("{}-wal", db_path.display())),
        PathBuf::from(format!("{}-shm", db_path.display())),
    ] {
        if let Ok(meta) = std::fs::metadata(path) {
            let len = meta.len() as u128;
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            signature ^= len
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(modified);
        }
    }
    signature
}

pub fn cached_stats_for_path(db_path: &Path) -> EnvStats {
    let signature = path_signature(db_path);
    if let Ok(cache) = stats_cache().lock() {
        if let Some((cached_signature, stats)) = cache.get(db_path) {
            if *cached_signature == signature {
                return stats.clone();
            }
        }
    }
    // 瞬态失败（如 Windows 句柄占用）只返回默认值，不写入缓存，下次仍会重新查询
    match stats_for_path(db_path) {
        Some(stats) => {
            if let Ok(mut cache) = stats_cache().lock() {
                cache.insert(db_path.to_path_buf(), (signature, stats.clone()));
            }
            stats
        }
        None => EnvStats::default(),
    }
}

pub fn invalidate_stats(db_path: &Path) {
    if let Ok(mut cache) = stats_cache().lock() {
        cache.remove(db_path);
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_root(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bm-env-{tag}-{}-{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bookmark(id: &str, url: &str, category: Option<&str>, tags: &[&str]) -> Value {
        json!({
            "id": id,
            "url": url,
            "title": format!("标题 {id}"),
            "categoryId": category,
            "manualCategoryId": category,
            "manualSet": category.is_some(),
            "tags": tags,
            "addedAt": 1,
            "createdAt": 1,
            "updatedAt": 1
        })
    }

    fn insert_article(db: &Db, bookmark_id: &str, content: &str) {
        db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO article_contents(bookmark_id,url,title,excerpt,content,word_count,fetched_at,extra)
                 VALUES(?1,'https://example.com','标题','摘要',?2,10,1,'{}')",
                params![bookmark_id, content],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO article_fts(bookmark_id,title,content) VALUES(?1,'标题',?2)",
                params![bookmark_id, content],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .unwrap();
    }

    fn bookmark_count(db: &Db) -> i64 {
        let conn = db.read().unwrap();
        conn.query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn registry_save_replaces_existing_file_atomically() {
        let root = temp_root("registry");
        let mut registry = EnvRegistry::default();
        registry.save(&root).unwrap();
        registry
            .environments
            .push(EnvMeta {
                id: "env-1".into(),
                name: "第二环境".into(),
                color: DEFAULT_COLOR.into(),
                icon: DEFAULT_ICON.into(),
                description: String::new(),
                created_at: 1,
                last_used_at: 2,
                migrated_from_legacy: false,
            });
        registry.current_env_id = "env-1".into();
        registry.save(&root).unwrap();
        let loaded = read_registry(&root).expect("注册表应可重复覆盖写入");
        assert_eq!(loaded.current_env_id, "env-1");
        assert_eq!(loaded.environments.len(), 2);
        assert!(!root.join(format!("{REGISTRY_FILE}.tmp")).exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn empty_structure_and_mirror_are_physically_isolated() {
        let root = temp_root("modes");
        let root_db = Db::open(&root).unwrap();
        let source = bookmark("bm-root", "https://root.example", Some("cat-dev"), &["源"]);
        bookmarks::upsert(&root_db, &source).unwrap();
        insert_article(&root_db, "bm-root", "根环境正文");

        let empty = create_environment(
            &root,
            &CreateSpec {
                with_default_categories: false,
                ..CreateSpec::normalized("空白", CreateMode::Empty)
            },
            None,
        )
        .unwrap();
        let empty_db = Db::open(&env_dir(&root, &empty.id).unwrap()).unwrap();
        assert_eq!(bookmark_count(&empty_db), 0);
        assert_eq!(categories::list(&empty_db).unwrap().len(), 0);

        let seeded = create_environment(
            &root,
            &CreateSpec {
                with_default_categories: true,
                ..CreateSpec::normalized("默认分类", CreateMode::Empty)
            },
            None,
        )
        .unwrap();
        let seeded_db = Db::open(&env_dir(&root, &seeded.id).unwrap()).unwrap();
        assert_eq!(bookmark_count(&seeded_db), 0);
        assert_eq!(categories::list(&seeded_db).unwrap().len(), 9);

        let structure = create_environment(
            &root,
            &CreateSpec::normalized("结构", CreateMode::Structure),
            Some(&root_db),
        )
        .unwrap();
        let structure_db = Db::open(&env_dir(&root, &structure.id).unwrap()).unwrap();
        assert_eq!(bookmark_count(&structure_db), 0);
        assert_eq!(
            categories::list(&structure_db).unwrap().len(),
            categories::list(&root_db).unwrap().len()
        );

        let mirror = create_environment(
            &root,
            &CreateSpec::normalized("镜像", CreateMode::Mirror),
            Some(&root_db),
        )
        .unwrap();
        let mirror_db = Db::open(&env_dir(&root, &mirror.id).unwrap()).unwrap();
        assert_eq!(bookmark_count(&mirror_db), 1);
        let mirrored = bookmarks::list_all(&mirror_db).unwrap();
        assert_eq!(mirrored[0]["tags"], json!(["源"]));
        let article: String = mirror_db
            .read()
            .unwrap()
            .query_row(
                "SELECT content FROM article_contents WHERE bookmark_id='bm-root'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(article, "根环境正文");
        let fts: i64 = mirror_db
            .read()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM article_fts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fts, 1);

        // 环境 A 的增删改查不影响 B 与默认库
        bookmarks::upsert(&empty_db, &bookmark("bm-empty", "https://empty.example", None, &[]))
            .unwrap();
        assert_eq!(bookmark_count(&empty_db), 1);
        assert_eq!(bookmark_count(&structure_db), 0);
        assert_eq!(bookmark_count(&mirror_db), 1);
        assert_eq!(bookmark_count(&root_db), 1);
        drop((empty_db, structure_db, mirror_db, root_db));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn transfer_copy_and_move_keep_tags_and_articles() {
        let root = temp_root("transfer");
        let root_db = Db::open(&root).unwrap();
        let source = bookmark("bm-1", "https://one.example", Some("cat-dev"), &["a", "b"]);
        bookmarks::upsert(&root_db, &source).unwrap();
        insert_article(&root_db, "bm-1", "可搬运正文");

        let env = create_environment(
            &root,
            &CreateSpec {
                with_default_categories: false,
                ..CreateSpec::normalized("目标", CreateMode::Empty)
            },
            None,
        )
        .unwrap();
        let target = Db::open(&env_dir(&root, &env.id).unwrap()).unwrap();
        categories::replace_all(
            &target,
            &[json!({ "id": "cat-target", "name": "目标分类", "parentId": null, "order": 0 })],
        )
        .unwrap();

        let ids = vec!["bm-1".to_string()];
        let copied = transfer_bookmarks(&root_db, &target, &ids, "copy", Some("cat-target")).unwrap();
        assert_eq!(copied, 1);
        assert_eq!(bookmark_count(&root_db), 1);
        let moved = bookmarks::list_all(&target).unwrap();
        assert_eq!(moved[0]["categoryId"], json!("cat-target"));
        assert_eq!(moved[0]["tags"], json!(["a", "b"]));
        let article: String = target
            .read()
            .unwrap()
            .query_row("SELECT content FROM article_contents WHERE bookmark_id='bm-1'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(article, "可搬运正文");

        // 再次 copy 同一书签：目标已存在同 ID，必须自动生成不冲突的新 ID
        transfer_bookmarks(&root_db, &target, &ids, "copy", None).unwrap();
        assert_eq!(bookmark_count(&target), 2);
        let ids_in_target: HashSet<String> = bookmarks::list_all(&target)
            .unwrap()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        assert_eq!(ids_in_target.len(), 2, "ID 冲突时必须重新生成");

        // move：目标保留，源删除（含 FTS / 正文）
        let source2 = bookmark("bm-2", "https://two.example", None, &["c"]);
        bookmarks::upsert(&root_db, &source2).unwrap();
        insert_article(&root_db, "bm-2", "第二篇");
        let moved_count =
            transfer_bookmarks(&root_db, &target, &["bm-2".to_string()], "move", None).unwrap();
        assert_eq!(moved_count, 1);
        assert_eq!(bookmark_count(&root_db), 1);
        assert_eq!(bookmark_count(&target), 3);
        let left: i64 = root_db
            .read()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM article_contents WHERE bookmark_id='bm-2'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop((root_db, target));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_kv_migrates_without_touching_default_db() {
        let root = temp_root("legacy");
        let root_db = Db::open(&root).unwrap();
        bookmarks::upsert(
            &root_db,
            &bookmark("bm-keep", "https://keep.example", Some("cat-dev"), &["保留"]),
        )
        .unwrap();
        bookmarks::upsert(&root_db, &bookmark("bm-old", "https://old.example", Some("cat-dev"), &[]))
            .unwrap();
        let legacy = json!({
            "currentEnvId": "01",
            "environments": [
                {
                    "id": "env-default",
                    "name": "默认环境",
                    "categories": categories::list(&root_db).unwrap(),
                    "bookmarkMappings": {}
                },
                {
                    "id": "01",
                    "name": "01",
                    "categories": [
                        { "id": "cat-legacy", "name": "旧分类", "parentId": null, "order": 0 }
                    ],
                    "bookmarkMappings": {
                        "bm-old": { "categoryId": "cat-legacy", "manualSet": true }
                    },
                    "createdAt": 7
                }
            ]
        });
        kv::set(&root_db, LEGACY_KEY, &legacy).unwrap();

        let registry = load_or_init(&root, &root_db).unwrap();
        assert_eq!(bookmark_count(&root_db), 2, "默认库书签绝不能丢失");
        assert!(registry.find(DEFAULT_ENV_ID).is_some());
        let migrated = registry
            .environments
            .iter()
            .find(|env| env.migrated_from_legacy)
            .expect("旧子环境应升级");
        assert_eq!(migrated.name, "01");
        let env_db = Db::open(&env_dir(&root, &migrated.id).unwrap()).unwrap();
        assert_eq!(bookmark_count(&env_db), 1);
        let cats = categories::list(&env_db).unwrap();
        assert!(cats.iter().any(|cat| cat["id"] == json!("cat-legacy")));
        let old = bookmarks::list_all(&env_db).unwrap();
        assert_eq!(old[0]["categoryId"], json!("cat-legacy"));
        assert_eq!(old[0]["manualSet"], json!(true));

        assert!(kv::get(&root_db, LEGACY_KEY).unwrap().is_none());
        assert!(kv::get(&root_db, LEGACY_BAK).unwrap().is_some());

        let again = load_or_init(&root, &root_db).unwrap();
        assert_eq!(
            again.environments.len(),
            registry.environments.len(),
            "注册表已存在时不得重复迁移"
        );
        drop((root_db, env_db));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn delete_rejects_default_active_and_traversal() {
        let root = temp_root("delete");
        let root_db = Db::open(&root).unwrap();
        let mut registry = EnvRegistry::default();
        let env = create_environment(
            &root,
            &CreateSpec {
                with_default_categories: false,
                ..CreateSpec::normalized("待删", CreateMode::Empty)
            },
            None,
        )
        .unwrap();
        registry.environments.push(env.clone());

        assert!(ensure_deletable(&registry, DEFAULT_ENV_ID, DEFAULT_ENV_ID).is_err());
        assert!(ensure_deletable(&registry, DEFAULT_ENV_ID, &env.id).is_ok());
        assert!(ensure_deletable(&registry, &env.id, &env.id).is_err());
        assert!(env_dir(&root, "../escape").is_err());
        assert!(env_dir(&root, "a/b").is_err());
        assert!(delete_env_dir(&root, DEFAULT_ENV_ID).is_err());

        let dir = env_dir(&root, &env.id).unwrap();
        std::fs::write(dir.join("bookmarks.db"), b"x").unwrap();
        delete_env_dir(&root, &env.id).unwrap();
        assert!(!dir.exists());
        assert!(ensure_deletable(&registry, DEFAULT_ENV_ID, "missing").is_err());
        drop(root_db);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolve_default_shares_root_and_custom_reads_own_db() {
        let root = temp_root("resolve");
        let root_db = std::sync::Arc::new(Db::open(&root).unwrap());
        bookmarks::upsert(
            &root_db,
            &bookmark("bm-root", "https://root.example", None, &[]),
        )
        .unwrap();
        let env = create_environment(
            &root,
            &CreateSpec {
                with_default_categories: false,
                ..CreateSpec::normalized("独立", CreateMode::Empty)
            },
            None,
        )
        .unwrap();
        let env_db = Db::open(&env_dir(&root, &env.id).unwrap()).unwrap();
        bookmarks::upsert(&env_db, &bookmark("bm-env", "https://env.example", None, &[])).unwrap();
        categories::replace_all(
            &env_db,
            &[json!({ "id": "cat-env", "name": "环境分类", "parentId": null, "order": 0 })],
        )
        .unwrap();
        kv::set(&root_db, "secure:credentials", &json!({ "example.com": [] })).unwrap();

        let default = resolve_env_db(&root, &root_db, DEFAULT_ENV_ID).unwrap();
        assert!(std::sync::Arc::ptr_eq(&default, &root_db));
        let custom = resolve_env_db(&root, &root_db, &env.id).unwrap();
        assert_eq!(bookmark_count(&custom), 1);
        assert_eq!(custom.bookmarks_first_id(), "bm-env");
        let custom_cats = categories::list(&custom).unwrap();
        assert!(custom_cats.iter().any(|cat| cat["id"] == json!("cat-env")));
        // 全局设置与凭证只写 root_db，环境库不持有
        kv::save_settings(&root_db, &json!({ "theme": "dark" })).unwrap();
        assert_eq!(kv::settings(&root_db).unwrap()["theme"], json!("dark"));
        assert!(kv::get(&custom, kv::SETTINGS_KEY).unwrap().is_none());
        assert!(kv::get(&custom, "secure:credentials").unwrap().is_none());
        assert!(kv::get(&root_db, "secure:credentials").unwrap().is_some());

        // 注册表的 currentEnvId 决定启动/切换后打开哪个环境库
        let mut registry = EnvRegistry::default();
        registry.environments.push(env.clone());
        registry.current_env_id = env.id.clone();
        registry.save(&root).unwrap();
        let loaded = load_or_init(&root, &root_db).unwrap();
        assert_eq!(loaded.current_env_id, env.id);
        let switched = resolve_env_db(&root, &root_db, &loaded.current_env_id).unwrap();
        assert_eq!(bookmark_count(&switched), 1);
        assert_eq!(switched.bookmarks_first_id(), "bm-env");
        drop(switched);
        drop((env_db, custom, default));
        drop(root_db);
        let _ = std::fs::remove_dir_all(root);
    }

    trait FirstBookmark {
        fn bookmarks_first_id(&self) -> String;
    }

    impl FirstBookmark for Db {
        fn bookmarks_first_id(&self) -> String {
            let conn = self.read().unwrap();
            conn.query_row("SELECT id FROM bookmarks LIMIT 1", [], |row| row.get(0))
                .unwrap()
        }
    }
}
