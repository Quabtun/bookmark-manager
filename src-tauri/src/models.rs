//! 阶段二数据层公共模型。
//!
//! 本模块只放「与存储域相关的枚举与开关」，**不允许**为 bookmarks /
//! categories / settings 定义强类型业务 struct —— 真实数据里存在大量
//! `DEFAULT_SETTINGS` 之外的键（`lockPassword` / `organizer` / `workspaces` /
//! `smartFolders` / `currentWorkspace` / `customAccentColor`）以及分类里的
//! `manual` / `origin`，一旦强类型反序列化再序列化就会被静默抹掉。
//!
//! 因此三域一律以 `serde_json::Value` 透传（见 `Json` 别名）。

use std::collections::HashSet;

use serde_json::{json, Value};

/// 三域统一的数据载体：透传 JSON，绝不重排（除缺键补默认外不删任何键）。
pub type Json = Value;

/// 域开关的环境变量名（Rust 与 Node 侧车读同一个变量，保证交接范围同源）。
pub const ENV_RUST_DOMAINS: &str = "BM_RUST_DOMAINS";
/// 由 Rust 解析后回写给侧车的「已接管域清单」（逗号分隔，空串表示 none）。
pub const ENV_RUST_DOMAINS_OWNED: &str = "BM_RUST_DOMAINS_OWNED";

/// 存储域（对应一个 JSON 文件）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Bookmarks,
    Categories,
    Settings,
}

impl Kind {
    /// 全部域（固定顺序，用于预热与状态上报）。
    pub const ALL: [Kind; 3] = [Kind::Bookmarks, Kind::Categories, Kind::Settings];

    /// 域开关里使用的名字（`BM_RUST_DOMAINS=bookmarks,categories,settings`）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Bookmarks => "bookmarks",
            Kind::Categories => "categories",
            Kind::Settings => "settings",
        }
    }

    /// 磁盘文件名（位于数据目录下）。
    pub fn file_name(&self) -> &'static str {
        match self {
            Kind::Bookmarks => "bookmarks.json",
            Kind::Categories => "categories.json",
            Kind::Settings => "settings.json",
        }
    }

    /// 由域开关里的名字解析出 `Kind`；无法识别返回 `None`。
    pub fn from_domain(name: &str) -> Option<Kind> {
        match name.trim().to_ascii_lowercase().as_str() {
            "bookmarks" | "bookmark" | "bm" => Some(Kind::Bookmarks),
            "categories" | "category" | "cat" => Some(Kind::Categories),
            "settings" | "setting" => Some(Kind::Settings),
            _ => None,
        }
    }
}

/// 域开关：决定 Rust 接管哪些存储域的写盘权。
///
/// 取值语义（大小写不敏感）：
/// - 空 / `none` / `off` / `false` / `0` → 不接管任何域（阶段一行为）
/// - `all` / `*` → 接管三域
/// - 逗号列表 `bookmarks,categories,settings` → 只接管列出的域
#[derive(Clone, Debug)]
pub struct DomainFlags {
    /// 原始开关字符串（透传给侧车，保证双方同源）。
    raw: String,
    /// 解析后的已接管域名集合。
    owned: HashSet<String>,
}

impl DomainFlags {
    /// 从环境变量 `BM_RUST_DOMAINS` 解析；未设置时等同 `all`（全部接管）。
    ///
    /// **T05-c 起默认值为 `all`**：三个存储域的写盘权默认全归 Rust。
    /// 设为 `none` / `off` / `false` / `0` / 空串可退回阶段一行为（侧车写盘）。
    pub fn from_env() -> Self {
        let raw = std::env::var(ENV_RUST_DOMAINS).unwrap_or_else(|_| "all".to_string());
        Self::from_spec(&raw)
    }

    /// 解析开关字符串。
    pub fn from_spec(spec: &str) -> Self {
        let raw = spec.to_string();
        let normalized = spec.trim().to_ascii_lowercase();
        if normalized.is_empty()
            || normalized == "none"
            || normalized == "off"
            || normalized == "false"
            || normalized == "0"
        {
            return Self { raw, owned: HashSet::new() };
        }
        if normalized == "all" || normalized == "*" {
            let owned = Kind::ALL.iter().map(|k| k.as_str().to_string()).collect();
            return Self { raw, owned };
        }
        let mut owned: HashSet<String> = HashSet::new();
        for part in normalized.split(',') {
            if let Some(kind) = Kind::from_domain(part) {
                owned.insert(kind.as_str().to_string());
            }
        }
        Self { raw, owned }
    }

    /// 该域是否已由 Rust 接管。
    pub fn owns(&self, kind: Kind) -> bool {
        self.owned.contains(kind.as_str())
    }

    /// 已接管域清单（稳定排序，便于日志与状态上报）。
    pub fn list(&self) -> Vec<String> {
        let mut list: Vec<String> = self.owned.iter().cloned().collect();
        list.sort();
        list
    }

    /// 解析后的清单字符串（`a,b,c`；未接管任何域时为空串）。
    /// 通过 `Command::env(ENV_RUST_DOMAINS_OWNED, …)` 传给侧车，
    /// 侧车无需自己解析 `all` / `none`，从根上消除两侧判定分叉。
    pub fn spec(&self) -> String {
        self.list().join(",")
    }

    /// 原始开关字符串（用于 `ENV_RUST_DOMAINS` 透传，保持可诊断）。
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// 是否一个域都没接管。
    #[allow(dead_code)]
    pub fn is_none(&self) -> bool {
        self.owned.is_empty()
    }
}

impl Default for DomainFlags {
    fn default() -> Self {
        Self::from_spec("none")
    }
}

/// 测试专用的**进程级**串行锁：凡会设置 `BM_USER_DATA` 的用例都必须持它。
///
/// `cargo test` 默认多线程跑用例，而 `DataPaths::resolve()` 读的是进程级环境变量 ——
/// 并发 `set_var` 会互相踩数据目录，表现为**随机失败**（单独跑过、一起跑挂）。
/// 这个锁必须全 crate 共用一把：各模块各搞一把等于没锁。
#[cfg(test)]
pub(crate) fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 数据层错误类型。
///
/// 注意错误语义：Node 侧 `safeHandle` 是「catch → `return { error: msg }`」，
/// 业务失败不抛异常。因此 Rust 侧把 `BmError` 转成 `Ok(json!({"error": …}))`
/// 返回（由 `to_value()` 完成），只有「通道未接管 / 侧车不可用」才返回 `Err`。
#[derive(Clone, Debug)]
pub enum BmError {
    /// 请求了未接管的域。
    #[allow(dead_code)]
    NotOwned(Kind),
    /// 入参非法或业务校验失败。
    InvalidArg(String),
    /// 磁盘 IO / 序列化失败。
    Io(String),
}

impl BmError {
    /// 转成前端期望的 `{ "error": msg }`（而不是让 invoke reject）。
    pub fn to_value(&self) -> Json {
        json!({ "error": self.to_string() })
    }
}

impl std::fmt::Display for BmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BmError::NotOwned(kind) => write!(f, "域 {} 未被 Rust 接管", kind.as_str()),
            BmError::InvalidArg(msg) => write!(f, "{msg}"),
            BmError::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for BmError {}

impl From<std::io::Error> for BmError {
    fn from(err: std::io::Error) -> Self {
        BmError::Io(err.to_string())
    }
}

impl From<String> for BmError {
    fn from(msg: String) -> Self {
        BmError::Io(msg)
    }
}

/// 复刻 JS 的对象展开 `{ ...base, ...over }`（**浅**合并，一层）。
///
/// 必须与 `store.js` 的合并语义逐字一致 —— 尤其 `loadSettings()` 只对
/// `defaultBrowser` / `geoip` / `autoValidate` / `proxy` 四个键做深一层合并，
/// 其余键（`whois` / `backup` / 未知键）是**浅覆盖**。用递归深合并会与 Node 侧分叉。
///
/// 展开规则（对齐 JS 语义）：
/// - `over` 为对象 → 逐键覆盖
/// - `over` 为 `null` → 不变
/// - `over` 为数组 / 字符串 → 按数字下标写入（JS 展开的等价结果）
/// - `over` 为数字 / 布尔 → 无键写入
/// - `base` 不是对象 → 直接返回 `over`
pub fn spread_merge(base: Json, over: Json) -> Json {
    let mut map = match base {
        Value::Object(map) => map,
        _ => return over,
    };
    match over {
        Value::Null => {}
        Value::Object(over_map) => {
            for (key, value) in over_map {
                map.insert(key, value);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.into_iter().enumerate() {
                map.insert(index.to_string(), value);
            }
        }
        Value::String(text) => {
            for (index, ch) in text.chars().enumerate() {
                map.insert(index.to_string(), Value::String(ch.to_string()));
            }
        }
        Value::Bool(_) | Value::Number(_) => {}
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_roundtrip() {
        assert_eq!(Kind::from_domain("Bookmarks"), Some(Kind::Bookmarks));
        assert_eq!(Kind::from_domain("categories"), Some(Kind::Categories));
        assert_eq!(Kind::from_domain("settings"), Some(Kind::Settings));
        assert_eq!(Kind::from_domain("snapshots"), None);
        assert_eq!(Kind::Bookmarks.file_name(), "bookmarks.json");
    }

    #[test]
    fn flags_parse() {
        assert!(DomainFlags::from_spec("").is_none());
        assert!(DomainFlags::from_spec("none").is_none());
        assert_eq!(DomainFlags::from_spec("all").list().len(), 3);
        assert_eq!(
            DomainFlags::from_spec("bookmarks,settings").list(),
            vec!["bookmarks".to_string(), "settings".to_string()]
        );
        assert!(DomainFlags::from_spec("bookmarks").owns(Kind::Bookmarks));
        assert!(!DomainFlags::from_spec("bookmarks").owns(Kind::Settings));
        assert_eq!(DomainFlags::from_spec("all").spec(), "bookmarks,categories,settings");
    }

    #[test]
    fn spread_merge_matches_js_semantics() {
        let base = json!({ "a": 1, "nested": { "x": 1, "y": 2 }, "keep": true });
        let over = json!({ "a": 9, "nested": { "x": 99 }, "unknown": { "k": [1, 2] } });
        let merged = spread_merge(base, over);
        assert_eq!(merged["a"], json!(9));
        assert_eq!(merged["keep"], json!(true), "base 独有键必须保留");
        // 关键：浅合并 —— nested 被整体覆盖（y 不再存在），而非递归合并
        assert_eq!(merged["nested"], json!({ "x": 99 }));
        assert_eq!(merged["unknown"]["k"], json!([1, 2]));
    }

    #[test]
    fn spread_merge_null_over_keeps_base() {
        let merged = spread_merge(json!({ "a": 1 }), Value::Null);
        assert_eq!(merged, json!({ "a": 1 }));
    }
}
