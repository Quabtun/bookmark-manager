//! 预览缓存：体积统计、按上限清理、读取与按需生成。
//!
//! Electron 时代的截图 / 插件 / 多预览窗口已全部下线。

use serde_json::{json, Value};

use crate::db::{bookmarks, kv, Db};
use crate::events;
use crate::state::AppState;

use super::{arg, as_error};

fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

fn files_by_age(dir: &std::path::Path) -> Vec<(std::path::PathBuf, u64, std::time::SystemTime)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(std::path::PathBuf, u64, std::time::SystemTime)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((entry.path(), meta.len(), meta.modified().ok()?))
        })
        .collect();
    files.sort_by_key(|(_, _, time)| *time);
    files
}

// ---------------------------------------------------------------------------
// 预览回写
// ---------------------------------------------------------------------------

/// 预览生成后同步回书签：previewHash / 空描述 / 缺失的站点画像。
/// `db` 与 `emit` 必须在网络 await 之前捕获：环境切换后只回写旧库，不向新环境广播。
fn persist_preview_feedback(
    state: &AppState,
    db: Option<std::sync::Arc<Db>>,
    bookmark_id: &str,
    meta: &Value,
    emit: bool,
) {
    let Some(db) = db else {
        return;
    };
    let current = db
        .read()
        .ok()
        .and_then(|conn| bookmarks::get_by_id(&conn, bookmark_id).ok().flatten());
    let Some(current) = current else {
        return;
    };
    let mut patch = json!({});
    // 深度合并站点画像与图片尺寸 / fit，已有 siteInfo 时也补齐缺失字段
    crate::inspect::merge_preview(&mut patch, meta);
    let description = meta
        .get("description")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let description_empty = current
        .get("description")
        .and_then(|value| value.as_str())
        .map(|text| text.trim().is_empty())
        .unwrap_or(true);
    if description_empty && !description.trim().is_empty() {
        patch["description"] = json!(description);
    }
    if let Err(err) = bookmarks::update(&db, bookmark_id, &patch) {
        eprintln!("[preview] 回写书签失败: {err}");
        return;
    }
    if !emit {
        return;
    }
    // 同时防住切环境与切 dataDir：仅当当前库仍是写入时的那个实例才广播
    let still_active = state
        .db()
        .ok()
        .map(|current| std::sync::Arc::ptr_eq(&current, &db))
        .unwrap_or(false);
    if !still_active {
        return;
    }
    // 统一走站点巡检事件：App 会合并预览 / 描述，并刷新卡片封面
    let mut payload = patch;
    if let Some(map) = payload.as_object_mut() {
        map.insert("id".into(), json!(bookmark_id));
        if let Some(url) = meta.get("url") {
            map.insert("url".into(), url.clone());
        }
    }
    events::emit(&state.app, "bm:site-inspected", payload);
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let previews = state.data_dir().join("previews").join("images");
    let result = match channel {
        "preview:cacheSize" => {
            let bytes = dir_size(&previews);
            Ok(json!({ "bytes": bytes, "mb": ((bytes as f64 / 1024.0 / 1024.0) * 100.0).round() / 100.0 }))
        }
        "preview:enforceLimit" => {
            let limit_mb = state
                .root_db()
                .ok()
                .and_then(|db| kv::settings(&db).ok())
                .and_then(|s| s.get("previewCacheLimitMB").and_then(|v| v.as_i64()))
                .unwrap_or(200)
                .max(1);
            let limit = (limit_mb as u64) * 1024 * 1024;
            let mut total = dir_size(&previews);
            let mut removed = 0usize;
            for (path, size, _) in files_by_age(&previews) {
                if total <= limit {
                    break;
                }
                if std::fs::remove_file(&path).is_ok() {
                    total = total.saturating_sub(size);
                    removed += 1;
                }
            }
            Ok(json!({ "removed": removed, "bytes": total, "limitMB": limit_mb }))
        }
        "preview:get" => {
            let url = arg(args, 0);
            Ok(crate::preview::read_preview(
                &state.data_dir(),
                url.as_str().unwrap_or(""),
            )
            .unwrap_or(Value::Null))
        }
        "preview:image" => {
            let url = arg(args, 0);
            Ok(crate::preview::image_data_url(
                &state.data_dir(),
                url.as_str().unwrap_or(""),
            )
            .map(|value| json!(value))
            .unwrap_or(Value::Null))
        }
        "preview:generate" => {
            let url = arg(args, 0);
            let url = url.as_str().unwrap_or("");
            if url.is_empty() {
                return Some(Ok(as_error("URL 为空")));
            }
            let bookmark_id = arg(args, 1)
                .as_str()
                .map(|value| value.to_string())
                .filter(|value| !value.is_empty());
            // await 前锁定当前环境库与 env_id：切换后只回写旧库、不广播
            let db = state.db().ok();
            let env_id = state.active_env_id();
            match state.http() {
                Ok(client) => {
                    match crate::preview::fetch_preview(&client, &state.data_dir(), url).await {
                        Ok(meta) => {
                            // 视口卡片透传 bookmarkId：预览生成后同步摘要 / 站点画像
                            if let Some(id) = bookmark_id {
                                let emit = state.active_env_id() == env_id;
                                persist_preview_feedback(state, db.clone(), &id, &meta, emit);
                            }
                            Ok(meta)
                        }
                        Err(err) => Ok(as_error(&err)),
                    }
                }
                Err(err) => Err(err),
            }
        }
        _ => return None,
    };
    Some(result)
}
