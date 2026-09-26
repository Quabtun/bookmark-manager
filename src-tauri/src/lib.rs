//! Tauri 2 宿主：管理 Node 侧车进程，并把前端 window.api.invoke 转发给它。
//!
//! 架构（分阶段迁移的阶段一 + 阶段二地基）：
//!   前端 Vue  ──invoke("bm_ipc"/"bm_call")──▶  Rust  ──TCP 回环 JSON──▶  Node 侧车（原 Electron 主进程逻辑）
//!   前端 Vue  ◀────────emit("bm:event")─────  Rust  ◀──TCP 回环 JSON───  Node 侧车
//!
//! 阶段二新增：Rust 侧 `Store`（单一写入者 + 内存缓存）与双向 RPC。
//! 前端代码零改动：window.api.invoke / window.api.on 由 src/utils/tauriApi.js 提供，
//! 与 Electron preload 暴露的接口完全一致。
//!
//! 传输层选择 TCP 回环而非匿名管道：后者在部分 Windows 环境下会因管道实例
//! 上限而创建失败（os error 231，「所有的管道范例都在使用中」）。

use std::sync::Arc;

use serde_json::{json, Value};
use tauri::{AppHandle, State};

mod bridge;
mod cmds;
#[cfg(test)]
mod qa_e2e;
// T05-c 端到端：默认开关翻到 all 后的全通道对照、真实数据副本无损往返、
// all/none 终态等价、以及 none 回滚通道可用性。用 --ignored 跑（需真实 Node 宿主）。
#[cfg(test)]
mod qa_t05c;
// T06（批 2）验收：导入/快照恢复复合写通道的语义、分叉根治（原 T05-b tripwire
// 的判据反转转正）、none 回退路径。
#[cfg(test)]
mod qa_batch2;
mod jsonio;
mod models;
mod paths;
mod store;

use bridge::Bridge;
use models::DomainFlags;
use store::Store;

/// 侧车反向调用宿主能力的回执（dialog 结果等）
#[tauri::command]
fn bm_host_result(
    id: u64,
    result: Option<Value>,
    error: Option<String>,
    bridge: State<'_, Bridge>,
) -> Result<(), String> {
    if let Some(tx) = bridge.host.lock().unwrap().remove(&id) {
        let outcome = match error {
            Some(e) => Err(e),
            None => Ok(result.unwrap_or(Value::Null)),
        };
        let _ = tx.send(outcome);
    }
    Ok(())
}

/// 统一入口：先查 Rust 原生分发表，未命中则转发侧车。
///
/// 契约恒定 —— 前端永远只调这一个命令，Rust 内部查表决定「本地执行 / 转发侧车」，
/// 因此后续每一批迁移都只改 `cmds::dispatch`，前端一行都不用动。
#[tauri::command]
async fn bm_call(
    channel: String,
    args: Option<Vec<Value>>,
    bridge: State<'_, Bridge>,
) -> Result<Value, String> {
    let args = args.unwrap_or_default();
    if let Some(outcome) = cmds::dispatch(&bridge.app, &bridge, &bridge.store, &channel, &args) {
        return outcome;
    }
    bridge.call_sidecar(&channel, args).await
}

/// 转发任意 IPC 通道到侧车 —— 前端 window.api.invoke 的落点（保留用于诊断与兜底回滚）
#[tauri::command]
async fn bm_ipc(
    channel: String,
    args: Option<Vec<Value>>,
    bridge: State<'_, Bridge>,
) -> Result<Value, String> {
    bridge.call_sidecar(&channel, args.unwrap_or_default()).await
}

/// 诊断：侧车状态、通道清单与数据层状态
#[tauri::command]
fn bm_status(bridge: State<'_, Bridge>) -> Value {
    let store = &bridge.store;
    json!({
        "channels": bridge.channel_list(),
        "pending": bridge.pending(),
        "rustDomains": store.flags().list(),
        "ownedKinds": store.flags().list(),
        "dataDir": store.data_dir().to_string_lossy(),
        "defaultDataDir": store.default_dir().to_string_lossy()
    })
}

// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            bm_ipc,
            bm_call,
            bm_host_result,
            bm_status
        ])
        .setup(|app| {
            // INV-4：域开关是唯一来源。Rust 读取后把**同一个值**（外加解析后的清单）
            // 通过 Command::env() 传给侧车，双方不可能出现「Rust 接管了但 Node 还在写」。
            let flags = Arc::new(DomainFlags::from_env());
            eprintln!(
                "[tauri] BM_RUST_DOMAINS={} → 接管域 [{}]",
                flags.raw(),
                flags.spec()
            );
            let store = Arc::new(Store::new(flags.as_ref().clone())?);
            eprintln!(
                "[tauri] 数据目录: {}（默认 {}）",
                store.data_dir().display(),
                store.default_dir().display()
            );
            start_bridge_with(app.handle().clone(), store, flags)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("启动 Tauri 应用失败");
}

/// 启动桥（封装到独立函数，便于 setup 的 `?` 错误传播）。
fn start_bridge_with(
    app: AppHandle,
    store: Arc<Store>,
    flags: Arc<DomainFlags>,
) -> Result<(), String> {
    bridge::start_bridge(app, store, flags)
}
