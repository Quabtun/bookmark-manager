//! 通道分发总入口。
//!
//! 前端仍然只调 `window.api.invoke(channel, ...args)` → `bm_call`，
//! 由这里在 Rust 内部路由；后续新增通道只需加一个分支，前端零改动。

use serde_json::{json, Value};

use crate::state::AppState;

pub mod backup;
pub mod browser_sync;
pub mod classify;
pub mod archive;
pub mod data;
pub mod envs;
pub mod importer;
pub mod io;
pub mod jobs;
pub mod media;
pub mod net;
pub mod netscape;
pub mod reader;
pub mod rich;
pub mod security;
pub mod system;
pub mod vault;
pub mod wayback;
pub mod webdav;

/// 取第 N 个参数（缺省为 null，与 JS 的 `undefined` 语义对齐）。
pub fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Null)
}

/// 业务错误：返回 `{error}` 而不是让 invoke reject（与旧 `safeHandle` 语义一致）。
pub fn as_error(message: &str) -> Value {
    json!({ "error": message })
}

pub async fn dispatch(state: &AppState, channel: &str, args: &[Value]) -> Result<Value, String> {
    if let Some(result) = data::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = jobs::dispatch(state, channel, args) {
        return settle(result);
    }
    if let Some(result) = classify::dispatch(state, channel, args) {
        return settle(result);
    }
    if let Some(result) = net::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = envs::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = backup::dispatch(state, channel, args) {
        return settle(result);
    }
    if let Some(result) = io::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = browser_sync::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = security::dispatch(state, channel, args) {
        return settle(result);
    }
    if let Some(result) = system::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = media::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = reader::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = wayback::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = webdav::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = vault::dispatch(state, channel, args).await {
        return settle(result);
    }
    if let Some(result) = rich::dispatch(state, channel, args).await {
        return settle(result);
    }
    Ok(as_error(&format!("原生后端未实现通道: {channel}")))
}

/// 统一错误收敛：业务失败一律变成 `{ error }`，不让 invoke reject。
/// 旧侧车的 `safeHandle` 就是这个语义，前端大量调用点依赖它。
fn settle(result: Result<Value, String>) -> Result<Value, String> {
    match result {
        Ok(value) => Ok(value),
        Err(err) => Ok(as_error(&err)),
    }
}
