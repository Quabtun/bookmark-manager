//! 导入导出：统一冲突预览向导 + 多格式导出。
//!
//! 所有文件选择都通过系统对话框（在独立线程里阻塞等待），
//! 解析在 Rust 侧完成；导入统一走 `io:previewImport*` → `io:applyImport`。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, Db};
use crate::state::AppState;

use super::data::gen_id;
use super::{archive, envs, importer, netscape};
use super::{arg, as_error};

const MAX_IMPORT_BYTES: u64 = 50 * 1024 * 1024;

/// 把导入来源清洗成「基础名 · MM-DD」的新环境建议名。
///
/// 说明：项目未引入时区依赖（Cargo.toml 锁定），日期按系统时钟的纪元日换算；
/// 跨零点最多相差一天，仅影响默认环境名的可读性，不影响导入数据。
pub(crate) fn suggest_env_name(base: &str) -> String {
    let raw = base.trim();
    let lower = raw.to_ascii_lowercase();
    let mut cleaned = raw;
    for suffix in [".html", ".htm", ".json", ".csv", ".txt", ".md"] {
        if lower.ends_with(suffix) {
            cleaned = &raw[..raw.len() - suffix.len()];
            break;
        }
    }
    let cleaned = cleaned.trim();
    let name: String = if cleaned.is_empty() {
        "导入书签".to_string()
    } else {
        cleaned.chars().take(80).collect()
    };
    let (_, month, day) = crate::util::civil_from_days(kv::now_millis() / 86_400_000);
    format!("{name} · {month:02}-{day:02}")
}

/// 路径主文件名（无扩展名）；空路径回退到「导入书签」。
fn file_stem_of(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|value| value.to_string_lossy().trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "导入书签".to_string())
}

async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    // 统一走 tokio 阻塞线程池，避免每次对话框都新建系统线程
    crate::netcore::run_blocking(f).await
}

pub(crate) async fn pick_file(state: &AppState, title: &str, exts: Vec<&'static str>) -> Option<PathBuf> {
    let app = state.app.clone();
    let title = title.to_string();
    let picked = run_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let mut builder = app.dialog().file().set_title(&title);
        if !exts.is_empty() {
            builder = builder.add_filter("文件", &exts);
        }
        builder.blocking_pick_file().and_then(|p| p.into_path().ok())
    })
    .await
    .ok()
    .flatten();
    if let Some(path) = &picked {
        state.authorize_path(path);
    }
    picked
}

pub(crate) async fn pick_save(
    state: &AppState,
    title: &str,
    default_name: &str,
    exts: Vec<&'static str>,
) -> Option<PathBuf> {
    let app = state.app.clone();
    let title = title.to_string();
    let default_name = default_name.to_string();
    let picked = run_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let mut builder = app
            .dialog()
            .file()
            .set_title(&title)
            .set_file_name(&default_name);
        if !exts.is_empty() {
            builder = builder.add_filter("文件", &exts);
        }
        builder.blocking_save_file().and_then(|p| p.into_path().ok())
    })
    .await
    .ok()
    .flatten();
    if let Some(path) = &picked {
        state.authorize_path(path);
    }
    picked
}

/// 选择目录（数据目录迁移用），选中即授权。
pub async fn pick_folder(state: &AppState, title: &str) -> Option<PathBuf> {
    let app = state.app.clone();
    let title = title.to_string();
    let picked = run_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .set_title(&title)
            .blocking_pick_folder()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .ok()
    .flatten();
    if let Some(path) = &picked {
        state.authorize_path(path);
    }
    picked
}

fn read_text(path: &PathBuf) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取文件失败: {e}"))?;
    if meta.len() > MAX_IMPORT_BYTES {
        return Err("文件过大（超过 50MB），请确认选择了正确的书签文件".to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// 原子写盘：同目录临时文件 → `sync_all` → 重命名。
///
/// 直接 `std::fs::write` 覆盖目标文件时，一旦进程在写入中途崩溃或磁盘写满，
/// 用户原有的书签备份就被截断成半个文件。这里改成「临时文件写完再原子改名」，
/// 任何失败都只影响临时文件，目标文件保持原样。
pub(crate) fn write_atomic(path: &std::path::Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    // 无父目录（纯文件名，如 "out.txt"）时必须退回当前目录，否则 join 会拿到相对路径
    let dir = parent.unwrap_or_else(|| std::path::Path::new("."));
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "export".to_string());
    let unique = gen_id("tmp");
    let temp = dir.join(format!("{file_name}.{unique}.tmp"));

    {
        use std::io::Write;
        let mut handle = std::fs::File::create(&temp).map_err(|e| format!("创建临时文件失败: {e}"))?;
        // 写失败必须先关句柄再删临时文件：Windows 上未关闭的文件无法删除
        if let Err(err) = handle.write_all(content) {
            drop(handle);
            let _ = std::fs::remove_file(&temp);
            return Err(format!("写入临时文件失败: {err}"));
        }
        // 落盘后再改名：否则断电可能得到一个「名字对但内容空」的文件
        let _ = handle.sync_all();
    }

    // Windows 上目标文件可能被其他进程短暂占用（杀毒扫描 / 预览），重试几次
    let mut last_error = String::new();
    for attempt in 0..3 {
        match std::fs::rename(&temp, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_error = err.to_string();
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&temp);
    Err(format!("写入目标文件失败: {last_error}"))
}

/// 书签是否在回收站中。
fn is_recycled(item: &Value) -> bool {
    item.get("recycled").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// 读取全库书签（读失败视为空列表，与旧行为一致）。
fn read_all(db: &Db) -> Vec<Value> {
    bookmarks::list_all(db)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// 过滤回收站书签（默认导出绝不包含回收站内容）。
pub(crate) fn filter_active(all: Vec<Value>, include_recycled: bool) -> Vec<Value> {
    if include_recycled {
        return all;
    }
    all.into_iter().filter(|item| !is_recycled(item)).collect()
}

/// 只保留被 `items` 引用的分类及其所有祖先，保持原有顺序。
///
/// 导出「某个分类 / 某些书签」时若直接把全库分类树交给 `netscape::export`，
/// 结果里会冒出大量与本次导出无关的空文件夹。
pub(crate) fn prune_categories_for_bookmarks(cats: &[Value], items: &[Value]) -> Vec<Value> {
    let by_id: std::collections::HashMap<&str, &Value> = cats
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()).map(|id| (id, cat)))
        .collect();

    let mut keep: std::collections::HashSet<String> = std::collections::HashSet::new();
    for item in items {
        let mut current = item.get("categoryId").and_then(|v| v.as_str()).map(|s| s.to_string());
        // 沿 parentId 向上追溯，直到根或无环
        while let Some(id) = current {
            if !keep.insert(id.clone()) {
                break;
            }
            let Some(cat) = by_id.get(id.as_str()) else {
                break;
            };
            current = cat.get("parentId").and_then(|v| v.as_str()).map(|s| s.to_string());
        }
    }
    cats.iter()
        .filter(|cat| {
            cat.get("id")
                .and_then(|v| v.as_str())
                .map(|id| keep.contains(id))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// 导出
// ---------------------------------------------------------------------------

fn export_json(cats: &[Value], all: &[Value]) -> Result<String, String> {
    let payload = json!({
        "version": 1,
        "exportedAt": crate::db::kv::now_millis(),
        "bookmarks": all,
        "categories": cats
    });
    serde_json::to_string_pretty(&payload).map_err(|e| format!("序列化失败: {e}"))
}

fn md_escape_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\n', '\r'], " ")
}

fn md_escape_url(url: &str) -> String {
    url.replace('(', "%28")
        .replace(')', "%29")
        .replace(' ', "%20")
        .replace(['\n', '\r'], "")
}

fn export_markdown(cats: &[Value], all: &[Value]) -> String {
    let mut out = String::from("# 书签导出\n\n");
    let known: std::collections::HashSet<String> = cats
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    let mut used_categories: std::collections::HashSet<String> = std::collections::HashSet::new();
    for cat in cats {
        let id = cat.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let name = cat.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let mut section = String::new();
        for item in all {
            if item.get("categoryId").and_then(|v| v.as_str()) == Some(id) {
                used_categories.insert(id.to_string());
                let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(url);
                section.push_str(&format!(
                    "- [{}]({})\n",
                    md_escape_text(title),
                    md_escape_url(url)
                ));
            }
        }
        if !section.is_empty() {
            out.push_str(&format!("## {}\n\n{section}\n", md_escape_text(name)));
        }
    }

    // 未分类（categoryId 为空，或指向已不存在的分类）：此前被静默丢弃，现在单独成章
    let mut orphan = String::new();
    for item in all {
        let category = item.get("categoryId").and_then(|v| v.as_str());
        let is_orphan = match category {
            None => true,
            Some(id) => !known.contains(id) || !used_categories.contains(id),
        };
        if !is_orphan {
            continue;
        }
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(url);
        orphan.push_str(&format!(
            "- [{}]({})\n",
            md_escape_text(title),
            md_escape_url(url)
        ));
    }
    if !orphan.is_empty() {
        out.push_str(&format!("## 未分类\n\n{orphan}\n"));
    }
    out
}

/// CSV 字段转义：先按 Excel 公式注入风险加前导单引号，再做双引号包裹转义。
fn csv_field(value: &str) -> String {
    // Excel / WPS 会把以这些字符开头的单元格当公式执行（CSV injection）
    let needs_guard = value
        .chars()
        .next()
        .map(|first| matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r'))
        .unwrap_or(false);
    let guarded = if needs_guard {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// 分类 id → 完整路径（`父 / 子`），未知分类返回空串。
fn category_path(cats: &[Value], id: &str) -> String {
    let by_id: std::collections::HashMap<&str, &Value> = cats
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()).map(|cid| (cid, cat)))
        .collect();
    let mut parts: Vec<String> = Vec::new();
    let mut current = Some(id.to_string());
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    while let Some(cid) = current {
        if !visited.insert(cid.clone()) {
            break;
        }
        let Some(cat) = by_id.get(cid.as_str()) else {
            break;
        };
        if let Some(name) = cat.get("name").and_then(|v| v.as_str()) {
            if !name.trim().is_empty() {
                parts.push(name.trim().to_string());
            }
        }
        current = cat.get("parentId").and_then(|v| v.as_str()).map(|s| s.to_string());
    }
    parts.reverse();
    parts.join(" / ")
}

/// 导出为 CSV（与 `plan_from_csv` 的表头对应，可再次导入）。
///
/// 带 UTF-8 BOM 是为了让 Excel 正确识别中文；缺 BOM 时中文会显示成乱码。
fn export_csv(cats: &[Value], all: &[Value]) -> String {
    let mut out = String::from("\u{feff}title,url,tags,folder,notes,createdAt\n");
    for item in all {
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let tags = item
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|tag| tag.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        let folder = item
            .get("categoryId")
            .and_then(|v| v.as_str())
            .map(|id| category_path(cats, id))
            .unwrap_or_default();
        let notes = item
            .get("notes")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let created = item
            .get("createdAt")
            .or_else(|| item.get("addedAt"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let created_text = if created > 0 { created.to_string() } else { String::new() };
        out.push_str(&format!(
            "{},{},{},{},{},{}\n",
            csv_field(title),
            csv_field(url),
            csv_field(&tags),
            csv_field(&folder),
            csv_field(&notes),
            csv_field(&created_text)
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 导入会话（预览 → 用户选择策略 → 应用）
// ---------------------------------------------------------------------------

struct ImportSession {
    plan: importer::ImportPlan,
    created_at: i64,
    /// 预览时的数据根目录：导入会新建独立环境，但数据根目录被迁移后
    /// 计划里的分类 / 冲突结论同样失效，仍必须拒绝
    data_dir: String,
}

fn sessions() -> &'static Mutex<HashMap<String, ImportSession>> {
    static CELL: OnceLock<Mutex<HashMap<String, ImportSession>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 暂存解析结果，返回预览 token；最多保留 5 个会话、30 分钟。
fn stash_plan(plan: importer::ImportPlan, data_dir: &str) -> String {
    let token = gen_id("imp");
    let now = kv::now_millis();
    if let Ok(mut map) = sessions().lock() {
        map.retain(|_, session| now - session.created_at < 30 * 60 * 1000);
        while map.len() >= 5 {
            let oldest = map
                .iter()
                .min_by_key(|(_, session)| session.created_at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    map.remove(&key);
                }
                None => break,
            }
        }
        map.insert(
            token.clone(),
            ImportSession {
                plan,
                created_at: now,
                data_dir: data_dir.to_string(),
            },
        );
    }
    token
}

pub(crate) fn preview_with_token(plan: importer::ImportPlan, data_dir: &str) -> Value {
    let token = stash_plan(plan.clone(), data_dir);
    let mut preview = plan.preview();
    preview["token"] = json!(token);
    preview
}

/// 预览期的环境 / 数据目录快照：必须在进入 `run_blocking` 之前取，
/// 否则阻塞期间用户迁移数据目录会让会话指向错误的位置。
pub(crate) fn session_scope(state: &AppState) -> (String, String) {
    (
        state.active_env_id(),
        state.data_dir().to_string_lossy().to_string(),
    )
}

// ---------------------------------------------------------------------------
// 通道
// ---------------------------------------------------------------------------

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        // ---- 导入预览 / 冲突向导 ----
        "io:previewImportHtml" => {
            let Some(path) = pick_file(state, "导入浏览器书签", vec!["html", "htm"]).await else {
                return Some(Ok(json!({ "canceled": true })));
            };
            let text = match read_text(&path) {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            let env_name = suggest_env_name(&file_stem_of(&path));
            // 数据根目录必须在解析开始前快照：解析可能耗时数秒，期间迁移目录会让会话失效
            let (_env_id, data_dir) = session_scope(state);
            // 大文件解析是 CPU 密集操作，必须离开 async 线程
            let plan =
                run_blocking(move || importer::plan_from_html_for_new_env(&text, &env_name)).await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:previewImportJson" => {
            let Some(path) = pick_file(state, "导入 JSON 备份", vec!["json"]).await else {
                return Some(Ok(json!({ "canceled": true })));
            };
            let text = match read_text(&path) {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            let value: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => return Some(Ok(as_error(&format!("JSON 解析失败: {err}")))),
            };
            if value.get("format").and_then(|v| v.as_str()) == Some("bookmark-manager-archive") {
                return Some(Ok(as_error("这是加密归档，请使用「导入加密归档」")));
            }
            let plain = if value.is_array() {
                json!({ "bookmarks": value, "categories": [] })
            } else {
                value
            };
            let env_name = suggest_env_name(&file_stem_of(&path));
            let (_env_id, data_dir) = session_scope(state);
            let plan =
                run_blocking(move || importer::plan_from_archive_for_new_env(&plain, &env_name))
                    .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:previewImportCsv" => {
            let Some(path) = pick_file(state, "导入 CSV / Pocket", vec!["csv"]).await else {
                return Some(Ok(json!({ "canceled": true })));
            };
            let text = match read_text(&path) {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            let env_name = suggest_env_name(&file_stem_of(&path));
            let (_env_id, data_dir) = session_scope(state);
            let plan = run_blocking(move || {
                importer::plan_from_csv_for_new_env(&text, &env_name)
            })
            .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        // 纯文本多行 URL 粘贴导入（前端「批量粘贴链接」入口）
        "io:previewImportText" => {
            let payload = arg(args, 0);
            let text = payload.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if text.trim().is_empty() {
                return Some(Ok(as_error("没有可导入的文本内容")));
            }
            // 新环境里没有旧分类可选：targetCategoryId 一律忽略，链接落在未分类
            let env_name = suggest_env_name("批量粘贴链接");
            let (_env_id, data_dir) = session_scope(state);
            let plan = run_blocking(move || {
                importer::plan_from_text_urls_for_new_env(&text, &env_name)
            })
            .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        // 拖放 .html / .json / .csv 文件：按扩展名路由，免去再弹一次选择框
        "io:previewImportFilePath" => {
            let raw_path = arg(args, 0);
            let Some(raw_path) = raw_path.as_str() else {
                return Some(Ok(as_error("文件路径无效")));
            };
            let Some(path) = state.authorized_path(std::path::Path::new(raw_path)) else {
                return Some(Ok(as_error("文件路径未授权，请重新从文件选择器导入")));
            };
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "html" | "htm" | "json" | "csv") {
                return Some(Ok(as_error("仅支持拖放 .html / .htm / .json / .csv 书签文件")));
            }
            let text = match read_text(&path) {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            // 新环境导入不再接受「导入到旧环境文件夹」：targetCategoryId 一律忽略
            let env_name = suggest_env_name(&file_stem_of(&path));
            let (_env_id, data_dir) = session_scope(state);
            let plan = run_blocking(move || match ext.as_str() {
                "html" | "htm" => importer::plan_from_html_for_new_env(&text, &env_name),
                "csv" => importer::plan_from_csv_for_new_env(&text, &env_name),
                _ => {
                    let value: Value = serde_json::from_str(&text)
                        .map_err(|err| format!("JSON 解析失败: {err}"))?;
                    if value.get("format").and_then(|v| v.as_str()) == Some("bookmark-manager-archive") {
                        return Err("这是加密归档，请使用「导入加密归档」".to_string());
                    }
                    let plain = if value.is_array() {
                        json!({ "bookmarks": value, "categories": [] })
                    } else {
                        value
                    };
                    importer::plan_from_archive_for_new_env(&plain, &env_name)
                }
            })
            .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        // 前端拖放书签文件：WebView2 关闭了原生拖放（HTML5 才能拿到 drop），
        // `dataTransfer.files` 也不给真实路径，只能把文件内容直接传上来解析。
        "io:previewImportContent" => {
            let payload = arg(args, 0);
            let kind = payload
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(kind.as_str(), "html" | "json" | "csv") {
                return Some(Ok(as_error("不支持的文件类型，仅支持 HTML / JSON / CSV")));
            }
            let content = payload
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if content.trim().is_empty() {
                return Some(Ok(as_error("文件内容为空")));
            }
            if content.len() as u64 > MAX_IMPORT_BYTES {
                return Some(Ok(as_error("文件过大（超过 50MB），请确认选择了正确的书签文件")));
            }
            // 环境名优先用前端传来的文件名（会剥掉扩展名），没有文件名时退回 kind
            let base = payload
                .get("fileName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string())
                .unwrap_or_else(|| kind.clone());
            let env_name = suggest_env_name(&base);
            let (_env_id, data_dir) = session_scope(state);
            let plan = run_blocking(move || match kind.as_str() {
                "html" => importer::plan_from_html_for_new_env(&content, &env_name),
                "csv" => importer::plan_from_csv_for_new_env(&content, &env_name),
                _ => {
                    let value: Value = serde_json::from_str(&content)
                        .map_err(|err| format!("JSON 解析失败: {err}"))?;
                    if value.get("format").and_then(|v| v.as_str()) == Some("bookmark-manager-archive") {
                        return Err("这是加密归档，请使用「导入加密归档」".to_string());
                    }
                    let plain = if value.is_array() {
                        json!({ "bookmarks": value, "categories": [] })
                    } else {
                        value
                    };
                    importer::plan_from_archive_for_new_env(&plain, &env_name)
                }
            })
            .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:pickArchive" => {
            let Some(path) = pick_file(state, "选择加密归档", vec!["json"]).await else {
                return Some(Ok(json!({ "canceled": true })));
            };
            Ok(json!({ "canceled": false, "path": path.to_string_lossy() }))
        }
        "io:previewImportArchive" => {
            let path = arg(args, 0);
            let password = arg(args, 1);
            let Some(path) = path.as_str() else {
                return Some(Ok(as_error("归档路径无效")));
            };
            let password = password.as_str().unwrap_or("");
            let Some(path) = state.authorized_path(std::path::Path::new(path)) else {
                return Some(Ok(as_error("归档路径未授权，请重新从文件选择器导入")));
            };
            let text = match read_text(&path) {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            let wrapper: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => return Some(Ok(as_error(&format!("归档 JSON 解析失败: {err}")))),
            };
            // PBKDF2 派生是重 CPU 操作，移入阻塞线程池
            let password = password.to_string();
            let wrapper_for_task = wrapper.clone();
            let decrypted = crate::netcore::run_blocking(move || {
                archive::decrypt(&wrapper_for_task, &password)
            })
            .await;
            let plain = match decrypted {
                Ok(Ok(value)) => value,
                Ok(Err(err)) => return Some(Ok(as_error(&err))),
                Err(err) => return Some(Ok(as_error(&err))),
            };
            // 解密是重 CPU 操作，期间用户可能迁移数据目录；作用域必须在之后取
            let env_name = suggest_env_name(&file_stem_of(&path));
            let (_env_id, data_dir) = session_scope(state);
            let plan = run_blocking(move || {
                importer::plan_from_archive_for_new_env(&plain, &env_name)
            })
            .await;
            match plan {
                Ok(Ok(plan)) => Ok(preview_with_token(plan, &data_dir)),
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:applyImport" => {
            let payload = arg(args, 0);
            let Some(token) = payload.get("token").and_then(|v| v.as_str()) else {
                return Some(Ok(as_error("缺少导入会话 token")));
            };
            let session = sessions().lock().ok().and_then(|mut map| map.remove(token));
            let Some(session) = session else {
                return Some(Ok(as_error("导入会话已过期，请重新选择文件")));
            };
            // 30 分钟 TTL：预览过久的计划内容可能已不可信
            if kv::now_millis() - session.created_at >= 30 * 60 * 1000 {
                return Some(Ok(as_error("导入会话已过期，请重新选择文件")));
            }
            // 导入会新建独立环境，环境切换不再使计划失效；数据根目录迁移仍然必须拒绝
            let current_dir = state.data_dir().to_string_lossy().to_string();
            if session.data_dir != current_dir {
                return Some(Ok(as_error("数据目录已变更，导入预览已失效，请重新选择文件")));
            }
            let policy = payload
                .get("policy")
                .and_then(|v| v.as_str())
                .unwrap_or("skip")
                .to_string();
            let overrides: HashMap<String, String> = payload
                .get("overrides")
                .and_then(|v| v.as_object())
                .map(|object| {
                    object
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|action| (key.clone(), action.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            // 环境名 / 颜色 / 图标可由前端覆盖；默认取预览时给出的建议名
            let env_name = payload
                .get("envName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string())
                .unwrap_or_else(|| {
                    let suggested = session.plan.suggested_env_name.trim();
                    if suggested.is_empty() {
                        "导入书签".to_string()
                    } else {
                        suggested.to_string()
                    }
                });
            let env_color = payload
                .get("envColor")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string());
            let env_icon = payload
                .get("envIcon")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string());

            // 第一步：先建全新空环境但不切换；后续任一步失败都能整体回滚
            let (meta, new_db) = match envs::create_empty_env_unswitched(
                state,
                &env_name,
                env_color.as_deref(),
                env_icon.as_deref(),
            )
            .await
            {
                Ok(created) => created,
                Err(err) => {
                    // 环境都没建起来：会话仍然有效，放回供用户直接重试
                    if let Ok(mut map) = sessions().lock() {
                        map.insert(token.to_string(), session);
                    }
                    return Some(Ok(as_error(&err)));
                }
            };

            // 第二步：只往新环境库写数据（不读旧环境，冲突已在预览期按文件内重复算好）
            let plan = session.plan.clone();
            let outcome =
                run_blocking(move || importer::apply(&new_db, &plan, &policy, &overrides, None))
                    .await;

            // 第三步：成功则切换并返回；失败则彻底清理新建环境
            match outcome {
                Ok(Ok(mut summary)) => {
                    match envs::commit_switch_to_env(state, &meta.id).await {
                        Ok(env_val) => {
                            summary["env"] = env_val;
                            summary["switched"] = json!(true);
                            Ok(summary)
                        }
                        Err(err) => {
                            // 数据已写入但切不过去：回滚，避免留下不可达的空壳环境
                            envs::rollback_created_env(state, &meta.id).await;
                            if let Ok(mut map) = sessions().lock() {
                                map.insert(token.to_string(), session);
                            }
                            Ok(as_error(&err))
                        }
                    }
                }
                Ok(Err(err)) | Err(err) => {
                    envs::rollback_created_env(state, &meta.id).await;
                    // 业务错误：会话仍放回，用户可直接重试而不是重新选择文件
                    if let Ok(mut map) = sessions().lock() {
                        map.insert(token.to_string(), session);
                    }
                    Ok(as_error(&err))
                }
            }
        }
        "io:exportArchive" => {
            let password = arg(args, 0);
            let password = password.as_str().unwrap_or("");
            if password.chars().count() < 6 {
                return Some(Ok(as_error("归档密码至少 6 位")));
            }
            // 位置参数保持兼容：args[1] 可选 includeRecycled。
            // 既接受 `{ includeRecycled: true }`，也接受裸布尔，避免调用方写法不同就静默丢参数。
            let include_recycled = match arg(args, 1) {
                Value::Bool(flag) => flag,
                other => other
                    .get("includeRecycled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            let Some(path) = pick_save(
                state,
                "导出加密归档",
                "bookmark-archive.json",
                vec!["json"],
            )
            .await
            else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let Some(path) = state.authorized_path(&path) else {
                return Some(Ok(as_error("导出路径未授权，请重新选择保存位置")));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let cats = categories::list(&db).unwrap_or_default();
            // 归档默认不含回收站内容：否则「恢复备份」会把用户已经删掉的书签又带回来
            let books = filter_active(read_all(&db), include_recycled);
            // 分类树同步裁剪，避免归档里全是没有任何书签的空文件夹
            let cats = prune_categories_for_bookmarks(&cats, &books);
            let settings = state
                .root_db()
                .ok()
                .and_then(|root| kv::settings(&root).ok())
                .unwrap_or_else(|| json!({}));
            let mut tags: Vec<String> = Vec::new();
            for bookmark in &books {
                if let Some(items) = bookmark.get("tags").and_then(|v| v.as_array()) {
                    for tag in items.iter().filter_map(|v| v.as_str()) {
                        if !tags.iter().any(|existing| existing == tag) {
                            tags.push(tag.to_string());
                        }
                    }
                }
            }
            let plain = json!({
                "version": 2,
                "exportedAt": kv::now_millis(),
                "app": "bookmark-manager",
                "bookmarks": books,
                "categories": cats,
                "settings": settings,
                "tags": tags
            });
            let password = password.to_string();
            let plain_for_task = plain.clone();
            let encrypted = crate::netcore::run_blocking(move || {
                archive::encrypt(&plain_for_task, &password)
            })
            .await;
            match encrypted {
                Ok(Ok(wrapper)) => match serde_json::to_string_pretty(&wrapper) {
                    Ok(text) => match write_atomic(&path, text.as_bytes()) {
                        Ok(()) => Ok(json!({
                            "exported": true,
                            "path": path.to_string_lossy(),
                            "count": plain["bookmarks"].as_array().map(|a| a.len()).unwrap_or(0)
                        })),
                        Err(err) => Ok(as_error(&err)),
                    },
                    Err(err) => Ok(as_error(&format!("序列化失败: {err}"))),
                },
                Ok(Err(err)) => Ok(as_error(&err)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "legacy:status" => {
            let db = match state.root_db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            match kv::get(&db, "legacy:migrated") {
                Ok(value) => Ok(value.unwrap_or(Value::Null)),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:exportJson" => {
            let Some(path) = pick_save(state, "导出 JSON 备份", "bookmark-backup.json", vec!["json"]).await
            else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let cats = categories::list(&db).unwrap_or_default();
            let all = filter_active(read_all(&db), false);
            let count = all.len();
            let items = all.clone();
            let text = match run_blocking(move || export_json(&cats, &items)).await {
                Ok(Ok(text)) => text,
                Ok(Err(err)) => return Some(Ok(as_error(&err))),
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:exportHtml" | "io:exportMarkdown" => {
            let (title, default_name, exts, kind) = match channel {
                "io:exportHtml" => ("导出为 Chrome 书签", "bookmarks.html", vec!["html"], "html"),
                _ => ("导出 Markdown", "bookmarks.md", vec!["md", "markdown"], "md"),
            };
            let Some(path) = pick_save(state, title, default_name, exts).await else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let all = filter_active(read_all(&db), false);
            let count = all.len();
            // 全库导出同样裁掉没有任何书签的空分类
            let cats = prune_categories_for_bookmarks(&categories::list(&db).unwrap_or_default(), &all);
            let items = all.clone();
            let text = match run_blocking(move || match kind {
                "html" => netscape::export(&cats, &items),
                _ => export_markdown(&cats, &items),
            })
            .await
            {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:exportCsv" => {
            let Some(path) = pick_save(state, "导出 CSV", "bookmarks.csv", vec!["csv"]).await else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let all = filter_active(read_all(&db), false);
            let count = all.len();
            let cats = prune_categories_for_bookmarks(&categories::list(&db).unwrap_or_default(), &all);
            let items = all.clone();
            let text = match run_blocking(move || export_csv(&cats, &items)).await {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:exportCategory" => {
            let category_id = arg(args, 0);
            let Some(category_id) = category_id.as_str() else {
                return Some(Ok(as_error("分类 ID 无效")));
            };
            let Some(path) = pick_save(state, "导出分类书签", "category-bookmarks.html", vec!["html"]).await
            else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let cats = categories::list(&db).unwrap_or_default();
            // 收集自身 + 所有后代分类
            let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            ids.insert(category_id.to_string());
            loop {
                let mut added = false;
                for cat in &cats {
                    if let (Some(parent), Some(id)) = (
                        cat.get("parentId").and_then(|v| v.as_str()),
                        cat.get("id").and_then(|v| v.as_str()),
                    ) {
                        if ids.contains(parent) && ids.insert(id.to_string()) {
                            added = true;
                        }
                    }
                }
                if !added {
                    break;
                }
            }
            let wanted = ids;
            let all: Vec<Value> = filter_active(read_all(&db), false)
                .into_iter()
                .filter(|item| {
                    item.get("categoryId")
                        .and_then(|v| v.as_str())
                        .map(|id| wanted.contains(id))
                        .unwrap_or(false)
                })
                .collect();
            let count = all.len();
            // 只保留本次导出涉及的分类及祖先，避免导出无关空文件夹
            let pruned = prune_categories_for_bookmarks(&cats, &all);
            let items = all.clone();
            let text = match run_blocking(move || netscape::export(&pruned, &items)).await {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        "io:exportSelection" => {
            let ids: Vec<String> = arg(args, 0)
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return Some(Ok(as_error("没有选中的书签")));
            }
            let Some(path) = pick_save(state, "导出所选书签", "selected-bookmarks.html", vec!["html"]).await
            else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let wanted: std::collections::HashSet<String> = ids.into_iter().collect();
            let all: Vec<Value> = filter_active(read_all(&db), false)
                .into_iter()
                .filter(|item| {
                    item.get("id")
                        .and_then(|v| v.as_str())
                        .map(|id| wanted.contains(id))
                        .unwrap_or(false)
                })
                .collect();
            let count = all.len();
            let cats = categories::list(&db).unwrap_or_default();
            let pruned = prune_categories_for_bookmarks(&cats, &all);
            let items = all.clone();
            let text = match run_blocking(move || netscape::export(&pruned, &items)).await {
                Ok(text) => text,
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        // 统一自定义导出：格式 + 选中项 / 分类（含子分类）/ 全库，可含回收站
        "io:exportCustom" => {
            let payload = arg(args, 0);
            let format = payload
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("json")
                .to_ascii_lowercase();
            if !matches!(format.as_str(), "html" | "json" | "csv" | "markdown" | "md") {
                return Some(Ok(as_error("不支持的导出格式")));
            }
            let include_recycled = payload
                .get("includeRecycled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let ids: Vec<String> = payload
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            // 空串等同于「未指定范围」：前端用 '' 表示「不在文件夹视图」，
            // 若当成真实分类 ID 处理会让结果集被过滤成空。
            let category_id = payload
                .get("categoryId")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let (title, default_name, exts) = match format.as_str() {
                "html" => ("导出自定义书签", "bookmarks.html", vec!["html"]),
                "csv" => ("导出 CSV", "bookmarks.csv", vec!["csv"]),
                "markdown" | "md" => ("导出 Markdown", "bookmarks.md", vec!["md"]),
                _ => ("导出 JSON 备份", "bookmark-backup.json", vec!["json"]),
            };
            let Some(path) = pick_save(state, title, default_name, exts).await else {
                return Some(Ok(json!({ "exported": false, "canceled": true })));
            };
            let db = match state.db() {
                Ok(db) => db,
                Err(err) => return Some(Err(err)),
            };
            let cats = categories::list(&db).unwrap_or_default();
            let mut all = filter_active(read_all(&db), include_recycled);
            if !ids.is_empty() {
                let wanted: std::collections::HashSet<String> = ids.into_iter().collect();
                all.retain(|item| {
                    item.get("id")
                        .and_then(|v| v.as_str())
                        .map(|id| wanted.contains(id))
                        .unwrap_or(false)
                });
            } else if let Some(root) = category_id.as_deref() {
                // 分类导出包含所有后代分类
                let mut scope: std::collections::HashSet<String> = std::collections::HashSet::new();
                scope.insert(root.to_string());
                loop {
                    let mut added = false;
                    for cat in &cats {
                        if let (Some(parent), Some(id)) = (
                            cat.get("parentId").and_then(|v| v.as_str()),
                            cat.get("id").and_then(|v| v.as_str()),
                        ) {
                            if scope.contains(parent) && scope.insert(id.to_string()) {
                                added = true;
                            }
                        }
                    }
                    if !added {
                        break;
                    }
                }
                all.retain(|item| {
                    item.get("categoryId")
                        .and_then(|v| v.as_str())
                        .map(|id| scope.contains(id))
                        .unwrap_or(false)
                });
            }
            let count = all.len();
            let pruned = prune_categories_for_bookmarks(&cats, &all);
            let items = all.clone();
            let fmt = format.clone();
            let text = match run_blocking(move || -> Result<String, String> {
                Ok(match fmt.as_str() {
                    "html" => netscape::export(&pruned, &items),
                    "csv" => export_csv(&pruned, &items),
                    "markdown" | "md" => export_markdown(&pruned, &items),
                    _ => export_json(&pruned, &items)?,
                })
            })
            .await
            {
                Ok(Ok(text)) => text,
                Ok(Err(err)) => return Some(Ok(as_error(&err))),
                Err(err) => return Some(Ok(as_error(&err))),
            };
            match write_atomic(&path, text.as_bytes()) {
                Ok(()) => Ok(json!({ "exported": true, "path": path.to_string_lossy(), "count": count })),
                Err(err) => Ok(as_error(&err)),
            }
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cats() -> Vec<Value> {
        vec![
            json!({ "id": "c-dev", "name": "开发", "parentId": null, "order": 0 }),
            json!({ "id": "c-front", "name": "前端", "parentId": "c-dev", "order": 0 }),
            json!({ "id": "c-life", "name": "生活", "parentId": null, "order": 1 }),
            json!({ "id": "c-empty", "name": "空分类", "parentId": null, "order": 2 }),
        ]
    }

    #[test]
    fn write_atomic_replaces_target_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("bm-io-atomic-{}-{}", std::process::id(), kv::now_millis()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("out.txt");
        std::fs::write(&target, b"old").unwrap();

        write_atomic(&target, b"new content").expect("原子写入失败");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new content");

        // 同目录不得残留临时文件
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件: {leftovers:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_atomic_creates_missing_parent_dir() {
        let dir = std::env::temp_dir().join(format!("bm-io-nested-{}-{}", std::process::id(), kv::now_millis()));
        let target = dir.join("a").join("b").join("out.csv");
        write_atomic(&target, b"x").expect("应自动创建父目录");
        assert!(target.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn filter_active_excludes_recycled_by_default() {
        let all = vec![
            json!({ "id": "a", "recycled": false }),
            json!({ "id": "b", "recycled": true }),
            json!({ "id": "c" }),
        ];
        let active = filter_active(all.clone(), false);
        assert_eq!(active.len(), 2);
        assert!(active.iter().all(|item| item["id"] != json!("b")));
        // 显式要求包含回收站时才保留
        assert_eq!(filter_active(all, true).len(), 3);
    }

    #[test]
    fn prune_categories_keeps_only_used_and_ancestors() {
        let cats = sample_cats();
        let items = vec![json!({ "id": "b1", "categoryId": "c-front" })];
        let pruned = prune_categories_for_bookmarks(&cats, &items);
        let ids: Vec<&str> = pruned
            .iter()
            .filter_map(|c| c.get("id").and_then(|v| v.as_str()))
            .collect();
        // 保留 c-front 及其祖先 c-dev，剔除无关的 c-life / c-empty
        assert_eq!(ids, vec!["c-dev", "c-front"], "实际: {ids:?}");
    }

    #[test]
    fn prune_categories_ignores_unknown_and_null_category() {
        let cats = sample_cats();
        let items = vec![
            json!({ "id": "b1", "categoryId": null }),
            json!({ "id": "b2", "categoryId": "gone" }),
        ];
        assert!(prune_categories_for_bookmarks(&cats, &items).is_empty());
    }

    #[test]
    fn export_markdown_includes_uncategorized_section() {
        let cats = sample_cats();
        let all = vec![
            json!({ "id": "b1", "url": "https://a.example/", "title": "A", "categoryId": "c-front" }),
            json!({ "id": "b2", "url": "https://b.example/", "title": "B", "categoryId": null }),
            json!({ "id": "b3", "url": "https://c.example/", "title": "C", "categoryId": "gone" }),
        ];
        let text = export_markdown(&cats, &all);
        assert!(text.contains("## 前端"), "{text}");
        assert!(text.contains("## 未分类"), "未分类书签不能被静默丢弃: {text}");
        // 未分类章节里应同时包含 null 与失效分类的两条
        let orphan = text.split("## 未分类").nth(1).unwrap();
        assert!(orphan.contains("https://b.example/"));
        assert!(orphan.contains("https://c.example/"));
    }

    #[test]
    fn export_csv_has_bom_guards_formulas_and_full_path() {
        let cats = sample_cats();
        let all = vec![
            json!({
                "id": "b1",
                "url": "https://a.example/",
                "title": "=CMD()",
                "categoryId": "c-front",
                "tags": ["x"],
                "notes": "备注",
                "createdAt": 1_700_000_000_000i64
            }),
            json!({ "id": "b2", "url": "https://b.example/", "title": "+SUM(1)", "categoryId": null }),
        ];
        let text = export_csv(&cats, &all);

        // UTF-8 BOM
        assert!(text.starts_with('\u{feff}'), "CSV 必须带 BOM");
        // 表头含 notes / createdAt
        assert!(text.contains("title,url,tags,folder,notes,createdAt"));
        // 公式注入被前置单引号兜住
        assert!(text.contains("'=CMD()"), "公式必须被转义: {text}");
        assert!(text.contains("'+SUM(1)"), "公式必须被转义: {text}");
        assert!(!text.contains("\n=CMD()"));
        // 完整层级路径而非叶子名
        assert!(text.contains("开发 / 前端"), "folder 必须是完整路径: {text}");
        // notes 与时间戳落列
        assert!(text.contains("备注"));
        assert!(text.contains("1700000000000"));
    }

    #[test]
    fn csv_field_guards_all_formula_prefixes() {
        for raw in ["=1+1", "+a", "-a", "@a", "\ta"] {
            let out = csv_field(raw);
            assert!(out.starts_with('\''), "{raw:?} 应被前置单引号: {out:?}");
        }
        // `\r` 开头的字段会被引号包裹（CSV 规范要求），此时单引号位于引号内首个字符，
        // Excel 解析出单元格内容后仍然看到 `'`，公式不会执行
        let cr = csv_field("\ra");
        assert_eq!(cr, "\"'\ra\"", "\\r 字段应被引号包裹且首字符是单引号: {cr:?}");
        // 普通文本不受影响
        assert_eq!(csv_field("普通标题"), "普通标题");
        // 含逗号时仍然正确加引号
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        // 引号转义与公式守卫可叠加
        assert_eq!(csv_field("=a\"b"), "\"'=a\"\"b\"");
    }

    #[test]
    fn category_path_walks_to_root() {
        let cats = sample_cats();
        assert_eq!(category_path(&cats, "c-front"), "开发 / 前端");
        assert_eq!(category_path(&cats, "c-dev"), "开发");
        assert_eq!(category_path(&cats, "gone"), "");
    }

    #[test]
    fn export_json_roundtrip_shape() {
        let cats = sample_cats();
        let all = vec![json!({ "id": "b1", "url": "https://a.example/", "title": "A" })];
        let text = export_json(&cats, &all).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["bookmarks"].as_array().map(|a| a.len()), Some(1));
        assert_eq!(parsed["categories"].as_array().map(|a| a.len()), Some(4));
    }

    // ---- B3-R：content 通道的内容路由（与 dispatch 内部分支同源） ----

    /// 复刻 `io:previewImportContent` 的 kind 路由，便于在无 AppState 的纯单测里验证解析分支。
    /// 与 dispatch 中的实现逐行一致，只是把 db 显式传入。
    fn preview_content(
        db: &Db,
        kind: &str,
        content: &str,
        target: Option<&str>,
    ) -> Result<importer::ImportPlan, String> {
        match kind {
            "html" => importer::plan_from_html_with(db, content, target),
            "csv" => importer::plan_from_csv_with(db, content, target),
            "json" => {
                let value: Value =
                    serde_json::from_str(content).map_err(|err| format!("JSON 解析失败: {err}"))?;
                if value.get("format").and_then(|v| v.as_str()) == Some("bookmark-manager-archive") {
                    return Err("这是加密归档，请使用「导入加密归档」".to_string());
                }
                let plain = if value.is_array() {
                    json!({ "bookmarks": value, "categories": [] })
                } else {
                    value
                };
                importer::plan_from_archive_with(db, &plain, target)
            }
            _ => Err("不支持的文件类型，仅支持 HTML / JSON / CSV".to_string()),
        }
    }

    fn content_db(tag: &str) -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "bm-io-content-{tag}-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        (Db::open(&dir).unwrap(), dir)
    }

    #[test]
    fn preview_content_routes_html_csv_and_json() {
        let (db, dir) = content_db("routes");

        // HTML：锚文本作为标题
        let html = r#"<DL><p><DT><A HREF="https://h.example/a">H 标题</A></DL><p>"#;
        let plan = preview_content(&db, "html", html, None).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["title"], json!("H 标题"));

        // CSV：表头识别 + 公式守卫还原
        let csv = "\u{feff}title,url,notes\n'- todo,https://c.example/a,'- 备注\n";
        let plan = preview_content(&db, "csv", csv, None).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["title"], json!("- todo"));
        assert_eq!(plan.bookmarks[0]["notes"], json!("- 备注"));

        // JSON：标准对象
        let object = json!({ "bookmarks": [{ "url": "https://j.example/a", "title": "J" }], "categories": [] });
        let plan = preview_content(&db, "json", &object.to_string(), None).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["title"], json!("J"));

        // JSON：裸数组自动包裹
        let array = json!([{ "url": "https://arr.example/a", "title": "裸数组" }]);
        let plan = preview_content(&db, "json", &array.to_string(), None).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["title"], json!("裸数组"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_content_rejects_archive_json_and_unknown_kind() {
        let (db, dir) = content_db("reject");

        // 加密归档拦截：必须指路「导入加密归档」
        let archive = json!({ "format": "bookmark-manager-archive", "data": "..." });
        let err = preview_content(&db, "json", &archive.to_string(), None).unwrap_err();
        assert!(err.contains("加密归档"), "实际错误: {err}");

        // 未知 kind 不得静默落到 JSON 分支
        let err = preview_content(&db, "xlsx", "{}", None).unwrap_err();
        assert!(err.contains("不支持的文件类型"), "实际错误: {err}");

        // 损坏的 JSON 给出解析错误而不是崩溃
        let err = preview_content(&db, "json", "{ not json", None).unwrap_err();
        assert!(err.contains("JSON 解析失败"), "实际错误: {err}");

        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B3-R：归档导出默认排除回收站 ----

    #[test]
    fn archive_export_payload_excludes_recycled_by_default() {
        let cats = sample_cats();
        let all = vec![
            json!({ "id": "a", "url": "https://a.example/", "title": "A", "categoryId": "c-front" }),
            json!({ "id": "b", "url": "https://b.example/", "title": "B", "recycled": true }),
        ];

        // 默认（include_recycled = false）：回收站条目不得进入归档
        let active = filter_active(all.clone(), false);
        let pruned = prune_categories_for_bookmarks(&cats, &active);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0]["id"], json!("a"));
        let ids: Vec<&str> = pruned.iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(ids, vec!["c-dev", "c-front"], "分类树同步裁剪: {ids:?}");

        // 显式要求时才带上回收站
        let with_bin = filter_active(all, true);
        assert_eq!(with_bin.len(), 2);
    }

    #[test]
    fn export_custom_ignores_blank_category_id() {
        // 与 dispatch 中的解析保持同源：空白 categoryId 必须视为「未指定」
        let parse = |value: Value| {
            value
                .get("categoryId")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        assert_eq!(parse(json!({ "categoryId": "" })), None);
        assert_eq!(parse(json!({ "categoryId": "   " })), None);
        assert_eq!(parse(json!({})), None);
        assert_eq!(parse(json!({ "categoryId": "c-dev" })), Some("c-dev".to_string()));
    }

    // ---- B3-R：导出 → 重导端到端往返 ----

    #[test]
    fn csv_export_then_import_restores_guarded_values() {
        let (db, dir) = content_db("csv-roundtrip-e2e");
        // 先建出真实分类树，export_csv 才能写出完整 folder 路径
        db.with_tx(|tx| {
            for cat in sample_cats() {
                categories::upsert_tx(tx, &cat)?;
            }
            Ok(())
        })
        .unwrap();

        // 三个字段都会触发公式守卫：备注 `- todo`、标签 `@work`、文件夹 `-目录`
        // 真正建一个名字以 `-` 开头的分类，让 folder 列也吃到守卫
        db.with_tx(|tx| {
            categories::upsert_tx(
                tx,
                &json!({ "id": "c-dash", "name": "-目录", "parentId": null, "order": 3 }),
            )
        })
        .unwrap();
        let docs = vec![json!({
            "id": "b1",
            "url": "https://a.example/x",
            "title": "示例",
            "tags": ["@work"],
            "notes": "- todo",
            "categoryId": "c-dash",
            "createdAt": 1_700_000_000_000i64
        })];

        let cats = categories::list(&db).unwrap();
        let csv = export_csv(&cats, &docs);
        // 守卫确实被写出来了：否则本用例无法证明「重导能还原」
        assert!(csv.contains("'- todo"), "备注应被守卫: {csv}");
        assert!(csv.contains("'@work"), "标签应被守卫: {csv}");
        assert!(csv.contains("'-目录"), "文件夹应被守卫: {csv}");

        let plan = importer::plan_from_csv_with(&db, &csv, None).unwrap();
        assert_eq!(plan.total, 1);
        let item = &plan.bookmarks[0];
        assert_eq!(item["title"], json!("示例"));
        assert_eq!(item["notes"], json!("- todo"), "备注往返必须还原");
        assert_eq!(item["tags"], json!(["@work"]), "标签往返必须还原");
        assert_eq!(item["createdAt"], json!(1_700_000_000_000i64));
        // folder 守卫剥离后应与已有分类 `-目录` 命中，而不是新建一个 `'-目录`
        assert!(
            plan.new_categories.is_empty(),
            "已存在同名分类时不应新建: {:?}",
            plan.new_categories
        );
        assert_eq!(item["categoryId"], json!("c-dash"), "folder 列应还原到真实分类");

        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- E1：新环境导入建议名 ----

    #[test]
    fn suggest_env_name_strips_suffix_and_appends_month_day() {
        let named = suggest_env_name("bookmarks.html");
        assert!(named.starts_with("bookmarks · "), "文件名后缀必须被剥掉: {named}");
        // 形如 `MM-DD`：恰好一个 '-' 分隔月日
        let date = named.rsplit(" · ").next().unwrap();
        assert_eq!(date.len(), 5, "日期必须是 MM-DD: {date}");
        assert_eq!(date.matches('-').count(), 1);
        assert!(date.chars().all(|c| c.is_ascii_digit() || c == '-'));

        // 空来源回退到通用名，并清理首尾空白
        let empty = suggest_env_name("   ");
        assert!(empty.starts_with("导入书签 · "), "空来源必须回退通用名: {empty}");
        let trimmed = suggest_env_name("  Chrome 书签.json  ");
        assert!(trimmed.starts_with("Chrome 书签 · "), "首尾空白必须清理: {trimmed}");
    }
}
