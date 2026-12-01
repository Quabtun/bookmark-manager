//! SQLite 连接管理：WAL + 读连接池 + 内存缓存。
//!
//! 并发模型：
//! - **单写连接**（`Mutex<Connection>`）：所有写操作串行化，配合显式事务，
//!   从根上消除 JSON 时代的「并发读改写丢更新」。
//! - **读连接池**：WAL 允许读与写并行，N 个只读连接轮询，互不阻塞。
//! - **内存缓存**：分类树与设置是每次首屏必读、且极少变化的小数据，
//!   读路径直接走缓存；任何写操作都会使对应缓存失效。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};
use std::time::Duration;

use rusqlite::{Connection, Transaction};
use serde_json::Value;

pub mod bookmarks;
pub mod categories;
pub mod defaults;
pub mod kv;
pub mod legacy;
pub mod snapshots;
pub mod tags;

const SCHEMA: &str = include_str!("schema.sql");
const SCHEMA_VERSION: i64 = 4;

/// 版本化 schema 迁移步骤：`(目标版本, SQL)`，按版本升序执行。
/// 新版本只需追加条目，旧库打开时自动补齐；幂等要求由 SQL 自身保证。
const MIGRATIONS: &[(i64, &str)] = &[
    // 4 及以前的表结构由 schema.sql 的 IF NOT EXISTS 保证，无需额外步骤。
];

fn apply_migrations(conn: &Connection, from_version: i64) -> Result<(), String> {
    for (version, sql) in MIGRATIONS {
        if from_version < *version {
            conn.execute_batch(sql)
                .map_err(|e| format!("执行 schema 迁移 v{version} 失败: {e}"))?;
        }
    }
    Ok(())
}
/// 读连接数：桌面端并发 invoke 通常不超过这个量级，再多只是浪费句柄。
const READERS: usize = 3;

/// 进程内缓存（只缓存小数据，书签本身永远走分页查询）。
#[derive(Default)]
pub struct Cache {
    pub categories: Option<Vec<Value>>,
    pub settings: Option<Value>,
    /// 缓存代次：读路径落缓存前比对，防止旧读把新数据覆盖回缓存。
    pub generation: u64,
}

pub struct Db {
    path: PathBuf,
    dir: PathBuf,
    write: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next: AtomicUsize,
    cache: RwLock<Cache>,
}

impl Db {
    /// 打开（必要时创建）数据库，并完成 schema 初始化与旧数据迁移。
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("创建数据目录失败 {}: {e}", dir.display()))?;
        let path = dir.join("bookmarks.db");
        let write = connect(&path)?;
        write
            .execute_batch(SCHEMA)
            .map_err(|e| format!("初始化数据库 Schema 失败: {e}"))?;
        let version: i64 = write
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap_or(0);
        if version < SCHEMA_VERSION {
            apply_migrations(&write, version)?;
            write
                .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
                .map_err(|e| format!("写入 Schema 版本失败: {e}"))?;
        }

        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            readers.push(Mutex::new(connect(&path)?));
        }

        let db = Self {
            path,
            dir: dir.to_path_buf(),
            write: Mutex::new(write),
            readers,
            next: AtomicUsize::new(0),
            cache: RwLock::new(Cache::default()),
        };

        // 旧 JSON 数据一次性导入（导入完成后原文件改名备份，绝不重复导入）。
        legacy::import_if_needed(&db)?;
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 取写连接（持锁期间不得跨 `.await`）。
    pub fn write(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.write.lock().map_err(|e| format!("写连接锁失败: {e}"))
    }

    /// 取一个读连接（轮询）。
    pub fn read(&self) -> Result<MutexGuard<'_, Connection>, String> {
        let index = self.next.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        self.readers[index]
            .lock()
            .map_err(|e| format!("读连接锁失败: {e}"))
    }

    /// 在单个事务里执行写操作；闭包返回 `Err` 自动回滚。
    pub fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T, String>) -> Result<T, String> {
        let mut conn = self.write()?;
        let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
        match f(&tx) {
            Ok(value) => {
                tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
                // 提交后立即在写锁仍被持有的临界区内失效缓存并递增代次，
                // 阻断并发旧读把过期快照回填到缓存。
                self.invalidate_all_caches();
                Ok(value)
            }
            Err(err) => {
                let _ = tx.rollback();
                Err(err)
            }
        }
    }

    pub fn cache_read(&self) -> Result<std::sync::RwLockReadGuard<'_, Cache>, String> {
        self.cache.read().map_err(|e| format!("缓存读锁失败: {e}"))
    }

    pub fn cache_write(&self) -> Result<std::sync::RwLockWriteGuard<'_, Cache>, String> {
        self.cache.write().map_err(|e| format!("缓存写锁失败: {e}"))
    }

    pub fn cache_generation(&self) -> u64 {
        self.cache_read().map(|cache| cache.generation).unwrap_or(0)
    }

    /// 写事务提交后调用：在写锁内清空缓存并递增代次，阻断旧读回填。
    pub fn invalidate_all_caches(&self) {
        if let Ok(mut cache) = self.cache_write() {
            cache.generation = cache.generation.wrapping_add(1);
            cache.categories = None;
            cache.settings = None;
        }
    }

    pub fn invalidate_settings(&self) {
        if let Ok(mut cache) = self.cache_write() {
            cache.generation = cache.generation.wrapping_add(1);
            cache.settings = None;
        }
    }

    /// 读路径回填缓存：仅当代次未变化时写入，避免旧读覆盖新数据。
    pub fn store_categories_if_fresh(&self, items: Vec<Value>, observed: u64) {
        if let Ok(mut cache) = self.cache_write() {
            if cache.generation == observed {
                cache.categories = Some(items);
            }
        }
    }

    pub fn store_settings_if_fresh(&self, value: Value, observed: u64) {
        if let Ok(mut cache) = self.cache_write() {
            if cache.generation == observed {
                cache.settings = Some(value);
            }
        }
    }
}

/// 建立一个带统一 PRAGMA 的连接。
fn connect(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("打开数据库失败 {}: {e}", path.display()))?;
    conn.busy_timeout(Duration::from_millis(5_000))
        .map_err(|e| format!("设置 busy_timeout 失败: {e}"))?;
    // WAL：读写并行 + 崩溃安全；foreign_keys：级联删除生效。
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -20000;
         PRAGMA mmap_size = 134217728;",
    )
    .map_err(|e| format!("设置数据库 PRAGMA 失败: {e}"))?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("bm-db-{tag}-{}-{}", std::process::id(), seq));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir
    }

    /// 冷启动关键路径：打开库 + 建表 + 首次种子数据，必须远低于 300ms。
    #[test]
    fn cold_open_is_under_300ms() {
        let dir = temp_dir("cold");
        let start = std::time::Instant::now();
        let db = Db::open(&dir).expect("打开数据库失败");
        let elapsed = start.elapsed();
        eprintln!("[cold-open] {:?}", elapsed);
        // 300ms 指标以 release 构建为准；debug 下 SQLite 的 C 代码是 -O0，
        // 首帧冷启动会额外付出数百毫秒，因此放宽到 800ms 仅用于回归告警。
        let budget = if cfg!(debug_assertions) { 800 } else { 300 };
        assert!(
            elapsed.as_millis() < budget,
            "冷启动数据层耗时 {:?}，超过 {}ms 指标",
            elapsed,
            budget
        );
        // 分类与 WAL 必须就位
        let categories: i64 = db
            .read()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0))
            .unwrap();
        assert_eq!(categories, 9, "首次启动应写入 9 个默认分类");
        let mode: String = db
            .read()
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 旧 JSON 一次性迁移：数据完整、文件改名备份、重复打开不重复导入。
    #[test]
    fn legacy_json_imports_once() {
        let dir = temp_dir("legacy");
        std::fs::write(
            dir.join("categories.json"),
            json!([
                { "id": "cat-dev", "name": "开发", "tags": ["GitHub"], "order": 0, "parentId": null },
                { "id": "cat-sub", "name": "子分类", "parentId": "cat-dev", "order": 1 }
            ])
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("bookmarks.json"),
            json!([
                { "id": "bm-1", "url": "https://a.example", "title": "A", "categoryId": "cat-dev", "tags": ["x"], "addedAt": 1, "createdAt": 1 },
                { "id": "bm-2", "url": "https://b.example", "title": "B", "categoryId": "cat-sub", "tags": [], "addedAt": 2, "createdAt": 2 }
            ])
            .to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("settings.json"), json!({ "theme": "dark", "dataDir": "" }).to_string())
            .unwrap();
        std::fs::write(
            dir.join("snapshots.json"),
            json!([{ "id": "snap-1", "name": "旧快照", "kind": "manual", "count": 1, "mapping": { "bm-1": "cat-dev" }, "createdAt": 1 }])
                .to_string(),
        )
        .unwrap();

        let db = Db::open(&dir).expect("打开数据库失败");
        let all = super::bookmarks::list_all(&db).unwrap();
        assert_eq!(all.as_array().map(|a| a.len()), Some(2), "两条书签都应导入");
        let cats = super::categories::list(&db).unwrap();
        assert_eq!(cats.len(), 2);
        let settings = super::kv::settings(&db).unwrap();
        assert_eq!(settings["theme"], json!("dark"));
        assert_eq!(
            super::snapshots::list(&db).unwrap().as_array().map(|a| a.len()),
            Some(1)
        );
        // 原文件必须改名备份，不能留在原位被二次导入
        assert!(!dir.join("bookmarks.json").exists());
        assert!(!dir.join("settings.json").exists());
        drop(db);

        let again = Db::open(&dir).expect("二次打开失败");
        let all = super::bookmarks::list_all(&again).unwrap();
        assert_eq!(all.as_array().map(|a| a.len()), Some(2), "不得重复导入");
        drop(again);
        let _ = std::fs::remove_dir_all(dir);
    }
}
