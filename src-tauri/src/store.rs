//! Rust 存储核心：单一写入者 + 内存缓存。
//!
//! 不变式（阶段二方案 E）：
//! - **INV-1 单一写入者**：域被接管后，`bookmarks/categories/settings` 只由本模块写盘。
//! - **INV-2 磁盘即真相**：`set()` 在返回前完成「同步落盘 + 更新缓存」，故 `磁盘 == 缓存`。
//!   ⚠️ 该等式的适用范围**只到 Rust 自己的写入**：缓存优先读（`get()`），且仅在切换
//!   dataDir 时清空。进程生命周期内若**外部**改动了 JSON 文件（手改、云同步换文件），
//!   读路径仍会返回旧缓存，需重启才可见。这是「单一写入者」前提下的取舍：既然 Rust
//!   是唯一写入者，磁盘就不该有 Rust 之外的写入源。
//! - **INV-3 Node 只读镜像**：Node 侧 `loadXxx()` 保持 fs 读，读到的永远是最后一次写入的完整快照。
//!
//! 锁策略：
//! - 全部用 `std::sync::Mutex`，**临界区内不得出现 `.await`**；
//!   任何时刻都不会「持 paths 锁再去拿 cache 锁」之外的反向顺序，避免死锁。
//! - **域事务锁**（`lock_domain`）跨越整个「读 → 改 → 写」复合操作，由
//!   `cmds::owned_write` 持有。`get()` / `set()` **绝不能**自己去拿这把锁 ——
//!   复合操作持锁期间会调用它们，`std::sync::Mutex` 不可重入，会立刻自锁。
//!   唯一例外是 `patch()`：它本身就是复合操作，且只由宿主路径（`store.patch`）调用，
//!   不会被 `owned_write` 嵌套。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{json, Value};

use crate::jsonio;
use crate::models::{spread_merge, BmError, DomainFlags, Json, Kind};
use crate::paths::DataPaths;

/// 域 → 数据 的内存缓存。
pub type CacheMap = HashMap<Kind, Json>;

/// 每个域一把事务锁，用于跨越「读 → 改 → 写」整个复合操作。
///
/// 为什么需要它：`bm_call` 是 async 命令，并发的 invoke 会被运行时**并行调度**到不同
/// 线程；而 `get()` / `set()` 内部的锁都是**用完即放**，没有任何锁跨越「读 → 改 → 写」
/// 这一段。所以「处理器是同步的」**不等于**「复合操作是原子的」——N 个并发删除会各自
/// 基于同一份旧快照回写，最终只剩最后一次生效（丢更新），与阶段二的 B1 同一形状。
struct DomainLocks {
    bookmarks: Mutex<()>,
    categories: Mutex<()>,
    settings: Mutex<()>,
}

impl DomainLocks {
    fn new() -> Self {
        Self {
            bookmarks: Mutex::new(()),
            categories: Mutex::new(()),
            settings: Mutex::new(()),
        }
    }

    fn for_kind(&self, kind: Kind) -> &Mutex<()> {
        match kind {
            Kind::Bookmarks => &self.bookmarks,
            Kind::Categories => &self.categories,
            Kind::Settings => &self.settings,
        }
    }
}

/// 默认设置：与 `store.js::DEFAULT_SETTINGS` 逐字段一致。
fn default_settings() -> &'static Json {
    static CACHE: OnceLock<Json> = OnceLock::new();
    CACHE.get_or_init(|| {
        json!({
            "theme": "system",
            "defaultBrowser": { "preset": "system", "path": "" },
            "previewCacheLimitMB": 200,
            "geoip": {
                "cityMmdbPath": "",
                "asnMmdbPath": "",
                "allowOnlineFallback": true
            },
            "autoValidate": {
                "onStartup": false,
                "intervalDays": 7
            },
            "proxy": {
                "enabled": false,
                "host": "",
                "port": "",
                "type": "http",
                "username": "",
                "password": ""
            },
            "whois": {
                "onlineFallback": true
            },
            "backup": {
                "enabled": false,
                "intervalMinutes": 60,
                "dir": ""
            },
            "autoCheckUpdate": true,
            "silentDownload": false,
            "dataDir": ""
        })
    })
}

/// 默认分类：与 `store.js::DEFAULT_CATEGORIES` 逐字段一致。
fn default_categories() -> &'static Json {
    static CACHE: OnceLock<Json> = OnceLock::new();
    CACHE.get_or_init(|| {
        json!([
            { "id": "cat-dev",    "name": "开发", "icon": "💻", "color": "#3563ff", "order": 0, "parentId": null, "tags": ["GitHub", "开源", "编程", "前端", "后端", "API", "框架", "代码"] },
            { "id": "cat-design", "name": "设计", "icon": "🎨", "color": "#ec4899", "order": 1, "parentId": null, "tags": ["UI", "UX", "图标", "配色", "素材", "Figma", "Sketch", "灵感"] },
            { "id": "cat-study",  "name": "学习", "icon": "📚", "color": "#10b981", "order": 2, "parentId": null, "tags": ["教程", "课程", "文档", "百科", "考试", "笔记"] },
            { "id": "cat-tools",  "name": "工具", "icon": "🛠️", "color": "#f59e0b", "order": 3, "parentId": null, "tags": ["在线工具", "转换", "生成器", "下载", "效率", "网盘"] },
            { "id": "cat-social", "name": "社交", "icon": "💬", "color": "#06b6d4", "order": 4, "parentId": null, "tags": ["社区", "论坛", "微博", "Twitter", "Discord", "Telegram"] },
            { "id": "cat-news",   "name": "新闻", "icon": "📰", "color": "#ef4444", "order": 5, "parentId": null, "tags": ["资讯", "头条", "日报", "科技", "财经"] },
            { "id": "cat-shop",   "name": "购物", "icon": "🛒", "color": "#8b5cf6", "order": 6, "parentId": null, "tags": ["淘宝", "京东", "拼多多", "亚马逊", "优惠", "折扣"] },
            { "id": "cat-fun",    "name": "娱乐", "icon": "🎮", "color": "#f43f5e", "order": 7, "parentId": null, "tags": ["游戏", "视频", "电影", "音乐", "动漫", "直播", "小说"] },
            { "id": "cat-other",  "name": "其他", "icon": "📦", "color": "#64748b", "order": 8, "parentId": null, "tags": [] }
        ])
    })
}

/// 取锁（把 PoisonError 转成 `BmError`，与 Node 侧「绝不因单点失败崩溃」一致）。
fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, BmError> {
    mutex
        .lock()
        .map_err(|e| BmError::Io(format!("存储锁失败: {e}")))
}

/// `loadSettings()` 里被显式深一层合并的键（其余键是浅覆盖，必须与 Node 一致）。
const SETTINGS_DEEP_MERGED_KEYS: [&str; 4] = ["defaultBrowser", "geoip", "autoValidate", "proxy"];

/// JS 的真值判定（用于复刻 `c.tags || def.tags`）。
fn is_truthy(value: Option<&Value>) -> bool {
    match value {
        None => false,
        Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// Rust 存储：路径 + 缓存 + 域开关。
pub struct Store {
    paths: Mutex<DataPaths>,
    cache: Mutex<CacheMap>,
    /// 域事务锁（见 `DomainLocks`）。只在复合操作的最外层取，不在 get/set 里取。
    tx: DomainLocks,
    flags: DomainFlags,
}

impl Store {
    /// 构造：解析数据目录。仅在启动时调用一次。
    pub fn new(flags: DomainFlags) -> Result<Self, String> {
        let paths = DataPaths::resolve()?;
        Ok(Self {
            paths: Mutex::new(paths),
            cache: Mutex::new(HashMap::new()),
            tx: DomainLocks::new(),
            flags,
        })
    }

    /// 取域事务锁：**跨越整个「读 → 改 → 写」**，由复合操作（`cmds::owned_write`、
    /// `Store::patch`）持有到操作结束。
    ///
    /// ⚠️ `get()` / `set()` / `read_raw()` **不得**调用本方法：复合操作持锁期间会调用它们，
    /// `std::sync::Mutex` 不可重入，会立刻自锁死锁。
    pub fn lock_domain(&self, kind: Kind) -> Result<MutexGuard<'_, ()>, BmError> {
        lock(self.tx.for_kind(kind))
    }

    /// 该域是否已由 Rust 接管（决定是否有写盘权）。
    pub fn owns(&self, kind: Kind) -> bool {
        self.flags.owns(kind)
    }

    /// 域开关（只读引用）。
    pub fn flags(&self) -> &DomainFlags {
        &self.flags
    }

    /// 当前数据目录。
    pub fn data_dir(&self) -> PathBuf {
        lock(&self.paths).map(|g| g.current()).unwrap_or_else(|_| PathBuf::new())
    }

    /// 默认数据目录。
    pub fn default_dir(&self) -> PathBuf {
        lock(&self.paths).map(|g| g.default()).unwrap_or_else(|_| PathBuf::new())
    }

    /// 读域数据（缓存优先；未命中则读盘 → 归一化 → 回填缓存）。
    ///
    /// 归一化语义与 Node 侧 `loadXxx()` 完全一致（见 `normalize`）。
    pub fn get(&self, kind: Kind) -> Result<Json, BmError> {
        if let Some(cached) = lock(&self.cache)?.get(&kind).cloned() {
            return Ok(cached);
        }
        let path = lock(&self.paths)?.file(kind);
        let fallback = Self::fallback(kind);
        let raw = jsonio::read_json(&path, fallback);
        let normalized = self.normalize(kind, raw);
        lock(&self.cache)?.insert(kind, normalized.clone());
        Ok(normalized)
    }

    /// 整域写盘：同步落盘成功后再更新内存缓存（INV-2）。
    ///
    /// 关键点：**磁盘写原样数据，缓存写归一化数据** —— 与 Node 侧一致
    /// （`saveSettings(s)` 原样落盘，`loadSettings()` 才补默认值）。
    /// 若缓存里放原样数据，`get()` 就会少掉默认值，与 `loadSettings()` 不等价。
    pub fn set(&self, kind: Kind, data: Json) -> Result<(), BmError> {
        let path = {
            let paths = lock(&self.paths)?;
            paths.ensure_dirs().map_err(BmError::Io)?;
            paths.file(kind)
        };
        jsonio::write_json(&path, &data).map_err(BmError::Io)?;
        let normalized = self.normalize(kind, data);
        lock(&self.cache)?.insert(kind, normalized);
        Ok(())
    }

    /// 单条字段级更新（后台 favicon / 截图富化用）。
    ///
    /// - 数组域：按 `id` 定位条目，合并 patch 后整域回写，返回合并后的条目
    /// - 对象域（settings）：把 patch 合并到根对象后回写
    ///
    /// 注意：这里基于**原样数据**（`read_raw`）而不是归一化数据操作。
    /// 若基于 `get()` 的归一化结果回写，会把默认值（`autoCheckUpdate`/`backup`/`whois`）
    /// 与预设 `tags` 注入用户文件，与 `set()`「磁盘写原样」的语义矛盾。
    /// 等价于 Node 侧的 `load → {...item, ...patch} → save`。
    pub fn patch(&self, kind: Kind, id: &str, patch: Json) -> Result<Option<Json>, BmError> {
        // patch 本身是「读-改-写」复合操作：必须持域事务锁到结束。
        // 它只由宿主路径（`store.patch`）调用，不会被 `owned_write` 嵌套，故不会自锁。
        let _guard = self.lock_domain(kind)?;
        let patch_map = match patch {
            Value::Object(map) => map,
            other => {
                return Err(BmError::InvalidArg(format!(
                    "patch 必须是对象，收到 {}",
                    other
                )))
            }
        };
        let mut current = self.read_raw(kind)?;
        let patched: Json = match &mut current {
            Value::Array(items) => {
                let index = match items
                    .iter()
                    .position(|item| item.get("id").and_then(|v| v.as_str()) == Some(id))
                {
                    Some(index) => index,
                    None => return Ok(None),
                };
                let merged = spread_merge(items[index].clone(), Value::Object(patch_map));
                items[index] = merged.clone();
                merged
            }
            Value::Object(map) => {
                for (key, value) in patch_map {
                    map.insert(key, value);
                }
                Value::Object(map.clone())
            }
            _other => {
                return Err(BmError::InvalidArg(format!(
                    "域 {} 不是数组或对象，无法 patch",
                    kind.as_str()
                )))
            }
        };
        self.set(kind, current)?;
        Ok(Some(patched))
    }

    /// 切换数据目录：创建目录 → 更新路径 → 清空缓存（旧目录的缓存立即失效）。
    pub fn set_data_dir(&self, dir: &str) -> Result<PathBuf, String> {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err("数据目录路径为空".to_string());
        }
        let mut paths = lock(&self.paths).map_err(|e| e.to_string())?;
        let current = paths.set_current(trimmed)?;
        paths.ensure_dirs()?;
        lock(&self.cache).map_err(|e| e.to_string())?.clear();
        Ok(current)
    }

    /// 恢复默认数据目录（清空缓存）。
    #[allow(dead_code)]
    pub fn reset_data_dir(&self) -> PathBuf {
        let current = match lock(&self.paths) {
            Ok(mut paths) => {
                paths.reset();
                let _ = paths.ensure_dirs();
                paths.current()
            }
            Err(_) => PathBuf::new(),
        };
        if let Ok(mut cache) = lock(&self.cache) {
            cache.clear();
        }
        current
    }

    /// 预热已接管域的缓存（后台线程调用，避免首次请求时读盘阻塞）。
    pub fn warm(&self) {
        for kind in Kind::ALL {
            if self.owns(kind) {
                if let Err(err) = self.get(kind) {
                    eprintln!("[tauri] 预热 {} 失败: {err}", kind.as_str());
                }
            }
        }
    }

    /// 文件缺失时的兜底值（与 `readJSON` 的 fallback 参数一致）。
    fn fallback(kind: Kind) -> Json {
        match kind {
            Kind::Bookmarks => Value::Array(Vec::new()),
            Kind::Categories => Value::Null,
            Kind::Settings => Value::Object(serde_json::Map::new()),
        }
    }

    /// 读域的**原样**数据（不做归一化），供「读-改-写」类操作（patch）使用。
    /// 保证写回磁盘的内容 = 磁盘原内容 + 变更，不注入任何默认值。
    fn read_raw(&self, kind: Kind) -> Result<Json, BmError> {
        let path = lock(&self.paths)?.file(kind);
        let fallback = match kind {
            Kind::Bookmarks => Value::Array(Vec::new()),
            Kind::Categories => default_categories().clone(),
            Kind::Settings => Value::Object(serde_json::Map::new()),
        };
        Ok(jsonio::read_json(&path, fallback))
    }

    /// 归一化：复刻 `store.js` 的 `loadBookmarks` / `loadCategories` / `loadSettings`。
    ///
    /// **只补默认键，绝不删未知键**（真实数据里有锁屏密码、布局状态等额外键）。
    fn normalize(&self, kind: Kind, raw: Json) -> Json {
        match kind {
            Kind::Bookmarks => match raw {
                Value::Array(_) => raw,
                _ => Value::Array(Vec::new()),
            },
            Kind::Categories => match raw {
                Value::Array(items) => {
                    let defaults = default_categories()
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let merged: Vec<Json> = items
                        .into_iter()
                        .map(|item| {
                            let mut map = match item {
                                Value::Object(map) => map,
                                other => return other,
                            };
                            if !is_truthy(map.get("tags")) {
                                let id = map
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let preset = defaults
                                    .iter()
                                    .find(|d| {
                                        d.get("id").and_then(|v| v.as_str()) == Some(id.as_str())
                                    })
                                    .and_then(|d| d.get("tags").cloned())
                                    .unwrap_or_else(|| Value::Array(Vec::new()));
                                map.insert("tags".to_string(), preset);
                            }
                            Value::Object(map)
                        })
                        .collect();
                    Value::Array(merged)
                }
                _ => default_categories().clone(),
            },
            Kind::Settings => {
                let file = match raw {
                    Value::Object(_) => raw,
                    _ => Value::Object(serde_json::Map::new()),
                };
                // 必须与 store.js::loadSettings() 逐字一致：
                //   { ...DEFAULT_SETTINGS, ...s }   —— 整体浅合并，未知键原样保留
                let defaults = default_settings().clone();
                let mut merged = spread_merge(defaults.clone(), file.clone());
                // 再只对这 4 个键做一层合并（Node 里是显式写死的 4 行）。
                // 其余键（whois / backup / organizer …）保持浅覆盖 —— 递归深合并会与 Node 分叉。
                for key in SETTINGS_DEEP_MERGED_KEYS {
                    let base_sub = defaults.get(key).cloned().unwrap_or(Value::Null);
                    // Node: { ...DEFAULT[k], ...(s[k] || {}) } —— s[k] 为 null 时按 {} 处理
                    let over_sub = match file.get(key).cloned() {
                        Some(Value::Null) | None => Value::Object(serde_json::Map::new()),
                        Some(other) => other,
                    };
                    if let Value::Object(map) = &mut merged {
                        map.insert(key.to_string(), spread_merge(base_sub, over_sub));
                    }
                }
                merged
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// 串行化「会改进程级环境变量 BM_USER_DATA」的用例。
    ///
    /// `cargo test` 默认多线程跑用例，而 `DataPaths::resolve()` 读的是进程级环境变量，
    /// 并发 set_var 会互相踩目录 → 结果不稳定。所有设置该变量的用例都必须持锁。
    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        // 必须用 crate 级共享锁（models::test_env_lock），
        // 否则与 qa_e2e 模块的用例仍会并发 set_var 互踩目录。
        crate::models::test_env_lock()
    }

    /// 唯一临时目录（避免多测试 / 多次运行互相干扰）。
    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bm-phase2-{}-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("创建测试目录失败");
        dir
    }

    /// 构造一份「像真实数据」的书签列表：含嵌套对象、大整数、null、布尔。
    fn sample_bookmarks(count: usize) -> Json {
        let mut items: Vec<Json> = Vec::with_capacity(count);
        for i in 0..count {
            items.push(json!({
                "id": format!("bm-{i}"),
                "url": format!("https://example.com/{i}"),
                "title": format!("示例 {i}"),
                "description": "",
                "categoryId": "cat-dev",
                "manualCategoryId": "cat-dev",
                "manualSet": false,
                "autoCategorySuggested": null,
                "tags": ["a", "b"],
                "notes": "",
                "favicon": null,
                "previewHash": null,
                "status": "unknown",
                "statusCheckedAt": null,
                "geo": { "country": "CN", "city": "Beijing", "asn": 13216312592000000u64 },
                "whois": { "registrar": "Test", "expiry": null },
                "openCount": i,
                "lastOpenedAt": null,
                "screenshot": null,
                "recycled": false,
                "recycledAt": null,
                "readStatus": null,
                "archived": false,
                "pinned": false,
                "createdAt": 13216312592000000u64 + i as u64,
                "addedAt": 13216312592000000u64 + i as u64
            }));
        }
        Value::Array(items)
    }

    /// 真实落盘往返：写 → 读 → 逐字段深度相等（含大整数、嵌套对象、未知键）。
    #[test]
    fn disk_roundtrip_is_lossless() {
        let _guard = env_guard();
        let dir = temp_dir("roundtrip");
        std::env::set_var("BM_USER_DATA", &dir);

        let store = Store::new(DomainFlags::from_spec("all")).expect("构造 Store 失败");
        assert_eq!(store.data_dir(), dir);

        // ---- bookmarks：996 条 ----
        let bookmarks = sample_bookmarks(996);
        store.set(Kind::Bookmarks, bookmarks.clone()).expect("写书签失败");
        let back = store.get(Kind::Bookmarks).expect("读书签失败");
        assert_eq!(back, bookmarks, "书签往返后应逐字段深度相等");
        assert_eq!(back.as_array().map(|a| a.len()), Some(996));
        // 大整数不得被写成 …0.0
        assert!(back[0]["geo"]["asn"].is_u64(), "大整数必须保真为 u64");
        assert_eq!(back[0]["createdAt"], json!(13216312592000000u64));

        // 磁盘内容必须与 Rust 缓存一致（INV-2），且能被标准 JSON 解析器读出
        let on_disk = std::fs::read_to_string(dir.join("bookmarks.json")).expect("读盘失败");
        let reparsed: Json = serde_json::from_str(&on_disk).expect("Rust 写出的必须是合法 JSON");
        assert_eq!(reparsed, back, "磁盘内容必须等于内存缓存");

        // ---- settings：未知键必须保留 ----
        let settings = json!({
            "theme": "dark",
            "lockEnabled": true,
            "lockPassword": "p@ss",
            "organizer": { "layout": "grid" },
            "workspaces": [1, 2, 3],
            "smartFolders": { "x": true },
            "currentWorkspace": "w1",
            "customAccentColor": "#ff0000",
            "previewCacheLimitMB": 512
        });
        store.set(Kind::Settings, settings.clone()).expect("写设置失败");
        let got = store.get(Kind::Settings).expect("读设置失败");
        for key in [
            "lockEnabled",
            "lockPassword",
            "organizer",
            "workspaces",
            "smartFolders",
            "currentWorkspace",
            "customAccentColor",
        ] {
            assert_eq!(got.get(key), settings.get(key), "未知键 {key} 必须原样保留");
        }
        // 默认值补齐
        assert_eq!(got["previewCacheLimitMB"], json!(512));
        assert_eq!(got["autoCheckUpdate"], json!(true));

        // ---- categories：额外键 manual / origin 必须保留 ----
        let cats = json!([
            { "id": "cat-dev", "name": "开发", "manual": true, "origin": "imported" },
            { "id": "cat-x", "name": "自定义", "tags": ["t"] }
        ]);
        store.set(Kind::Categories, cats.clone()).expect("写分类失败");
        let got_cats = store.get(Kind::Categories).expect("读分类失败");
        assert_eq!(got_cats[0]["manual"], json!(true));
        assert_eq!(got_cats[0]["origin"], json!("imported"));
        assert_eq!(got_cats[0]["tags"][0], json!("GitHub"), "缺 tags 时补预设");
        assert_eq!(got_cats[1]["tags"], json!(["t"]), "已有 tags 不得被覆盖");

        // ---- 未接管：域开关为 none 时 owns() 必须为 false ----
        let none_store = Store::new(DomainFlags::from_spec("none")).expect("构造 Store 失败");
        assert!(!none_store.owns(Kind::Bookmarks));

        // ---- patch：单条字段级更新 ----
        store
            .patch(Kind::Bookmarks, "bm-5", json!({ "favicon": "abc.png" }))
            .expect("patch 失败");
        let patched = store.get(Kind::Bookmarks).expect("读失败");
        assert_eq!(patched[5]["favicon"], json!("abc.png"));
        assert_eq!(patched[5]["title"], json!("示例 5"), "patch 不得抹掉其它字段");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 自定义 dataDir 必须继续支持：`settings.dataDir` 指向的目录存在时生效。
    #[test]
    fn custom_data_dir_is_honored() {
        let _guard = env_guard();
        let default_dir = temp_dir("default");
        let custom_dir = temp_dir("custom");
        std::env::set_var("BM_USER_DATA", &default_dir);
        std::fs::write(
            default_dir.join("settings.json"),
            format!("{{\"dataDir\": \"{}\"}}", custom_dir.display().to_string().replace('\\', "/")),
        )
        .expect("写指针设置失败");

        let paths = DataPaths::resolve().expect("解析路径失败");
        assert_eq!(paths.current(), custom_dir, "应解析到自定义 dataDir");
        assert_eq!(paths.default(), default_dir);

        let _ = std::fs::remove_dir_all(&default_dir);
        let _ = std::fs::remove_dir_all(&custom_dir);
    }

    /// `loadSettings()` 的合并语义必须与 Node 逐字一致：
    /// 只有 defaultBrowser / geoip / autoValidate / proxy 四个键做深一层合并，
    /// 其余键（whois / backup …）是**浅覆盖**。递归深合并会与 Node 侧分叉。
    #[test]
    fn normalize_settings_shallow_overrides_whois_and_backup() {
        let store = Store {
            paths: Mutex::new(DataPaths {
                default_dir: PathBuf::from("."),
                current_dir: PathBuf::from("."),
            }),
            cache: Mutex::new(HashMap::new()),
            tx: DomainLocks::new(),
            flags: DomainFlags::from_spec("all"),
        };
        let out = store.normalize(
            Kind::Settings,
            json!({
                "whois": { "onlineFallback": false },
                "backup": { "enabled": true },
                "proxy": { "enabled": true }
            }),
        );
        // 浅覆盖：默认值里多出来的键不得被补回
        assert_eq!(out["whois"], json!({ "onlineFallback": false }));
        assert_eq!(out["backup"], json!({ "enabled": true }));
        // 深一层合并的键：默认键必须保留
        assert_eq!(out["proxy"]["enabled"], json!(true));
        assert_eq!(out["proxy"]["type"], json!("http"));
        // 未提供 → 取完整默认值
        assert_eq!(out["geoip"]["allowOnlineFallback"], json!(true));
        assert_eq!(out["autoCheckUpdate"], json!(true));
    }

    /// `patch()` 必须基于**原样**数据回写：不得把默认值 / 预设 tags 注入用户文件。
    #[test]
    fn patch_writes_raw_not_normalized() {
        let _guard = env_guard();
        let dir = temp_dir("patchraw");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Store::new(DomainFlags::from_spec("all")).unwrap();

        // categories：条目没有 tags → patch 后磁盘上也不得出现预设 tags
        store
            .set(Kind::Categories, json!([{ "id": "c1", "name": "n" }]))
            .unwrap();
        store
            .patch(Kind::Categories, "c1", json!({ "color": "#ffffff" }))
            .unwrap();
        let on_disk: Json =
            serde_json::from_str(&std::fs::read_to_string(dir.join("categories.json")).unwrap())
                .unwrap();
        assert_eq!(on_disk[0]["color"], json!("#ffffff"));
        assert!(
            on_disk[0].get("tags").is_none(),
            "patch 不得把预设 tags 注入磁盘：{on_disk}"
        );

        // settings：patch 后磁盘上不得出现 autoCheckUpdate 等默认值
        store.set(Kind::Settings, json!({ "theme": "dark" })).unwrap();
        store
            .patch(Kind::Settings, "", json!({ "lockEnabled": true }))
            .unwrap();
        let on_disk: Json =
            serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(on_disk["theme"], json!("dark"));
        assert_eq!(on_disk["lockEnabled"], json!(true));
        assert!(
            on_disk.get("autoCheckUpdate").is_none(),
            "patch 不得把默认值注入磁盘：{on_disk}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 域开关为 none 时不接管任何域；为列表时只接管列出的域。
    #[test]
    fn owns_follows_flags() {
        let _guard = env_guard();
        let dir = temp_dir("flags");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Store::new(DomainFlags::from_spec("bookmarks,settings")).unwrap();
        assert!(store.owns(Kind::Bookmarks));
        assert!(store.owns(Kind::Settings));
        assert!(!store.owns(Kind::Categories));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_settings_keeps_unknown_keys() {
        let store = Store {
            paths: Mutex::new(DataPaths {
                default_dir: PathBuf::from("."),
                current_dir: PathBuf::from("."),
            }),
            cache: Mutex::new(HashMap::new()),
            tx: DomainLocks::new(),
            flags: DomainFlags::from_spec("all"),
        };
        let raw = json!({
            "theme": "dark",
            "lockEnabled": true,
            "lockPassword": "secret",
            "organizer": { "layout": "grid" },
            "workspaces": [1, 2, 3],
            "bigInt": 13216312592000000u64,
            "geoip": { "cityMmdbPath": "D:/x.mmdb" }
        });
        let out = store.normalize(Kind::Settings, raw);
        assert_eq!(out["theme"], json!("dark"));
        assert_eq!(out["lockEnabled"], json!(true));
        assert_eq!(out["lockPassword"], json!("secret"));
        assert_eq!(out["organizer"]["layout"], json!("grid"));
        assert_eq!(out["workspaces"], json!([1, 2, 3]));
        // 大整数不得被写成 13216312592000000.0
        assert_eq!(out["bigInt"], json!(13216312592000000u64));
        assert!(out["bigInt"].is_u64());
        // 深合并：默认键保留，文件键覆盖
        assert_eq!(out["geoip"]["cityMmdbPath"], json!("D:/x.mmdb"));
        assert_eq!(out["geoip"]["allowOnlineFallback"], json!(true));
        // 默认值补齐
        assert_eq!(out["previewCacheLimitMB"], json!(200));
    }

    #[test]
    fn normalize_categories_falls_back_to_defaults() {
        let store = Store {
            paths: Mutex::new(DataPaths {
                default_dir: PathBuf::from("."),
                current_dir: PathBuf::from("."),
            }),
            cache: Mutex::new(HashMap::new()),
            tx: DomainLocks::new(),
            flags: DomainFlags::from_spec("all"),
        };
        let out = store.normalize(Kind::Categories, Value::Null);
        assert_eq!(out.as_array().map(|a| a.len()), Some(9));

        let with_extra = json!([
            { "id": "cat-dev", "name": "开发", "manual": true, "origin": "imported" }
        ]);
        let out = store.normalize(Kind::Categories, with_extra);
        assert_eq!(out[0]["manual"], json!(true));
        assert_eq!(out[0]["origin"], json!("imported"));
        // tags 缺失 → 用预设补齐
        assert_eq!(out[0]["tags"][0], json!("GitHub"));
    }
}
