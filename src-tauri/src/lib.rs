//! 纯血 Tauri v2 宿主。
//!
//! 架构：
//!   前端 Vue ──invoke("bm_call"/强类型命令)──▶ Rust 通道路由 ──▶ SQLite(WAL)
//!
//! 与旧版的关键差异：
//! - **没有 Node 侧车**，没有 TCP 回环握手，启动不再等待子进程；
//! - **没有 JSON 全量序列化**，持久化统一走 SQLite 事务；
//! - 冷启动只做「打开数据库 + 建 schema」两件本地事，无网络、无 sleep。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State, WindowEvent};

mod db;
mod diagnose;
mod environments;
mod events;
mod hash;
mod inspect;
mod jobs;
mod netcore;
mod paths;
mod pinyin;
mod preview;
mod service;
mod state;
mod threat;
mod util;

use state::AppState;

/// 托盘「退出」时置位，避免关闭事件把退出流程又拦成隐藏。
static QUITTING: AtomicBool = AtomicBool::new(false);

/// 显示并聚焦主窗口（托盘双击 / 再次启动 exe 时复用已渲染好的 WebView）。
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 统一通道入口：前端 `window.api.invoke(channel, ...args)` 的落点。
#[tauri::command]
async fn bm_call(
    channel: String,
    args: Option<Vec<Value>>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    service::dispatch(&state, &channel, &args.unwrap_or_default()).await
}

/// 分页读取书签（首屏首选接口）。
#[tauri::command]
async fn get_bookmarks_paged(
    params: Option<Value>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let db = state.db()?;
    db::bookmarks::list_paged(&db, &params.unwrap_or_else(|| json!({})))
}

/// FTS5 全文检索（中文子串 + 拼音首字母）。
#[tauri::command]
async fn query_fts(
    query: String,
    limit: Option<i64>,
    offset: Option<i64>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let db = state.db()?;
    db::bookmarks::query_fts(
        &db,
        &json!({ "query": query, "limit": limit.unwrap_or(60), "offset": offset.unwrap_or(0) }),
    )
}

/// 首屏书签真正进入 DOM 的时刻（导航开始后的毫秒数）。
#[tauri::command]
async fn boot_render(
    render_ms: f64,
    count: i64,
    bootstrapped: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    Ok(state.record_render(render_ms, count, bootstrapped.unwrap_or(false)))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let boot = Instant::now();
    let boot_epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let app = tauri::Builder::default()
        // 单实例必须最先注册：再次双击 exe 只唤起已有窗口，不再冷启 WebView2
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            bm_call,
            get_bookmarks_paged,
            query_fts,
            boot_render
        ])
        .setup(move |app| {
            let setup_start = boot.elapsed().as_millis() as i64;
            let handle = app.handle().clone();
            match AppState::new(handle, boot_epoch_ms) {
                Ok(state) => {
                    // 注入备份重启回调后再启动一次，保持开机自动备份行为
                    state.set_backup_hook(crate::service::backup::restart_if_enabled);
                    crate::service::backup::restart_if_enabled(&state);
                    state.mark_phase(0, setup_start);
                    state.mark_phase(1, boot.elapsed().as_millis() as i64);
                    // 只打印一个数字：冷启动核心耗时（目录解析 + SQLite 打开 + 迁移检查）
                    eprintln!(
                        "[boot] 数据层就绪 {:?}，库文件 {}",
                        boot.elapsed(),
                        state
                            .db()
                            .map(|db| db.path().to_string_lossy().to_string())
                            .unwrap_or_default()
                    );
                    app.manage(state);
                }
                Err(err) => {
                    eprintln!("[boot] 数据层初始化失败: {err}");
                    return Err(err.into());
                }
            }

            // 托盘常驻：关闭窗口只是隐藏，WebView 与 60 条首屏保持热态；
            // 之后双击 exe 或托盘图标都能做到 <250ms 秒开。
            // 托盘创建失败时不能拦截关闭，否则用户无法退出应用。
            let tray_ready = (|| -> tauri::Result<bool> {
                let show_item = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
                let quit_item = MenuItem::with_id(app, "quit", "退出 BookmarkPro", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&show_item, &quit_item])?;
                let mut tray = TrayIconBuilder::with_id("main")
                    .tooltip("BookmarkPro · 双击恢复窗口")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => show_main_window(app),
                        "quit" => {
                            QUITTING.store(true, Ordering::SeqCst);
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            show_main_window(tray.app_handle());
                        }
                    });
                if let Some(icon) = app.default_window_icon() {
                    tray = tray.icon(icon.clone());
                }
                tray.build(app)?;
                Ok(true)
            })()
            .unwrap_or_else(|err| {
                eprintln!("[tray] 创建托盘失败，关闭窗口将直接退出: {err}");
                false
            });

            if tray_ready {
                if let Some(window) = app.get_webview_window("main") {
                    let win = window.clone();
                    window.on_window_event(move |event| {
                        if let WindowEvent::CloseRequested { api, .. } = event {
                            if QUITTING.load(Ordering::SeqCst) {
                                return;
                            }
                            api.prevent_close();
                            let _ = win.hide();
                        }
                    });
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("启动 Tauri 应用失败");

    if let Some(state) = app.try_state::<AppState>() {
        state.mark_phase(2, boot.elapsed().as_millis() as i64);
    }

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = handle.try_state::<AppState>() {
                state.stop_backup();
            }
        }
    });
}
