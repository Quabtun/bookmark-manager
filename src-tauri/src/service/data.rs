//! 数据类通道：书签 / 分类 / 设置 / 数据目录 / 快照 / 标签。

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, snapshots, Db};
use crate::state::AppState;
use crate::util::{civil_from_days, js_truthy};

use super::{arg, as_error};

pub use crate::util::gen_id;

/// ISO 时间（`recycledAt` 沿用前端的 ISO 字符串语义）。
pub fn now_iso() -> String {
    let millis = kv::now_millis();
    let secs = millis / 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        millis % 1000
    )
}

fn is_http_url(value: &Value) -> bool {
    match value.as_str() {
        Some(text) => matches!(url::Url::parse(text).map(|u| u.scheme().to_string()), Ok(s) if s == "http" || s == "https"),
        None => false,
    }
}

// ---------------------------------------------------------------------------
// 书签
// ---------------------------------------------------------------------------

/// `bm:add`：按旧实现的字段默认值构造条目。
pub fn bm_add(db: &Db, input: &Value) -> Result<Value, String> {
    if !is_http_url(input.get("url").unwrap_or(&Value::Null)) {
        return Ok(as_error("无效的 URL，仅允许 http/https 协议"));
    }
    let raw_url = input.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    // 入库前剥离 utm_* / spm / ref 等营销追踪参数
    let url = super::wayback::clean_url(&raw_url);
    let now = kv::now_millis();
    let category = input
        .get("categoryId")
        .filter(|v| js_truthy(Some(v)))
        .cloned()
        .unwrap_or(Value::Null);
    let has_category = category.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false);
    // 只有「用户明确给出了非空分类」才算手动分类；未分类一律 manualSet=false，
    // 否则自动分类会把新书签全部误判为手动保护而跳过。
    let manual_flag = match input.get("manualSet") {
        Some(value) => js_truthy(Some(value)),
        None => true,
    };
    let manual_set = has_category && manual_flag;
    let mut item = json!({
        "id": gen_id("bm"),
        "url": url.clone(),
        "title": input.get("title").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!(url)),
        "description": input.get("description").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!("")),
        "categoryId": category.clone(),
        "manualCategoryId": if manual_set { category } else { Value::Null },
        "manualSet": manual_set,
        "autoCategorySuggested": Value::Null,
        "tags": input.get("tags").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!([])),
        "notes": input.get("notes").filter(|v| js_truthy(Some(v))).cloned().unwrap_or_else(|| json!("")),
        "favicon": Value::Null,
        "previewHash": Value::Null,
        "status": "unknown",
        "statusCheckedAt": Value::Null,
        "geo": Value::Null,
        "whois": Value::Null,
        "pinned": js_truthy(input.get("pinned")),
        "archived": false,
        "recycled": false,
        "recycledAt": Value::Null,
        "openCount": 0,
        "lastOpenedAt": Value::Null,
        "createdAt": now,
        "addedAt": now,
        "updatedAt": now
    });
    // 与旧实现一致：readStatus 为假值时键不存在
    if js_truthy(input.get("readStatus")) {
        if let Some(map) = item.as_object_mut() {
            map.insert("readStatus".into(), input.get("readStatus").cloned().unwrap_or(Value::Null));
        }
    }
    bookmarks::upsert(db, &item)
}

/// `bm:updateBatch`
pub fn bm_update_batch(db: &Db, items: &Value) -> Result<Value, String> {
    let list = match items.as_array() {
        Some(list) if !list.is_empty() => list,
        _ => return Ok(json!({ "error": "批量更新数据无效", "count": 0 })),
    };
    if list.len() > 5000 {
        return Ok(json!({ "error": "单次批量更新不能超过 5000 条", "count": 0 }));
    }
    match bookmarks::update_batch(db, list) {
        Ok(count) => Ok(json!({ "count": count })),
        Err(err) => Ok(as_error(&err)),
    }
}

// ---------------------------------------------------------------------------
// 分类
// ---------------------------------------------------------------------------

/// `cat:save`：整表覆盖（增量 upsert + 删除缺失，避免书签分类被级联清空）。
pub fn cat_save(db: &Db, cats: &Value) -> Result<Value, String> {
    let items = match cats.as_array() {
        Some(items) => items,
        None => return Ok(as_error("分类数据格式无效")),
    };
    for item in items {
        let valid = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            && item
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.chars().count() <= 200)
                .unwrap_or(false);
        if !valid {
            return Ok(as_error("分类数据格式无效"));
        }
    }
    match categories::replace_all(db, items) {
        Ok(()) => Ok(json!(true)),
        Err(err) => Ok(as_error(&err)),
    }
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

/// 读取设置并把可复用凭据替换为掩码（绝不把密文/明文回传前端）。
fn masked_settings(db: &Db) -> Result<Value, String> {
    let mut settings = kv::settings(db)?;
    if let Some(proxy) = settings.get_mut("proxy").and_then(|v| v.as_object_mut()) {
        let has_password = proxy
            .get("passwordSealed")
            .and_then(|v| v.as_str())
            .map(|v| !v.is_empty())
            .unwrap_or(false)
            || proxy
                .get("password")
                .and_then(|v| v.as_str())
                .map(|v| !v.is_empty())
                .unwrap_or(false);
        proxy.remove("passwordSealed");
        proxy.insert("password".into(), json!(""));
        proxy.insert("hasPassword".into(), json!(has_password));
    }
    if let Some(security) = settings.get_mut("security").and_then(|v| v.as_object_mut()) {
        for (plain, sealed, has, clear) in [
            (
                "safeBrowsingKey",
                "safeBrowsingKeySealed",
                "hasSafeBrowsingKey",
                "clearSafeBrowsingKey",
            ),
            (
                "virusTotalKey",
                "virusTotalKeySealed",
                "hasVirusTotalKey",
                "clearVirusTotalKey",
            ),
        ] {
            let present = security
                .get(sealed)
                .and_then(|v| v.as_str())
                .map(|v| !v.is_empty())
                .unwrap_or(false)
                || security
                    .get(plain)
                    .and_then(|v| v.as_str())
                    .map(|v| !v.is_empty())
                    .unwrap_or(false);
            security.remove(sealed);
            security.insert(plain.into(), json!(""));
            security.insert(has.into(), json!(present));
            security.remove(clear);
        }
    }
    Ok(settings)
}

/// `settings:save`：整体覆盖。前端传完整对象。
pub fn settings_save(state: &AppState, value: &Value) -> Result<Value, String> {
    if !value.is_object() {
        return Ok(as_error("设置数据格式无效"));
    }
    let mut value = value.clone();

    // 数据目录必须最先切换：先切库再写设置，且切换失败要显式返回，绝不吞错
    if let Some(dir) = value.get("dataDir").and_then(|v| v.as_str()) {
        let dir = dir.trim();
        if !dir.is_empty() && state.data_dir().as_path() != Path::new(dir) {
            let path = Path::new(dir);
            let allowed = state.is_authorized(path) || path == state.default_dir();
            if !allowed {
                return Ok(as_error("数据目录未授权，请先通过目录选择器选择"));
            }
            state.switch_data_dir(dir)?;
        }
    }

    // 切库后重新取全局主库，设置必须落到 root_db
    let db = state.root_db()?;

    // 代理密码加密落库：非空输入立即封装；显式 clearPassword 清空；留空沿用既有密文
    if let Some(proxy) = value.get_mut("proxy").and_then(|v| v.as_object_mut()) {
        let incoming = proxy
            .get("password")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let clear_password = proxy
            .get("clearPassword")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let existing = kv::settings(&db).ok().and_then(|s| {
            s.get("proxy")
                .and_then(|p| p.get("passwordSealed"))
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string())
        });
        if !incoming.trim().is_empty() {
            let sealed = super::security::seal(&state.root_dir(), &incoming)?;
            proxy.insert("passwordSealed".into(), json!(sealed));
        } else if clear_password {
            proxy.remove("passwordSealed");
        } else if let Some(sealed) = existing {
            proxy.insert("passwordSealed".into(), json!(sealed));
        } else {
            proxy.remove("passwordSealed");
        }
        proxy.insert("password".into(), json!(""));
        proxy.remove("hasPassword");
        proxy.remove("clearPassword");
    }

    // 安全云 API Key：与代理密码完全一致的 DPAPI 加密 / 留空沿用 / 显式清除
    if let Some(security) = value.get_mut("security") {
        let existing = kv::settings(&db)
            .ok()
            .and_then(|settings| settings.get("security").cloned())
            .unwrap_or(Value::Null);
        seal_security_keys(security, &existing, &state.root_dir())?;
    }

    kv::save_settings(&db, &value)?;
    // 设置里持久化的目录在本次会话内立即登记，供备份/导出直接使用
    if let Some(dir) = value.get("dataDir").and_then(|v| v.as_str()) {
        if !dir.trim().is_empty() {
            state.authorize_path(Path::new(dir.trim()));
        }
    }
    if let Some(dir) = value
        .get("backup")
        .and_then(|b| b.get("dir"))
        .and_then(|v| v.as_str())
    {
        if !dir.trim().is_empty() {
            state.authorize_path(Path::new(dir.trim()));
        }
    }
    if let Some(list) = value.get("workspaces").and_then(|v| v.as_array()) {
        for workspace in list {
            if let Some(dir) = workspace.get("dir").and_then(|v| v.as_str()) {
                if !dir.trim().is_empty() {
                    state.authorize_path(Path::new(dir.trim()));
                }
            }
        }
    }
    if let Some(path) = value
        .get("defaultBrowser")
        .and_then(|b| b.get("path"))
        .and_then(|v| v.as_str())
    {
        if !path.trim().is_empty() {
            state.authorize_path(Path::new(path.trim()));
        }
    }
    // 代理配置可能变化：丢弃旧客户端，下次请求重建
    state.rebuild_http();

    // 备份定时器随设置联动（switch_data_dir 已停掉旧库任务）
    if let Some(backup) = value.get("backup") {
        let enabled = backup.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        let minutes = backup
            .get("intervalMinutes")
            .and_then(|v| v.as_i64())
            .unwrap_or(60);
        if enabled {
            super::backup::start(state, minutes)?;
        } else {
            state.stop_backup();
        }
    }
    Ok(json!(true))
}

use std::path::Path;

/// 安全云 Key 落库规则：非空输入加密、留空沿用旧密文、clear* 显式清空；
/// 明文字段与 has* 掩码永远从持久化对象里移除。
fn seal_security_keys(security: &mut Value, existing: &Value, root_dir: &Path) -> Result<(), String> {
    let Some(map) = security.as_object_mut() else {
        return Ok(());
    };
    for (plain, sealed, has, clear) in [
        (
            "safeBrowsingKey",
            "safeBrowsingKeySealed",
            "hasSafeBrowsingKey",
            "clearSafeBrowsingKey",
        ),
        (
            "virusTotalKey",
            "virusTotalKeySealed",
            "hasVirusTotalKey",
            "clearVirusTotalKey",
        ),
    ] {
        let incoming = map
            .get(plain)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let clear_value = map
            .get(clear)
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let previous = existing
            .get(sealed)
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string());
        if !incoming.trim().is_empty() {
            let sealed_value = super::security::seal(root_dir, &incoming)?;
            map.insert(sealed.into(), json!(sealed_value));
        } else if clear_value {
            map.remove(sealed);
        } else if let Some(previous) = previous {
            map.insert(sealed.into(), json!(previous));
        } else {
            map.remove(sealed);
        }
        map.insert(plain.into(), json!(""));
        map.remove(has);
        map.remove(clear);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 数据目录
// ---------------------------------------------------------------------------

pub fn data_dir_info(state: &AppState) -> Value {
    json!({
        "current": state.data_dir().to_string_lossy(),
        "default": state.default_dir().to_string_lossy(),
        // 兼容旧字段名
        "path": state.data_dir().to_string_lossy()
    })
}

// ---------------------------------------------------------------------------
// 通道分发
// ---------------------------------------------------------------------------

/// 处理数据类通道；未命中返回 `None`，交给其它模块。
pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let db = || state.db();
    let result = match channel {
        "bm:list" => match db() {
            Ok(db) => bookmarks::list_all(&db),
            Err(err) => Err(err),
        },
        "bm:save" => match db() {
            Ok(db) => {
                let items = arg(args, 0);
                let list = items.as_array().cloned().unwrap_or_default();
                bookmarks::save_all(&db, &list).map(|_| json!(true))
            }
            Err(err) => Err(err),
        },
        "bm:add" => match db() {
            Ok(db) => bm_add(&db, &arg(args, 0)),
            Err(err) => Err(err),
        },
        "bm:update" => {
            let id = arg(args, 0);
            let patch = arg(args, 1);
            match (id.as_str(), db()) {
                (Some(id), Ok(db)) => bookmarks::update(&db, id, &patch),
                (None, _) => Ok(Some(as_error("书签更新数据无效"))),
                (_, Err(err)) => Err(err),
            }
            .map(|outcome| outcome.unwrap_or(Value::Null))
        }
        "bm:updateBatch" => match db() {
            Ok(db) => bm_update_batch(&db, &arg(args, 0)),
            Err(err) => Err(err),
        },
        "bm:delete" => {
            let id = arg(args, 0);
            match (id.as_str(), db()) {
                (Some(id), Ok(db)) => bookmarks::delete(&db, id).map(|_| json!(true)),
                (None, _) => Ok(json!(true)),
                (_, Err(err)) => Err(err),
            }
        }
        "bm:deleteBatch" => {
            let ids = string_list(&arg(args, 0));
            match db() {
                // 保留 `deleted: true` 兼容旧的 truthy 判断，同时给出准确删除条数
                Ok(db) => bookmarks::delete_batch(&db, &ids)
                    .map(|count| json!({ "deleted": true, "count": count })),
                Err(err) => Err(err),
            }
        }
        "bm:recycleBatch" => {
            let ids = string_list(&arg(args, 0));
            if ids.is_empty() {
                return Some(Ok(json!({ "count": 0 })));
            }
            match db() {
                Ok(db) => bookmarks::recycle_batch(&db, &ids, true, Some(&now_iso()))
                    .map(|changed| json!({ "count": changed })),
                Err(err) => Err(err),
            }
        }
        // 批量还原：`recycled = false` 且清空 `recycled_at`
        "bm:restoreBatch" => {
            let ids = string_list(&arg(args, 0));
            if ids.is_empty() {
                return Some(Ok(json!({ "count": 0 })));
            }
            match db() {
                Ok(db) => bookmarks::recycle_batch(&db, &ids, false, None)
                    .map(|changed| json!({ "count": changed })),
                Err(err) => Err(err),
            }
        }
        // 清空回收站：物理删除所有 recycled 书签，同步清理 FTS
        "bm:emptyTrash" => match db() {
            Ok(db) => bookmarks::empty_trash(&db).map(|deleted| json!({ "count": deleted })),
            Err(err) => Err(err),
        },
        "bm:reorder" => {
            let orders = arg(args, 0);
            match (orders.as_array(), db()) {
                (Some(list), Ok(db)) => bookmarks::reorder(&db, list).map(|changed| json!({ "changed": changed })),
                (None, _) => Ok(as_error("排序参数无效")),
                (_, Err(err)) => Err(err),
            }
        }
        "cat:list" => match db() {
            Ok(db) => categories::list(&db).map(Value::Array),
            Err(err) => Err(err),
        },
        "cat:save" => match db() {
            Ok(db) => cat_save(&db, &arg(args, 0)),
            Err(err) => Err(err),
        },
        "settings:get" => match state.root_db() {
            Ok(db) => masked_settings(&db),
            Err(err) => Err(err),
        },
        "settings:save" => settings_save(state, &arg(args, 0)),
        "dataDir:get" => Ok(data_dir_info(state)),
        "dataDir:set" => {
            let dir = arg(args, 1).as_str().map(|s| s.to_string()).or_else(|| arg(args, 0).as_str().map(|s| s.to_string()));
            match dir {
                Some(dir) => {
                    let path = std::path::Path::new(&dir);
                    let allowed = state.is_authorized(path)
                        || path == state.data_dir()
                        || path == state.default_dir();
                    if !allowed {
                        Ok(as_error("数据目录未授权，请先通过目录选择器选择"))
                    } else if let Err(err) = state.switch_data_dir(&dir) {
                        Ok(as_error(&err))
                    } else {
                        // 切换后把新目录登记为授权路径，后续导出/备份可直接使用
                        state.authorize_path(&state.data_dir());
                        Ok(json!({ "ok": true, "path": state.data_dir().to_string_lossy() }))
                    }
                }
                None => Ok(as_error("数据目录路径为空")),
            }
        }
        "dataDir:reset" => state.reset_data_dir(),
        "dataDir:pick" => {
            match super::io::pick_folder(state, "选择数据目录").await {
                Some(path) => Ok(json!({ "canceled": false, "path": path.to_string_lossy() })),
                None => Ok(json!({ "canceled": true, "path": "" })),
            }
        }
        "app:openDataDir" => {
            let dir = state.data_dir();
            match open::that(&dir) {
                Ok(()) => Ok(json!({ "ok": true })),
                Err(err) => Ok(as_error(&format!("打开目录失败: {err}"))),
            }
        }
        "app:openBackupDir" => {
            let configured = state
                .root_db()
                .ok()
                .and_then(|db| kv::settings(&db).ok())
                .and_then(|settings| settings.get("backup").cloned())
                .and_then(|backup| backup.get("dir").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            let dir = if configured.trim().is_empty() {
                state.data_dir().join("backups")
            } else {
                std::path::PathBuf::from(configured.trim())
            };
            let _ = std::fs::create_dir_all(&dir);
            match open::that(&dir) {
                Ok(()) => Ok(json!({ "ok": true, "path": dir.to_string_lossy() })),
                Err(err) => Ok(as_error(&format!("打开备份目录失败: {err}"))),
            }
        }
        "snap:list" => match db() {
            Ok(db) => snapshots::list(&db),
            Err(err) => Err(err),
        },
        "snap:create" => {
            let list = arg(args, 0);
            let opts = arg(args, 1);
            let name = opts.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let kind = opts.get("kind").and_then(|v| v.as_str()).unwrap_or("manual");
            match (list.as_array(), db()) {
                (Some(items), Ok(db)) => snapshots::create(&db, items, name, kind),
                (None, _) => Ok(as_error("没有书签数据可保存")),
                (_, Err(err)) => Err(err),
            }
        }
        "snap:delete" => {
            let id = arg(args, 0);
            match (id.as_str(), db()) {
                (Some(id), Ok(db)) => snapshots::delete(&db, id).map(|_| json!(true)),
                (None, _) => Ok(json!(true)),
                (_, Err(err)) => Err(err),
            }
        }
        "snap:restore" => {
            let id = arg(args, 0);
            match (id.as_str(), db()) {
                (Some(id), Ok(db)) => snapshots::restore(&db, id),
                (None, _) => Ok(json!({ "restored": 0 })),
                (_, Err(err)) => Err(err),
            }
        }
        "boot:report" => {
            let payload = arg(args, 0);
            let nav_start = payload
                .get("navStartMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let mount = payload.get("mountMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let first_paint = payload.get("firstPaintMs").and_then(|v| v.as_f64());
            Ok(state.record_boot(nav_start, mount, first_paint))
        }
        _ => return None,
    };
    Some(result)
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_key_save_seals_keeps_and_clears() {
        let dir = std::env::temp_dir().join(format!(
            "bm-security-save-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut fresh = json!({
            "safeBrowsingKey": "sb-plain",
            "virusTotalKey": "vt-plain"
        });
        seal_security_keys(&mut fresh, &json!({}), &dir).unwrap();
        assert_eq!(fresh["safeBrowsingKey"], json!(""));
        assert_eq!(fresh["virusTotalKey"], json!(""));
        let sealed_sb = fresh["safeBrowsingKeySealed"].as_str().unwrap().to_string();
        let sealed_vt = fresh["virusTotalKeySealed"].as_str().unwrap().to_string();
        assert_eq!(
            crate::service::security::unseal(&dir, &sealed_sb).unwrap(),
            "sb-plain"
        );
        assert_eq!(
            crate::service::security::unseal(&dir, &sealed_vt).unwrap(),
            "vt-plain"
        );

        // 留空沿用旧密文
        let mut keep = json!({ "safeBrowsingKey": "", "virusTotalKey": "" });
        seal_security_keys(&mut keep, &fresh, &dir).unwrap();
        assert_eq!(keep["safeBrowsingKeySealed"], json!(sealed_sb));
        assert_eq!(keep["virusTotalKeySealed"], json!(sealed_vt));
        assert!(!serde_json::to_string(&keep).unwrap().contains("sb-plain"));

        // 显式 clear 才删除密文
        let mut clear = json!({
            "safeBrowsingKey": "",
            "virusTotalKey": "",
            "clearSafeBrowsingKey": true,
            "clearVirusTotalKey": true
        });
        seal_security_keys(&mut clear, &keep, &dir).unwrap();
        assert!(clear.get("safeBrowsingKeySealed").is_none());
        assert!(clear.get("virusTotalKeySealed").is_none());
        assert!(clear.get("clearSafeBrowsingKey").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn security_keys_are_sealed_and_masked_without_plaintext() {
        let dir = std::env::temp_dir().join(format!(
            "bm-security-settings-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        let sealed_sb = crate::service::security::seal(&dir, "safe-browsing-secret").unwrap();
        let sealed_vt = crate::service::security::seal(&dir, "virus-total-secret").unwrap();
        kv::save_settings(
            &db,
            &json!({
                "security": {
                    "enableLocalFeeds": true,
                    "cloudEnabled": true,
                    "safeBrowsingKeySealed": sealed_sb,
                    "virusTotalKeySealed": sealed_vt
                }
            }),
        )
        .unwrap();

        let masked = masked_settings(&db).unwrap();
        assert_eq!(masked["security"]["safeBrowsingKey"], json!(""));
        assert_eq!(masked["security"]["virusTotalKey"], json!(""));
        assert_eq!(masked["security"]["hasSafeBrowsingKey"], json!(true));
        assert_eq!(masked["security"]["hasVirusTotalKey"], json!(true));
        let text = serde_json::to_string(&masked).unwrap();
        assert!(!text.contains("safe-browsing-secret"));
        assert!(!text.contains("virus-total-secret"));
        assert!(!text.contains("Sealed"));

        // 密文本身可被同一数据目录解封，校验落库链路真实可用
        let sealed = kv::settings(&db).unwrap()["security"]["safeBrowsingKeySealed"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            crate::service::security::unseal(&dir, &sealed).unwrap(),
            "safe-browsing-secret"
        );

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
