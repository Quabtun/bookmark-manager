//! 导入计划：解析结果 → 分类映射 → 冲突检测 → 可预览、可选择的落库。
//!
//! 冲突策略：
//! - `exact`：规范化 URL 完全一致（忽略 http/https、www、末尾斜杠、跟踪参数、query 顺序）；
//! - `similar`：同 host 下标题相似度或路径相似度 ≥ 0.82；
//! - 默认 `skip`，用户可切换 `merge`（合并标签/备注/描述）或 `keep`（保留两份）。

use std::collections::{HashMap, HashSet};

use rusqlite::Transaction;
use serde_json::{json, Map, Value};
use url::Url;

use crate::db::{bookmarks, categories, kv, Db};

use super::netscape;

#[derive(Clone, Debug)]
pub struct Conflict {
    pub incoming_index: usize,
    pub incoming_title: String,
    pub incoming_url: String,
    pub existing_id: String,
    pub existing_title: String,
    pub existing_url: String,
    pub reason: &'static str,
    pub score: f64,
}

#[derive(Clone, Debug)]
pub struct ImportPlan {
    pub source: String,
    pub bookmarks: Vec<Value>,
    pub new_categories: Vec<Value>,
    pub conflicts: Vec<Conflict>,
    pub total: usize,
    pub exact: usize,
    pub similar: usize,
    /// 因协议非法（javascript: / chrome:// / file: …）或格式无效被跳过的条数
    pub skipped_invalid: usize,
    /// 建议的新环境名称（导入强制新建独立环境；前端可覆盖）
    pub suggested_env_name: String,
}

/// 是否为可导入的 http(s) URL。
///
/// 只放行 `http` / `https`（大小写不敏感）且必须有主机名：
/// `javascript:` / `data:` / `file:` / `chrome://` 这类地址一旦落库，
/// 前端打开时会成为 XSS 或本地文件读取入口。
pub fn is_valid_http_url(raw: &str) -> bool {
    let text = raw.trim();
    if text.is_empty() {
        return false;
    }
    let Ok(parsed) = Url::parse(text) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some_and(|host| !host.is_empty())
}

impl ImportPlan {
    pub fn preview(&self) -> Value {
        let conflicts: Vec<Value> = self
            .conflicts
            .iter()
            .take(80)
            .map(|c| {
                let incoming_id = self
                    .bookmarks
                    .get(c.incoming_index)
                    .and_then(|b| b.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                json!({
                    "incomingId": incoming_id,
                    "incoming": { "title": c.incoming_title, "url": c.incoming_url },
                    "existing": { "id": c.existing_id, "title": c.existing_title, "url": c.existing_url },
                    "reason": c.reason,
                    "score": (c.score * 100.0).round() / 100.0
                })
            })
            .collect();
        json!({
            "source": self.source,
            "suggestedEnvName": self.suggested_env_name,
            "total": self.total,
            "newCount": self.total.saturating_sub(self.exact + self.similar),
            "exactCount": self.exact,
            "similarCount": self.similar,
            "categoryCount": self.new_categories.len(),
            "skippedInvalid": self.skipped_invalid,
            "conflicts": conflicts,
            "conflictsTruncated": self.conflicts.len() > conflicts.len()
        })
    }
}

/// Netscape HTML → 导入计划。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_html(db: &Db, html: &str) -> Result<ImportPlan, String> {
    plan_from_html_with(db, html, None)
}

/// 同 `plan_from_html`，可指定目标文件夹（覆盖源文件目录层级）。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_html_with(
    db: &Db,
    html: &str,
    target_category_id: Option<&str>,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) =
        parse_html_inputs(html, categories::list(db)?, non_empty(target_category_id))?;
    build_plan(db, "html", items, new_categories, skipped_invalid)
}

/// 面向全新空环境的 HTML 解析：不读取任何旧库数据，文件夹层级从零建树。
pub fn plan_from_html_for_new_env(
    html: &str,
    suggested_env_name: &str,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) = parse_html_inputs(html, Vec::new(), None)?;
    Ok(build_plan_for_new_env(
        "html",
        items,
        new_categories,
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

/// 共用解析核心：`existing_categories` 为空即「全新环境」，
/// `target` 为 `None` 时按源文件目录层级建树。
fn parse_html_inputs(
    html: &str,
    existing_categories: Vec<Value>,
    target: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>, usize), String> {
    let parsed = netscape::parse(html);
    if parsed.bookmarks.is_empty() {
        // 解析层已把非法协议计入 skipped：这里要区分「根本不是书签文件」与
        // 「全是 javascript:/chrome:// 之类被过滤」，否则后者会得到误导性提示
        if parsed.skipped > 0 {
            return Err(format!(
                "文件中没有有效的 http/https 书签链接（{} 条因协议非法或格式无效被跳过）",
                parsed.skipped
            ));
        }
        return Err("没有解析到任何书签，请确认文件是 Netscape Bookmark HTML".to_string());
    }
    let mut builder = CategoryBuilder::new(existing_categories);
    let now = kv::now_millis();
    let mut items = Vec::with_capacity(parsed.bookmarks.len());
    // netscape::parse 已在解析层丢弃非法协议，这里继承它的跳过计数
    let mut skipped_invalid = parsed.skipped;

    for (index, item) in parsed.bookmarks.iter().enumerate() {
        // 非法协议（javascript:/chrome://…）必须跳过计数，绝不能让整批事务回滚
        if !is_valid_http_url(&item.url) {
            skipped_invalid += 1;
            continue;
        }
        let category_id = match target {
            Some(id) => Some(id.to_string()),
            None => builder.ensure_path(&item.folder),
        };
        let created = item
            .add_date
            .filter(|seconds| *seconds > 0)
            .map(|seconds| seconds.saturating_mul(1000))
            .unwrap_or(now);
        items.push(json!({
            "id": format!("imp-bm-{index}"),
            "url": item.url,
            "title": item.title,
            "description": item.description,
            "notes": "",
            "categoryId": category_id,
            "manualCategoryId": category_id,
            // 只有源文件夹明确给出非空分类才算手动分类；根目录书签保持未分类可自动归类
            "manualSet": category_id.is_some(),
            "tags": item.tags,
            "pinned": false,
            "archived": false,
            "recycled": false,
            "status": "unknown",
            "openCount": 0,
            "createdAt": created,
            "addedAt": created,
            "updatedAt": created
        }));
    }

    // 全文件都是非法协议时必须明确报错：返回空计划会让用户以为「导入成功但 0 条」
    if items.is_empty() {
        return Err(format!(
            "文件中没有有效的 http/https 书签链接（{skipped_invalid} 条因协议非法或格式无效被跳过）"
        ));
    }

    Ok((items, builder.new, skipped_invalid))
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.and_then(|v| {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

/// 还原导出时为防 Excel 公式注入而加的 `'` 前缀。
///
/// `export_csv` 会给以 `= + - @ \t \r` 开头的单元格加一个前导单引号；
/// 若导入侧不剥离，`- todo` 导入后会变成 `'- todo`，导出→重导往返就被破坏。
/// 只有「`'` + 危险首字符」才剥离，普通 `'hello` 必须原样保留。
pub fn unescape_csv_formula_guard(raw: &str) -> &str {
    let mut chars = raw.chars();
    if chars.next() != Some('\'') {
        return raw;
    }
    match chars.next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => &raw[1..],
        _ => raw,
    }
}

/// CSV（含 Pocket CSV）→ 导入计划。
/// 自动识别表头（title/url/tags/folder/notes/createdAt 等列名）；
/// 无表头时按「首个合法 http(s) 字段」定位 URL。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_csv(db: &Db, text: &str) -> Result<ImportPlan, String> {
    plan_from_csv_with(db, text, None)
}

/// 同 `plan_from_csv`，可指定目标文件夹。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_csv_with(
    db: &Db,
    text: &str,
    target_category_id: Option<&str>,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) =
        parse_csv_inputs(text, categories::list(db)?, non_empty(target_category_id))?;
    build_plan(db, "csv", items, new_categories, skipped_invalid)
}

/// 面向全新空环境的 CSV 解析：不读取旧库分类，folder 列从零建树。
pub fn plan_from_csv_for_new_env(
    text: &str,
    suggested_env_name: &str,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) = parse_csv_inputs(text, Vec::new(), None)?;
    Ok(build_plan_for_new_env(
        "csv",
        items,
        new_categories,
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

fn parse_csv_inputs(
    text: &str,
    existing_categories: Vec<Value>,
    target: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>, usize), String> {
    let rows = parse_csv_rows(text);
    if rows.is_empty() {
        return Err("CSV 中没有可解析的行".to_string());
    }
    let lower = |value: &str| value.trim().trim_start_matches('\u{feff}').to_ascii_lowercase();
    let header: Vec<String> = rows[0].iter().map(|cell| lower(cell)).collect();
    let find = |names: &[&str]| header.iter().position(|cell| names.contains(&cell.as_str()));
    let url_index = find(&["url", "uri", "link", "href"]);
    let title_index = find(&["title", "name"]);
    let tags_index = find(&["tags", "tag"]);
    let folder_index = find(&["folder", "collection", "category", "path"]);
    let notes_index = find(&["notes", "note", "description", "desc"]);
    let created_index = find(&["createdat", "time_added", "addedat", "created", "added"]);
    let has_header = url_index.is_some() || title_index.is_some() || tags_index.is_some();

    let mut builder = CategoryBuilder::new(existing_categories);
    let now = kv::now_millis();
    let mut items = Vec::new();
    let mut skipped_invalid = 0usize;
    for (index, row) in rows.iter().enumerate().skip(usize::from(has_header)) {
        // 每个单元格都要剥离导出的公式守卫前缀，否则「导出 → 重导」往返会多出 `'`
        let cell = |idx: Option<usize>| -> String {
            idx.and_then(|i| row.get(i))
                .map(|value| {
                    let raw = value.trim().trim_start_matches('\u{feff}').trim();
                    unescape_csv_formula_guard(raw).trim().to_string()
                })
                .unwrap_or_default()
        };
        let url = match url_index {
            Some(index) => cell(Some(index)),
            None => row
                .iter()
                .map(|value| {
                    let raw = value.trim().trim_start_matches('\u{feff}');
                    // 公式守卫剥离后可能留下首尾空白，必须再 trim 一次才参与 URL 校验
                    unescape_csv_formula_guard(raw).trim().to_string()
                })
                .find(|value| is_valid_http_url(value))
                .unwrap_or_default(),
        };
        // 非法协议 / 格式无效：跳过并计数，不中断整批解析
        if !is_valid_http_url(&url) {
            skipped_invalid += 1;
            continue;
        }
        let mut title = cell(title_index);
        if title.is_empty() {
            title = row
                .iter()
                .map(|value| {
                    let raw = value.trim();
                    unescape_csv_formula_guard(raw).trim()
                })
                .find(|value| !value.is_empty() && !is_valid_http_url(value))
                .unwrap_or("")
                .to_string();
        }
        if title.is_empty() {
            title = url.clone();
        }
        let category_id = match target {
            Some(id) => Some(id.to_string()),
            None => builder.ensure_path(&cell(folder_index)),
        };
        let tags: Vec<String> = cell(tags_index)
            .split(['|', ',', ';'])
            // 逐个 tag 再剥离一次：导出时守卫加在整串首个字符，拆分后仍可能落在单个 tag 上
            .map(|tag| unescape_csv_formula_guard(tag.trim()).trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect();
        let notes = cell(notes_index);
        let created = parse_csv_time(&cell(created_index)).unwrap_or(now);
        items.push(json!({
            "id": format!("imp-bm-{index}"),
            "url": url,
            "title": title,
            "description": "",
            "notes": notes,
            "categoryId": category_id,
            "manualCategoryId": if category_id.is_some() { category_id.clone() } else { None::<String> },
            "manualSet": category_id.is_some(),
            "tags": tags,
            "pinned": false,
            "archived": false,
            "recycled": false,
            "status": "unknown",
            "openCount": 0,
            "createdAt": created,
            "addedAt": created,
            "updatedAt": created
        }));
    }
    if items.is_empty() {
        if skipped_invalid > 0 {
            return Err(format!(
                "CSV 中没有可导入的有效书签（{skipped_invalid} 条因协议非法或格式无效被跳过）"
            ));
        }
        return Err("CSV 中没有解析到有效书签（需要至少一个 http/https URL）".to_string());
    }
    Ok((items, builder.new, skipped_invalid))
}

/// 解析 CSV 时间列：支持秒 / 毫秒时间戳与 `YYYY-MM-DD[THH:MM[:SS]]` 形式。
fn parse_csv_time(raw: &str) -> Option<i64> {
    let text = raw.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<i64>() {
        if number <= 0 {
            return None;
        }
        // 10 位以内视为秒，13 位视为毫秒
        return Some(if number < 100_000_000_000 { number * 1000 } else { number });
    }
    let head = text.get(0..10)?;
    let normalized = head.replace(['.', '/'], "-");
    let mut parts = normalized.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    // 日期段 → 纪元天数（与 util::civil_from_days 互逆）
    let days = days_from_civil(year, month, day);
    Some(days * 86_400_000)
}

/// Howard Hinnant 的 civil date → days since epoch。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month_index = (month + 9) % 12;
    let doy = (153 * month_index + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    // 首行 UTF-8 BOM 必须剥离，否则无表头文件的第一条 URL 无法被识别
    let text = text.trim_start_matches('\u{feff}');
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    let mut push_row = |fields: &mut Vec<String>, field: &mut String| {
        fields.push(std::mem::take(field));
        if !(fields.len() == 1 && fields[0].trim().is_empty()) {
            rows.push(std::mem::take(fields));
        } else {
            fields.clear();
        }
    };
    while let Some(ch) = chars.next() {
        match ch {
            // RFC 4180：引号内换行属于字段内容，`""` 是转义引号
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            '"' => in_quotes = true,
            ',' if !in_quotes => fields.push(std::mem::take(&mut field)),
            '\r' if !in_quotes => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                push_row(&mut fields, &mut field);
            }
            '\n' if !in_quotes => push_row(&mut fields, &mut field),
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !fields.is_empty() {
        push_row(&mut fields, &mut field);
    }
    rows
}

/// 加密归档解密后的明文 → 导入计划。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_archive(db: &Db, plain: &Value) -> Result<ImportPlan, String> {
    plan_from_archive_with(db, plain, None)
}

/// 同 `plan_from_archive`，可指定目标文件夹。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_archive_with(
    db: &Db,
    plain: &Value,
    target_category_id: Option<&str>,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) = parse_archive_inputs(
        plain,
        categories::list(db)?,
        non_empty(target_category_id),
    )?;
    build_plan(db, "archive", items, new_categories, skipped_invalid)
}

/// 面向全新空环境的归档解析：不读取旧库分类，归档目录树从零建树。
pub fn plan_from_archive_for_new_env(
    plain: &Value,
    suggested_env_name: &str,
) -> Result<ImportPlan, String> {
    let (items, new_categories, skipped_invalid) =
        parse_archive_inputs(plain, Vec::new(), None)?;
    Ok(build_plan_for_new_env(
        "archive",
        items,
        new_categories,
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

fn parse_archive_inputs(
    plain: &Value,
    existing_categories: Vec<Value>,
    target: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>, usize), String> {
    let source_categories = plain
        .get("categories")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let source_bookmarks = plain
        .get("bookmarks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if source_bookmarks.is_empty() {
        return Err("归档中没有书签".to_string());
    }

    let mut builder = CategoryBuilder::new(existing_categories);
    let mut id_map: HashMap<String, Option<String>> = HashMap::new();
    let by_id: HashMap<String, Value> = source_categories
        .iter()
        .filter_map(|c| {
            c.get("id")
                .and_then(|v| v.as_str())
                .map(|id| (id.to_string(), c.clone()))
        })
        .collect();
    for category in &source_categories {
        let Some(id) = category.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let path = archive_path(id, &by_id);
        // 指定目标文件夹时不再创建归档里的目录树
        id_map.insert(
            id.to_string(),
            match target {
                Some(target_id) => Some(target_id.to_string()),
                None => builder.ensure_path(&path),
            },
        );
    }

    let now = kv::now_millis();
    let mut items = Vec::new();
    let mut skipped_invalid = 0usize;
    for (index, item) in source_bookmarks.iter().enumerate() {
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        // 加密归档可能是旧版本导出的，同样要挡住 javascript: / chrome:// 等协议
        if !is_valid_http_url(url) {
            skipped_invalid += 1;
            continue;
        }
        let mut value = item.clone();
        let mapped_category = match target {
            Some(target_id) => Some(target_id.to_string()),
            None => value
                .get("categoryId")
                .and_then(|v| v.as_str())
                .and_then(|id| id_map.get(id).cloned().flatten()),
        };
        let object = value.as_object_mut().ok_or_else(|| "归档书签格式无效".to_string())?;
        object.insert("id".into(), json!(format!("imp-bm-{index}")));
        object.insert("title".into(), json!(item.get("title").and_then(|v| v.as_str()).unwrap_or(url)));
        object.insert("url".into(), json!(url));
        object.insert("categoryId".into(), json!(mapped_category));
        object.insert(
            "manualCategoryId".into(),
            json!(if mapped_category.is_some() { mapped_category.clone() } else { None::<String> }),
        );
        object.insert("manualSet".into(), json!(mapped_category.is_some()));
        object.insert("notes".into(), object.get("notes").cloned().unwrap_or_else(|| json!("")));
        object.insert("tags".into(), object.get("tags").cloned().unwrap_or_else(|| json!([])));
        object.insert("pinned".into(), object.get("pinned").cloned().unwrap_or(json!(false)));
        object.insert("addedAt".into(), object.get("addedAt").cloned().unwrap_or_else(|| json!(now)));
        object.insert("createdAt".into(), object.get("createdAt").cloned().unwrap_or_else(|| json!(now)));
        items.push(value);
    }
    if items.is_empty() {
        if skipped_invalid > 0 {
            return Err(format!(
                "归档中没有可导入的有效书签（{skipped_invalid} 条因协议非法或格式无效被跳过）"
            ));
        }
        return Err("归档中没有有效书签".to_string());
    }

    Ok((items, builder.new, skipped_invalid))
}

/// 目标文件夹覆盖语义。
///
/// 三态必须显式区分：`None` 的旧签名无法表达「用户显式选择未分类」，
/// 会把预览阶段写入的 `imp-cat-*` 占位分类带进落库，触发外键约束回滚。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetCategoryOverride<'a> {
    /// 未传字段：沿用预览 / 原分类（占位分类未入库时回落未分类）
    KeepOriginal,
    /// 显式传 `null` 或 `""`：清空回未分类（即使预览时写入过 categoryId）
    #[allow(dead_code)] // 新环境导入不再需要清空旧分类，此分支保留给回归单测与历史调用方
    ClearToRoot,
    /// 显式指定已存在的分类 ID
    Set(&'a str),
}

/// 纯文本多行 URL → 导入计划。
///
/// 每行支持三种写法：
/// - `https://example.com`
/// - `标题 | https://example.com`
/// - `标题\thttps://example.com`
///
/// 空行与 `#` 开头注释行忽略；协议非法的行计入 `skipped_invalid`。
#[allow(dead_code)] // 旧库冲突入口仅供回归单测；生产导入已统一走 *_for_new_env
pub fn plan_from_text_urls(
    db: &Db,
    text: &str,
    target_category_id: Option<&str>,
) -> Result<ImportPlan, String> {
    let (items, skipped_invalid) = parse_text_inputs(text, non_empty(target_category_id))?;
    build_plan(db, "text", items, Vec::new(), skipped_invalid)
}

/// 面向全新空环境的纯文本解析：链接一律落在未分类（新库里没有旧分类可选）。
pub fn plan_from_text_urls_for_new_env(
    text: &str,
    suggested_env_name: &str,
) -> Result<ImportPlan, String> {
    let (items, skipped_invalid) = parse_text_inputs(text, None)?;
    Ok(build_plan_for_new_env(
        "text",
        items,
        Vec::new(),
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

fn parse_text_inputs(
    text: &str,
    target: Option<&str>,
) -> Result<(Vec<Value>, usize), String> {
    let mut items = Vec::new();
    let mut skipped_invalid = 0usize;
    let now = kv::now_millis();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 整行本身就是合法 URL 时直接采用，绝不能按 `|` 拆开：
        // `https://fonts.googleapis.com/css?family=Roboto|Open+Sans` 这类
        // 带竖线查询参数的地址一旦被 split_once 截断，落库的就是坏链。
        // 标题侧同理，用 rsplit_once 从右侧拆出 URL，保留标题里的 `|`。
        let (title_part, url_part) = if is_valid_http_url(line) {
            (String::new(), line.to_string())
        } else if let Some((left, right)) = line.rsplit_once('|') {
            (left.trim().to_string(), right.trim().to_string())
        } else if let Some((left, right)) = line.rsplit_once('\t') {
            (left.trim().to_string(), right.trim().to_string())
        } else {
            (String::new(), line.to_string())
        };
        if !is_valid_http_url(&url_part) {
            skipped_invalid += 1;
            continue;
        }
        let title = if title_part.is_empty() {
            url_part.clone()
        } else {
            title_part
        };
        let category_id = target.map(|id| id.to_string());
        items.push(json!({
            "id": format!("imp-bm-{index}"),
            "url": url_part,
            "title": title,
            "description": "",
            "notes": "",
            "categoryId": category_id,
            "manualCategoryId": category_id,
            "manualSet": category_id.is_some(),
            "tags": [],
            "pinned": false,
            "archived": false,
            "recycled": false,
            "status": "unknown",
            "openCount": 0,
            "createdAt": now,
            "addedAt": now,
            "updatedAt": now
        }));
    }
    if items.is_empty() {
        if skipped_invalid > 0 {
            return Err(format!(
                "文本中没有可导入的有效链接（{skipped_invalid} 行因协议非法或格式无效被跳过）"
            ));
        }
        return Err("文本中没有解析到任何 http/https 链接".to_string());
    }
    Ok((items, skipped_invalid))
}

#[allow(dead_code)] // 旧库冲突检测核心：保留给回归单测，生产导入不再读旧环境
fn build_plan(
    db: &Db,
    source: &str,
    items: Vec<Value>,
    new_categories: Vec<Value>,
    skipped_invalid: usize,
) -> Result<ImportPlan, String> {
    let existing = bookmarks::list_all(db)?;
    let mut by_key: HashMap<String, Value> = HashMap::new();
    let mut by_host: HashMap<String, Vec<Value>> = HashMap::new();
    for item in existing.as_array().cloned().unwrap_or_default() {
        if item.get("recycled").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(url) = item.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        by_key.entry(canonical_url(url)).or_insert_with(|| item.clone());
        if let Some(host) = host_of(url) {
            by_host.entry(host).or_default().push(item.clone());
        }
    }

    let mut conflicts = Vec::new();
    let mut exact = 0usize;
    let mut similar = 0usize;
    for (index, item) in items.iter().enumerate() {
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        if url.is_empty() {
            continue;
        }
        let key = canonical_url(url);
        if let Some(found) = by_key.get(&key) {
            conflicts.push(Conflict {
                incoming_index: index,
                incoming_title: title.to_string(),
                incoming_url: url.to_string(),
                existing_id: found.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                existing_title: found.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                existing_url: found.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                reason: "exact",
                score: 1.0,
            });
            exact += 1;
            continue;
        }
        if let Some((found, score)) = best_similar(&by_host, url, title) {
            conflicts.push(Conflict {
                incoming_index: index,
                incoming_title: title.to_string(),
                incoming_url: url.to_string(),
                existing_id: found.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                existing_title: found.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                existing_url: found.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                reason: "similar",
                score,
            });
            similar += 1;
            continue;
        }
        // 文件内去重：把本批已扫描的条目也登记进 `by_key`，
        // 否则同一文件里重复的 URL 全部会被当作「新书签」重复入库。
        // `existing_id` 用 `in-file:` 前缀标记，apply 阶段据此避免查不存在的库 ID。
        by_key.insert(
            key,
            json!({
                "id": format!("in-file:{index}"),
                "url": url,
                "title": title
            }),
        );
    }

    Ok(ImportPlan {
        source: source.to_string(),
        total: items.len(),
        bookmarks: items,
        new_categories,
        conflicts,
        exact,
        similar,
        skipped_invalid,
        // 旧入口不新建环境，建议名为空；新环境入口会显式填入
        suggested_env_name: String::new(),
    })
}

/// 面向**全新空环境**的导入计划：不读取任何旧库数据，只检测本批内部的精确重复。
///
/// 导入已改为「每次新建独立环境」：若继续拿当前环境算冲突，
/// 上一个环境的书签会被整批误报成重复，预览数字与用户预期完全不符。
pub fn build_plan_for_new_env(
    source: &str,
    items: Vec<Value>,
    new_categories: Vec<Value>,
    skipped_invalid: usize,
    suggested_env_name: String,
) -> ImportPlan {
    let mut first_seen: HashMap<String, usize> = HashMap::new();
    let mut conflicts = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        if url.is_empty() {
            continue;
        }
        let key = canonical_url(url);
        match first_seen.get(&key).copied() {
            Some(first) => {
                let previous = items.get(first);
                conflicts.push(Conflict {
                    incoming_index: index,
                    incoming_title: item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    incoming_url: url.to_string(),
                    // `in-file:` 前缀标记同批次重复：apply 阶段据此避免查询不存在的库 ID
                    existing_id: format!("in-file:{first}"),
                    existing_title: previous
                        .and_then(|b| b.get("title"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    existing_url: previous
                        .and_then(|b| b.get("url"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    reason: "exact",
                    score: 1.0,
                });
            }
            None => {
                first_seen.insert(key, index);
            }
        }
    }
    let exact = conflicts.len();
    ImportPlan {
        source: source.to_string(),
        total: items.len(),
        bookmarks: items,
        new_categories,
        conflicts,
        exact,
        similar: 0,
        skipped_invalid,
        suggested_env_name,
    }
}

/// browser_sync 复用入口：浏览器收藏 / 标签页已是结构化条目，直接生成新环境计划。
/// browser_sync 复用入口：浏览器收藏 / 标签页已是结构化条目，直接生成新环境计划。
pub fn plan_from_browser_items(
    source: &str,
    items: Vec<Value>,
    new_categories: Vec<Value>,
    skipped_invalid: usize,
    suggested_env_name: String,
) -> ImportPlan {
    build_plan_for_new_env(
        source,
        items,
        new_categories,
        skipped_invalid,
        suggested_env_name,
    )
}

/// 应用导入计划。
///
/// `policy`：`skip`（默认）/ `merge` / `keep`。
/// `overrides`：`incoming id -> skip|merge|keep`，用于单条冲突覆盖。
/// `target_category_id`：指定目标文件夹时，覆盖所有新导入书签的分类归属。
pub fn apply(
    db: &Db,
    plan: &ImportPlan,
    policy: &str,
    overrides: &HashMap<String, String>,
    target_category_id: Option<&str>,
) -> Result<Value, String> {
    // 旧入口无法区分「未传」与「显式清空」：非空即 Set，空 / 缺省即 KeepOriginal
    let target = match non_empty(target_category_id) {
        Some(id) => TargetCategoryOverride::Set(id),
        None => TargetCategoryOverride::KeepOriginal,
    };
    apply_with_target(db, plan, policy, overrides, target)
}

/// 带三态目标文件夹覆盖语义的 `apply`。
///
/// `ClearToRoot` 会主动清掉预览阶段写入的 `categoryId`，
/// 这正是修复「显式选未分类」无法生效的关键。
pub fn apply_with_target(
    db: &Db,
    plan: &ImportPlan,
    policy: &str,
    overrides: &HashMap<String, String>,
    target: TargetCategoryOverride<'_>,
) -> Result<Value, String> {
    // 分类与书签必须在同一事务内落库：任一条失败整体回滚，绝不留下半套数据
    db.with_tx(|tx| {
        let existing_ids: HashSet<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM categories")
                .map_err(|e| format!("读取分类失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("读取分类失败: {e}"))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        // 显式指定了目标文件夹但它已被删除时，提前给出可读错误；
        // 否则 bookmarks.category_id 的外键约束会以晦涩的 SQLITE_CONSTRAINT
        // 让整个事务回滚（merge + target 组合尤其难排查）。
        if let TargetCategoryOverride::Set(id) = target {
            if !existing_ids.contains(id) {
                return Err("目标文件夹不存在或已被删除，请重新选择".to_string());
            }
        }
        let mut created_categories = 0usize;
        // 目标文件夹已明确（指定或清空）时不再创建源文件的目录树，避免导入一堆空文件夹
        let keep_original = matches!(target, TargetCategoryOverride::KeepOriginal);
        if keep_original {
            for category in &plan.new_categories {
                if let Some(id) = category.get("id").and_then(|v| v.as_str()) {
                    if !existing_ids.contains(id) {
                        categories::upsert_tx(tx, category)?;
                        created_categories += 1;
                    }
                }
            }
        }
        // 本次事务后真正存在于库中的分类集合：仅 KeepOriginal 会把新建分类写库，
        // 此时新建的 `imp-cat-*` 也要计入，否则 KeepOriginal 会把刚建好的分类误判为占位 ID；
        // 指定 / 清空目标文件夹时这些分类不会入库，不能提前塞进 valid_ids。
        let mut valid_ids = existing_ids.clone();
        if keep_original {
            for category in &plan.new_categories {
                if let Some(id) = category.get("id").and_then(|v| v.as_str()) {
                    valid_ids.insert(id.to_string());
                }
            }
        }

        let conflict_by_index: HashMap<usize, &Conflict> = plan
            .conflicts
            .iter()
            .map(|conflict| (conflict.incoming_index, conflict))
            .collect();

        let mut imported = 0usize;
        let mut merged = 0usize;
        let mut skipped = 0usize;

        for (index, item) in plan.bookmarks.iter().enumerate() {
            let conflict = conflict_by_index.get(&index).copied();
            let incoming_id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let action = overrides
                .get(incoming_id)
                .map(|s| s.as_str())
                .unwrap_or_else(|| {
                    if conflict.is_some() {
                        policy
                    } else {
                        "keep"
                    }
                });
            // `in-file:*` 是本批次内的重复项，数据库里并不存在对应行：
            // merge 无法合并到一个尚不存在的 ID，只能退化为跳过。
            let in_file = conflict
                .map(|c| c.existing_id.starts_with("in-file:"))
                .unwrap_or(false);
            match (conflict, action) {
                (Some(_conflict), "skip") => skipped += 1,
                (Some(conflict), "merge") if in_file => {
                    // 同批次内已有同一 URL：合并到本批刚插入的那条不划算（ID 未回填），
                    // 直接跳过即可保证「文件内不重复入库」的核心契约。
                    let _ = conflict;
                    skipped += 1;
                }
                (Some(conflict), "merge") => {
                    merge_into_tx(tx, &conflict.existing_id, item, target, &valid_ids)?;
                    merged += 1;
                }
                _ => {
                    insert_new_tx(tx, item, target, &valid_ids)?;
                    imported += 1;
                }
            }
        }

        Ok(json!({
            "imported": imported,
            "merged": merged,
            "skipped": skipped,
            "categoriesCreated": created_categories,
            "skippedInvalid": plan.skipped_invalid
        }))
    })
    .map_err(|err| format!("导入失败（事务已回滚，未写入任何数据）: {err}"))
}

fn insert_new_tx(
    tx: &Transaction<'_>,
    item: &Value,
    target: TargetCategoryOverride<'_>,
    valid_ids: &HashSet<String>,
) -> Result<(), String> {
    let mut value = item.clone();
    let mut id = value.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let exists = if id.is_empty() {
        true
    } else {
        bookmarks::get_by_id(tx, &id)?.is_some()
    };
    if exists {
        id = crate::service::data::gen_id("bm");
    }
    value["id"] = json!(id);
    match target {
        // 用户指定了目标文件夹：新导入书签统一归入该分类（语义明确，不再猜源目录）
        TargetCategoryOverride::Set(target_id) => {
            value["categoryId"] = json!(target_id);
            value["manualCategoryId"] = json!(target_id);
            value["manualSet"] = json!(true);
        }
        TargetCategoryOverride::ClearToRoot => {
            value["categoryId"] = json!(null);
            value["manualCategoryId"] = json!(null);
            value["manualSet"] = json!(false);
        }
        TargetCategoryOverride::KeepOriginal => {
            // 预览阶段写入的 `imp-cat-*` 若最终没入库（例如目标文件夹清空后不再建树），
            // 直接写进 category_id 会触发外键约束；这类占位 ID 必须回落为未分类。
            let placeholder = value
                .get("categoryId")
                .and_then(|v| v.as_str())
                .filter(|id| !valid_ids.contains(*id));
            if placeholder.is_some() {
                value["categoryId"] = json!(null);
                value["manualCategoryId"] = json!(null);
                value["manualSet"] = json!(false);
            }
        }
    }
    let now = kv::now_millis();
    if value.get("addedAt").and_then(|v| v.as_i64()).unwrap_or(0) <= 0 {
        value["addedAt"] = json!(now);
    }
    bookmarks::upsert_tx(tx, &value)?;
    Ok(())
}

fn merge_into_tx(
    tx: &Transaction<'_>,
    target_id: &str,
    incoming: &Value,
    target: TargetCategoryOverride<'_>,
    valid_ids: &HashSet<String>,
) -> Result<(), String> {
    let existing = bookmarks::get_by_id(tx, target_id)?;
    let Some(existing) = existing else {
        // 目标行已不存在（并发删除）：退化为插入，但保留同样的覆盖语义，
        // 否则「显式指定目标文件夹」会在这条回退路径上静默丢失。
        return insert_new_tx(tx, incoming, target, valid_ids);
    };

    let mut patch = Map::new();
    let existing_tags: Vec<String> = existing
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|items| items.iter().filter_map(|t| t.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let mut tags = existing_tags.clone();
    if let Some(items) = incoming.get("tags").and_then(|v| v.as_array()) {
        for tag in items.iter().filter_map(|t| t.as_str()) {
            if !tags.iter().any(|t| t == tag) {
                tags.push(tag.to_string());
            }
        }
    }
    if tags != existing_tags {
        patch.insert("tags".into(), json!(tags));
    }

    let existing_notes = existing.get("notes").and_then(|v| v.as_str()).unwrap_or("");
    if let Some(notes) = incoming.get("notes").and_then(|v| v.as_str()) {
        if !notes.trim().is_empty() && !existing_notes.contains(notes.trim()) {
            let merged_notes = if existing_notes.trim().is_empty() {
                notes.trim().to_string()
            } else {
                format!("{existing_notes}\n{notes}")
            };
            patch.insert("notes".into(), json!(merged_notes));
        }
    }

    if existing.get("description").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
        if let Some(desc) = incoming.get("description").and_then(|v| v.as_str()) {
            if !desc.trim().is_empty() {
                patch.insert("description".into(), json!(desc.trim()));
            }
        }
    }

    if incoming.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false)
        && !existing.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false)
    {
        patch.insert("pinned".into(), json!(true));
    }

    // 分类归属按三态覆盖语义处理：
    // - Set(id)：目标文件夹是用户的明确意图，必须写进去（即便被合并书签原有分类为空）
    // - ClearToRoot：仅对新导入书签生效（见 insert_new_tx）；冲突合并的已有书签
    //   必须保留用户原有分类，绝不能因为「目标选未分类」被移回未分类
    // - KeepOriginal：仅当原书签未分类、且传入分类确实是库中分类时才补上；
    //   预览期写入的 `imp-cat-*` 占位 ID 绝不能落库，否则触发外键约束
    let existing_category = existing.get("categoryId").and_then(|v| v.as_str());
    let incoming_category = incoming
        .get("categoryId")
        .and_then(|v| v.as_str())
        .filter(|id| valid_ids.contains(*id));
    match target {
        TargetCategoryOverride::Set(target_id) => {
            patch.insert("categoryId".into(), json!(target_id));
            patch.insert("manualCategoryId".into(), json!(target_id));
            patch.insert("manualSet".into(), json!(true));
        }
        // 已有书签保持原有分类：ClearToRoot 只用于清除新建书签的预览分类
        TargetCategoryOverride::ClearToRoot => {}
        TargetCategoryOverride::KeepOriginal => {
            if existing_category.is_none() {
                if let Some(category) = incoming_category {
                    patch.insert("categoryId".into(), json!(category));
                    patch.insert("manualCategoryId".into(), json!(category));
                    patch.insert("manualSet".into(), json!(true));
                }
            }
        }
    }

    let existing_title = existing.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let existing_url = existing.get("url").and_then(|v| v.as_str()).unwrap_or("");
    if existing_title.is_empty() || existing_title == existing_url {
        if let Some(title) = incoming.get("title").and_then(|v| v.as_str()) {
            if !title.trim().is_empty() {
                patch.insert("title".into(), json!(title.trim()));
            }
        }
    }

    if patch.is_empty() {
        return Ok(());
    }
    bookmarks::update_tx(tx, target_id, &Value::Object(patch))?;
    Ok(())
}

pub(crate) struct CategoryBuilder {
    pub(crate) new: Vec<Value>,
    by_path: HashMap<String, String>,
    seq: usize,
}

impl CategoryBuilder {
    pub(crate) fn new(existing: Vec<Value>) -> Self {
        let by_id: HashMap<String, Value> = existing
            .iter()
            .filter_map(|c| {
                c.get("id")
                    .and_then(|v| v.as_str())
                    .map(|id| (id.to_string(), c.clone()))
            })
            .collect();
        let mut by_path = HashMap::new();
        for category in &existing {
            if let Some(id) = category.get("id").and_then(|v| v.as_str()) {
                let path = existing_path(id, &by_id);
                if !path.is_empty() {
                    by_path.insert(path, id.to_string());
                }
            }
        }
        Self {
            new: Vec::new(),
            by_path,
            seq: 0,
        }
    }

    pub(crate) fn ensure_path(&mut self, path: &str) -> Option<String> {
        let raw = path.trim().trim_matches('/').trim();
        if raw.is_empty() {
            return None;
        }
        // 同时支持 "A / B" 与 "A/B" 两种层级写法，统一用 " / " 作为内部键
        let parts: Vec<String> = raw
            .split('/')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let clean = parts.join(" / ");
        if let Some(id) = self.by_path.get(&clean) {
            return Some(id.clone());
        }
        let mut parent: Option<String> = None;
        let mut accumulated = String::new();
        for part in parts {
            accumulated = if accumulated.is_empty() {
                part.clone()
            } else {
                format!("{accumulated} / {part}")
            };
            if let Some(id) = self.by_path.get(&accumulated) {
                parent = Some(id.clone());
                continue;
            }
            let id = format!("imp-cat-{}-{}", kv::now_millis(), self.seq);
            self.seq += 1;
            self.new.push(json!({
                "id": id,
                "name": part,
                "parentId": parent,
                "icon": "folder",
                "color": "#64748b",
                "order": self.new.len() as i64,
                "tags": [],
                "origin": "imported",
                "manual": true
            }));
            self.by_path.insert(accumulated.clone(), id.clone());
            parent = Some(id);
        }
        parent
    }
}

fn existing_path(id: &str, by_id: &HashMap<String, Value>) -> String {
    let mut parts = Vec::new();
    let mut current = Some(id.to_string());
    let mut visited = HashSet::new();
    while let Some(cid) = current {
        if !visited.insert(cid.clone()) {
            break;
        }
        let Some(category) = by_id.get(&cid) else {
            break;
        };
        if let Some(name) = category.get("name").and_then(|v| v.as_str()) {
            if !name.trim().is_empty() {
                parts.push(name.trim().to_string());
            }
        }
        current = category
            .get("parentId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }
    parts.reverse();
    parts.join(" / ")
}

fn archive_path(id: &str, by_id: &HashMap<String, Value>) -> String {
    existing_path(id, by_id)
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn host_of(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_lowercase();
    Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
}

/// URL 规范化：忽略 scheme / fragment / www / 末尾斜杠 / 跟踪参数 / query 顺序。
pub fn canonical_url(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw.trim()) else {
        return raw.trim().to_lowercase();
    };
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let mut path = parsed.path().trim_end_matches('/').to_string();
    if path.is_empty() {
        path = "/".to_string();
    }
    let mut pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| !is_tracking(key))
        .map(|(key, value)| (key.to_lowercase(), value.to_string()))
        .collect();
    pairs.sort();
    let query = pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    if query.is_empty() {
        format!("{host}{path}")
    } else {
        format!("{host}{path}?{query}")
    }
}

fn is_tracking(key: &str) -> bool {
    let key = key.to_lowercase();
    key.starts_with("utm_")
        || matches!(
            key.as_str(),
            "fbclid" | "gclid" | "dclid" | "msclkid" | "ref" | "referrer" | "spm" | "from" | "share"
        )
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn best_similar(
    by_host: &HashMap<String, Vec<Value>>,
    url: &str,
    title: &str,
) -> Option<(Value, f64)> {
    let host = host_of(url)?;
    let candidates = by_host.get(&host)?;
    let mut best: Option<(Value, f64)> = None;
    for candidate in candidates {
        let candidate_url = candidate.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let candidate_title = candidate.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let score = similarity(title, url, candidate_title, candidate_url);
        if best.as_ref().map(|(_, current)| score > *current).unwrap_or(true) {
            best = Some((candidate.clone(), score));
        }
    }
    match best {
        Some((candidate, score)) if score >= 0.82 => Some((candidate, score)),
        _ => None,
    }
}

/// 标题 + 路径的综合相似度。
#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
pub fn similarity(title_a: &str, url_a: &str, title_b: &str, url_b: &str) -> f64 {
    let title_score = title_similarity(title_a, title_b);
    let path_score = path_similarity(url_a, url_b);
    (title_score * 0.7 + path_score * 0.3).max(path_score * 0.9)
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn title_similarity(a: &str, b: &str) -> f64 {
    let left = normalize_title(a);
    let right = normalize_title(b);
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    let distance = levenshtein(&left, &right);
    let max_len = left.chars().count().max(right.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    1.0 - distance as f64 / max_len as f64
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn normalize_title(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(c))
        .collect()
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn path_similarity(a: &str, b: &str) -> f64 {
    let path_of = |raw: &str| -> Vec<String> {
        Url::parse(raw)
            .map(|url| {
                url.path()
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    };
    let left = path_of(a);
    let right = path_of(b);
    if left.is_empty() && right.is_empty() {
        return 1.0;
    }
    let set_a: HashSet<&String> = left.iter().collect();
    let set_b: HashSet<&String> = right.iter().collect();
    let union = set_a.union(&set_b).count();
    if union == 0 {
        return 1.0;
    }
    set_a.intersection(&set_b).count() as f64 / union as f64
}

#[allow(dead_code)] // 仅供旧库冲突检测（build_plan）使用
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(120).collect();
    let b: Vec<char> = b.chars().take(120).collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "bm-import-{tag}-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        (Db::open(&dir).unwrap(), dir)
    }

    #[test]
    fn canonical_url_ignores_noise() {
        assert_eq!(
            canonical_url("https://www.Example.com/path/?utm_source=x&b=2&a=1"),
            canonical_url("http://example.com/path?a=1&b=2")
        );
        assert_eq!(
            canonical_url("https://example.com/"),
            canonical_url("https://example.com")
        );
        assert_ne!(
            canonical_url("https://example.com/a"),
            canonical_url("https://example.com/b")
        );
    }

    #[test]
    fn similarity_prefers_same_path_and_title() {
        let high = similarity("示例站点", "https://example.com/path/sub", "示例站点", "https://example.com/path");
        assert!(high >= 0.82, "score={high}");
        let low = similarity("完全不同的标题", "https://example.com/x", "另一件事", "https://example.com/y");
        assert!(low < 0.5, "score={low}");
    }

    #[test]
    fn plan_detects_exact_and_similar_conflicts() {
        let (db, dir) = temp_db("plan");
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-1",
                "url": "https://www.example.com/path/?utm_source=news",
                "title": "示例站点",
                "categoryId": null,
                "tags": ["旧标签"],
                "notes": "",
                "addedAt": 1
            }),
        )
        .unwrap();

        let html = r#"<DL><p>
            <DT><A HREF="https://example.com/path">示例站点</A>
            <DT><A HREF="https://example.com/path/sub">示例站点</A>
            <DT><A HREF="https://other.example/x">其它</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        assert_eq!(plan.total, 3);
        assert_eq!(plan.exact, 1);
        assert_eq!(plan.similar, 1);
        assert_eq!(plan.conflicts.len(), 2);
        assert!(plan.conflicts.iter().any(|c| c.reason == "exact"));
        assert!(plan.conflicts.iter().any(|c| c.reason == "similar"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_handles_bom_and_quoted_newlines_with_slash_folders() {
        let (db, dir) = temp_db("csv-quoted");
        let text = "\u{feff}title,url,tags,folder\n\"多行\n标题\",https://example.com/a,\"tag1,tag2\",工作/项目\n";
        let plan = plan_from_csv(&db, text).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["title"], json!("多行\n标题"));
        assert_eq!(plan.bookmarks[0]["tags"], json!(["tag1", "tag2"]));
        let names: Vec<String> = plan
            .new_categories
            .iter()
            .filter_map(|c| c.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        assert!(names.contains(&"工作".to_string()));
        assert!(names.contains(&"项目".to_string()));
        // 项目必须挂在工作下（"/" 分隔被识别为层级）
        let parent_name = plan
            .new_categories
            .iter()
            .find(|c| c["name"] == json!("项目"))
            .and_then(|c| c.get("parentId"))
            .and_then(|v| v.as_str())
            .and_then(|id| {
                plan.new_categories
                    .iter()
                    .find(|c| c["id"] == json!(id))
                    .and_then(|c| c["name"].as_str())
            });
        assert_eq!(parent_name, Some("工作"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_without_header_recognizes_first_row_after_bom() {
        let (db, dir) = temp_db("csv-noheader");
        let plan = plan_from_csv(&db, "\u{feff}https://example.com/first,首条\n").unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["url"], json!("https://example.com/first"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn apply_skip_merge_and_keep() {
        let (db, dir) = temp_db("apply");
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-1",
                "url": "https://example.com/path",
                "title": "示例站点",
                "categoryId": null,
                "tags": ["旧标签"],
                "notes": "",
                "description": "",
                "addedAt": 1
            }),
        )
        .unwrap();

        let html = r#"<DL><p>
            <DT><A HREF="https://example.com/path">示例站点</A>
            <DT><A HREF="https://other.example/x">其它</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();

        let overrides = HashMap::new();
        let result = apply(&db, &plan, "skip", &overrides, None).unwrap();
        assert_eq!(result["skipped"], json!(1));
        assert_eq!(result["imported"], json!(1));

        let overrides = HashMap::new();
        let result = apply(&db, &plan, "merge", &overrides, None).unwrap();
        assert_eq!(result["merged"], json!(1));

        let overrides = HashMap::new();
        let result = apply(&db, &plan, "keep", &overrides, None).unwrap();
        assert_eq!(result["imported"], json!(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B1：非法协议跳过、文件内去重、纯文本解析 ----

    #[test]
    fn invalid_schemes_are_skipped_and_counted() {
        assert!(is_valid_http_url("https://example.com/"));
        assert!(is_valid_http_url("HTTP://EXAMPLE.COM/a"));
        for bad in [
            "javascript:alert(1)",
            "chrome://settings",
            "file:///C:/Windows/system32",
            "data:text/html,<script>alert(1)</script>",
            "ftp://example.com/f",
            "",
            "not-a-url",
        ] {
            assert!(!is_valid_http_url(bad), "{bad} 不应被判为合法 URL");
        }
    }

    #[test]
    fn archive_skips_javascript_and_chrome_urls() {
        let (db, dir) = temp_db("archive-invalid");
        let plain = json!({
            "categories": [],
            "bookmarks": [
                { "url": "javascript:alert(1)", "title": "注入" },
                { "url": "chrome://settings", "title": "设置页" },
                { "url": "https://ok.example/a", "title": "合法" }
            ]
        });
        let plan = plan_from_archive(&db, &plain).unwrap();
        assert_eq!(plan.skipped_invalid, 2, "两条非法协议必须计数");
        assert_eq!(plan.total, 1, "只保留合法书签");

        let result = apply(&db, &plan, "skip", &HashMap::new(), None).unwrap();
        assert_eq!(result["imported"], json!(1), "合法书签应成功入库");
        assert_eq!(result["skippedInvalid"], json!(2));
        // 整批不得回滚
        let all = bookmarks::list_all(&db).unwrap();
        assert_eq!(all.as_array().map(|a| a.len()), Some(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn html_skips_invalid_scheme_without_rollback() {
        let (db, dir) = temp_db("html-invalid");
        let html = r#"<DL><p>
            <DT><A HREF="javascript:alert(1)">坏</A>
            <DT><A HREF="HTTPS://Upper.Example/x">大写协议</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.skipped_invalid, 1);
        assert_eq!(plan.bookmarks[0]["url"], json!("HTTPS://Upper.Example/x"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn in_file_duplicate_urls_are_deduplicated_under_skip() {
        let (db, dir) = temp_db("in-file-dup");
        let html = r#"<DL><p>
            <DT><A HREF="https://dup.example/a">第一次</A>
            <DT><A HREF="https://dup.example/a">第二次</A>
            <DT><A HREF="https://dup.example/b">不同</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        assert_eq!(plan.total, 3);
        // 只有第二条与首条冲突
        assert_eq!(plan.exact, 1);
        assert!(plan.conflicts.iter().any(|c| c.existing_id.starts_with("in-file:")));

        let result = apply(&db, &plan, "skip", &HashMap::new(), None).unwrap();
        assert_eq!(result["imported"], json!(2), "同文件重复 URL 只入库 1 条");
        assert_eq!(result["skipped"], json!(1));

        let all = bookmarks::list_all(&db).unwrap();
        let urls: Vec<String> = all
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b.get("url").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        assert_eq!(urls.iter().filter(|u| u.contains("dup.example/a")).count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn in_file_conflict_merge_never_queries_bogus_id() {
        let (db, dir) = temp_db("in-file-merge");
        let html = r#"<DL><p>
            <DT><A HREF="https://dup2.example/a">第一次</A>
            <DT><A HREF="https://dup2.example/a">第二次</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        // merge 遇到 `in-file:` 冲突必须退化为跳过，不能去查不存在的库 ID
        let result = apply(&db, &plan, "merge", &HashMap::new(), None).unwrap();
        assert_eq!(result["imported"], json!(1));
        assert_eq!(result["skipped"], json!(1));
        assert_eq!(result["merged"], json!(0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_urls_parse_plain_title_pipe_and_tab() {
        let (db, dir) = temp_db("text-urls");
        let text = "\
# 这是注释
https://plain.example/a
标题 | https://pipe.example/b

制表符标题\thttps://tab.example/c
javascript:alert(1)
不是链接
";
        let plan = plan_from_text_urls(&db, text, None).unwrap();
        assert_eq!(plan.total, 3, "注释 / 空行 / 非法行都要剔除");
        assert_eq!(plan.skipped_invalid, 2);
        assert_eq!(plan.bookmarks[0]["title"], json!("https://plain.example/a"));
        assert_eq!(plan.bookmarks[1]["title"], json!("标题"));
        assert_eq!(plan.bookmarks[1]["url"], json!("https://pipe.example/b"));
        assert_eq!(plan.bookmarks[2]["title"], json!("制表符标题"));
        assert_eq!(plan.bookmarks[2]["url"], json!("https://tab.example/c"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_urls_bind_target_category() {
        let (db, dir) = temp_db("text-urls-target");
        let plan = plan_from_text_urls(&db, "https://a.example/x\nhttps://b.example/y\n", Some("cat-dev"))
            .unwrap();
        for item in &plan.bookmarks {
            assert_eq!(item["categoryId"], json!("cat-dev"));
            assert_eq!(item["manualCategoryId"], json!("cat-dev"));
            assert_eq!(item["manualSet"], json!(true));
        }
        apply(&db, &plan, "skip", &HashMap::new(), Some("cat-dev")).unwrap();
        let all = bookmarks::list_all(&db).unwrap();
        for item in all.as_array().unwrap() {
            assert_eq!(item["categoryId"], json!("cat-dev"), "落库分类必须是指定目标文件夹");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn text_urls_reject_when_all_invalid() {
        let (db, dir) = temp_db("text-urls-all-bad");
        let err = plan_from_text_urls(&db, "chrome://a\njavascript:1\n", None).unwrap_err();
        assert!(err.contains("2 行"), "错误信息应包含被跳过条数: {err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_reads_notes_and_created_at_columns() {
        let (db, dir) = temp_db("csv-extended");
        let text = "\u{feff}title,url,tags,folder,notes,createdAt\n\
                    示例,https://example.com/a,\"t1,t2\",工作/项目,\"备注内容\",1700000000\n";
        let plan = plan_from_csv(&db, text).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.bookmarks[0]["notes"], json!("备注内容"));
        assert_eq!(plan.bookmarks[0]["createdAt"], json!(1_700_000_000_000i64), "秒级时间戳应转毫秒");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_accepts_iso_date_and_millis() {
        let (db, dir) = temp_db("csv-time");
        let text = "\u{feff}title,url,createdAt\nA,https://a.example/,1700000000000\nB,https://b.example/,2017-11-14\n";
        let plan = plan_from_csv(&db, text).unwrap();
        assert_eq!(plan.bookmarks[0]["createdAt"], json!(1_700_000_000_000i64));
        assert_eq!(plan.bookmarks[1]["createdAt"], json!(1_510_617_600_000i64));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_skips_invalid_schemes_and_counts() {
        let (db, dir) = temp_db("csv-invalid");
        let text = "\u{feff}title,url\n坏,javascript:alert(1)\n好,https://good.example/\n";
        let plan = plan_from_csv(&db, text).unwrap();
        assert_eq!(plan.total, 1);
        assert_eq!(plan.skipped_invalid, 1);
        assert_eq!(plan.bookmarks[0]["url"], json!("https://good.example/"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn target_category_overrides_source_folder() {
        let (db, dir) = temp_db("target-cat");
        let html = r#"<DL><p>
            <DT><H3>源文件夹</H3>
            <DL><p><DT><A HREF="https://x.example/a">A</A></DL><p>
        </DL><p>"#;
        let plan = plan_from_html_with(&db, html, Some("cat-dev")).unwrap();
        assert_eq!(plan.bookmarks[0]["categoryId"], json!("cat-dev"));
        // 指定目标文件夹时不应再创建源目录
        assert!(plan.new_categories.is_empty(), "不应创建多余空文件夹");
        apply(&db, &plan, "skip", &HashMap::new(), Some("cat-dev")).unwrap();
        let all = bookmarks::list_all(&db).unwrap();
        assert_eq!(all.as_array().unwrap()[0]["categoryId"], json!("cat-dev"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_exposes_skipped_invalid() {
        let (db, dir) = temp_db("preview-skip");
        let plan = plan_from_archive(
            &db,
            &json!({
                "categories": [],
                "bookmarks": [
                    { "url": "chrome://settings" },
                    { "url": "https://ok.example/" }
                ]
            }),
        )
        .unwrap();
        let preview = plan.preview();
        assert_eq!(preview["skippedInvalid"], json!(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- E1：面向全新空环境的计划 ----

    #[test]
    fn plan_for_new_env_only_reports_in_file_duplicates() {
        let (db, dir) = temp_db("new-env-plan");
        // 旧库里存在同 URL 书签：新环境计划绝不能把它算成冲突
        bookmarks::upsert(
            &db,
            &json!({
                "id": "old-1",
                "url": "https://dup.example/a",
                "title": "旧库同链",
                "categoryId": null,
                "tags": [],
                "notes": "",
                "description": "",
                "addedAt": 1
            }),
        )
        .unwrap();

        let html = r#"<DL><p>
            <DT><A HREF="https://dup.example/a">首个</A>
            <DT><A HREF="https://dup.example/a/">文件内重复</A>
            <DT><A HREF="https://uniq.example/b">唯一</A>
        </DL><p>"#;
        let plan = plan_from_html_for_new_env(html, "Chrome 书签 · 12-01").unwrap();

        assert_eq!(plan.total, 3, "新环境计划必须按文件总数统计");
        assert_eq!(plan.exact, 1, "只应检出文件内重复，不得把旧库算进来");
        assert_eq!(plan.similar, 0);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].incoming_index, 1);
        assert_eq!(plan.conflicts[0].existing_id, "in-file:0");
        assert_eq!(plan.suggested_env_name, "Chrome 书签 · 12-01");
        let preview = plan.preview();
        assert_eq!(preview["suggestedEnvName"], json!("Chrome 书签 · 12-01"));
        assert_eq!(preview["exactCount"], json!(1));
        assert_eq!(preview["newCount"], json!(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B3-R：目标文件夹三态覆盖 / 外键约束 ----

    /// 建一个真实分类，供 Set / ClearToRoot 用例断言外键有效
    fn seed_category(db: &Db, id: &str, name: &str) {
        // categories 只暴露 upsert_tx，必须包在事务里
        db.with_tx(|tx| {
            categories::upsert_tx(
                tx,
                &json!({ "id": id, "name": name, "parentId": null, "order": 0 }),
            )
        })
        .unwrap();
    }

    #[test]
    fn merge_with_target_category_commits_without_fk_error() {
        let (db, dir) = temp_db("merge-target-fk");
        seed_category(&db, "cat-target", "目标文件夹");
        // 被合并书签原本没有分类：merge 时写 categoryId 最容易撞外键
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-1",
                "url": "https://example.com/path",
                "title": "示例站点",
                "categoryId": null,
                "manualCategoryId": null,
                "manualSet": false,
                "tags": [],
                "notes": "",
                "description": "",
                "addedAt": 1
            }),
        )
        .unwrap();

        let html = r#"<DL><p>
            <DT><A HREF="https://example.com/path">示例站点</A>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        assert_eq!(plan.exact, 1, "必须命中冲突才会走 merge 分支");

        let result = apply_with_target(
            &db,
            &plan,
            "merge",
            &HashMap::new(),
            TargetCategoryOverride::Set("cat-target"),
        )
        .expect("merge + target 不得因外键约束回滚");
        assert_eq!(result["merged"], json!(1));

        // 落库后分类真的写进去了（merge 也必须尊重目标文件夹）
        let all = bookmarks::list_all(&db).unwrap();
        let item = all.as_array().unwrap().iter().find(|b| b["url"] == json!("https://example.com/path")).unwrap();
        assert_eq!(item["categoryId"], json!("cat-target"));
        assert_eq!(item["manualSet"], json!(true));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn merge_with_clear_to_root_keeps_existing_category() {
        let (db, dir) = temp_db("merge-clear-keep");
        seed_category(&db, "cat-old", "原有文件夹");
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-1",
                "url": "https://example.com/path",
                "title": "示例站点",
                "categoryId": "cat-old",
                "manualCategoryId": "cat-old",
                "manualSet": true,
                "tags": [],
                "notes": "",
                "description": "",
                "addedAt": 1
            }),
        )
        .unwrap();

        let html = r#"<DL><p>
            <DT><A HREF="https://example.com/path">示例站点</A>
            <DT><H3>源文件夹</H3>
            <DL><p><DT><A HREF="https://new.example/x">新书签</A></DL><p>
        </DL><p>"#;
        let plan = plan_from_html(&db, html).unwrap();
        assert_eq!(plan.exact, 1, "必须命中冲突才会走 merge 分支");

        let result = apply_with_target(
            &db,
            &plan,
            "merge",
            &HashMap::new(),
            TargetCategoryOverride::ClearToRoot,
        )
        .unwrap();
        assert_eq!(result["merged"], json!(1));
        assert_eq!(result["imported"], json!(1));

        let all = bookmarks::list_all(&db).unwrap();
        let items = all.as_array().unwrap();
        // 冲突合并的已有书签必须保留原分类：ClearToRoot 只作用于新导入条目
        let merged = items.iter().find(|b| b["id"] == json!("bm-1")).unwrap();
        assert_eq!(merged["categoryId"], json!("cat-old"));
        assert_eq!(merged["manualCategoryId"], json!("cat-old"));
        assert_eq!(merged["manualSet"], json!(true));
        // 同一批次的新书签仍然按 ClearToRoot 落为未分类
        let fresh = items
            .iter()
            .find(|b| b["url"] == json!("https://new.example/x"))
            .unwrap();
        assert_eq!(fresh["categoryId"], Value::Null);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn target_category_must_exist_and_clear_to_root_wipes_preview_category() {
        let (db, dir) = temp_db("target-missing-and-clear");
        seed_category(&db, "cat-ok", "可用分类");

        let html = r#"<DL><p>
            <DT><H3>源文件夹</H3>
            <DL><p><DT><A HREF="https://a.example/x">A</A></DL><p>
        </DL><p>"#;
        // 预览时指定了合法分类，计划条目上就带着 categoryId
        let plan = plan_from_html_with(&db, html, Some("cat-ok")).unwrap();
        assert_eq!(plan.bookmarks[0]["categoryId"], json!("cat-ok"));
        assert!(plan.new_categories.is_empty());

        // 1) 目标文件夹不存在：必须给友好错误，而不是 SQLite 约束错误
        let err = apply_with_target(
            &db,
            &plan,
            "keep",
            &HashMap::new(),
            TargetCategoryOverride::Set("cat-gone"),
        )
        .unwrap_err();
        assert!(err.contains("目标文件夹不存在"), "实际错误: {err}");
        assert_eq!(bookmarks::list_all(&db).unwrap().as_array().map(|a| a.len()), Some(0), "失败时不得写入任何数据");

        // 2) ClearToRoot：清掉预览阶段写入的 categoryId
        let result = apply_with_target(
            &db,
            &plan,
            "keep",
            &HashMap::new(),
            TargetCategoryOverride::ClearToRoot,
        )
        .unwrap();
        assert_eq!(result["imported"], json!(1));
        let all = bookmarks::list_all(&db).unwrap();
        let item = &all.as_array().unwrap()[0];
        assert_eq!(item["categoryId"], Value::Null, "显式清空必须覆盖预览期分类");
        assert_eq!(item["manualSet"], json!(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keep_original_never_writes_unknown_placeholder_category() {
        let (db, dir) = temp_db("placeholder-cat");
        // 预览阶段新建的 `imp-cat-*` 占位分类，最终没有落库（这里模拟整个 new_categories 丢失）
        let mut plan = plan_from_html(
            &db,
            r#"<DL><p><DT><H3>新目录</H3><DL><p><DT><A HREF="https://p.example/a">A</A></DL><p></DL><p>"#,
        )
        .unwrap();
        assert!(plan.bookmarks[0]["categoryId"].as_str().unwrap().starts_with("imp-cat-"));
        plan.new_categories.clear();

        let result = apply(&db, &plan, "keep", &HashMap::new(), None)
            .expect("占位分类必须回落未分类，而不是触发外键约束");
        assert_eq!(result["imported"], json!(1));
        let all = bookmarks::list_all(&db).unwrap();
        assert_eq!(all.as_array().unwrap()[0]["categoryId"], Value::Null);
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B3-R：CSV 公式守卫往返 ----

    #[test]
    fn csv_formula_guard_unescape_roundtrip() {
        // 只剥离 ' + 危险首字符
        assert_eq!(unescape_csv_formula_guard("'=1+1"), "=1+1");
        assert_eq!(unescape_csv_formula_guard("'+sum"), "+sum");
        assert_eq!(unescape_csv_formula_guard("'- todo"), "- todo");
        assert_eq!(unescape_csv_formula_guard("'@work"), "@work");
        assert_eq!(unescape_csv_formula_guard("'\tx"), "\tx");
        // 普通文本原样保留
        assert_eq!(unescape_csv_formula_guard("'hello"), "'hello");
        assert_eq!(unescape_csv_formula_guard("普通标题"), "普通标题");
        assert_eq!(unescape_csv_formula_guard(""), "");
    }

    #[test]
    fn csv_reimport_restores_guarded_values() {
        let (db, dir) = temp_db("csv-roundtrip");
        // 模拟 export_csv 加了守卫后的真实产物
        let text = "\u{feff}title,url,tags,folder,notes,createdAt\n\
                    '=SUM(1),https://a.example/x,'@work,'-目录,'- todo,1700000000000\n";
        let plan = plan_from_csv(&db, text).unwrap();
        assert_eq!(plan.total, 1);
        let item = &plan.bookmarks[0];
        assert_eq!(item["title"], json!("=SUM(1)"), "标题守卫必须剥离");
        assert_eq!(item["tags"], json!(["@work"]), "标签守卫必须剥离");
        assert_eq!(item["notes"], json!("- todo"), "备注守卫必须剥离");
        // 文件夹守卫剥离后才能识别成真实目录名
        let names: Vec<String> = plan
            .new_categories
            .iter()
            .filter_map(|c| c["name"].as_str().map(|s| s.to_string()))
            .collect();
        assert_eq!(names, vec!["-目录".to_string()], "文件夹守卫必须剥离");
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B3-R：纯文本含 `|` 的 URL / 标题 ----

    #[test]
    fn text_urls_keep_pipe_inside_url_and_title() {
        let (db, dir) = temp_db("text-pipe");
        let text = "\
https://fonts.googleapis.com/css?family=Roboto|Open+Sans
标题含|竖线 | https://pipe.example/b
";
        let plan = plan_from_text_urls(&db, text, None).unwrap();
        assert_eq!(plan.total, 2);
        // 整行是合法 URL：绝不能被 `|` 截断
        assert_eq!(
            plan.bookmarks[0]["url"],
            json!("https://fonts.googleapis.com/css?family=Roboto|Open+Sans")
        );
        assert_eq!(
            plan.bookmarks[0]["title"],
            json!("https://fonts.googleapis.com/css?family=Roboto|Open+Sans")
        );
        // 标题里的 `|` 用 rsplit_once 保留
        assert_eq!(plan.bookmarks[1]["title"], json!("标题含|竖线"));
        assert_eq!(plan.bookmarks[1]["url"], json!("https://pipe.example/b"));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- B3-R：HTML 全非法时明确报错 ----

    #[test]
    fn html_all_invalid_returns_error() {
        let (db, dir) = temp_db("html-all-bad");
        let html = r#"<DL><p>
            <DT><A HREF="javascript:alert(1)">坏</A>
            <DT><A HREF="chrome://settings">设置页</A>
        </DL><p>"#;
        let err = plan_from_html(&db, html).unwrap_err();
        assert!(err.contains("没有有效的 http/https"), "实际错误: {err}");
        assert!(err.contains('2'), "应告知跳过条数: {err}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
