//! 通道分发表 + 侧车反向 RPC 的 `store.*` 方法实现。
//!
//! ## 分发表
//! `dispatch()` 返回 `Option<Result<Json, String>>`：
//! - `None` → 该通道未由 Rust 接管，交给 `Bridge::call_sidecar()` 转发
//! - `Some(Ok/Err)` → 就地执行；**业务失败必须返回 `Ok(json!({"error": …}))`**，
//!   因为 Node 的 `safeHandle` 是「catch → return {error}」，业务失败不抛异常，
//!   前端用 `if (r && r.error)` 判断。返回 `Err` 会让前端 invoke 直接 reject，
//!   而现有业务代码没有 catch，会造成静默功能失效。
//!
//! ## 分批次范围
//! - T01–T03：分发表为空，落地的是 `store.*` 五个反向 RPC（T03「单一写入者」的地基）。
//! - T04：加入 4 个**只读高频**分支 `bm:list` / `cat:list` / `settings:get` / `dataDir:get`。
//! - T05-a（本批）：加入 8 个**纯写**分支（无异步副作用，可逐字对齐 Node）：
//!   `bm:save` / `bm:delete` / `bm:deleteBatch` / `bm:recycleBatch` / `bm:clearAll` /
//!   `bm:reorder` / `bm:removeDuplicates` / `cat:save`。
//! - T05-b（后续）：`bm:add` / `bm:update` / `bm:updateBatch` / `settings:save`
//!   —— 这 4 个带 favicon/截图富化编排与 `clearProxyCache()` 副作用。
//!
//! ## 接管门控
//! 每个分支只在 `BM_RUST_DOMAINS` 接管该域时命中，否则返回 `None` 转发侧车。
//! 默认开关为 `none` → 4 个分支全部不命中 → 行为与阶段一逐字一致。
//! `bm_ipc` 命令保留不删，作为回滚通道。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::bridge::Bridge;
use crate::models::{spread_merge, BmError, Json, Kind};
use crate::store::Store;

/// 常量 `null`：供 `unwrap_or(&NULL)` 这类需要引用处使用。
static NULL: Value = Value::Null;

/// 通道分发表：命中原生处理器则本地执行，未命中返回 `None`。
///
/// 签名保持跨批次稳定：后续批次（T05）只往这里加分支，前端零改动。
#[allow(unused_variables)]
pub fn dispatch(
    app: &AppHandle,
    bridge: &Bridge,
    store: &Arc<Store>,
    channel: &str,
    args: &[Json],
) -> Option<Result<Json, String>> {
    dispatch_store(store, channel, args)
}

/// 分发表本体：不依赖 `AppHandle` / `Bridge`，便于单测直接调用。
///
/// **门控**：只有 `BM_RUST_DOMAINS` 接管对应域时才命中；未接管一律 `None`（转发侧车）。
/// 默认开关 `none` → 全部不命中 → 与阶段一行为完全一致。
#[allow(unused_variables)]
pub fn dispatch_store(
    store: &Arc<Store>,
    channel: &str,
    args: &[Json],
) -> Option<Result<Json, String>> {
    match channel {
        // T04：只读高频通道。返回值语义与 Node 侧 loadXxx() 一致
        //（Store::get 内部已复刻 loadBookmarks/loadCategories/loadSettings 的归一化）。
        "bm:list" => read_domain(store, Kind::Bookmarks),
        "cat:list" => read_domain(store, Kind::Categories),
        "settings:get" => read_domain(store, Kind::Settings),
        // dataDir 指针写在 settings.json 里：只有接管 settings 时，Rust 的目录视图
        // 才被保证与 Node 同步（Node 切换目录后会通过 store.setDataDir 同步过来）。
        "dataDir:get" => {
            if !store.owns(Kind::Settings) {
                return None;
            }
            Some(Ok(json!({
                "current": store.data_dir().to_string_lossy(),
                "default": store.default_dir().to_string_lossy()
            })))
        }
        // T05-a：8 个纯写通道。处理器本身同步执行，且由 `owned_write` 持域事务锁
        // 跨越「读 → 改 → 写」，故并发下不丢更新（Node 侧靠 withDomainTx 达到同等效果）。
        "bm:save" => owned_write(store, Kind::Bookmarks, args, bm_save),
        "bm:delete" => owned_write(store, Kind::Bookmarks, args, bm_delete),
        "bm:deleteBatch" => owned_write(store, Kind::Bookmarks, args, bm_delete_batch),
        "bm:recycleBatch" => owned_write(store, Kind::Bookmarks, args, bm_recycle_batch),
        "bm:clearAll" => owned_write(store, Kind::Bookmarks, args, bm_clear_all),
        "bm:reorder" => owned_write(store, Kind::Bookmarks, args, bm_reorder),
        "bm:removeDuplicates" => owned_write(store, Kind::Bookmarks, args, bm_remove_duplicates),
        "cat:save" => owned_write(store, Kind::Categories, args, cat_save),
        // T05-b（带副作用的 4 个写通道）在此加分支。
        _ => None,
    }
}

/// 写通道的统一门控：未接管该域 → `None`（转发侧车）；已接管 → 执行处理器。
fn owned_write(
    store: &Arc<Store>,
    kind: Kind,
    args: &[Json],
    handler: fn(&Arc<Store>, &[Json]) -> Result<Json, String>,
) -> Option<Result<Json, String>> {
    if !store.owns(kind) {
        return None;
    }
    // 域事务锁必须跨越整个「读 → 改 → 写」。
    //
    // ⚠️ 「处理器是同步的」**不等于**「复合操作是原子的」：`bm_call` 是 async 命令，
    // 并发 invoke 会被运行时并行调度到不同线程，而 `store.get/set` 内部锁用完即放，
    // 中间那段「改」是裸的。不在此持锁时，20 个并发 bm:delete 只有 1 次生效（丢 19 次）
    // —— 与阶段二 B1 同一形状，而这次 Node 侧的 `withDomainTx` 已不在路径上，救不了。
    let _guard = match store.lock_domain(kind) {
        Ok(guard) => guard,
        Err(err) => return Some(Ok(as_error_value(err))),
    };
    Some(handler(store, args))
}

// ---------------------------------------------------------------------------
// 校验工具：逐条复刻 ipc.js 的 isValidId / isValidHttpUrl / isStringArray
// ---------------------------------------------------------------------------

/// JS `isValidId`：`typeof v === 'string' && v.length > 0 && v.length <= 160`。
///
/// 长度用 `chars().count()`（码点数）而非字节数：JS 的 `.length` 数的是 UTF-16 码元，
/// 对 BMP 字符两者一致，比 `len()`（字节）更接近 JS 语义。
fn is_valid_id(value: &Json) -> bool {
    match value.as_str() {
        Some(text) => {
            let n = text.chars().count();
            n > 0 && n <= 160
        }
        None => false,
    }
}

/// JS `isValidHttpUrl`：字符串、长度 1..=4096、`new URL(s)` 的 protocol 是 http/https。
///
/// 必须用真正的 WHATWG URL 解析器（`url` crate 与 `new URL()` 同源），不能手写前缀判定：
/// URL 规范会**剥离** tab/换行、并**百分号编码**路径与查询里的空格，因此
/// `"https://example.com/my file.pdf"`、`"?q=a b"`、`"x\ty"` 都是合法 URL；
/// 而 host 里的空格（`https://exa mple.com/`）是 forbidden host code point，非法。
/// 手写的「扫一遍空白就拒」会把前一类全误杀 —— `bm:save` 对列表每一项做此校验，
/// 一项不过整批返回 `{error}`，表现为用户一条书签都存不进去。
fn is_valid_http_url(value: &Json) -> bool {
    let text = match value.as_str() {
        Some(text) => text,
        None => return false,
    };
    // 与 ipc.js:83 一致：先用长度挡一道（JS 的 `.length` 是 UTF-16 码元，
    // 这里用码点数，对 ASCII/BMP 一致）。
    if text.is_empty() || text.chars().count() > 4096 {
        return false;
    }
    match url::Url::parse(text) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https"),
        Err(_) => false,
    }
}

/// JS `isStringArray(value, max)`：数组、长度 <= max、每项都是合法 id。
fn is_string_array(value: &Json, max: usize) -> bool {
    match value.as_array() {
        Some(items) => items.len() <= max && items.iter().all(is_valid_id),
        None => false,
    }
}

/// JS `isValidCategories`：数组、`len <= 1000`、每项 id 合法且 name 是长度 <= 200 的字符串。
fn is_valid_categories(value: &Json) -> bool {
    match value.as_array() {
        Some(items) => {
            if items.len() > 1000 {
                return false;
            }
            items.iter().all(|item| {
                item.is_object()
                    && is_valid_id(item.get("id").unwrap_or(&NULL))
                    && match item.get("name").and_then(|n| n.as_str()) {
                        Some(name) => name.chars().count() <= 200,
                        None => false,
                    }
            })
        }
        None => false,
    }
}

/// 取第 i 个实参；缺失时按 JS 的 `undefined` 处理为 `null`（后续校验一律不通过）。
fn arg(args: &[Json], index: usize) -> Json {
    args.get(index).cloned().unwrap_or_else(|| NULL.clone())
}

/// 业务失败的返回体：Node 的 `safeHandle` 是「catch → return { error }」。
fn error_value(message: &str) -> Json {
    json!({ "error": message })
}

/// 读域失败 → `Ok({error})`（不抛）。
fn read_json_or_error(store: &Arc<Store>, kind: Kind) -> Result<Json, Json> {
    store.get(kind).map_err(as_error_value)
}

/// 写域失败 → `Ok({error})`（不抛）。
fn write_or_error(store: &Arc<Store>, kind: Kind, data: Json) -> Result<(), Json> {
    store.set(kind, data).map_err(as_error_value)
}

/// `bm:save` 里「服务端字段」：这些字段前端传来的值一律不覆盖已有值。
const SERVER_FIELDS: [&str; 5] = ["favicon", "screenshot", "previewHash", "geo", "whois"];

// ---------------------------------------------------------------------------
// 时间戳：复刻 JS `new Date().toISOString()`
// ---------------------------------------------------------------------------

/// Howard Hinnant 的 civil_from_days：把「距 1970-01-01 的天数」转成 (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (
        if month <= 2 { y + 1 } else { y },
        month as u32,
        day as u32,
    )
}

/// 把毫秒时间戳格式化成 `YYYY-MM-DDTHH:mm:ss.sssZ`，与 JS `toISOString()` 同形。
fn format_iso(millis: i64) -> String {
    const MS_PER_DAY: i64 = 86_400_000;
    let days = millis.div_euclid(MS_PER_DAY);
    let rem = millis.rem_euclid(MS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3_600_000;
    let minute = rem % 3_600_000 / 60_000;
    let second = rem % 60_000 / 1_000;
    let millisecond = rem % 1_000;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, millisecond
    )
}

/// 当前时刻的 ISO 字符串（复刻 `new Date().toISOString()`）。
fn now_iso() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    format_iso(millis)
}

// ---------------------------------------------------------------------------
// T05-a：8 个纯写处理器（语义逐条来自 electron/main/ipc.js）
// ---------------------------------------------------------------------------

/// `bm:save {list}` → ipc.js:126。合并已有条目的「服务端字段」后整域回写。
fn bm_save(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let list = arg(args, 0);
    let items = match list.as_array() {
        Some(items) if items.len() <= 10_000 => items,
        _ => return Ok(error_value("书签数据格式无效")),
    };
    let valid = items.iter().all(|item| {
        item.is_object()
            && is_valid_id(item.get("id").unwrap_or(&NULL))
            && is_valid_http_url(item.get("url").unwrap_or(&NULL))
    });
    if !valid {
        return Ok(error_value("书签数据格式无效"));
    }
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    // new Map(current.map(b => [b.id, b]))：重复 id 后者覆盖前者。
    // 非字符串 id 的条目永远查不到（JS 里键是 undefined，而查询键必为合法字符串），故跳过。
    let mut existing_by_id: HashMap<String, Json> = HashMap::new();
    for item in current.as_array().cloned().unwrap_or_default() {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            existing_by_id.insert(id.to_string(), item);
        }
    }
    let mut merged: Vec<Json> = Vec::with_capacity(items.len());
    for bookmark in items {
        let id = bookmark
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let existing = match existing_by_id.get(&id) {
            Some(existing) => existing.clone(),
            None => {
                merged.push(bookmark.clone());
                continue;
            }
        };
        // JS: { ...existing, ...bookmark }，随后对每个 serverField：
        //   if (existing[f] != null && bookmark[f] !== existing[f]) result[f] = existing[f]
        // `!==` 对对象是引用比较 → 只要 existing[f] 非 null 且 bookmark[f] 是对象，条件恒真；
        // 若 bookmark[f] 是原语且相等，条件为假，但此时 result[f] 本来就 == existing[f]。
        // 两种分支结果相同 ⇒ 直接无条件回填。
        let mut result = spread_merge(existing.clone(), bookmark.clone());
        for field in SERVER_FIELDS {
            if let Some(value) = existing.get(field) {
                if !value.is_null() {
                    if let Value::Object(map) = &mut result {
                        map.insert(field.to_string(), value.clone());
                    }
                }
            }
        }
        merged.push(result);
    }
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(merged)) {
        return Ok(err_value);
    }
    Ok(json!(true))
}

/// `bm:delete {id}` → ipc.js:258。按 id 严格不等过滤（无校验、无 404 判定，与 JS 一致）。
fn bm_delete(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let id = arg(args, 0);
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    // JS: x.id !== id —— 类型不同即不等；缺 id 的条目（undefined）也保留。
    let kept: Vec<Json> = current
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.get("id") != Some(&id))
        .collect();
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(kept)) {
        return Ok(err_value);
    }
    Ok(json!(true))
}

/// `bm:deleteBatch {ids}` → ipc.js:384。硬删除，命中集合的条目剔除。
fn bm_delete_batch(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let ids = arg(args, 0);
    if !is_string_array(&ids, 1000) {
        return Ok(error_value("书签 ID 列表无效"));
    }
    let target: HashSet<String> = ids
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    let kept: Vec<Json> = current
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|item| {
            item.get("id")
                .and_then(|v| v.as_str())
                .map(|id| !target.contains(id))
                .unwrap_or(true)
        })
        .collect();
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(kept)) {
        return Ok(err_value);
    }
    Ok(json!(true))
}

/// `bm:recycleBatch {ids}` → ipc.js:395。软删除；**空集合直接返回，不写盘**。
fn bm_recycle_batch(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let ids = arg(args, 0);
    if !is_string_array(&ids, 1000) {
        return Ok(error_value("书签 ID 列表无效"));
    }
    let target: HashSet<String> = ids
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    if target.is_empty() {
        // JS 在此提前 return —— 必须照做，否则会对全量数据做一次无意义回写。
        return Ok(json!({ "count": 0 }));
    }
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    let now = now_iso();
    let updated: Vec<Json> = current
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let hit = item
                .get("id")
                .and_then(|v| v.as_str())
                .map(|id| target.contains(id))
                .unwrap_or(false);
            if hit {
                spread_merge(item, json!({ "recycled": true, "recycledAt": now }))
            } else {
                item
            }
        })
        .collect();
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(updated)) {
        return Ok(err_value);
    }
    // count 是入参去重后的集合大小，不是实际匹配数（JS 如此）。
    Ok(json!({ "count": target.len() }))
}

/// `bm:clearAll` → ipc.js:379。清空书签。
fn bm_clear_all(store: &Arc<Store>, _args: &[Json]) -> Result<Json, String> {
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, json!([])) {
        return Ok(err_value);
    }
    Ok(json!({ "ok": true }))
}

/// `bm:reorder {orders}` → ipc.js:345。仅当命中条目数 > 0 时才回写。
fn bm_reorder(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let orders = arg(args, 0);
    let items = match orders.as_array() {
        Some(items) => items,
        // JS 会抛 `orders.map is not a function`，被 safeHandle 转成 {error}；
        // 这里给出更清晰的文案（唯一一处与 Node 文案不同，已与 team-lead 确认允许）。
        None => return Ok(error_value("排序参数无效")),
    };
    // new Map(orders.map(o => [o.id, o.order]))：后者覆盖前者；非字符串 id 的键查不到。
    let mut order_by_id: HashMap<String, Json> = HashMap::new();
    for entry in items {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
            let order = entry.get("order").cloned().unwrap_or(Value::Null);
            order_by_id.insert(id.to_string(), order);
        }
    }
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    let mut list = current.as_array().cloned().unwrap_or_default();
    let mut changed: usize = 0;
    for item in list.iter_mut() {
        let id = match item.get("id").and_then(|v| v.as_str()) {
            Some(id) => id.to_string(),
            None => continue,
        };
        if let Some(order) = order_by_id.get(&id) {
            if let Value::Object(map) = item {
                map.insert("order".to_string(), order.clone());
            }
            changed += 1;
        }
    }
    if changed > 0 {
        if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(list)) {
            return Ok(err_value);
        }
    }
    Ok(json!({ "changed": changed }))
}

/// `bm:removeDuplicates` → ipc.js:331。按 url（trim + 小写）去重，保首次出现。
fn bm_remove_duplicates(store: &Arc<Store>, _args: &[Json]) -> Result<Json, String> {
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return Ok(err_value),
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut kept: Vec<Json> = Vec::new();
    let mut removed: usize = 0;
    for item in current.as_array().cloned().unwrap_or_default() {
        // JS: (bm.url || '').trim().toLowerCase()
        let key = item
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if seen.contains(&key) {
            removed += 1;
        } else {
            seen.insert(key);
            kept.push(item);
        }
    }
    // JS 即使 removed === 0 也会 saveBookmarks(toKeep) —— 无条件写盘，照做。
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(kept.clone())) {
        return Ok(err_value);
    }
    Ok(json!({ "removed": removed, "kept": kept.len() }))
}

/// `cat:save {cats}` → ipc.js:409。原样写盘（不归一化，与 `saveCategories` 一致）。
fn cat_save(store: &Arc<Store>, args: &[Json]) -> Result<Json, String> {
    let cats = arg(args, 0);
    if !is_valid_categories(&cats) {
        return Ok(error_value("分类数据格式无效"));
    }
    if let Err(err_value) = write_or_error(store, Kind::Categories, cats) {
        return Ok(err_value);
    }
    Ok(json!(true))
}

/// 只读域读取：未接管 → `None`（转发侧车）；读失败 → `Ok({error})`。
///
/// 读失败走 `Ok({error})` 而非 `Err`：Node 的 `safeHandle` 是「catch → return {error}」，
/// 业务失败不抛异常；返回 `Err` 会让前端 invoke reject，而业务代码没有 catch，会静默失效。
fn read_domain(store: &Arc<Store>, kind: Kind) -> Option<Result<Json, String>> {
    if !store.owns(kind) {
        return None;
    }
    Some(match store.get(kind) {
        Ok(data) => Ok(data),
        Err(err) => Ok(as_error_value(err)),
    })
}

/// 侧车反向 RPC 方法分发：`store.*` 就地应答，其余返回 `None`（交给前端）。
pub fn handle_host(
    store: &Arc<Store>,
    method: &str,
    params: &Json,
) -> Option<Result<Json, String>> {
    match method {
        "store.read" => Some(store_read(store, params)),
        "store.write" => Some(store_write(store, params)),
        "store.patch" => Some(store_patch(store, params)),
        "store.setDataDir" => Some(store_set_data_dir(store, params)),
        "store.getDataDir" => Some(store_get_data_dir(store)),
        _ => None,
    }
}

/// `store.read {kind}` → `{owned, data}`。
///
/// 未接管的域返回 `owned:false`（调用方应回退到自己的读路径）。
fn store_read(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let kind = parse_kind(params)?;
    if !store.owns(kind) {
        return Ok(json!({ "owned": false, "data": Value::Null }));
    }
    let data = store.get(kind).map_err(|e| e.to_string())?;
    Ok(json!({ "owned": true, "data": data }))
}

/// `store.write {kind, data}` → `{owned, ok}`。
///
/// 未接管的域返回 `owned:false`，Node 侧 store.js 会静默回退到 fs 写；
/// 已接管但写盘失败则 `Err`（Node 侧抛出，由 `safeHandle` 转成 `{error}`）。
fn store_write(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let kind = parse_kind(params)?;
    let data = params
        .get("data")
        .cloned()
        .ok_or_else(|| "store.write 缺少 data 参数".to_string())?;
    if !store.owns(kind) {
        return Ok(json!({ "owned": false, "ok": false }));
    }
    store.set(kind, data).map_err(|e| e.to_string())?;
    Ok(json!({ "owned": true, "ok": true }))
}

/// `store.patch {kind, id, patch}` → `{owned, ok, item}`。
///
/// 用于 favicon / 截图这类单条字段级富化，比「读全量 → 改 → 写全量」更不容易丢更新。
fn store_patch(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let kind = parse_kind(params)?;
    let id = params
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let patch = params.get("patch").cloned().unwrap_or(Value::Null);
    if !store.owns(kind) {
        return Ok(json!({ "owned": false, "ok": false, "item": Value::Null }));
    }
    let item = store
        .patch(kind, &id, patch)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "owned": true,
        "ok": item.is_some(),
        "item": item.unwrap_or(Value::Null)
    }))
}

/// `store.setDataDir {path}` → `{ok, current}`。
///
/// Node 侧切换数据目录后必须同步 Rust，否则两侧会写到不同目录。
fn store_set_data_dir(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let path = params
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "store.setDataDir 缺少 path 参数".to_string())?;
    let current = store.set_data_dir(path)?;
    Ok(json!({ "ok": true, "current": current.to_string_lossy() }))
}

/// `store.getDataDir {}` → `{current, default}`。
fn store_get_data_dir(store: &Arc<Store>) -> Result<Json, String> {
    Ok(json!({
        "current": store.data_dir().to_string_lossy(),
        "default": store.default_dir().to_string_lossy()
    }))
}

/// 从 `params.kind` 解析存储域。
fn parse_kind(params: &Json) -> Result<Kind, String> {
    let name = params
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Kind::from_domain(&name).ok_or_else(|| format!("未知的 kind: {name}"))
}

/// 把 `BmError` 转成前端期望的 `{error}`（业务失败不抛异常）。
pub fn as_error_value(err: BmError) -> Json {
    err.to_value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DomainFlags;
    use crate::qa_e2e::{temp_dir, Host};
    use crate::store::Store;
    use std::path::Path;

    /// 真实数据里的大整数（13216312592000000，> 2^53）。
    ///
    /// 注意：夹具里**不要用 `BIG + i`**。1.32e16 处 f64 的格距是 2，奇数偏移
    /// 在 JS 里无法精确表示，`JSON.parse` 会取整到相邻偶数 —— 那样两侧必然不等，
    /// 但那是 JS number 的固有精度，不是本批次引入的差异（Rust 保真 u64，反而更准）。
    /// 真实数据里出现的值本身是偶数，落在 f64 可精确表示的格点上，故两侧一致。
    const BIG: u64 = 13216312592000000;

    /// 构造一份「像真实数据」的书签：大整数、嵌套对象、null、布尔。
    fn sample_bookmarks(count: usize) -> Json {
        let mut items: Vec<Json> = Vec::with_capacity(count);
        for i in 0..count {
            items.push(json!({
                "id": format!("bm-{i}"),
                "url": format!("https://example.com/{i}"),
                "title": format!("示例 {i}"),
                "categoryId": "cat-dev",
                "tags": ["a", "b"],
                "favicon": null,
                "geo": { "country": "CN", "asn": BIG },
                "openCount": i,
                "recycled": false,
                "createdAt": BIG
            }));
        }
        Value::Array(items)
    }

    /// 真实 settings.json 里存在、但不在 DEFAULT_SETTINGS 里的 7 个键。
    const UNKNOWN_SETTINGS_KEYS: [&str; 7] = [
        "lockEnabled",
        "lockPassword",
        "organizer",
        "workspaces",
        "smartFolders",
        "currentWorkspace",
        "customAccentColor",
    ];

    fn sample_settings() -> Json {
        json!({
            "theme": "ocean",
            "previewCacheLimitMB": 200,
            "lockEnabled": true,
            "lockPassword": "p@ss",
            "organizer": { "layout": "grid", "nested": { "deep": [1, 2, 3] } },
            "workspaces": [1, 2, 3],
            "smartFolders": { "x": true },
            "currentWorkspace": "w1",
            "customAccentColor": "#ff0000",
            "bigInt": BIG,
            "geoip": { "cityMmdbPath": "D:/x.mmdb" }
        })
    }

    /// T04 核心验收：4 个只读处理器的返回值必须与 Node 侧 fs 读逐字段一致。
    ///
    /// 这里的 Node 侧是**真实侧车**（`qa_e2e::start` 拉起 `sidecar/node-host.mjs`），
    /// 走的是 `loadBookmarks/loadCategories/loadSettings` 的真实实现；
    /// Rust 侧走的是 `dispatch_store` → `Store::get`。两侧独立计算后深度比对。
    #[test]
    fn t04_readonly_handlers_equal_node_fs_reads() {
        let dir = temp_dir("t04-diff");
        let host: Host = crate::qa_e2e::start("bookmarks,categories,settings", &dir);

        // 直接落盘（绕过 host），保证两侧读的是同一份文件
        std::fs::write(
            dir.join("bookmarks.json"),
            serde_json::to_string_pretty(&sample_bookmarks(50)).unwrap(),
        )
        .expect("写书签失败");
        std::fs::write(
            dir.join("categories.json"),
            serde_json::to_string_pretty(&json!([
                { "id": "cat-dev", "name": "开发", "manual": true, "origin": "imported" },
                { "id": "cat-x", "name": "自定义", "tags": ["t"] },
                { "id": "cat-y", "name": "空标签", "tags": [] }
            ]))
            .unwrap(),
        )
        .expect("写分类失败");
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_string_pretty(&sample_settings()).unwrap(),
        )
        .expect("写设置失败");

        let mut failures: Vec<String> = Vec::new();
        // 每个域用全新 Store，避免缓存掩盖「读盘 → 归一化」这一段
        for channel in ["bm:list", "cat:list", "settings:get", "dataDir:get"] {
            let store = Arc::new(
                Store::new(DomainFlags::from_spec("bookmarks,categories,settings"))
                    .expect("构造 Store 失败"),
            );
            let rust = dispatch_store(&store, channel, &[]);
            let rust_value = match rust {
                Some(Ok(v)) => v,
                other => {
                    failures.push(format!("  ✗ {channel}: Rust 返回非预期 {other:?}"));
                    continue;
                }
            };
            let node = host.ask(channel, vec![])["result"].clone();
            if rust_value != node {
                failures.push(format!(
                    "  ✗ {channel}\n     Rust: {}\n     Node: {}",
                    serde_json::to_string(&rust_value).unwrap_or_default(),
                    serde_json::to_string(&node).unwrap_or_default()
                ));
            }
        }

        // settings 的 7 个未知键必须原样保留（真实数据里有，删了就是丢用户配置）
        let store = Arc::new(Store::new(DomainFlags::from_spec("settings")).unwrap());
        let got = match dispatch_store(&store, "settings:get", &[]) {
            Some(Ok(v)) => v,
            other => panic!("settings:get 失败: {other:?}"),
        };
        let expected = sample_settings();
        for key in UNKNOWN_SETTINGS_KEYS {
            assert_eq!(
                got.get(key),
                expected.get(key),
                "未知键 {key} 必须原样保留：{got}"
            );
        }
        assert!(got["bigInt"].is_u64(), "大整数必须保真为 u64");

        drop(host);
        assert!(
            failures.is_empty(),
            "T04 只读处理器与 Node fs 读不一致（{} 处）：\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// 未接管（`BM_RUST_DOMAINS=none`，即默认值）时 4 个分支必须全部转发侧车。
    #[test]
    fn t04_readonly_handlers_forward_when_not_owned() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t04-none");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Arc::new(Store::new(DomainFlags::from_spec("none")).unwrap());
        for channel in ["bm:list", "cat:list", "settings:get", "dataDir:get"] {
            assert!(
                dispatch_store(&store, channel, &[]).is_none(),
                "{channel} 未接管时必须返回 None 转发侧车"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // T05-a：8 个纯写通道
    // -----------------------------------------------------------------------

    const OWNED: &str = "bookmarks,categories,settings";

    fn new_store() -> Arc<Store> {
        Arc::new(Store::new(DomainFlags::from_spec(OWNED)).expect("构造 Store 失败"))
    }

    fn write_seed(dir: &Path, name: &str, data: &Json) {
        std::fs::write(dir.join(name), serde_json::to_string_pretty(data).expect("序列化失败"))
            .expect("写种子文件失败");
    }

    fn read_file(dir: &Path, name: &str) -> Json {
        let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn file_mtime(dir: &Path, name: &str) -> Option<std::time::SystemTime> {
        std::fs::metadata(dir.join(name))
            .ok()
            .and_then(|m| m.modified().ok())
    }

    /// 把 `recycledAt` 这类「每次运行都不同」的时刻字段抹平，便于两侧比对。
    fn mask_timestamps(value: &mut Json) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(_)) = map.get("recycledAt") {
                    map.insert("recycledAt".to_string(), Value::String("<ts>".into()));
                }
                for v in map.values_mut() {
                    mask_timestamps(v);
                }
            }
            Value::Array(items) => {
                for v in items {
                    mask_timestamps(v);
                }
            }
            _ => {}
        }
    }

    fn truncate(value: &Json) -> String {
        let text = serde_json::to_string(value).unwrap_or_default();
        if text.len() > 300 {
            format!("{}…(共 {} 字节)", &text[..300], text.len())
        } else {
            text
        }
    }

    struct Outcome {
        result: Json,
        disk: Json,
        cache: Json,
    }

    fn rust_side(
        dir: &Path,
        channel: &str,
        args: Vec<Json>,
        seeds: &[(&str, Json)],
        read_back: &str,
    ) -> Outcome {
        for (name, data) in seeds {
            write_seed(dir, name, data);
        }
        let store = new_store();
        let result = match dispatch_store(&store, channel, &args) {
            Some(Ok(value)) => value,
            other => panic!("{channel}: Rust 侧返回非预期 {other:?}"),
        };
        let kind = if read_back.starts_with("categories") {
            Kind::Categories
        } else {
            Kind::Bookmarks
        };
        let cache = store.get(kind).expect("读缓存失败");
        Outcome {
            result,
            disk: read_file(dir, read_back),
            cache,
        }
    }

    fn node_side(
        host: &Host,
        dir: &Path,
        channel: &str,
        args: Vec<Json>,
        seeds: &[(&str, Json)],
        read_back: &str,
    ) -> Outcome {
        for (name, data) in seeds {
            write_seed(dir, name, data);
        }
        let result = host.ask(channel, args)["result"].clone();
        Outcome {
            result,
            disk: read_file(dir, read_back),
            cache: Value::Null,
        }
    }

    /// 一次通道的双侧比对：返回值 + 落盘内容（+ bookmarks 的「磁盘 == 缓存」）。
    #[allow(clippy::too_many_arguments)]
    fn compare(
        failures: &mut Vec<String>,
        host: &Host,
        dir: &Path,
        label: &str,
        channel: &str,
        args: Vec<Json>,
        seeds: &[(&str, Json)],
        read_back: &str,
        mask: bool,
    ) {
        let r = rust_side(dir, channel, args.clone(), seeds, read_back);
        let n = node_side(host, dir, channel, args, seeds, read_back);
        let mut rd = r.disk.clone();
        let mut nd = n.disk.clone();
        let mut rc = r.cache.clone();
        if mask {
            mask_timestamps(&mut rd);
            mask_timestamps(&mut nd);
            mask_timestamps(&mut rc);
        }
        if r.result != n.result {
            failures.push(format!(
                "  ✗ {label} 返回值\n     Rust: {}\n     Node: {}",
                truncate(&r.result),
                truncate(&n.result)
            ));
        }
        if rd != nd {
            failures.push(format!(
                "  ✗ {label} 落盘\n     Rust: {}\n     Node: {}",
                truncate(&rd),
                truncate(&nd)
            ));
        }
        let result_same = r.result == n.result;
        let disk_same = rd == nd;
        let node_text = if result_same {
            "同上".to_string()
        } else {
            truncate(&n.result)
        };
        eprintln!(
            "  {} {:<32} 返回 Rust={} Node={} | 落盘 {}",
            if result_same && disk_same { "✓" } else { "✗" },
            label,
            truncate(&r.result),
            node_text,
            if disk_same { "一致" } else { "不一致" }
        );
        // bookmarks 的 normalize 是恒等，故「磁盘 == 缓存」必须成立（INV-2）。
        // categories 的 normalize 会补预设 tags，磁盘存的是原样数据，故不比。
        if read_back.starts_with("bookmarks") && rd != rc {
            failures.push(format!(
                "  ✗ {label} 磁盘 != Rust 缓存\n     disk : {}\n     cache: {}",
                truncate(&rd),
                truncate(&r.cache)
            ));
        }
    }

    /// 含服务端字段（favicon / screenshot / previewHash / geo / whois）的种子数据。
    fn seed_bookmarks() -> Json {
        let mut items = sample_bookmarks(200)
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (i, item) in items.iter_mut().enumerate().take(20) {
            if let Value::Object(map) = item {
                map.insert("favicon".into(), json!(format!("fav-{i}.png")));
                map.insert("screenshot".into(), json!(format!("shot-{i}.png")));
                map.insert("previewHash".into(), json!(format!("hash-{i}")));
                map.insert("geo".into(), json!({ "country": "CN", "city": "Beijing" }));
                map.insert("whois".into(), json!({ "registrar": "MarkMonitor" }));
            }
        }
        Value::Array(items)
    }

    /// `bm:save` 的入参：前 20 条把服务端字段改成客户端值（验证不被覆盖）。
    fn save_payload(seed: &Json) -> Json {
        let items = seed.as_array().cloned().unwrap_or_default();
        let mut out: Vec<Json> = Vec::with_capacity(items.len());
        for (i, mut item) in items.into_iter().enumerate() {
            if i < 20 {
                if let Value::Object(map) = &mut item {
                    map.insert("favicon".into(), json!("client-favicon"));
                    map.insert("screenshot".into(), json!("client-screenshot"));
                    map.insert("previewHash".into(), json!("client-hash"));
                    map.insert("geo".into(), json!({ "country": "CLIENT" }));
                    map.insert("whois".into(), json!({ "registrar": "CLIENT" }));
                    map.insert("title".into(), json!(format!("改后标题 {i}")));
                }
            }
            out.push(item);
        }
        Value::Array(out)
    }

    /// 含重复 url 的种子：验证去重保首次出现。
    fn seed_with_duplicates() -> Json {
        let mut items = sample_bookmarks(200)
            .as_array()
            .cloned()
            .unwrap_or_default();
        // 让后面若干条与前 20 条 url 相同（含大小写/空白差异，验证 trim+lowercase）
        for i in 0..20 {
            let url = items
                .get(i)
                .and_then(|src| src.get("url").cloned())
                .unwrap_or(Value::Null);
            if let Some(Value::Object(dst)) = items.get_mut(100 + i) {
                dst.insert("url".into(), url);
                dst.insert("order".into(), json!(1000 + i));
            }
        }
        Value::Array(items)
    }

    fn seed_categories() -> Json {
        json!([
            { "id": "cat-dev", "name": "开发", "icon": "💻", "color": "#3563ff", "order": 0 },
            { "id": "cat-x", "name": "自定义", "tags": ["t"], "manual": true }
        ])
    }

    fn cat_payload() -> Json {
        json!([
            { "id": "cat-dev", "name": "开发改名", "icon": "💻", "order": 0 },
            { "id": "cat-new", "name": "新分类" }
        ])
    }

    /// 8 个纯写通道：Rust 返回值 / 落盘内容 与真实侧车逐字段一致。
    #[test]
    fn t05_write_channels_match_node() {
        let dir = temp_dir("t05-writes");
        let seed = seed_bookmarks();
        let dup_seed = seed_with_duplicates();
        let cats = seed_categories();
        let cats_new = cat_payload();
        write_seed(&dir, "bookmarks.json", &seed);
        write_seed(&dir, "categories.json", &cats);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let mut failures: Vec<String> = Vec::new();

        let bm_seed = vec![("bookmarks.json", seed.clone())];
        let cat_seed = vec![("categories.json", cats.clone())];

        // 1. bm:save —— 服务端字段必须保留已有值，其余字段被覆盖
        compare(
            &mut failures, &host, &dir, "bm:save（serverFields 保护）", "bm:save",
            vec![save_payload(&seed)], &bm_seed, "bookmarks.json", false,
        );
        // 2. bm:delete
        compare(
            &mut failures, &host, &dir, "bm:delete", "bm:delete",
            vec![json!("bm-5")], &bm_seed, "bookmarks.json", false,
        );
        // 3. bm:deleteBatch
        compare(
            &mut failures, &host, &dir, "bm:deleteBatch", "bm:deleteBatch",
            vec![json!(["bm-1", "bm-2", "bm-3"])], &bm_seed, "bookmarks.json", false,
        );
        // 4. bm:recycleBatch（recycledAt 是时刻值，两侧必然不同 → 抹平后比对）
        compare(
            &mut failures, &host, &dir, "bm:recycleBatch", "bm:recycleBatch",
            vec![json!(["bm-7", "bm-8", "bm-9"])], &bm_seed, "bookmarks.json", true,
        );
        // 5. bm:clearAll
        compare(
            &mut failures, &host, &dir, "bm:clearAll", "bm:clearAll",
            vec![], &bm_seed, "bookmarks.json", false,
        );
        // 6. bm:reorder（含一个不存在的 id）
        compare(
            &mut failures, &host, &dir, "bm:reorder", "bm:reorder",
            vec![json!([{ "id": "bm-0", "order": 99 }, { "id": "bm-1", "order": 98 }, { "id": "nope", "order": 1 }])],
            &bm_seed, "bookmarks.json", false,
        );
        // 7. bm:removeDuplicates
        let dup_seed_vec = vec![("bookmarks.json", dup_seed)];
        compare(
            &mut failures, &host, &dir, "bm:removeDuplicates", "bm:removeDuplicates",
            vec![], &dup_seed_vec, "bookmarks.json", false,
        );
        // 8. cat:save
        compare(
            &mut failures, &host, &dir, "cat:save", "cat:save",
            vec![cats_new], &cat_seed, "categories.json", false,
        );

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            failures.is_empty(),
            "T05-a 写通道与 Node 不等价（{} 处）：\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// 8 个通道 × 非法入参：返回值必须与 Node 一致（含 `{error}` 文案）。
    #[test]
    fn t05_write_channels_error_cases_match_node() {
        let dir = temp_dir("t05-errors");
        let seed = seed_bookmarks();
        let cats = seed_categories();
        write_seed(&dir, "bookmarks.json", &seed);
        write_seed(&dir, "categories.json", &cats);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);

        let bm_seed = vec![("bookmarks.json", seed.clone())];
        let cat_seed = vec![("categories.json", cats.clone())];
        let mut failures: Vec<String> = Vec::new();

        /// 一条非法入参用例：标签 / 实参 / 该用例要重写的种子文件。
        struct ErrorCase<'a> {
            label: &'a str,
            args: Vec<Json>,
            seeds: Vec<(&'a str, Json)>,
        }
        let cases: Vec<ErrorCase<'_>> = vec![
            ErrorCase { label: "bm:save 非数组", args: vec![json!("不是数组")], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:save 非法 url", args: vec![json!([{ "id": "x", "url": "javascript:alert(1)" }])], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:save 缺 id", args: vec![json!([{ "url": "https://a.com" }])], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:save 空数组（合法）", args: vec![json!([])], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:deleteBatch 非字符串数组", args: vec![json!("nope")], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:deleteBatch 含非字符串", args: vec![json!(["bm-1", 5])], seeds: bm_seed.clone() },
            ErrorCase { label: "bm:recycleBatch 非字符串数组", args: vec![json!({ "a": 1 })], seeds: bm_seed.clone() },
            ErrorCase { label: "cat:save 非数组", args: vec![json!("nope")], seeds: cat_seed.clone() },
            ErrorCase { label: "cat:save name 超长", args: vec![json!([{ "id": "c1", "name": "x".repeat(201) }])], seeds: cat_seed.clone() },
            ErrorCase { label: "cat:save 非对象项", args: vec![json!(["字符串"])], seeds: cat_seed.clone() },
        ];
        for case in cases {
            let channel = case.label.split(' ').next().unwrap_or("");
            let r = rust_side(&dir, channel, case.args.clone(), &case.seeds, "bookmarks.json");
            let n = node_side(&host, &dir, channel, case.args, &case.seeds, "bookmarks.json");
        let same = r.result == n.result;
        let node_text = if same {
            "同上".to_string()
        } else {
            truncate(&n.result)
        };
        eprintln!(
            "  {} {:<32} Rust={} Node={}",
            if same { "✓" } else { "✗" },
            case.label,
            truncate(&r.result),
            node_text
        );
        if !same {
            failures.push(format!(
                "  ✗ {}\n     Rust: {}\n     Node: {}",
                case.label,
                truncate(&r.result),
                truncate(&n.result)
            ));
        }
        }

        // bm:reorder 非数组：Node 抛的是 V8 TypeError 文案（"orders.map is not a function"），
        // 与本分支的中文文案不同 —— 这是唯一一处已确认允许的文案分歧，故只断言「两侧都是 error」。
        let r = rust_side(
            &dir,
            "bm:reorder",
            vec![json!("nope")],
            &[("bookmarks.json", seed.clone())],
            "bookmarks.json",
        );
        let n = host.ask("bm:reorder", vec![json!("nope")])["result"].clone();
        assert_eq!(
            r.result.get("error").and_then(|e| e.as_str()),
            Some("排序参数无效"),
            "Rust 侧应返回中文文案，实际 {}",
            truncate(&r.result)
        );
        assert!(
            n.get("error").and_then(|e| e.as_str()).map(|s| !s.is_empty()).unwrap_or(false),
            "Node 侧也应返回非空 error（文案是 V8 的 TypeError，允许不同），实际 {n}"
        );

        // bm:save 超 10000 条
        let too_many: Vec<Json> = (0..10_001)
            .map(|i| json!({ "id": format!("bm-{i}"), "url": format!("https://example.com/{i}") }))
            .collect();
        let r = rust_side(
            &dir,
            "bm:save",
            vec![Value::Array(too_many.clone())],
            &[("bookmarks.json", seed.clone())],
            "bookmarks.json",
        );
        let n = node_side(
            &host,
            &dir,
            "bm:save",
            vec![Value::Array(too_many)],
            &[("bookmarks.json", seed)],
            "bookmarks.json",
        );
        assert_eq!(r.result, n.result, "bm:save 超 10000 条两侧必须一致");

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            failures.is_empty(),
            "T05-a 非法入参处理与 Node 不一致（{} 处）：\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// 「不写盘」与「必须写盘」的边界：用文件 mtime 判定，而不是只看返回值。
    #[test]
    fn t05_no_write_and_must_write_boundaries() {
        let dir = temp_dir("t05-boundaries");
        let seed = seed_bookmarks();
        write_seed(&dir, "bookmarks.json", &seed);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);

        // 1) bm:recycleBatch 空数组 → {count:0} 且不写盘
        for (label, who) in [("Rust", true), ("Node", false)] {
            write_seed(&dir, "bookmarks.json", &seed);
            std::thread::sleep(std::time::Duration::from_millis(20));
            let before = file_mtime(&dir, "bookmarks.json");
            let result = if who {
                // 注意：这里不能传 seeds —— rust_side 会先重写种子文件，mtime 基线就被污染了
                rust_side(&dir, "bm:recycleBatch", vec![json!([])], &[], "bookmarks.json").result
            } else {
                host.ask("bm:recycleBatch", vec![json!([])])["result"].clone()
            };
            let after = file_mtime(&dir, "bookmarks.json");
            assert_eq!(result, json!({ "count": 0 }), "{label} 应返回 count:0，实际 {result}");
            assert_eq!(before, after, "{label}: bm:recycleBatch([]) 不得写盘（mtime 变了）");
        }

        // 2) bm:reorder 空 orders → {changed:0} 且不写盘
        for (label, who) in [("Rust", true), ("Node", false)] {
            write_seed(&dir, "bookmarks.json", &seed);
            std::thread::sleep(std::time::Duration::from_millis(20));
            let before = file_mtime(&dir, "bookmarks.json");
            let result = if who {
                rust_side(&dir, "bm:reorder", vec![json!([])], &[], "bookmarks.json").result
            } else {
                host.ask("bm:reorder", vec![json!([])])["result"].clone()
            };
            let after = file_mtime(&dir, "bookmarks.json");
            assert_eq!(result, json!({ "changed": 0 }), "{label} 应返回 changed:0，实际 {result}");
            assert_eq!(before, after, "{label}: bm:reorder([]) 不得写盘（mtime 变了）");
        }

        // 3) bm:removeDuplicates 无重复 → 仍然写盘（JS 无条件 saveBookmarks）
        for (label, who) in [("Rust", true), ("Node", false)] {
            write_seed(&dir, "bookmarks.json", &seed);
            std::thread::sleep(std::time::Duration::from_millis(20));
            let before = file_mtime(&dir, "bookmarks.json");
            let result = if who {
                rust_side(&dir, "bm:removeDuplicates", vec![], &[], "bookmarks.json").result
            } else {
                host.ask("bm:removeDuplicates", vec![])["result"].clone()
            };
            let after = file_mtime(&dir, "bookmarks.json");
            assert_eq!(
                result,
                json!({ "removed": 0, "kept": 200 }),
                "{label}: 无重复时应返回 removed:0 / kept:200，实际 {result}"
            );
            assert_ne!(before, after, "{label}: 无重复也必须写盘（mtime 未变）");
        }

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `none` 对照：8 个写通道必须全部返回 `None`（转发侧车）。
    #[test]
    fn t05_write_channels_forward_when_not_owned() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t05-none");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Arc::new(Store::new(DomainFlags::from_spec("none")).unwrap());
        let channels = [
            "bm:save",
            "bm:delete",
            "bm:deleteBatch",
            "bm:recycleBatch",
            "bm:clearAll",
            "bm:reorder",
            "bm:removeDuplicates",
            "cat:save",
        ];
        for channel in channels {
            assert!(
                dispatch_store(&store, channel, &[]).is_none(),
                "{channel} 未接管时必须返回 None 转发侧车"
            );
        }
        // 只接管 categories 时：cat:save 命中，7 个 bookmarks 通道转发
        let partial = Arc::new(Store::new(DomainFlags::from_spec("categories")).unwrap());
        assert!(dispatch_store(&partial, "cat:save", &[json!([])]).is_some());
        for channel in channels {
            if channel == "cat:save" {
                continue;
            }
            assert!(
                dispatch_store(&partial, channel, &[]).is_none(),
                "{channel} 在 categories-only 下必须转发"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// URL 校验必须与前端 `new URL()` 逐条一致 —— P0 回归护栏。
    ///
    /// 手写判定会把「路径/查询里带空格、含 tab」的合法 URL 误杀（URL 规范要求把空格
    /// 百分号编码、把 tab/换行剥离，这些 URL 是合法的），而 `bm:save` 对列表每一项校验，
    /// 一项不过整批 `{error}` → 用户一条都存不进去。故这里逐条与真实侧车比对。
    #[test]
    fn t05_url_validation_matches_new_url() {
        let dir = temp_dir("t05-url");
        write_seed(&dir, "bookmarks.json", &json!([]));
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let mut failures: Vec<String> = Vec::new();

        let cases: Vec<(&str, &str)> = vec![
            ("路径带空格", "https://example.com/my file.pdf"),
            ("CJK 路径带空格", "https://例子.com/路径 一"),
            ("查询带空格", "https://example.com/?q=a b#frag"),
            ("路径含 tab", "https://example.com/x\ty"),
            ("host 带空格", "https://exa mple.com/"),
            ("大写 scheme", "HTTP://Example.COM/A"),
            ("前后空白", "  https://example.com/  "),
            ("javascript 协议", "javascript:alert(1)"),
            ("file 协议", "file:///etc/passwd"),
            ("http 空 host", "http://"),
            ("https 空 host", "https://"),
            ("空串", ""),
        ];
        for (label, raw) in cases {
            let list = json!([{ "id": "u1", "url": raw }]);
            let seeds: Vec<(&str, Json)> = vec![("bookmarks.json", json!([]))];
            let r = rust_side(&dir, "bm:save", vec![list.clone()], &seeds, "bookmarks.json");
            let n = node_side(&host, &dir, "bm:save", vec![list], &seeds, "bookmarks.json");
            let accepted = |v: &Json| *v == json!(true);
            let same = r.result == n.result && r.disk == n.disk;
            eprintln!(
                "  {} {:<14} {:<34} JS={:<7} Rust={:<7}",
                if same { "✓" } else { "✗" },
                label,
                format!("{raw:?}"),
                if accepted(&n.result) { "接受" } else { "拒绝" },
                if accepted(&r.result) { "接受" } else { "拒绝" }
            );
            if !same {
                failures.push(format!(
                    "  ✗ {label} ({raw:?})\n     Rust 返回 {} / 落盘 {}\n     Node 返回 {} / 落盘 {}",
                    truncate(&r.result),
                    truncate(&r.disk),
                    truncate(&n.result),
                    truncate(&n.disk)
                ));
            }
        }

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            failures.is_empty(),
            "URL 校验与 new URL() 不一致（{} 处）：\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// P0 回归护栏：200 条正常 + 第 201 条 URL 带空格 → 两侧都必须**接受并落盘**。
    ///
    /// 手写 URL 判定会在这里整批返回 `{error}`，是「用户一条书签都存不进去」的直接成因。
    #[test]
    fn t05_bm_save_accepts_url_with_space() {
        let dir = temp_dir("t05-url-space");
        let mut items = seed_bookmarks().as_array().cloned().unwrap_or_default();
        items.push(json!({
            "id": "bm-space",
            "url": "https://example.com/my file.pdf",
            "title": "带空格的合法 URL"
        }));
        let payload = Value::Array(items);
        let seeds: Vec<(&str, Json)> = vec![("bookmarks.json", json!([]))];

        write_seed(&dir, "bookmarks.json", &json!([]));
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let mut failures: Vec<String> = Vec::new();
        compare(
            &mut failures, &host, &dir, "bm:save 含带空格 URL", "bm:save",
            vec![payload], &seeds, "bookmarks.json", false,
        );
        let r = rust_side(&dir, "bm:save", vec![Value::Array(
            {
                let mut v = seed_bookmarks().as_array().cloned().unwrap_or_default();
                v.push(json!({ "id": "bm-space", "url": "https://example.com/my file.pdf" }));
                v
            }
        )], &seeds, "bookmarks.json");

        assert_eq!(r.result, json!(true), "带空格的合法 URL 必须被接受，实际 {}", truncate(&r.result));
        assert_eq!(
            r.disk.as_array().map(|a| a.len()),
            Some(201),
            "201 条必须全部落盘，实际 {}",
            truncate(&r.disk)
        );
        assert_eq!(
            r.disk[200]["url"],
            json!("https://example.com/my file.pdf"),
            "URL 必须原样落盘（不得被百分号编码改写）"
        );

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// 纯函数级断言：`bm:add`（T05-b）复用同一个 `is_valid_http_url`，先把它的边界钉住。
    #[test]
    fn t05_is_valid_http_url_pure_cases() {
        // P0：带空格 / tab 的合法 URL 必须接受
        assert!(is_valid_http_url(&json!("https://example.com/my file.pdf")));
        assert!(is_valid_http_url(&json!("https://例子.com/路径 一")));
        assert!(is_valid_http_url(&json!("https://example.com/?q=a b#frag")));
        assert!(is_valid_http_url(&json!("https://example.com/x\ty")));
        // 大小写 scheme、前后空白
        assert!(is_valid_http_url(&json!("HTTP://Example.COM/A")));
        assert!(is_valid_http_url(&json!("  https://example.com/  ")));
        // 危险协议与非法 URL
        assert!(!is_valid_http_url(&json!("javascript:alert(1)")));
        assert!(!is_valid_http_url(&json!("file:///etc/passwd")));
        assert!(!is_valid_http_url(&json!("data:text/html,<script>")));
        assert!(!is_valid_http_url(&json!("ftp://example.com/a")));
        assert!(!is_valid_http_url(&json!("http://")));
        assert!(!is_valid_http_url(&json!("https://")));
        assert!(!is_valid_http_url(&json!("https:://x")));
        // host 里的空格是 forbidden host code point
        assert!(!is_valid_http_url(&json!("https://exa mple.com/")));
        // 非字符串 / 空串 / 超长
        assert!(!is_valid_http_url(&json!("")));
        assert!(!is_valid_http_url(&json!(null)));
        assert!(!is_valid_http_url(&json!(123)));
        assert!(!is_valid_http_url(&json!(format!("https://example.com/{}", "a".repeat(4090)))));
    }

    /// `format_iso` 必须与 JS `new Date().toISOString()` 同形且数值正确。
    #[test]
    fn t05_format_iso_matches_js_to_iso_string() {
        assert_eq!(format_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_iso(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
        // 闰日
        assert_eq!(format_iso(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
        // 负数（1970 之前）走 div_euclid 分支
        assert_eq!(format_iso(-86_400_000), "1969-12-31T00:00:00.000Z");
        assert_eq!(format_iso(86_399_999), "1970-01-01T23:59:59.999Z");

        let now = now_iso();
        let bytes = now.as_bytes();
        assert_eq!(now.len(), 24, "toISOString 固定 24 字符，实际 {now}");
        assert!(now.ends_with('Z'), "必须以 Z 结尾，实际 {now}");
        let shape: Vec<bool> = bytes
            .iter()
            .enumerate()
            .map(|(i, b)| match i {
                4 | 7 => *b == b'-',
                10 => *b == b'T',
                13 | 16 => *b == b':',
                19 => *b == b'.',
                23 => *b == b'Z',
                _ => b.is_ascii_digit(),
            })
            .collect();
        assert!(shape.iter().all(|ok| *ok), "格式不合 YYYY-MM-DDTHH:mm:ss.sssZ：{now}");
        // 毫秒固定 3 位
        assert_eq!(&now[20..23].chars().count(), &3);

        // 能被 serde 当普通字符串原样落盘
        let round: Json = serde_json::from_str(&serde_json::to_string(&Value::String(now_iso())).unwrap()).unwrap();
        assert!(round.is_string(), "时间戳必须作为字符串往返：{round}");
    }

    /// 部分接管：只命中已接管的域，其余仍然转发。
    #[test]
    fn t04_partial_ownership_hits_only_owned_domain() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t04-partial");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Arc::new(Store::new(DomainFlags::from_spec("bookmarks")).unwrap());

        assert!(dispatch_store(&store, "bm:list", &[]).is_some(), "bookmarks 已接管");
        assert!(dispatch_store(&store, "cat:list", &[]).is_none(), "categories 未接管");
        assert!(dispatch_store(&store, "settings:get", &[]).is_none(), "settings 未接管");
        // dataDir 指针在 settings.json 里，settings 未接管 → 转发
        assert!(dispatch_store(&store, "dataDir:get", &[]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
