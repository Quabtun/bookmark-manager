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
//! - T05-b（本批）：`bm:add` / `bm:update` / `bm:updateBatch` —— 带 favicon/截图富化编排。
//!   富化不在 Rust 侧做（要用 Node 的网络与窗口能力），而是**写盘完成后** spawn 一个
//!   `bm:enrich` 交给侧车；侧车落盘用字段级 `store.patch`，不整域回写。
//! - 批 2：`io.importBatch` / `io.importReplace` / `snap.restoreCategories` 三个
//!   **侧车反向 RPC**（不是前端通道，入口仍是侧车持有的 `io:import*` / `snap:restore`）。
//!   根治「残留分叉」：侧车原实现是「读镜像 → 改 → 经 hostWrite 整域写回」，持的是
//!   Node 的 Promise 链锁，与 Rust 域锁内复合操作并发会互相覆盖（lost update），即
//!   `qa_e2e::t05b_host_path_fork_is_real` 记录的分叉。根治 = 复合操作整体移进 Rust
//!   域锁；侧车只留对话框 / GBK 解码 / HTML·CSV 解析 / 分类建议（纯计算或只读）。
//!   同批 `store.write` 进域锁：classify:apply / settings:save 等剩余 hostWrite 调用方
//!   都是「整域替换」语义，持锁写入后不再有锁外写盘。
//!
//! ## 一处刻意的缩范围：`settings:save` 不迁（12 → 11）
//! 设计文档列了 12 个写通道，其中 `settings:save`（ipc.js:1050）额外要调一行
//! `clearProxyCache()`。迁它就得凭空发明一个 `settings:afterSave` 反向通道去清
//! Node 侧的代理缓存，收益不抵复杂度。它留在侧车后，写依然经双模 `store.js`
//! 落到 Rust，**单一写入者契约不受影响**，故本批实际只迁 11 个。
//!
//! ## 接管门控
//! 每个分支只在 `BM_RUST_DOMAINS` 接管该域时命中，否则返回 `None` 转发侧车。
//! 默认开关为 `none` → 4 个分支全部不命中 → 行为与阶段一逐字一致。
//! `bm_ipc` 命令保留不删，作为回滚通道。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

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
    _bridge: &Bridge,
    store: &Arc<Store>,
    channel: &str,
    args: &[Json],
) -> Option<Result<Json, String>> {
    let outcome = dispatch_store_inner(store, channel, args);
    // 富化必须在域事务锁**释放之后**触发（dispatch_store_inner 返回时锁已释放）。
    // 这里只是投递一个 fire-and-forget 的侧车调用，不等待结果。
    if let Some(result) = &outcome {
        for request in &result.enrich {
            spawn_enrich(app, request.ids.clone(), request.url.clone());
        }
    }
    outcome.map(|result| result.response)
}

/// 一次富化请求：一组共享同一 url 的 id + 该 url。
#[derive(Clone)]
pub struct EnrichRequest {
    pub ids: Vec<String>,
    pub url: String,
}

/// 写处理器的返回：响应体 + 零个或多个富化请求。
pub struct WriteResult {
    pub response: Result<Json, String>,
    pub enrich: Vec<EnrichRequest>,
}

impl WriteResult {
    pub fn just(response: Result<Json, String>) -> Self {
        Self { response, enrich: Vec::new() }
    }

    pub fn with_enrich(response: Result<Json, String>, ids: Vec<String>, url: String) -> Self {
        let enrich = if response.is_ok() && !ids.is_empty() && !url.is_empty() {
            vec![EnrichRequest { ids, url }]
        } else {
            Vec::new()
        };
        Self { response, enrich }
    }
}

/// 投递富化请求给侧车（`bm:enrich`）。失败只记日志 —— 富化是旁路增强。
fn spawn_enrich(app: &AppHandle, ids: Vec<String>, url: String) {
    if ids.is_empty() || url.is_empty() {
        return;
    }
    let app = app.clone();
    let payload = vec![
        Value::Array(ids.into_iter().map(Value::String).collect()),
        Value::String(url),
    ];
    tauri::async_runtime::spawn(async move {
        let bridge = app.state::<Bridge>();
        if let Err(err) = bridge.call_sidecar("bm:enrich", payload).await {
            eprintln!("[tauri] bm:enrich 失败（不影响主流程）: {err}");
        }
    });
}

/// 分发表本体：不依赖 `AppHandle` / `Bridge`，便于单测直接调用。
///
/// **门控**：只有 `BM_RUST_DOMAINS` 接管对应域时才命中；未接管一律 `None`（转发侧车）。
/// 默认开关 `none` → 全部不命中 → 与阶段一行为完全一致。
///
/// 生产路径走 `dispatch()`（它额外负责写盘后投递 `bm:enrich`）；本入口是
/// 单测与 `bm_status` 诊断用的纯函数视图，故在 lib 构建里没有调用者。
#[allow(dead_code, unused_variables)]
pub fn dispatch_store(
    store: &Arc<Store>,
    channel: &str,
    args: &[Json],
) -> Option<Result<Json, String>> {
    // 单测直接调这个入口：不触发富化（富化需要 AppHandle，且是旁路增强）。
    dispatch_store_inner(store, channel, args).map(|result| result.response)
}

/// `dispatch_store` 的内部版本：保留 `WriteResult`，供 `dispatch()` 取富化请求。
fn dispatch_store_inner(store: &Arc<Store>, channel: &str, args: &[Json]) -> Option<WriteResult> {
    match channel {
        "bm:list" => read_domain(store, Kind::Bookmarks).map(WriteResult::just),
        "cat:list" => read_domain(store, Kind::Categories).map(WriteResult::just),
        "settings:get" => read_domain(store, Kind::Settings).map(WriteResult::just),
        // dataDir 指针写在 settings.json 里：只有接管 settings 时，Rust 的目录视图
        // 才被保证与 Node 同步（Node 切换目录后会通过 store.setDataDir 同步过来）。
        "dataDir:get" => {
            if !store.owns(Kind::Settings) {
                return None;
            }
            Some(WriteResult::just(Ok(json!({
                "current": store.data_dir().to_string_lossy(),
                "default": store.default_dir().to_string_lossy()
            }))))
        }
        "bm:save" => owned_write(store, Kind::Bookmarks, args, bm_save).map(WriteResult::just),
        "bm:delete" => owned_write(store, Kind::Bookmarks, args, bm_delete).map(WriteResult::just),
        "bm:deleteBatch" => owned_write(store, Kind::Bookmarks, args, bm_delete_batch).map(WriteResult::just),
        "bm:recycleBatch" => owned_write(store, Kind::Bookmarks, args, bm_recycle_batch).map(WriteResult::just),
        "bm:clearAll" => owned_write(store, Kind::Bookmarks, args, bm_clear_all).map(WriteResult::just),
        "bm:reorder" => owned_write(store, Kind::Bookmarks, args, bm_reorder).map(WriteResult::just),
        "bm:removeDuplicates" => owned_write(store, Kind::Bookmarks, args, bm_remove_duplicates).map(WriteResult::just),
        "cat:save" => owned_write(store, Kind::Categories, args, cat_save).map(WriteResult::just),
        "bm:add" => owned_write_enrich(store, Kind::Bookmarks, args, bm_add),
        "bm:update" => owned_write_enrich(store, Kind::Bookmarks, args, bm_update),
        "bm:updateBatch" => owned_write_enrich(store, Kind::Bookmarks, args, bm_update_batch),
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
    owned_write_core(store, kind, args, |s, a| WriteResult::just(handler(s, a)))
        .map(|result| result.response)
}

/// 同上，但处理器可以回报富化请求（`bm:add` / `bm:update` / `bm:updateBatch`）。
fn owned_write_enrich(
    store: &Arc<Store>,
    kind: Kind,
    args: &[Json],
    handler: fn(&Arc<Store>, &[Json]) -> WriteResult,
) -> Option<WriteResult> {
    owned_write_core(store, kind, args, handler)
}

/// 门控 + 域事务锁：所有写通道共用的最外层。
fn owned_write_core(
    store: &Arc<Store>,
    kind: Kind,
    args: &[Json],
    handler: impl FnOnce(&Arc<Store>, &[Json]) -> WriteResult,
) -> Option<WriteResult> {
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
        Err(err) => return Some(WriteResult::just(Ok(as_error_value(err)))),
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
    // URL 校验只针对**新增**条目，已存在的条目不再校验 —— 必须与 ipc.js:127 逐字一致。
    //
    // 为什么要放宽：bm:save 是「把已有的列表存回去」，威胁模型不是防用户输入
    //（那条由 bm:add / bm:update 的 is_valid_http_url 拦着）。而浏览器导入进来的
    // 书签小工具（javascript:）会让整批 all() 失败 → 不写盘 → 调用方 persistAll()
    // 又不看返回值 → 批量校验的结果一直存不进去，用户只看到「校验完成 ✅」。
    // 已存在的条目本来就在磁盘上，放行它不引入新的攻击面。
    let valid = items.iter().all(|item| {
        if !item.is_object() {
            return false;
        }
        let id = item.get("id").unwrap_or(&NULL);
        if !is_valid_id(id) {
            return false;
        }
        match id.as_str() {
            Some(id) if existing_by_id.contains_key(id) => true,
            _ => is_valid_http_url(item.get("url").unwrap_or(&NULL)),
        }
    });
    if !valid {
        return Ok(error_value("书签数据格式无效"));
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

// ---------------------------------------------------------------------------
// T05-b：3 个带富化编排的写通道
// ---------------------------------------------------------------------------

/// JS 真值判定（复刻 `bookmark.readStatus || undefined` 这类 `||` 语义）。
fn js_truthy(value: Option<&Json>) -> bool {
    match value {
        None => false,
        Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// 当前毫秒时间戳（与 `Date.now()` 同义）。
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// base36 字符集（`Math.random().toString(36)` 用的同一套）。
const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// 复刻 `genId(prefix)` = `prefix-<Date.now()>-<Math.random().toString(36).slice(2,7)>`。
///
/// 随机数用「纳秒时钟 + 进程内自增序号」合成：不引入 rand 依赖，
/// 且同一纳秒内并发调用也不会撞 id。
fn gen_id(prefix: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut mixed = nanos.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(seq);
    mixed ^= mixed >> 33;
    mixed = mixed.wrapping_mul(0xff51afd7ed558ccd);
    mixed ^= mixed >> 33;
    let mut tail = String::with_capacity(5);
    for _ in 0..5 {
        tail.push(BASE36[(mixed % 36) as usize] as char);
        mixed /= 36;
    }
    format!("{prefix}-{}-{tail}", now_millis())
}

/// `bm:update` / `bm:updateBatch` 的字段白名单 —— 与 ipc.js:112 的
/// `BM_UPDATE_ALLOWED_FIELDS` 逐字一致（25 个，禁止覆盖 id / createdAt 等关键字段）。
const BM_UPDATE_ALLOWED_FIELDS: [&str; 25] = [
    "url", "title", "description", "categoryId", "manualCategoryId", "manualSet",
    "autoCategorySuggested", "tags", "notes", "favicon", "previewHash",
    "status", "statusCheckedAt", "geo", "whois", "pinned", "archived",
    "recycled", "recycledAt", "readStatus", "openCount", "lastOpenedAt",
    "addedAt", "order", "_isManual",
];

/// 按白名单过滤 patch（顺序与 JS 的 `Object.keys(patch)` 遍历一致）。
fn filter_patch(patch: &Json) -> Json {
    let mut out = serde_json::Map::new();
    if let Value::Object(map) = patch {
        for key in BM_UPDATE_ALLOWED_FIELDS {
            if let Some(value) = map.get(key) {
                out.insert(key.to_string(), value.clone());
            }
        }
    }
    Value::Object(out)
}

/// `bm:add {bookmark}` → ipc.js:146。构造条目 → push → 写盘 → 返回该条目。
fn bm_add(store: &Arc<Store>, args: &[Json]) -> WriteResult {
    let bookmark = arg(args, 0);
    // JS: !bookmark || !bookmark.url || !isValidHttpUrl(bookmark.url)
    let url = match bookmark.get("url") {
        Some(url) if bookmark.is_object() => url.clone(),
        _ => {
            return WriteResult::just(Ok(error_value("无效的 URL，仅允许 http/https 协议")));
        }
    };
    if !is_valid_http_url(&url) {
        return WriteResult::just(Ok(error_value("无效的 URL，仅允许 http/https 协议")));
    }
    let url_text = url.as_str().unwrap_or("").to_string();
    let now = now_millis();
    let mut map = serde_json::Map::new();
    let mut put = |key: &str, value: Json| {
        map.insert(key.to_string(), value);
    };
    put("id", json!(gen_id("bm")));
    put("url", json!(url_text));
    put(
        "title",
        bookmark
            .get("title")
            .filter(|v| js_truthy(Some(v)))
            .cloned()
            .unwrap_or_else(|| json!(url_text)),
    );
    put(
        "description",
        bookmark.get("description").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!("")),
    );
    let category = bookmark.get("categoryId").filter(|v| js_truthy(Some(v))).cloned().unwrap_or(Value::Null);
    put("categoryId", category.clone());
    put("manualCategoryId", category);
    put("manualSet", json!(js_truthy(bookmark.get("manualSet"))));
    put("autoCategorySuggested", Value::Null);
    put(
        "tags",
        bookmark.get("tags").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!([])),
    );
    put(
        "notes",
        bookmark.get("notes").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!("")),
    );
    put("favicon", Value::Null);
    put("previewHash", Value::Null);
    put("status", json!("unknown"));
    put("statusCheckedAt", Value::Null);
    put("geo", Value::Null);
    put("whois", Value::Null);
    put("pinned", json!(js_truthy(bookmark.get("pinned"))));
    put("archived", json!(false));
    put("recycled", json!(false));
    put("recycledAt", Value::Null);
    // ⚠️ JS 是 `bookmark.readStatus || undefined`：值为假（null/''/0/false）时该键
    // 被 JSON.stringify 丢掉，**键不存在**。写成 null 就与 Node 分叉了。
    if js_truthy(bookmark.get("readStatus")) {
        put("readStatus", bookmark.get("readStatus").cloned().unwrap_or(Value::Null));
    }
    put("openCount", json!(0));
    put("lastOpenedAt", Value::Null);
    put("createdAt", json!(now));
    put("addedAt", json!(now));
    let item = Value::Object(map);

    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return WriteResult::just(Ok(err_value)),
    };
    let mut list = current.as_array().cloned().unwrap_or_default();
    list.push(item.clone());
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(list)) {
        return WriteResult::just(Ok(err_value));
    }
    let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    WriteResult::with_enrich(Ok(item), vec![id], url_text)
}

/// `bm:update {id, patch}` → ipc.js:209。白名单过滤后合并，URL 变化时回报富化。
fn bm_update(store: &Arc<Store>, args: &[Json]) -> WriteResult {
    let id = arg(args, 0);
    let patch = arg(args, 1);
    if !is_valid_id(&id) || !patch.is_object() {
        return WriteResult::just(Ok(error_value("书签更新数据无效")));
    }
    if let Some(url) = patch.get("url") {
        if !is_valid_http_url(url) {
            return WriteResult::just(Ok(error_value("无效的 URL，仅允许 http/https 协议")));
        }
    }
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return WriteResult::just(Ok(err_value)),
    };
    let mut list = current.as_array().cloned().unwrap_or_default();
    let id_text = id.as_str().unwrap_or("").to_string();
    let index = match list.iter().position(|item| item.get("id") == Some(&id)) {
        Some(index) => index,
        None => return WriteResult::just(Ok(Value::Null)), // JS: 找不到返回 null
    };

    let clean = filter_patch(&patch);
    let is_manual = js_truthy(clean.get("_isManual"));
    let safe_patch = match &clean {
        Value::Object(map) => {
            let mut m = map.clone();
            m.remove("_isManual");
            Value::Object(m)
        }
        other => other.clone(),
    };
    let old_url = list[index].get("url").cloned().unwrap_or(Value::Null);
    let new_url = safe_patch.get("url").cloned();
    // JS: safePatch.url && safePatch.url !== list[idx].url
    let url_changed = js_truthy(new_url.as_ref()) && new_url.as_ref() != Some(&old_url);

    let mut merged = spread_merge(list[index].clone(), safe_patch);
    if let Value::Object(map) = &mut merged {
        map.insert("updatedAt".to_string(), json!(now_millis()));
        // 改动 categoryId 且明确是手动操作 → 记录 manual
        if safe_patch_has_category_id(&clean) && is_manual {
            let category = patch.get("categoryId").cloned().unwrap_or(Value::Null);
            map.insert("manualCategoryId".to_string(), category);
            map.insert("manualSet".to_string(), json!(true));
        }
    }
    list[index] = merged.clone();
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(list)) {
        return WriteResult::just(Ok(err_value));
    }
    let enrich_url = if url_changed {
        new_url.and_then(|v| v.as_str().map(|s| s.to_string())).unwrap_or_default()
    } else {
        String::new()
    };
    WriteResult::with_enrich(Ok(merged), vec![id_text], enrich_url)
}

/// `safePatch.categoryId !== undefined`（ipc.js:278 / :318）。
///
/// ⚠️ JS 里 `null !== undefined` 为**真**，所以 `categoryId: null` 也算「显式改动了分类」，
/// 会连带写 `manualCategoryId / manualSet`。写成「存在且非 null」就与 Node 分叉了。
/// 至于 `undefined`：JSON 线上不存在该值（`JSON.stringify` 会丢掉值为 undefined 的键），
/// 因此「键存在」在此处即等价于 JS 的 `!== undefined`。
fn safe_patch_has_category_id(clean: &Json) -> bool {
    clean.get("categoryId").is_some()
}

/// `bm:updateBatch {items}` → ipc.js:265。逐项白名单合并，按 url 分组回报富化。
fn bm_update_batch(store: &Arc<Store>, args: &[Json]) -> WriteResult {
    let items = arg(args, 0);
    let list_arg = match items.as_array() {
        Some(list) => list,
        None => {
            return WriteResult::just(Ok(json!({ "error": "批量更新数据无效", "count": 0 })));
        }
    };
    if list_arg.is_empty() {
        return WriteResult::just(Ok(json!({ "error": "批量更新数据无效", "count": 0 })));
    }
    if list_arg.len() > 5000 {
        return WriteResult::just(Ok(json!({ "error": "单次批量更新不能超过 5000 条", "count": 0 })));
    }
    let current = match read_json_or_error(store, Kind::Bookmarks) {
        Ok(value) => value,
        Err(err_value) => return WriteResult::just(Ok(err_value)),
    };
    let mut list = current.as_array().cloned().unwrap_or_default();
    let mut count: usize = 0;
    // url → 变更条目的 id（JS 侧是按 url 反查条目，Rust 侧写盘时已知 id，更精确）
    let mut by_url: HashMap<String, Vec<String>> = HashMap::new();

    for entry in list_arg {
        if !entry.is_object() {
            continue;
        }
        let id = match entry.get("id") {
            Some(id) => id.clone(),
            None => continue,
        };
        let data = match entry.get("data") {
            Some(data) => data.clone(),
            None => continue,
        };
        if !is_valid_id(&id) || !data.is_object() {
            continue;
        }
        let id_text = id.as_str().unwrap_or("").to_string();
        let index = match list.iter().position(|item| item.get("id") == Some(&id)) {
            Some(index) => index,
            None => continue,
        };
        let clean = filter_patch(&data);
        let is_manual = js_truthy(clean.get("_isManual"));
        let safe_patch = match &clean {
            Value::Object(map) => {
                let mut m = map.clone();
                m.remove("_isManual");
                Value::Object(m)
            }
            other => other.clone(),
        };
        // urlChanged 先算，随后才做「非法 url → 跳过本项」判定（与 JS 顺序一致）
        let old_url = list[index].get("url").cloned().unwrap_or(Value::Null);
        let new_url = safe_patch.get("url").cloned();
        let url_changed = js_truthy(new_url.as_ref()) && new_url.as_ref() != Some(&old_url);
        if let Some(url) = safe_patch.get("url") {
            if !is_valid_http_url(url) {
                continue;
            }
        }

        let mut merged = spread_merge(list[index].clone(), safe_patch);
        if let Value::Object(map) = &mut merged {
            map.insert("updatedAt".to_string(), json!(now_millis()));
            if safe_patch_has_category_id(&clean) && is_manual {
                let category = data.get("categoryId").cloned().unwrap_or(Value::Null);
                map.insert("manualCategoryId".to_string(), category);
                map.insert("manualSet".to_string(), json!(true));
            }
        }
        list[index] = merged;
        if url_changed {
            if let Some(url_text) = new_url.and_then(|v| v.as_str().map(|s| s.to_string())) {
                by_url.entry(url_text).or_default().push(id_text);
            }
        }
        count += 1;
    }

    if count > 0 {
        if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(list)) {
            return WriteResult::just(Ok(err_value));
        }
    }
    let enrich: Vec<EnrichRequest> = by_url
        .into_iter()
        .map(|(url, ids)| EnrichRequest { ids, url })
        .collect();
    WriteResult {
        response: Ok(json!({ "count": count })),
        enrich,
    }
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
        // 批 2：导入 / 快照恢复的复合写（见下方各函数文档）。
        // 失败语义与 store.write 一致：参数/业务问题 → Ok({error})（Node safeHandle
        // 捕获成错误对象）；基础设施故障 → Err（Node 抛出）。
        "io.importBatch" => Some(host_import_batch(store, params)),
        "io.importReplace" => Some(host_import_replace(store, params)),
        "snap.restoreCategories" => Some(host_restore_categories(store, params)),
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
///
/// 批 2 起进入域事务锁：hostWrite 的调用方（classify:apply / settings:save /
/// 导入回退路径等）持的是 Node 域锁，若此处不与 Rust 复合操作互斥，两边会基于
/// 各自读到的旧快照互相覆盖（`qa_e2e::t05b_host_path_fork_is_real` 的分叉）。
/// 锁序只有「Node 锁 → Rust 锁」一个方向（Rust 复合操作绝不反向请求 Node 锁），
/// 不存在死锁环。
fn store_write(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let kind = parse_kind(params)?;
    let data = params
        .get("data")
        .cloned()
        .ok_or_else(|| "store.write 缺少 data 参数".to_string())?;
    if !store.owns(kind) {
        return Ok(json!({ "owned": false, "ok": false }));
    }
    let _guard = store.lock_domain(kind).map_err(|e| e.to_string())?;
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

// ---------------------------------------------------------------------------
// 批 2：导入 / 快照恢复的复合写通道（侧车反向 RPC，入口仍在侧车）
// ---------------------------------------------------------------------------

/// JS `(url || '').toLowerCase().trim()`：导入去重键。
///
/// 注：JS `trim()` 还会剥 \u{FEFF}（BOM），`char::is_whitespace` 不含它；
/// 去重键是启发式而非安全边界，该差异可忽略。`to_lowercase` 与 JS 同为
/// Unicode 全表小写（非 ASCII lower）。
fn normalize_url_key(url: &str) -> String {
    url.trim().to_lowercase()
}

/// 复刻 Node `genId('cat-import')`（ipc.js:652）：`cat-import-{millis}-{rand36}`。
///
/// Rust 无 rand 依赖：纳秒低位 ^ 进程内原子序数后转 base36。Node 的
/// `Math.random().toString(36).slice(2, 5)` 是 2~4 位，这里 3~6 位，同批内
/// 由序数保证不重复 —— id 只要求唯一，不要求可复现。
fn gen_import_cat_id(millis: u64) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut v = SEQ.fetch_add(1, Ordering::Relaxed) ^ nanos;
    if v == 0 {
        v = 1; // 避免 rand 段为空串
    }
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut buf = Vec::new();
    while v > 0 {
        buf.push(CHARS[(v % 36) as usize]);
        v /= 36;
    }
    let rand_part: String = buf.iter().map(|&b| b as char).collect();
    format!("cat-import-{millis}-{rand_part}")
}

/// 复刻 ipc.js `ensureCategoryForFolder`（:640）的单级查找：
/// 按 `(name, parentId)` 精确匹配（parentId 严格相等，`null` 即根）。
/// 命中复用既有 id，未命中创建（字段逐字对齐 :651-658）。
fn ensure_category_level(
    cats: &mut Vec<Json>,
    name: &str,
    parent_json: &Json,
    millis: u64,
) -> Result<String, Json> {
    let existing = cats.iter().find(|c| {
        c.get("name").and_then(|n| n.as_str()) == Some(name)
            && c.get("parentId").unwrap_or(&NULL) == parent_json
    });
    if let Some(hit) = existing {
        return Ok(hit
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string());
    }
    let id = gen_import_cat_id(millis);
    cats.push(json!({
        "id": id,
        "name": name,
        "icon": "📁",
        "color": "#64748b",
        "order": cats.len(),
        "parentId": parent_json,
        "tags": [],
        // 标记为导入来源：左窗分类树；不会被右窗的 manualTree 显示
        "origin": "imported",
        "manual": false
    }));
    Ok(id)
}

/// `io.importBatch {folders, items}` → `{imported, skipped, parsed, categoriesCreated}`。
///
/// 服务四个「追加式」导入通道（侧车 ipc.js 的 `io:importFromBrowser` / `importHtml` /
/// `importCsv` / `importPocketCsv`）。`items` / `folders` 由侧车解析构造（文件对话框、
/// GBK 解码、HTML/CSV 解析、suggestCategory 全留在 Node —— 解析器语义零复刻），
/// Rust 只做域锁内的「建分类 → 查重 → 追加 → 落盘」：
///
/// - `folders`: `[{key, parts: ["开发工具","前端"]}]` —— 层级分类路径，逐级
///   ensure（复用既有分类或创建 `cat-import-*`），`key → 末级分类 id` 进映射；
/// - `items`: 完整书签候选（id/url/字段由 Node 补齐），`categoryId` 可为 `"@key"`
///   引用 folder 映射，解析失败兜底 `"cat-other"`（对齐 Node 版 `ensureCategoryForFolder`
///   恒返回有效 id 的约定）。
///
/// 去重与跳过语义（对齐 ipc.js 各导入循环）：URL 规范化键（lowercase+trim）为空、
/// 或与现有/本批重复 → `skipped`。**有意收紧**：非 http/https 的新条目也计入
/// `skipped` 而非照单导入 —— Node 旧路径会把 `javascript:` 一并写盘，而 `bm:save`
/// 对新增条目校验协议，导入后下一次 persistAll 会整批失败；在导入入口即拒并让
/// skipped 计数可见，两处语义自洽。
fn host_import_batch(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let items = match params.get("items") {
        Some(Value::Array(list)) => list,
        _ => return Ok(error_value("导入数据格式无效：items 必须是数组")),
    };
    let folders = params.get("folders").cloned().unwrap_or(json!([]));
    let folders = match folders.as_array() {
        Some(list) => list,
        None => return Ok(error_value("导入数据格式无效：folders 必须是数组")),
    };

    // 结构校验在进锁之前：每条必须 object + 合法 id + 非空字符串 url。
    // 非法结构说明侧车解析层有 bug，整批拒绝（与 bm:save 的批量校验语义一致）。
    for item in items {
        if !item.is_object()
            || !is_valid_id(item.get("id").unwrap_or(&NULL))
            || !item
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        {
            return Ok(error_value("导入数据格式无效：存在缺少合法 id/url 的条目"));
        }
    }
    for folder in folders {
        let parts_ok = folder
            .get("parts")
            .and_then(|v| v.as_array())
            .map(|parts| {
                !parts.is_empty()
                    && parts
                        .iter()
                        .all(|p| p.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false))
            })
            .unwrap_or(false);
        let key_ok = folder
            .get("key")
            .and_then(|v| v.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !parts_ok || !key_ok {
            return Ok(error_value("导入数据格式无效：folders 条目缺少 key/parts"));
        }
    }

    if !store.owns(Kind::Bookmarks) {
        return Ok(error_value("书签域未由 Rust 接管，导入通道不可用"));
    }
    let need_categories = !folders.is_empty();
    if need_categories && !store.owns(Kind::Categories) {
        return Ok(error_value("分类域未由 Rust 接管，无法创建导入分类"));
    }

    // 域事务锁：锁序与 Node `DOMAIN_ORDER`（bookmarks → categories）一致，全仓
    // 复合操作固定同序，不会成环。锁必须跨越「读分类 → 建分类 → 读书签 → 追加 → 双写」。
    let guard_bookmarks = match store.lock_domain(Kind::Bookmarks) {
        Ok(g) => g,
        Err(err) => return Ok(as_error_value(err)),
    };
    let guard_categories = if need_categories {
        match store.lock_domain(Kind::Categories) {
            Ok(g) => Some(g),
            Err(err) => return Ok(as_error_value(err)),
        }
    } else {
        None
    };

    let millis = now_millis();

    // ---- 阶段一：层级分类（在 categories 权威数据上 ensure）----
    let mut mapping: HashMap<String, String> = HashMap::new();
    let mut cats: Vec<Json> = if need_categories {
        match store.get(Kind::Categories) {
            Ok(Value::Array(list)) => list,
            Ok(other) => {
                if other.is_null() {
                    Vec::new()
                } else {
                    return Ok(error_value("分类数据损坏：categories.json 根节点不是数组"));
                }
            }
            Err(err) => return Ok(as_error_value(err)),
        }
    } else {
        Vec::new()
    };
    let cats_before = cats.len();
    for folder in folders {
        let key = folder.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let parts = folder.get("parts").and_then(|v| v.as_array()).unwrap();
        let mut parent_json = json!(null);
        let mut last_cat_id = String::new();
        for part in parts {
            let name = part.as_str().unwrap_or("");
            last_cat_id = match ensure_category_level(&mut cats, name, &parent_json, millis) {
                Ok(id) => id,
                Err(err_value) => return Ok(err_value),
            };
            parent_json = json!(last_cat_id);
        }
        mapping.insert(key.to_string(), last_cat_id);
    }
    let categories_created = cats.len() - cats_before;

    // ---- 阶段二：书签追加（URL 去重 + '@key' 解析）----
    let list = match store.get(Kind::Bookmarks) {
        Ok(Value::Array(list)) => list,
        Ok(other) => {
            if other.is_null() {
                Vec::new()
            } else {
                return Ok(error_value("书签数据损坏：bookmarks.json 根节点不是数组"));
            }
        }
        Err(err) => return Ok(as_error_value(err)),
    };
    let mut existing: HashSet<String> = HashSet::new();
    let mut existing_ids: HashSet<String> = HashSet::new();
    for bm in &list {
        if let Some(url) = bm.get("url").and_then(|v| v.as_str()) {
            existing.insert(normalize_url_key(url));
        }
        if let Some(id) = bm.get("id").and_then(|v| v.as_str()) {
            existing_ids.insert(id.to_string());
        }
    }
    let mut appended: Vec<Json> = Vec::new();
    let mut imported: u64 = 0;
    let mut skipped: u64 = 0;
    for item in items {
        let url_raw = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let key = normalize_url_key(url_raw);
        if key.is_empty() || existing.contains(&key) {
            skipped += 1;
            continue;
        }
        // 有意收紧：非 http/https 的新条目计入 skipped（见函数头注释）。
        if !is_valid_http_url(item.get("url").unwrap_or(&NULL)) {
            skipped += 1;
            continue;
        }
        let mut entry = item.clone();
        if let Value::Object(map) = &mut entry {
            // '@key' 引用解析：ipc.js 的导入条目有三个分类字段同取 catId
            // （categoryId / manualCategoryId / autoCategorySuggested），Node 端把
            // 三处一起写成 '@key'，这里统一替换 —— 只认这三个键，不泛化到任意
            // '@' 开头的字符串（title 里完全可以出现 "@f0"）。
            let resolved = item
                .get("categoryId")
                .and_then(|v| v.as_str())
                .and_then(|s| s.strip_prefix('@'))
                .map(|key| mapping.get(key).cloned().unwrap_or_else(|| "cat-other".to_string()));
            if let Some(category_id) = resolved {
                for field in ["categoryId", "manualCategoryId", "autoCategorySuggested"] {
                    let is_ref = map
                        .get(field)
                        .and_then(|v| v.as_str())
                        .map(|s| s.starts_with('@'))
                        .unwrap_or(false);
                    if is_ref {
                        map.insert(field.to_string(), json!(category_id));
                    }
                }
            }
        }
        // id 防御：将追加条目与现有 id 冲突说明侧车 genId 失效，整批拒绝。
        let entry_id = entry.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if existing_ids.contains(entry_id) {
            return Ok(error_value("导入数据冲突：新条目 id 与现有书签重复"));
        }
        existing_ids.insert(entry_id.to_string());
        existing.insert(key);
        appended.push(entry);
        imported += 1;
    }

    // ---- 阶段三：落盘（有变更才写，与 Node 版一致）----
    if !appended.is_empty() {
        let mut new_list = list;
        new_list.extend(appended);
        if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(new_list)) {
            return Ok(err_value);
        }
    }
    if categories_created > 0 {
        if let Err(err_value) = write_or_error(store, Kind::Categories, Value::Array(cats)) {
            return Ok(err_value);
        }
    }
    drop(guard_categories);
    drop(guard_bookmarks);
    Ok(json!({
        "imported": imported,
        "skipped": skipped,
        "parsed": items.len(),
        "categoriesCreated": categories_created
    }))
}

/// `io.importReplace {bookmarks, categories?, skipped?}` → `{imported, categories, skipped}`。
///
/// 服务 `io:importJson`（备份恢复）：**整表替换** bookmarks，categories 仅在
/// 传入数组时替换（对齐 ipc.js:933 `Array.isArray(data.categories)`）。Node 侧
/// 已完成「备份 JSON 结构校验 + validBookmarks 过滤（非法 URL 剔除）」，Rust 复刻
/// 同一条防线兜底：任何非法条目 → error 而非静默写入。替换是备份恢复语义，
/// 不做 URL 去重 —— 备份里是什么就恢复什么。
fn host_import_replace(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let bookmarks = match params.get("bookmarks") {
        Some(Value::Array(list)) => list,
        _ => return Ok(error_value("备份数据格式无效：bookmarks 必须是数组")),
    };
    let categories = params.get("categories");
    let write_categories = categories.map(|c| c.as_array().is_some()).unwrap_or(false);
    let skipped = params.get("skipped").and_then(|v| v.as_u64()).unwrap_or(0);

    for item in bookmarks {
        let url_ok = item
            .get("url")
            .map(is_valid_http_url)
            .unwrap_or(false);
        if !item.is_object() || !is_valid_id(item.get("id").unwrap_or(&NULL)) || !url_ok {
            return Ok(error_value("备份数据无效：存在缺少合法 id 或 http/https url 的书签"));
        }
    }
    if let Some(cats) = categories {
        if cats.as_array().is_some() && !is_valid_categories(cats) {
            return Ok(error_value("备份数据无效：categories 格式不合法"));
        }
    }
    if !store.owns(Kind::Bookmarks) {
        return Ok(error_value("书签域未由 Rust 接管，导入通道不可用"));
    }

    // 域事务锁：锁序与 Node DOMAIN_ORDER 一致（bookmarks → categories）。
    let guard_bookmarks = match store.lock_domain(Kind::Bookmarks) {
        Ok(g) => g,
        Err(err) => return Ok(as_error_value(err)),
    };
    let guard_categories = if write_categories {
        match store.lock_domain(Kind::Categories) {
            Ok(g) => Some(g),
            Err(err) => return Ok(as_error_value(err)),
        }
    } else {
        None
    };

    // 校验全部通过后才写：先 categories 后 bookmarks（都在锁内，顺序无关紧要，
    // 但任一写失败都应让另一个也失败 —— 与 Node 版「尽力而为」不同，这里是原子语义）。
    if let Some(cats) = categories {
        if cats.as_array().is_some() {
            if let Err(err_value) = write_or_error(store, Kind::Categories, cats.clone()) {
                return Ok(err_value);
            }
        }
    }
    if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(bookmarks.clone())) {
        return Ok(err_value);
    }
    drop(guard_categories);
    drop(guard_bookmarks);
    Ok(json!({
        "imported": bookmarks.len(),
        "categories": categories.and_then(|c| c.as_array()).map(|a| a.len()).unwrap_or(0),
        "skipped": skipped
    }))
}

/// `snap.restoreCategories {mapping}` → `{restored}`。
///
/// 服务 `snap:restore`（ipc.js:611 + snapshot.js `restoreSnapshot`）：快照存的是
/// `{bookmarkId: categoryId}` 映射（非完整数据），恢复 = 按 id 更新现有书签的
/// `categoryId`。mapping 由侧车从 snapshots.json 读取并规范化（null 值兜底
/// `'cat-other'`，缺失的 id 不动），Rust 在书签域锁内完成「读 → 改 → 写」。
fn host_restore_categories(store: &Arc<Store>, params: &Json) -> Result<Json, String> {
    let mapping = match params.get("mapping") {
        Some(Value::Object(map)) => map,
        _ => return Ok(error_value("快照数据格式无效：mapping 必须是对象")),
    };
    for (id, value) in mapping {
        if !is_valid_id(&json!(id)) || !value.is_string() {
            return Ok(error_value("快照数据格式无效：mapping 必须是 {id: categoryId}"));
        }
    }
    if !store.owns(Kind::Bookmarks) {
        return Ok(error_value("书签域未由 Rust 接管，快照恢复通道不可用"));
    }
    // 域事务锁跨越「读 → 改 → 写」。
    let _guard = match store.lock_domain(Kind::Bookmarks) {
        Ok(g) => g,
        Err(err) => return Ok(as_error_value(err)),
    };
    let list = match store.get(Kind::Bookmarks) {
        Ok(Value::Array(list)) => list,
        Ok(other) => {
            if other.is_null() {
                Vec::new()
            } else {
                return Ok(error_value("书签数据损坏：bookmarks.json 根节点不是数组"));
            }
        }
        Err(err) => return Ok(as_error_value(err)),
    };
    let mut restored: u64 = 0;
    let mut out: Vec<Json> = Vec::with_capacity(list.len());
    for mut bm in list {
        let hit = bm
            .get("id")
            .and_then(|v| v.as_str())
            .and_then(|id| mapping.get(id))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let Some(category_id) = hit {
            if let Value::Object(map) = &mut bm {
                map.insert("categoryId".to_string(), json!(category_id));
            }
            restored += 1;
        }
        out.push(bm);
    }
    if restored > 0 {
        if let Err(err_value) = write_or_error(store, Kind::Bookmarks, Value::Array(out)) {
            return Ok(err_value);
        }
    }
    Ok(json!({ "restored": restored }))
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

    // -----------------------------------------------------------------------
    // T05-b：3 个带富化编排的通道（bm:add / bm:update / bm:updateBatch）
    // -----------------------------------------------------------------------

    /// 抹掉「每次运行必然不同」的字段：随机 id 与 `Date.now()` 时刻。
    ///
    /// `bm:add` 返回的新条目带 `genId()` 随机 id 与 `createdAt/addedAt` 时间戳，
    /// `bm:update*` 带 `updatedAt`。这些值两侧不可能相等，逐字段比对必须先抹平；
    /// 它们本身的**类型与形状**由 `t05b_bm_add_item_structure_matches_node` 单独钉住。
    fn mask_volatile(value: &mut Json) {
        const VOLATILE: [&str; 4] = ["id", "createdAt", "addedAt", "updatedAt"];
        match value {
            Value::Object(map) => {
                for key in VOLATILE {
                    if map.contains_key(key) {
                        map.insert(key.to_string(), Value::String(format!("<{key}>")));
                    }
                }
                for v in map.values_mut() {
                    mask_volatile(v);
                }
            }
            Value::Array(items) => {
                for v in items {
                    mask_volatile(v);
                }
            }
            _ => {}
        }
    }

    /// 对象的键集合（排序后）—— 用于「结构一致」而非「值一致」的断言。
    fn key_set(value: &Json) -> Vec<String> {
        let mut keys: Vec<String> = match value {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => Vec::new(),
        };
        keys.sort();
        keys
    }

    /// 三个富化通道的双侧比对：返回值 + 落盘（抹平易变字段后）+ 磁盘==缓存。
    #[allow(clippy::too_many_arguments)]
    fn compare_vol(
        failures: &mut Vec<String>,
        host: &Host,
        dir: &Path,
        label: &str,
        channel: &str,
        args: Vec<Json>,
        seeds: &[(&str, Json)],
        read_back: &str,
    ) {
        let r = rust_side(dir, channel, args.clone(), seeds, read_back);
        let n = node_side(host, dir, channel, args, seeds, read_back);
        let mut rr = r.result.clone();
        let mut nn = n.result.clone();
        let mut rd = r.disk.clone();
        let mut nd = n.disk.clone();
        let mut rc = r.cache.clone();
        mask_volatile(&mut rr);
        mask_volatile(&mut nn);
        mask_volatile(&mut rd);
        mask_volatile(&mut nd);
        mask_volatile(&mut rc);

        let result_same = rr == nn;
        let disk_same = rd == nd;
        let node_text = if result_same {
            "同上".to_string()
        } else {
            truncate(&nn)
        };
        eprintln!(
            "  {} {:<34} 返回 Rust={} Node={} | 落盘 {}",
            if result_same && disk_same { "✓" } else { "✗" },
            label,
            truncate(&rr),
            node_text,
            if disk_same { "一致" } else { "不一致" }
        );
        if !result_same {
            failures.push(format!(
                "  ✗ {label} 返回值\n     Rust: {}\n     Node: {}",
                truncate(&rr),
                truncate(&nn)
            ));
        }
        if !disk_same {
            failures.push(format!(
                "  ✗ {label} 落盘\n     Rust: {}\n     Node: {}",
                truncate(&rd),
                truncate(&nd)
            ));
        }
        if rd != rc {
            failures.push(format!(
                "  ✗ {label} 磁盘 != Rust 缓存\n     disk : {}\n     cache: {}",
                truncate(&rd),
                truncate(&rc)
            ));
        }
    }

    /// 三个富化通道 × 正常路径：与真实侧车逐字段比对返回值与落盘。
    ///
    /// 与 T05-a 的差别：`bm:add` / `bm:update` / `bm:updateBatch` 在 Node 侧
    /// 会 fire-and-forget 地触发富化（`setImmediate(runEnrich)`）。富化是旁路增强，
    /// 走的是字段级 `store.patch`，不影响本通道的返回值与本次落盘，故这里只比对
    /// 「同步可见」的返回值与磁盘内容；富化本身由 `t05b_enrich_channel_registered`
    /// 与生产路径用例覆盖。
    #[test]
    fn t05b_enrich_channels_match_node() {
        let dir = temp_dir("t05b-diff");
        let seed = seed_bookmarks();
        write_seed(&dir, "bookmarks.json", &seed);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let bm_seed: Vec<(&str, Json)> = vec![("bookmarks.json", seed)];
        let mut failures: Vec<String> = Vec::new();

        // ---- bm:add ----
        compare_vol(
            &mut failures, &host, &dir, "bm:add 全字段", "bm:add",
            vec![json!({
                "url": "https://example.com/add-full",
                "title": "新书签",
                "description": "说明",
                "categoryId": "cat-dev",
                "manualSet": true,
                "tags": ["x", "y"],
                "notes": "备注",
                "pinned": true,
                "readStatus": "read"
            })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:add 仅 url（默认兜底）", "bm:add",
            vec![json!({ "url": "https://example.com/add-min" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:add 空标题走 url 兜底", "bm:add",
            vec![json!({ "url": "https://example.com/add-empty", "title": "", "description": null })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:add 非法 url", "bm:add",
            vec![json!({ "url": "javascript:alert(1)" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:add 非对象入参", "bm:add",
            vec![json!("https://example.com/x")],
            &bm_seed, "bookmarks.json",
        );

        // ---- bm:update ----
        compare_vol(
            &mut failures, &host, &dir, "bm:update 改标题（url 不变）", "bm:update",
            vec![json!("bm-3"), json!({ "title": "改后", "tags": ["t1"] })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update 改 url（触发富化）", "bm:update",
            vec![json!("bm-4"), json!({ "url": "https://example.com/changed" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update 手动改分类", "bm:update",
            vec![json!("bm-5"), json!({ "categoryId": "cat-x", "_isManual": true })],
            &bm_seed, "bookmarks.json",
        );
        // categoryId 为 null + _isManual：JS 的 `null !== undefined` 为真 → 仍写 manual*
        compare_vol(
            &mut failures, &host, &dir, "bm:update 分类置空+手动", "bm:update",
            vec![json!("bm-6"), json!({ "categoryId": null, "_isManual": true })],
            &bm_seed, "bookmarks.json",
        );
        // 无 _isManual → 只改 categoryId，不动 manual*
        compare_vol(
            &mut failures, &host, &dir, "bm:update 改分类非手动", "bm:update",
            vec![json!("bm-7"), json!({ "categoryId": "cat-x" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update 非法 url", "bm:update",
            vec![json!("bm-8"), json!({ "url": "ftp://x.com/a" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update 不存在的 id", "bm:update",
            vec![json!("no-such"), json!({ "title": "x" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update 非法 id", "bm:update",
            vec![json!(""), json!({ "title": "x" })],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:update patch 非对象", "bm:update",
            vec![json!("bm-9"), json!("不是对象")],
            &bm_seed, "bookmarks.json",
        );

        // ---- bm:updateBatch ----
        compare_vol(
            &mut failures, &host, &dir, "bm:updateBatch 三条混合", "bm:updateBatch",
            vec![json!([
                { "id": "bm-10", "data": { "title": "批量改" } },
                { "id": "bm-11", "data": { "url": "https://example.com/batch" } },
                { "id": "no-such", "data": { "title": "找不到" } }
            ])],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:updateBatch 手动改分类", "bm:updateBatch",
            vec![json!([
                { "id": "bm-12", "data": { "categoryId": "cat-x", "_isManual": true } }
            ])],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:updateBatch 空数组", "bm:updateBatch",
            vec![json!([])],
            &bm_seed, "bookmarks.json",
        );
        compare_vol(
            &mut failures, &host, &dir, "bm:updateBatch 非数组", "bm:updateBatch",
            vec![json!("nope")],
            &bm_seed, "bookmarks.json",
        );

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            failures.is_empty(),
            "T05-b 富化通道与 Node 不等价（{} 处）：\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// `bm:add` 的条目结构必须与 Node 逐键一致 —— 尤其是 `readStatus` 的**缺失**。
    ///
    /// JS 写的是 `readStatus: bookmark.readStatus || undefined`：值为假时该键
    /// 被 `JSON.stringify` 丢掉，**键根本不存在**。若 Rust 写成 `null`，
    /// 键集合就多出一个键，前端 `if ('readStatus' in bm)` 之类的判定会分叉。
    #[test]
    fn t05b_bm_add_item_structure_matches_node() {
        let dir = temp_dir("t05b-keyset");
        write_seed(&dir, "bookmarks.json", &json!([]));
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let seeds: Vec<(&str, Json)> = vec![("bookmarks.json", json!([]))];
        let mut failures: Vec<String> = Vec::new();

        // 真值 / 假值 / 缺失 全覆盖：`||` 的语义差异只在假值分支暴露。
        let variants: Vec<(&str, Json)> = vec![
            ("readStatus 字符串", json!({ "readStatus": "read" })),
            ("readStatus 空串", json!({ "readStatus": "" })),
            ("readStatus null", json!({ "readStatus": null })),
            ("readStatus 0", json!({ "readStatus": 0 })),
            ("readStatus false", json!({ "readStatus": false })),
            ("readStatus 对象（真值）", json!({ "readStatus": { "a": 1 } })),
            ("readStatus 缺失", json!({})),
            ("title 空串（兜底）", json!({ "title": "" })),
            ("tags 空数组（假值→[]）", json!({ "tags": [] })),
            ("pinned false", json!({ "pinned": false })),
            ("categoryId 空串", json!({ "categoryId": "" })),
        ];

        for (label, extra) in variants {
            let mut payload = json!({ "url": "https://example.com/ks" });
            if let Value::Object(dst) = &mut payload {
                if let Value::Object(src) = &extra {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            let r = rust_side(&dir, "bm:add", vec![payload.clone()], &seeds, "bookmarks.json").result;
            let n = host.ask("bm:add", vec![payload.clone()])["result"].clone();

            let rk = key_set(&r);
            let nk = key_set(&n);
            let has = |v: &Json| v.get("readStatus").is_some();
            let same_keys = rk == nk;
            let same_presence = has(&r) == has(&n);
            // 期望：readStatus 真值 → 存在；假值或缺省 → 不存在
            let expected = js_truthy(payload.get("readStatus"));
            let correct = has(&r) == expected;

            eprintln!(
                "  {} {:<22} 键数 Rust={} Node={} | readStatus Rust={} Node={} 期望={}",
                if same_keys && same_presence && correct { "✓" } else { "✗" },
                label,
                rk.len(),
                nk.len(),
                has(&r),
                has(&n),
                expected
            );
            if !same_keys {
                failures.push(format!(
                    "  ✗ {label} 键集合不一致\n     Rust: {rk:?}\n     Node: {nk:?}"
                ));
            }
            if !same_presence {
                failures.push(format!(
                    "  ✗ {label} readStatus 存在性不一致：Rust={} Node={}",
                    has(&r),
                    has(&n)
                ));
            }
            if !correct {
                failures.push(format!(
                    "  ✗ {label} readStatus 存在性应为 {expected}（JS `|| undefined` 语义），实际 {}",
                    has(&r)
                ));
            }
        }

        // id 形状必须与 genId 同构：`bm-<13 位毫秒>-<5 位 base36>`
        let added = rust_side(
            &dir,
            "bm:add",
            vec![json!({ "url": "https://example.com/id-shape" })],
            &seeds,
            "bookmarks.json",
        )
        .result;
        let id = added.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.len(), 3, "id 应为 bm-<ms>-<rand> 三段，实际 {id}");
        assert_eq!(parts[0], "bm", "id 前缀应为 bm，实际 {id}");
        assert_eq!(parts[1].len(), 13, "中段应为 13 位毫秒时间戳，实际 {id}");
        assert!(
            parts[1].chars().all(|c| c.is_ascii_digit()),
            "中段应全为数字，实际 {id}"
        );
        assert_eq!(parts[2].len(), 5, "尾段应为 5 位 base36，实际 {id}");
        assert!(
            parts[2]
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()),
            "尾段应为 base36 小写，实际 {id}"
        );
        // createdAt / addedAt 必须是 u64 毫秒（不是 ISO 字符串）
        for key in ["createdAt", "addedAt"] {
            assert!(
                added.get(key).and_then(|v| v.as_u64()).is_some(),
                "{key} 应为 u64 毫秒时间戳，实际 {}",
                truncate(&added)
            );
        }

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// 字段白名单：`bm:update` / `bm:updateBatch` 必须逐字丢弃非白名单键。
    ///
    /// 白名单的作用是不让前端覆盖 `id` / `createdAt` 这类关键字段；漏一个键
    /// 就是「批量移动分类把 createdAt 也改了」这类静默数据损坏。
    #[test]
    fn t05b_update_whitelist_matches_node() {
        let dir = temp_dir("t05b-whitelist");
        let seed = seed_bookmarks();
        write_seed(&dir, "bookmarks.json", &seed);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let bm_seed: Vec<(&str, Json)> = vec![("bookmarks.json", seed)];
        let mut failures: Vec<String> = Vec::new();

        // patch 里混入：白名单内(title/tags/pinned/favicon/previewHash/status/geo/whois/
        // order/openCount/lastOpenedAt/recycled/recycledAt/addedAt/notes/description/
        // manualCategoryId/manualSet/autoCategorySuggested/url/statusCheckedAt/readStatus/
        // _isManual) + 白名单外(id/createdAt/updatedAt 之外的自定义键)
        let patch = json!({
            "title": "白名单内",
            "id": "hacked-id",
            "createdAt": 1,
            "evilField": "不该落盘",
            "categoryId": "cat-x",
            "manualCategoryId": "cat-y",
            "manualSet": true,
            "autoCategorySuggested": "cat-z",
            "tags": ["w"],
            "notes": "n",
            "favicon": "f.png",
            "previewHash": "h",
            "status": "ok",
            "statusCheckedAt": 2,
            "geo": { "country": "US" },
            "whois": { "registrar": "R" },
            "pinned": true,
            "archived": true,
            "recycled": true,
            "recycledAt": "2024-01-01T00:00:00.000Z",
            "readStatus": "read",
            "openCount": 9,
            "lastOpenedAt": 3,
            "addedAt": 4,
            "order": 7,
            "description": "d"
        });

        let r = rust_side(&dir, "bm:update", vec![json!("bm-0"), patch.clone()], &bm_seed, "bookmarks.json");
        let n = node_side(&host, &dir, "bm:update", vec![json!("bm-0"), patch.clone()], &bm_seed, "bookmarks.json");

        let mut rr = r.result.clone();
        let mut nn = n.result.clone();
        let mut rd = r.disk.clone();
        let mut nd = n.disk.clone();
        mask_volatile(&mut rr);
        mask_volatile(&mut nn);
        mask_volatile(&mut rd);
        mask_volatile(&mut nd);

        eprintln!("  Rust 返回 {}", truncate(&rr));
        eprintln!("  Node 返回 {}", truncate(&nn));

        if rr != nn {
            failures.push(format!(
                "  ✗ bm:update 白名单过滤后返回值不一致\n     Rust: {}\n     Node: {}",
                truncate(&rr),
                truncate(&nn)
            ));
        }
        if rd != nd {
            failures.push(format!(
                "  ✗ bm:update 白名单过滤后落盘不一致\n     Rust: {}\n     Node: {}",
                truncate(&rd),
                truncate(&nd)
            ));
        }
        // 关键字段必须原样保留
        assert_eq!(
            r.result.get("id"),
            Some(&json!("bm-0")),
            "id 不得被 patch 覆盖，实际 {}",
            truncate(&r.result)
        );
        assert_eq!(
            r.result.get("createdAt"),
            Some(&json!(BIG)),
            "createdAt 不得被 patch 覆盖，实际 {}",
            truncate(&r.result)
        );
        assert!(
            r.result.get("evilField").is_none(),
            "非白名单字段不得落盘，实际 {}",
            truncate(&r.result)
        );

        // 同一份 patch 走 bm:updateBatch，结论必须一致
        let batch = json!([{ "id": "bm-1", "data": patch }]);
        let rb = rust_side(&dir, "bm:updateBatch", vec![batch.clone()], &bm_seed, "bookmarks.json");
        let nb = node_side(&host, &dir, "bm:updateBatch", vec![batch], &bm_seed, "bookmarks.json");
        let mut rbr = rb.result.clone();
        let mut nbr = nb.result.clone();
        let mut rbd = rb.disk.clone();
        let mut nbd = nb.disk.clone();
        mask_volatile(&mut rbr);
        mask_volatile(&mut nbr);
        mask_volatile(&mut rbd);
        mask_volatile(&mut nbd);
        if rbr != nbr {
            failures.push(format!(
                "  ✗ bm:updateBatch 返回值不一致\n     Rust: {}\n     Node: {}",
                truncate(&rbr),
                truncate(&nbr)
            ));
        }
        if rbd != nbd {
            failures.push(format!(
                "  ✗ bm:updateBatch 落盘不一致\n     Rust: {}\n     Node: {}",
                truncate(&rbd),
                truncate(&nbd)
            ));
        }

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// `bm:updateBatch` 遇到非法 url 的项必须**跳过该项**、其余照常应用。
    ///
    /// 与 `bm:update` 不同：单条 update 的非法 url 是整请求 `{error}`，
    /// 批量是静默跳过 —— 混用会表现为「批量移动分类时合法项也没生效」。
    #[test]
    fn t05b_update_batch_invalid_url_is_skipped() {
        let dir = temp_dir("t05b-skip");
        let seed = seed_bookmarks();
        write_seed(&dir, "bookmarks.json", &seed);
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let bm_seed: Vec<(&str, Json)> = vec![("bookmarks.json", seed)];

        let items = json!([
            { "id": "bm-0", "data": { "url": "javascript:alert(1)", "title": "非法" } },
            { "id": "bm-1", "data": { "title": "合法改标题" } },
            { "id": "bm-2", "data": { "url": "https://example.com/ok" } },
            { "id": "bm-3", "data": { "url": "not a url", "title": "也非法" } }
        ]);

        let r = rust_side(&dir, "bm:updateBatch", vec![items.clone()], &bm_seed, "bookmarks.json");
        let n = node_side(&host, &dir, "bm:updateBatch", vec![items], &bm_seed, "bookmarks.json");

        eprintln!("  Rust 返回 {} / Node 返回 {}", truncate(&r.result), truncate(&n.result));
        assert_eq!(r.result, n.result, "返回值必须与 Node 一致");
        assert_eq!(r.result, json!({ "count": 2 }), "只有两条合法项应被计入，实际 {}", truncate(&r.result));

        let by_id = |value: &Json, id: &str| -> Json {
            value
                .as_array()
                .and_then(|a| a.iter().find(|x| x.get("id") == Some(&json!(id))))
                .cloned()
                .unwrap_or(Value::Null)
        };
        for (id, key) in [("bm-0", "url"), ("bm-1", "title"), ("bm-2", "url"), ("bm-3", "url")] {
            assert_eq!(
                by_id(&r.disk, id).get(key),
                by_id(&n.disk, id).get(key),
                "{id}.{key} 落盘不一致（Rust {} / Node {}）",
                truncate(&r.disk),
                truncate(&n.disk)
            );
        }
        // 被跳过的项：url 保持原值，且**不**被写成非法值
        assert_eq!(
            by_id(&r.disk, "bm-0").get("url"),
            Some(&json!("https://example.com/0")),
            "非法 url 的项必须原样跳过，实际 {}",
            truncate(&by_id(&r.disk, "bm-0"))
        );
        assert_eq!(
            by_id(&r.disk, "bm-0").get("title"),
            Some(&json!("示例 0")),
            "被跳过的项连合法字段也不得应用，实际 {}",
            truncate(&by_id(&r.disk, "bm-0"))
        );
        assert_eq!(
            by_id(&r.disk, "bm-2").get("url"),
            Some(&json!("https://example.com/ok")),
            "合法项必须生效，实际 {}",
            truncate(&by_id(&r.disk, "bm-2"))
        );
        // INV-2：磁盘 == Rust 缓存。必须用 `rust_side` 当时那份缓存 ——
        // 下一步 `node_side` 会把磁盘改写成 Node 的输出，此刻再 new 一个 Store
        // 读到的就是 Node 的结果，断言会假失败。
        assert_eq!(r.disk, r.cache, "落盘与 Rust 缓存必须一致");

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 并发护栏：20 线程并发 `bm:add` → 落盘 20 条，一条不丢。
    ///
    /// 这是 T05-a 那条丢更新 bug 的回归护栏（当时 20 并发 `bm:delete` 只生效 1 次）。
    /// 「处理器是同步的」不等于「复合操作是原子的」：`bm_call` 是 async 命令，
    /// 并发 invoke 会被并行调度，读-改-写中间那段是裸的，必须靠域事务锁兜住。
    #[test]
    fn t05b_concurrent_add_keeps_every_write() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t05b-conc-add");
        std::env::set_var("BM_USER_DATA", &dir);
        write_seed(&dir, "bookmarks.json", &json!([]));

        let store = new_store();
        let handles: Vec<_> = (0..20)
            .map(|i| {
                let store = Arc::clone(&store);
                std::thread::spawn(move || {
                    dispatch_store(
                        &store,
                        "bm:add",
                        &[json!({
                            "url": format!("https://example.com/conc-{i}"),
                            "title": format!("并发 {i}")
                        })],
                    )
                })
            })
            .collect();

        let mut added: usize = 0;
        let mut ids: Vec<String> = Vec::new();
        for handle in handles {
            match handle.join().expect("线程 panic") {
                Some(Ok(item)) => {
                    if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                        added += 1;
                        ids.push(id.to_string());
                    }
                }
                other => panic!("bm:add 并发返回非预期 {other:?}"),
            }
        }
        assert_eq!(added, 20, "20 次并发 bm:add 必须全部成功，实际 {added}");
        let unique: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        assert_eq!(unique.len(), 20, "并发生成的 id 不得重复：{ids:?}");

        let disk = read_file(&dir, "bookmarks.json");
        assert_eq!(
            disk.as_array().map(|a| a.len()),
            Some(20),
            "落盘必须是 20 条（丢更新会少于 20），实际 {}",
            truncate(&disk)
        );
        let titles: HashSet<String> = disk
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.get("title").and_then(|t| t.as_str()).map(|s| s.to_string()))
            .collect();
        for i in 0..20 {
            assert!(
                titles.contains(&format!("并发 {i}")),
                "并发第 {i} 条丢失（落盘只剩 {} 条）",
                titles.len()
            );
        }
        // INV-2：磁盘 == 缓存
        let cache = store.get(Kind::Bookmarks).expect("读缓存失败");
        assert_eq!(disk, cache, "落盘与 Rust 缓存必须一致");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 并发护栏（`bm:update` 版）：20 线程各改一条 → 20 条改动全部生效。
    ///
    /// 与 `bm:add` 版互补：`bm:update` 是「读全量 → 改一条 → 写全量」，
    /// 无锁时后写的会用旧快照覆盖前面 19 条的改动。
    #[test]
    fn t05b_concurrent_update_keeps_every_write() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t05b-conc-upd");
        std::env::set_var("BM_USER_DATA", &dir);
        let seed = seed_bookmarks();
        write_seed(&dir, "bookmarks.json", &seed);

        let store = new_store();
        let handles: Vec<_> = (0..20)
            .map(|i| {
                let store = Arc::clone(&store);
                std::thread::spawn(move || {
                    dispatch_store(
                        &store,
                        "bm:update",
                        &[
                            json!(format!("bm-{i}")),
                            json!({ "title": format!("并发改 {i}") }),
                        ],
                    )
                })
            })
            .collect();

        let mut applied: usize = 0;
        for handle in handles {
            match handle.join().expect("线程 panic") {
                Some(Ok(item)) => {
                    if item.get("title").is_some() {
                        applied += 1;
                    }
                }
                other => panic!("bm:update 并发返回非预期 {other:?}"),
            }
        }
        assert_eq!(applied, 20, "20 次并发 bm:update 必须全部命中，实际 {applied}");

        let disk = read_file(&dir, "bookmarks.json");
        let titles: HashSet<String> = disk
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.get("title").and_then(|t| t.as_str()).map(|s| s.to_string()))
            .collect();
        for i in 0..20 {
            assert!(
                titles.contains(&format!("并发改 {i}")),
                "并发第 {i} 条更新丢失（落盘里没有该标题）"
            );
        }
        // 未参与并发的第 21 条必须原样保留（证明不是整域被覆盖成旧快照）
        assert!(
            titles.contains("示例 20"),
            "未改动的条目不得被并发写覆盖，实际标题集合 {} 个",
            titles.len()
        );
        let cache = store.get(Kind::Bookmarks).expect("读缓存失败");
        assert_eq!(disk, cache, "落盘与 Rust 缓存必须一致");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `bm:enrich` 必须已注册进侧车（否则 Rust 投递的富化请求会被回
    /// 「未注册的 IPC 通道」），同时把 11 个已接管通道一并钉住。
    #[test]
    fn t05b_enrich_channel_registered() {
        let dir = temp_dir("t05b-channels");
        write_seed(&dir, "bookmarks.json", &json!([]));
        let host: Host = crate::qa_e2e::start(OWNED, &dir);
        let channels: Vec<String> = host.channels().to_vec();
        eprintln!("  侧车上报通道数 = {}", channels.len());

        assert!(
            channels.iter().any(|c| c == "bm:enrich"),
            "bm:enrich 必须注册（Rust 写盘后会投递它），实际 {} 个通道里没有",
            channels.len()
        );
        // 11 个已接管通道必须都在（Rust 未接管时会转发到这些同名通道）
        for channel in [
            "bm:save", "bm:delete", "bm:deleteBatch", "bm:recycleBatch", "bm:clearAll",
            "bm:reorder", "bm:removeDuplicates", "cat:save",
            "bm:add", "bm:update", "bm:updateBatch",
        ] {
            assert!(
                channels.iter().any(|c| c == channel),
                "{channel} 必须注册（未接管时前端请求会转发到它）"
            );
        }
        // 未注册的通道必须被明确拒绝（反证上面的断言不是恒真）
        let miss = host.ask("__no_such_channel__", vec![]);
        assert_eq!(miss.get("ok"), Some(&json!(false)), "未知通道必须回 ok:false，实际 {miss}");

        drop(host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `none` 对照：3 个富化通道必须全部返回 `None`（转发侧车）。
    #[test]
    fn t05b_enrich_channels_forward_when_not_owned() {
        let _guard = crate::models::test_env_lock();
        let dir = temp_dir("t05b-none");
        std::env::set_var("BM_USER_DATA", &dir);
        let store = Arc::new(Store::new(DomainFlags::from_spec("none")).unwrap());
        for channel in ["bm:add", "bm:update", "bm:updateBatch"] {
            assert!(
                dispatch_store(&store, channel, &[]).is_none(),
                "{channel} 未接管时必须返回 None 转发侧车"
            );
        }
        // 只接管 categories：3 个 bookmarks 通道仍然转发
        let partial = Arc::new(Store::new(DomainFlags::from_spec("categories")).unwrap());
        for channel in ["bm:add", "bm:update", "bm:updateBatch"] {
            assert!(
                dispatch_store(&partial, channel, &[]).is_none(),
                "{channel} 在 categories-only 下必须转发"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 默认开关自 T05-c 起是 `all`：未设 `BM_RUST_DOMAINS` 时 Rust 接管三域写盘权。
    ///
    /// 这是阶段二最危险的一把开关 —— 它改变线上默认行为（14 个通道从 Node 切到
    /// Rust 执行）。本用例是这次翻转的登记闸门：一旦有人把它悄悄拨回 `none`，
    /// 这里必须立刻转红。
    ///
    /// 同时锁定回滚能力：显式 `BM_RUST_DOMAINS=none` 必须仍能退回无人接管，
    /// 否则「先翻后修」就成了单向门。
    #[test]
    fn t05c_default_switch_is_all() {
        let _guard = crate::models::test_env_lock();
        let previous = std::env::var(crate::models::ENV_RUST_DOMAINS).ok();

        // 1) 未设环境变量 → 默认必须是 all，三域全接管
        std::env::remove_var(crate::models::ENV_RUST_DOMAINS);
        let flags = DomainFlags::from_env();
        assert_eq!(flags.raw(), "all", "默认开关解析源必须是 all，实际 raw={:?}", flags.raw());
        assert!(!flags.is_none(), "默认不得是无人接管");
        let expected: Vec<String> =
            Kind::ALL.iter().map(|k| k.as_str().to_string()).collect();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        assert_eq!(
            flags.list(),
            expected_sorted,
            "默认必须接管全部三域（bookmarks/categories/settings），实际 {:?}",
            flags.list()
        );
        for kind in Kind::ALL {
            assert!(
                flags.owns(kind),
                "默认必须接管 {} 域",
                kind.as_str()
            );
        }
        // 透传给侧车的清单必须与 Rust 侧判定同源
        assert_eq!(flags.spec(), "bookmarks,categories,settings", "spec 必须是三域清单");

        // 2) 显式 none 仍可回滚（应急手段必须活著）
        std::env::set_var(crate::models::ENV_RUST_DOMAINS, "none");
        let rolled_back = DomainFlags::from_env();
        assert!(rolled_back.is_none(), "显式 none 必须能退回无人接管");
        assert_eq!(rolled_back.list(), Vec::<String>::new(), "显式 none 不得接管任何域");

        // 3) 还原现场
        std::env::remove_var(crate::models::ENV_RUST_DOMAINS);
        if let Some(value) = previous {
            std::env::set_var(crate::models::ENV_RUST_DOMAINS, value);
        }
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
