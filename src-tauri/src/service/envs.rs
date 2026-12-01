//! 分类环境：物理独立书签库 + `environments.json` 注册表。
//!
//! 默认环境直接复用 `<root>/bookmarks.db`；其他环境使用
//! `<root>/envs/<env_id>/bookmarks.db`，书签/分类/标签/FTS/离线正文/
//! 快照/保险箱/任务断点完全隔离。全局设置与凭证始终在 root_db。

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, Db};
use crate::environments::{
    self, CreateMode, CreateSpec, EnvMeta, EnvRegistry, EnvStats, DEFAULT_ENV_ID,
};
use crate::state::AppState;

use super::{arg, as_error};

/// 环境注册表是「读整份 → 改内存 → 写整份」的复合操作；
/// 用异步锁串行化，避免并发 IPC 丢更新，同时允许等待文件对话框。
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct EnvContext {
    root: PathBuf,
    root_db: Arc<Db>,
    registry: EnvRegistry,
}

fn load_context(state: &AppState) -> Result<EnvContext, String> {
    let root = state.root_dir();
    let root_db = state.root_db()?;
    let registry = environments::load_or_init(&root, &root_db)?;
    Ok(EnvContext {
        root,
        root_db,
        registry,
    })
}

fn env_json(meta: &EnvMeta, stats: &EnvStats) -> Value {
    json!({
        "id": meta.id,
        "name": meta.name,
        "color": meta.color,
        "icon": meta.icon,
        "description": meta.description,
        "createdAt": meta.created_at,
        "lastUsedAt": meta.last_used_at,
        "migratedFromLegacy": meta.migrated_from_legacy,
        "isDefault": meta.id == DEFAULT_ENV_ID,
        "bookmarkCount": stats.bookmark_count,
        "categoryCount": stats.category_count,
        "recycledCount": stats.recycled_count,
        "dbSizeBytes": stats.db_size_bytes,
        "vaultLocked": stats.vault_locked
    })
}

fn stats_for_env(
    state: &AppState,
    ctx: &EnvContext,
    env_id: &str,
    active_db: &Db,
) -> Result<EnvStats, String> {
    if env_id == state.active_env_id() {
        return environments::stats_for_db(active_db);
    }
    if env_id == DEFAULT_ENV_ID {
        return environments::stats_for_db(&ctx.root_db);
    }
    let db_path = state.env_dir(env_id)?.join("bookmarks.db");
    Ok(environments::cached_stats_for_path(&db_path))
}

fn env_list(state: &AppState) -> Result<Value, String> {
    let ctx = load_context(state)?;
    let active_db = state.db()?;
    let active_id = state.active_env_id();
    let mut list = Vec::with_capacity(ctx.registry.environments.len());
    for meta in &ctx.registry.environments {
        let stats = stats_for_env(state, &ctx, &meta.id, &active_db)?;
        list.push(env_json(meta, &stats));
    }
    Ok(json!({
        "ok": true,
        "currentEnvId": active_id,
        "environments": list
    }))
}

fn parse_create_payload(args: &[Value]) -> Result<(CreateSpec, Option<String>, bool), String> {
    let first = arg(args, 0);
    if let Some(map) = first.as_object() {
        let name = map
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("新环境")
            .trim()
            .to_string();
        let mode_text = map.get("mode").and_then(|v| v.as_str()).unwrap_or("");
        let copy_current = map
            .get("copyCurrent")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mode = if mode_text.is_empty() {
            if copy_current {
                CreateMode::Structure
            } else {
                CreateMode::Empty
            }
        } else {
            CreateMode::parse(mode_text).ok_or_else(|| "未知的环境创建模式".to_string())?
        };
        let mut spec = CreateSpec::normalized(&name, mode);
        spec.color = map
            .get("color")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        spec.icon = map
            .get("icon")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        spec.description = map
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        spec.with_default_categories = map
            .get("withDefaultCategories")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let source = map
            .get("sourceEnvId")
            .and_then(|v| v.as_str())
            .filter(|id| !id.trim().is_empty())
            .map(|s| s.to_string());
        let switch_after = map
            .get("switchAfterCreate")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        return Ok((spec, source, switch_after));
    }

    // 旧签名：env:create(name, copyCurrent)
    let name = first.as_str().unwrap_or("新环境");
    let copy_current = arg(args, 1).as_bool().unwrap_or(false);
    let mode = if copy_current {
        CreateMode::Structure
    } else {
        CreateMode::Empty
    };
    Ok((CreateSpec::normalized(name, mode), None, false))
}

async fn create_internal(
    state: &AppState,
    ctx: &mut EnvContext,
    spec: CreateSpec,
    source_env_id: Option<String>,
    switch_after: bool,
) -> Result<Value, String> {
    let source = if spec.mode == CreateMode::Empty {
        None
    } else {
        let source_id = source_env_id
            .clone()
            .unwrap_or_else(|| state.active_env_id());
        if ctx.registry.find(&source_id).is_none() {
            return Ok(as_error("源环境不存在"));
        }
        Some(environments::resolve_env_db(
            &ctx.root,
            &ctx.root_db,
            &source_id,
        )?)
    };

    let root = ctx.root.clone();
    let spec_for_task = spec.clone();
    let meta = crate::netcore::run_blocking(move || {
        environments::create_environment(&root, &spec_for_task, source.as_deref())
    })
    .await??;

    let previous_current = ctx.registry.current_env_id.clone();
    ctx.registry.environments.push(meta.clone());
    if switch_after {
        ctx.registry.current_env_id = meta.id.clone();
        if let Some(target) = ctx.registry.find_mut(&meta.id) {
            target.last_used_at = kv::now_millis();
        }
    }
    ctx.registry.save(&ctx.root)?;
    let mut switched = false;
    if switch_after {
        match state.switch_environment(&meta.id) {
            Ok(()) => switched = true,
            Err(err) => {
                ctx.registry.current_env_id = previous_current;
                let _ = ctx.registry.save(&ctx.root);
                return Err(format!("环境已创建，但切换失败: {err}"));
            }
        }
    }
    let active_db = state.db()?;
    let stats = stats_for_env(state, ctx, &meta.id, &active_db)?;
    Ok(json!({
        "ok": true,
        "switched": switched,
        "env": env_json(&meta, &stats)
    }))
}

async fn env_create(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let (spec, source, switch_after) = match parse_create_payload(args) {
        Ok(value) => value,
        Err(err) => return Ok(as_error(&err)),
    };
    let mut ctx = load_context(state)?;
    create_internal(state, &mut ctx, spec, source, switch_after).await
}

// ---------------------------------------------------------------------------
// 导入专用：创建 → 写入 → 提交 / 回滚（与手动建环境共享 ENV_LOCK）
// ---------------------------------------------------------------------------

/// 生成不与现有环境重名的名称：`导入书签` → `导入书签 (2)` → `导入书签 (3)`…
fn unique_env_name(registry: &EnvRegistry, preferred: &str) -> String {
    let trimmed = preferred.trim();
    let base: String = if trimmed.is_empty() {
        "导入书签".to_string()
    } else {
        // 环境名上限 120：先截断基名，给 " (n)" 后缀留出空间
        trimmed.chars().take(100).collect()
    };
    let base = base.trim().to_string();
    let base = if base.is_empty() {
        "导入书签".to_string()
    } else {
        base
    };
    let mut candidate = base.clone();
    let mut seq = 2usize;
    while registry.environments.iter().any(|env| env.name == candidate) {
        candidate = format!("{base} ({seq})");
        seq += 1;
    }
    candidate
}

/// 创建并登记一个全新的空环境（**不切换**），返回环境元数据与库句柄。
///
/// 独立成不依赖 `AppState` 的纯函数，便于单测验证「导入成功」与「失败回滚」。
fn create_empty_env_in(
    root: &std::path::Path,
    root_db: &Arc<Db>,
    preferred_name: &str,
    color: Option<&str>,
    icon: Option<&str>,
) -> Result<(EnvMeta, Arc<Db>), String> {
    let mut registry = environments::load_or_init(root, root_db)?;
    let unique = unique_env_name(&registry, preferred_name);
    let mut spec = CreateSpec::normalized(&unique, CreateMode::Empty);
    // 导入的目录树就是新环境唯一的分类来源，绝不能补默认分类
    spec.with_default_categories = false;
    if let Some(color) = color.map(str::trim).filter(|value| !value.is_empty()) {
        spec.color = color.to_string();
    }
    if let Some(icon) = icon.map(str::trim).filter(|value| !value.is_empty()) {
        spec.icon = icon.to_string();
    }
    let meta = environments::create_environment(root, &spec, None)?;
    registry.environments.push(meta.clone());
    if let Err(err) = registry.save(root) {
        // 注册表写失败时回收刚建好的目录，避免留下无法管理的游离环境
        let _ = environments::delete_env_dir(root, &meta.id);
        return Err(err);
    }
    match environments::resolve_env_db(root, root_db, &meta.id) {
        Ok(db) => Ok((meta, db)),
        Err(err) => {
            // 库打不开说明目录已损坏：连同注册表记录一起回滚
            let _ = rollback_created_env_in(root, root_db, &meta.id);
            Err(err)
        }
    }
}

/// 供导入链路复用：创建并登记一个全新的空环境，但暂不切换。
pub(crate) async fn create_empty_env_unswitched(
    state: &AppState,
    preferred_name: &str,
    color: Option<&str>,
    icon: Option<&str>,
) -> Result<(EnvMeta, Arc<Db>), String> {
    let _guard = ENV_LOCK.lock().await;
    let ctx = load_context(state)?;
    let root = ctx.root.clone();
    let root_db = ctx.root_db.clone();
    let preferred = preferred_name.to_string();
    let color = color.map(|value| value.to_string());
    let icon = icon.map(|value| value.to_string());
    crate::netcore::run_blocking(move || {
        create_empty_env_in(
            &root,
            &root_db,
            &preferred,
            color.as_deref(),
            icon.as_deref(),
        )
    })
    .await?
}

/// 导入成功后把当前环境切到新库，并返回前端需要的环境 JSON。
pub(crate) async fn commit_switch_to_env(state: &AppState, env_id: &str) -> Result<Value, String> {
    let _guard = ENV_LOCK.lock().await;
    let mut ctx = load_context(state)?;
    let Some(meta) = ctx.registry.find(env_id).cloned() else {
        return Err("环境不存在".to_string());
    };
    let previous_current = ctx.registry.current_env_id.clone();
    ctx.registry.current_env_id = env_id.to_string();
    if let Some(target) = ctx.registry.find_mut(env_id) {
        target.last_used_at = kv::now_millis();
    }
    ctx.registry.save(&ctx.root)?;
    if let Err(err) = state.switch_environment(env_id) {
        // 切换失败必须把注册表指针退回，避免下次启动指向打不开的库
        ctx.registry.current_env_id = previous_current;
        let _ = ctx.registry.save(&ctx.root);
        return Err(err);
    }
    // 已切换成功：统计失败不能反向让调用方回滚并删除当前活跃环境
    let stats = state
        .db()
        .ok()
        .and_then(|active_db| stats_for_env(state, &ctx, env_id, &active_db).ok())
        .unwrap_or_default();
    Ok(env_json(&meta, &stats))
}

/// 回滚新建环境：移除注册表记录并删除 `<root>/envs/<id>` 目录。
/// 默认环境绝对禁止删除。
fn rollback_created_env_in(
    root: &std::path::Path,
    root_db: &Arc<Db>,
    env_id: &str,
) -> Result<(), String> {
    if env_id == DEFAULT_ENV_ID {
        return Err("默认环境不可删除".to_string());
    }
    let mut registry = environments::load_or_init(root, root_db)?;
    if registry.find(env_id).is_none() {
        // 已回滚或从未登记：不重复删除
        return Ok(());
    }
    registry.environments.retain(|env| env.id != env_id);
    if registry.current_env_id == env_id {
        registry.current_env_id = DEFAULT_ENV_ID.to_string();
    }
    registry.save(root)?;
    let db_path = environments::env_dir(root, env_id)?.join("bookmarks.db");
    environments::delete_env_dir(root, env_id)?;
    environments::invalidate_stats(&db_path);
    Ok(())
}

/// 导入失败时彻底清理刚创建的环境；清理失败不向上传递，避免掩盖原始错误。
pub(crate) async fn rollback_created_env(state: &AppState, env_id: &str) {
    if env_id == DEFAULT_ENV_ID {
        return;
    }
    let _guard = ENV_LOCK.lock().await;
    let Ok(ctx) = load_context(state) else {
        return;
    };
    let root = ctx.root.clone();
    let root_db = ctx.root_db.clone();
    let env_id = env_id.to_string();
    let _ = crate::netcore::run_blocking(move || {
        rollback_created_env_in(&root, &root_db, &env_id)
    })
    .await;
}

async fn env_mirror(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let name = arg(args, 0).as_str().unwrap_or("").trim().to_string();
    let options = arg(args, 1);
    let include_bookmarks = options
        .get("includeBookmarks")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let mode = if include_bookmarks {
        CreateMode::Mirror
    } else {
        CreateMode::Structure
    };
    let base_name = if name.is_empty() {
        "当前环境 (镜像)".to_string()
    } else {
        name
    };
    let mut spec = CreateSpec::normalized(&base_name, mode);
    if let Some(color) = options.get("color").and_then(|v| v.as_str()) {
        spec.color = color.to_string();
    }
    if let Some(icon) = options.get("icon").and_then(|v| v.as_str()) {
        spec.icon = icon.to_string();
    }
    if let Some(description) = options.get("description").and_then(|v| v.as_str()) {
        spec.description = description.to_string();
    }
    let mut ctx = load_context(state)?;
    create_internal(state, &mut ctx, spec, None, false).await
}

fn env_switch(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let env_id = arg(args, 0)
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if env_id.is_empty() {
        return Ok(as_error("环境 ID 为空"));
    }
    let mut ctx = load_context(state)?;
    let Some(meta) = ctx.registry.find(&env_id).cloned() else {
        return Ok(as_error("环境不存在"));
    };
    if env_id == state.active_env_id() {
        ctx.registry.current_env_id = env_id.clone();
        if let Some(target) = ctx.registry.find_mut(&env_id) {
            target.last_used_at = kv::now_millis();
        }
        ctx.registry.save(&ctx.root)?;
        let stats = ctx_stats(&env_id, state, &ctx)?;
        return Ok(json!({ "ok": true, "unchanged": true, "env": env_json(&meta, &stats) }));
    }
    let previous_current = ctx.registry.current_env_id.clone();
    ctx.registry.current_env_id = env_id.clone();
    if let Some(target) = ctx.registry.find_mut(&env_id) {
        target.last_used_at = kv::now_millis();
    }
    ctx.registry.save(&ctx.root)?;
    match state.switch_environment(&env_id) {
        Ok(()) => {
            let stats = ctx_stats(&env_id, state, &ctx)?;
            Ok(json!({ "ok": true, "currentEnvId": env_id, "env": env_json(&meta, &stats) }))
        }
        Err(err) => {
            ctx.registry.current_env_id = previous_current;
            let _ = ctx.registry.save(&ctx.root);
            Ok(as_error(&err))
        }
    }
}

fn ctx_stats(env_id: &str, state: &AppState, ctx: &EnvContext) -> Result<EnvStats, String> {
    let active_db = state.db()?;
    stats_for_env(state, ctx, env_id, &active_db)
}

fn env_update(state: &AppState, args: &[Value], rename_only: bool) -> Result<Value, String> {
    let env_id = arg(args, 0)
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if env_id.is_empty() {
        return Ok(as_error("环境 ID 为空"));
    }
    let patch = arg(args, 1);
    let mut ctx = load_context(state)?;
    let Some(target) = ctx.registry.find_mut(&env_id) else {
        return Ok(as_error("环境不存在"));
    };
    if rename_only {
        let name = patch.as_str().unwrap_or("").trim();
        if name.is_empty() {
            return Ok(as_error("环境名称不能为空"));
        }
        target.name = name.to_string();
    } else {
        if let Some(name) = patch.get("name").and_then(|v| v.as_str()) {
            let name = name.trim();
            if name.is_empty() {
                return Ok(as_error("环境名称不能为空"));
            }
            target.name = name.to_string();
        }
        if let Some(color) = patch.get("color").and_then(|v| v.as_str()) {
            if !environments::valid_color(color) {
                return Ok(as_error("主题色格式无效"));
            }
            target.color = color.to_string();
        }
        if let Some(icon) = patch.get("icon").and_then(|v| v.as_str()) {
            target.icon = icon.trim().chars().take(32).collect();
        }
        if let Some(description) = patch.get("description").and_then(|v| v.as_str()) {
            target.description = description.trim().chars().take(500).collect();
        }
    }
    let updated = target.clone();
    ctx.registry.save(&ctx.root)?;
    let stats = ctx_stats(&env_id, state, &ctx)?;
    Ok(json!({ "ok": true, "env": env_json(&updated, &stats) }))
}

fn env_delete(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let env_id = arg(args, 0).as_str().unwrap_or("").trim().to_string();
    let mut ctx = load_context(state)?;
    if let Err(err) = environments::ensure_deletable(
        &ctx.registry,
        &state.active_env_id(),
        &env_id,
    ) {
        return Ok(as_error(&err));
    }
    let db_path = state.env_dir(&env_id)?.join("bookmarks.db");
    if let Err(err) = environments::delete_env_dir(&ctx.root, &env_id) {
        return Ok(as_error(&err));
    }
    ctx.registry.environments.retain(|env| env.id != env_id);
    ctx.registry.save(&ctx.root)?;
    environments::invalidate_stats(&db_path);
    Ok(json!({ "ok": true, "removed": env_id }))
}

async fn env_transfer(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let payload = arg(args, 0);
    let target_env_id = payload
        .get("targetEnvId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if target_env_id.is_empty() {
        return Ok(as_error("目标环境为空"));
    }
    if target_env_id == state.active_env_id() {
        return Ok(as_error("目标环境不能是当前环境"));
    }
    let ids: Vec<String> = payload
        .get("bookmarkIds")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(as_error("没有选中的书签"));
    }
    let mode = payload
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("copy")
        .to_string();
    if mode != "copy" && mode != "move" {
        return Ok(as_error("转移模式只能是 copy 或 move"));
    }
    let target_category = payload.get("targetCategoryId").map(|value| {
        value
            .as_str()
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    });

    let ctx = load_context(state)?;
    let Some(target_meta) = ctx.registry.find(&target_env_id).cloned() else {
        return Ok(as_error("目标环境不存在"));
    };
    let target_db = environments::resolve_env_db(&ctx.root, &ctx.root_db, &target_env_id)?;
    let source_db = state.db()?;
    let mode_for_task = mode.clone();
    let transferred = crate::netcore::run_blocking(move || {
        environments::transfer_bookmarks(
            &source_db,
            &target_db,
            &ids,
            &mode_for_task,
            target_category.as_deref(),
        )
    })
    .await??;
    if target_env_id != DEFAULT_ENV_ID {
        let db_path = state.env_dir(&target_env_id)?.join("bookmarks.db");
        environments::invalidate_stats(&db_path);
    }
    Ok(json!({
        "ok": true,
        "transferred": transferred,
        "mode": mode,
        "targetEnvId": target_env_id,
        "targetEnvName": target_meta.name
    }))
}

async fn env_export(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let env_id = arg(args, 0)
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| state.active_env_id());
    let ctx = load_context(state)?;
    let Some(meta) = ctx.registry.find(&env_id).cloned() else {
        return Ok(as_error("环境不存在"));
    };
    let db = environments::resolve_env_db(&ctx.root, &ctx.root_db, &env_id)?;
    let default_name = format!("{}-backup.json", env_id);
    let Some(path) = super::io::pick_save(state, "导出环境 JSON", &default_name, vec!["json"]).await
    else {
        return Ok(json!({ "exported": false, "canceled": true }));
    };
    let payload = json!({
        "version": 1,
        "exportedAt": kv::now_millis(),
        "envId": env_id,
        "envName": meta.name,
        "bookmarks": bookmarks::list_all(&db)?,
        "categories": categories::list(&db)?
    });
    let text = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("序列化环境备份失败: {e}"))?;
    match std::fs::write(&path, text) {
        Ok(()) => Ok(json!({
            "exported": true,
            "path": path.to_string_lossy(),
            "count": payload.get("bookmarks").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            "envId": env_id
        })),
        Err(err) => Ok(as_error(&format!("写入失败: {err}"))),
    }
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    // 先判断通道前缀，绝不因为非 env 通道而阻塞全局 IPC
    if !channel.starts_with("env:") {
        return None;
    }
    let _guard = ENV_LOCK.lock().await;
    let result = match channel {
        "env:list" => env_list(state),
        "env:create" => env_create(state, args).await,
        "env:mirror" => env_mirror(state, args).await,
        "env:switch" => env_switch(state, args),
        "env:update" => env_update(state, args, false),
        "env:rename" => env_update(state, args, true),
        "env:delete" => env_delete(state, args),
        "env:transferBookmarks" => env_transfer(state, args).await,
        "env:export" => env_export(state, args).await,
        _ => return None,
    };
    Some(result)
}

// ---------------------------------------------------------------------------
// E1：新环境导入与原子回滚
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::bookmarks;
    use crate::service::importer;
    use std::collections::HashMap;

    fn temp_root(tag: &str) -> (PathBuf, Arc<Db>) {
        let dir = std::env::temp_dir().join(format!(
            "bm-env-{tag}-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open(&dir).unwrap());
        (dir, db)
    }

    #[test]
    fn import_into_new_env_keeps_original_db_untouched() {
        let (root, root_db) = temp_root("new-env-import");
        // 原 default 环境里已有一条书签
        bookmarks::upsert(
            &root_db,
            &json!({
                "id": "old-1",
                "url": "https://old.example/a",
                "title": "原书签",
                "categoryId": null,
                "tags": [],
                "notes": "",
                "description": "",
                "addedAt": 1
            }),
        )
        .unwrap();
        let before = bookmarks::list_all(&root_db).unwrap();

        let (meta, new_db) = create_empty_env_in(
            &root,
            &root_db,
            "导入测试",
            Some("#22c55e"),
            Some("inbox"),
        )
        .unwrap();
        assert_ne!(meta.id, DEFAULT_ENV_ID);
        assert_eq!(meta.color, "#22c55e");
        assert_eq!(meta.icon, "inbox");
        let registry = environments::load_or_init(&root, &root_db).unwrap();
        assert!(registry.find(&meta.id).is_some(), "新环境必须写入注册表");

        let html = r#"<DL><p>
            <DT><H3>开发</H3>
            <DL><p>
                <DT><A HREF="https://a.example/x">A</A>
                <DT><A HREF="https://b.example/y">B</A>
            </DL><p>
        </DL><p>"#;
        let plan = importer::plan_from_html_for_new_env(html, "导入测试 · 12-01").unwrap();
        let result = importer::apply(&new_db, &plan, "keep", &HashMap::new(), None).unwrap();
        assert_eq!(result["imported"], json!(2));
        assert_eq!(result["categoriesCreated"], json!(1));

        // 新环境拥有完整分类与书签
        let cats = categories::list(&new_db).unwrap();
        let names: Vec<&str> = cats
            .iter()
            .filter_map(|c| c["name"].as_str())
            .collect();
        assert!(names.contains(&"开发"), "新环境必须带上源目录树: {names:?}");
        let items = bookmarks::list_all(&new_db).unwrap();
        assert_eq!(items.as_array().map(|list| list.len()), Some(2));

        // 原环境数据完全未被修改
        assert_eq!(bookmarks::list_all(&root_db).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_removes_env_dir_and_registry_but_never_default() {
        let (root, root_db) = temp_root("rollback");
        let (meta, db_handle) = create_empty_env_in(&root, &root_db, "待回滚", None, None).unwrap();
        let env_path = environments::env_dir(&root, &meta.id).unwrap();
        assert!(env_path.join("bookmarks.db").exists());
        // Windows 下必须先释放库句柄，目录才能被删除（与 applyImport 中闭包结束即释放一致）
        drop(db_handle);

        // 与 pub(crate) rollback_created_env 共用同一实现（后者只额外加 ENV_LOCK）
        rollback_created_env_in(&root, &root_db, &meta.id).unwrap();
        assert!(!env_path.exists(), "回滚必须删除物理目录");
        let registry = environments::load_or_init(&root, &root_db).unwrap();
        assert!(registry.find(&meta.id).is_none(), "回滚必须移除注册表记录");

        // 默认环境绝不删除
        assert!(rollback_created_env_in(&root, &root_db, DEFAULT_ENV_ID).is_err());
        let registry = environments::load_or_init(&root, &root_db).unwrap();
        assert!(registry.find(DEFAULT_ENV_ID).is_some());
        assert!(root.join("bookmarks.db").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unique_env_name_appends_sequence() {
        let (root, root_db) = temp_root("unique-name");
        let (_first, _db1) = create_empty_env_in(&root, &root_db, "导入书签", None, None).unwrap();
        let (second, _db2) = create_empty_env_in(&root, &root_db, "导入书签", None, None).unwrap();
        assert_eq!(second.name, "导入书签 (2)");
        let _ = std::fs::remove_dir_all(&root);
    }
}
