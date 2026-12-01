//! 前端事件广播原语。放在 crate 根层，避免 `jobs` 为了发事件反向依赖 `service`。

use serde_json::{json, Value};
use tauri::Emitter;

pub fn emit(app: &tauri::AppHandle, channel: &str, payload: Value) {
    let _ = app.emit("bm:event", json!({ "channel": channel, "payload": payload }));
}
