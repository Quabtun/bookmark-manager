//! 宿主 ⇄ Node 侧车的双向 RPC 桥。
//!
//! - **Rust → Node**：`call_sidecar()`（把 `bm_ipc` 里写 `req` 帧的逻辑抽出来复用，
//!   让 Rust 能主动调用侧车的任意通道，例如 favicon / 截图）。
//! - **Node → Rust**：侧车发 `{type:'host', method, params}`，在 `spawn_reader` 里
//!   对 `store.*` 前缀**就地应答**（`host-result` 帧直接回写 socket），
//!   不惊动前端；其余方法仍 `emit('bm:host-request')` 交给前端兑现。
//!
//! 传输层沿用阶段一的 TCP 回环（匿名管道在部分 Windows 环境会创建失败）。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::models::{DomainFlags, Json, ENV_RUST_DOMAINS, ENV_RUST_DOMAINS_OWNED};
use crate::store::Store;

/// 请求 / 宿主回调的兑现器
pub type Resolver = tokio::sync::oneshot::Sender<Result<Value, String>>;

/// 宿主 ⇄ 侧车桥（由 `app.manage()` 托管为全局状态）。
pub struct Bridge {
    /// 侧车连接（TCP 回环）。用 TCP 而非匿名管道：管道在某些 Windows 环境下
    /// 会因句柄/管道实例限制而创建失败（os error 231）。
    pub conn: Arc<Mutex<TcpStream>>,
    /// 前端发起的 IPC 请求（id → 兑现器）
    pub req: Arc<Mutex<HashMap<u64, Resolver>>>,
    /// 侧车反向调用宿主能力（dialog 等；id → 兑现器）
    pub host: Arc<Mutex<HashMap<u64, Resolver>>>,
    /// 请求自增序号
    pub seq: AtomicU64,
    /// 侧车就绪后上报的通道清单
    pub channels: Arc<Mutex<Vec<String>>>,
    /// Rust 存储（单一写入者）
    pub store: Arc<Store>,
    /// 域开关（与侧车同源；T04 起供 `bm_status` / 分发表使用）
    #[allow(dead_code)]
    pub flags: Arc<DomainFlags>,
    /// 应用句柄（用于 emit 事件）
    pub app: AppHandle,
    _child: Arc<Mutex<Child>>,
}

impl Bridge {
    /// Rust → Node：调用侧车的任意通道并等待回执。
    ///
    /// 与 `bm_ipc` 的帧格式完全一致：`{type:'req', id, channel, args}`。
    pub async fn call_sidecar(&self, channel: &str, args: Vec<Json>) -> Result<Json, String> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.req
            .lock()
            .map_err(|e| format!("请求表锁失败: {e}"))?
            .insert(id, tx);

        let frame = json!({
            "type": "req",
            "id": id,
            "channel": channel,
            "args": args
        });
        write_frame(&self.conn, &frame)?;

        match rx.await {
            Ok(outcome) => outcome,
            Err(_) => Err(format!("IPC 无响应：{channel}（侧车可能已退出）")),
        }
    }

    /// 侧车通道清单（诊断用）。
    pub fn channel_list(&self) -> Vec<String> {
        self.channels
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 未完成请求数（诊断用）。
    pub fn pending(&self) -> usize {
        self.req.lock().map(|g| g.len()).unwrap_or(0)
    }
}

/// 向侧车写一帧（持锁写 + flush，保证帧的原子性）。
pub fn write_frame(conn: &Arc<Mutex<TcpStream>>, frame: &Value) -> Result<(), String> {
    let mut guard = conn
        .lock()
        .map_err(|e| format!("侧车连接锁失败: {e}"))?;
    writeln!(guard, "{frame}").map_err(|e| format!("写入侧车失败: {e}"))?;
    guard.flush().map_err(|e| format!("刷新侧车失败: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 侧车定位：优先打包资源目录，其次开发目录
// ---------------------------------------------------------------------------

/// 前端工程根目录（`src-tauri/..`）。
fn frontend_root() -> PathBuf {
    // src-tauri/.. 即前端工程根目录（编译期常量，开发态一定正确）
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 去掉 Windows 的 `\\?\` verbatim 前缀。
///
/// `current_exe()` / `resource_dir()` 在 Windows 上可能返回 `\\?\D:\...`，
/// 这种路径交给 Node 会被当成 UNC 解析并报 `EISDIR: illegal operation on a directory, lstat 'D:'`，
/// 因此传给侧车之前必须还原成普通路径。
fn simplify(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if let Some(unc) = rest.strip_prefix("UNC\\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        return PathBuf::from(rest);
    }
    p.to_path_buf()
}

fn backend_dir(app: &AppHandle) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(res) = app.path().resource_dir() {
        roots.push(simplify(&res));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(simplify(dir));
        }
    }
    let mut candidates = Vec::new();
    for r in roots {
        candidates.push(r.join("backend"));
        candidates.push(r.join("resources").join("backend"));
    }
    candidates.into_iter().find(|p| locate_script(p).is_some())
}

/// 在 backend 目录里找侧车入口：`backend/node-host.mjs` 或 `backend/sidecar/node-host.mjs`
fn locate_script(dir: &Path) -> Option<PathBuf> {
    for rel in [
        Path::new("node-host.mjs"),
        Path::new("sidecar").join("node-host.mjs").as_path(),
    ] {
        let p = dir.join(rel);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

fn resolve_script(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(dir) = backend_dir(app) {
        if let Some(p) = locate_script(&dir) {
            return Ok(p);
        }
    }
    let p = frontend_root().join("sidecar").join("node-host.mjs");
    if p.exists() {
        return Ok(p);
    }
    Err(format!("未找到侧车脚本，已尝试：{}", p.display()))
}

/// 侧车工作目录：打包态用 backend 根目录（内含 package.json / node_modules / electron / sidecar），
/// 开发态用前端工程根目录。
fn resolve_cwd(app: &AppHandle, script: &Path) -> PathBuf {
    if script.starts_with(frontend_root()) {
        return frontend_root();
    }
    backend_dir(app).unwrap_or_else(|| {
        script
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(frontend_root)
    })
}

fn resolve_node(app: &AppHandle) -> String {
    if let Ok(v) = std::env::var("BM_NODE_BIN") {
        if !v.trim().is_empty() {
            return v;
        }
    }
    // 打包态：优先用 backend 目录里自带的便携 Node，保证没有系统 Node 也能跑
    if let Some(dir) = backend_dir(app) {
        let p = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
        if p.exists() {
            return p.to_string_lossy().to_string();
        }
    }
    "node".to_string()
}

// ---------------------------------------------------------------------------
// 启动
// ---------------------------------------------------------------------------

/// 启动侧车并建立双向链路；成功后把 `Bridge` 托管为全局状态。
pub fn start_bridge(
    app: AppHandle,
    store: Arc<Store>,
    flags: Arc<DomainFlags>,
) -> Result<(), String> {
    let script = resolve_script(&app)?;
    let node = resolve_node(&app);
    let cwd = resolve_cwd(&app, &script);

    // 本地回环监听：侧车启动后主动连回来，端口通过环境变量传递
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("创建本地回环监听失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取监听端口失败: {e}"))?
        .port();

    // 注意：不传 --import。侧车入口内部会自行注册 ESM 解析钩子，
    // 这样既避免 Windows 上 --import 需要 file:// URL 的坑，也少一个参数。
    eprintln!(
        "[tauri] 启动侧车: {} {}（回环端口 {}，接管域 [{}]）",
        node,
        script.display(),
        port,
        flags.spec()
    );

    let mut cmd = Command::new(&node);
    cmd.arg(&script)
        .current_dir(&cwd)
        .env("BM_PORT", port.to_string())
        // INV-4：交接范围同源 —— Rust 与侧车读同一个开关值，
        // 并把 Rust 解析后的清单一并传下去，侧车无需自行解析 all/none。
        .env(ENV_RUST_DOMAINS, flags.raw())
        .env(ENV_RUST_DOMAINS_OWNED, flags.spec())
        // 不使用管道：规避 Windows 管道实例上限问题（os error 231）
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW：避免弹出黑色控制台窗口
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动侧车失败（{node}）: {e}"))?;

    // 等待侧车连回（最多 20 秒，避免侧车启动失败时永久阻塞）
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置监听非阻塞失败: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let conn = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    return Err("等待侧车连接超时（20 秒）".to_string());
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    // 关键：Windows 上 accept() 出来的 socket 会继承监听套接字的非阻塞模式，
    // 必须显式改回阻塞，否则读取会立刻返回 WouldBlock 而被误判为连接断开。
    conn.set_nonblocking(false)
        .map_err(|e| format!("设置侧车连接为阻塞失败: {e}"))?;
    let reader_conn = conn
        .try_clone()
        .map_err(|e| format!("克隆侧车连接失败: {e}"))?;

    let req: Arc<Mutex<HashMap<u64, Resolver>>> = Arc::new(Mutex::new(HashMap::new()));
    let host: Arc<Mutex<HashMap<u64, Resolver>>> = Arc::new(Mutex::new(HashMap::new()));
    let channels: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let child = Arc::new(Mutex::new(child));
    let conn = Arc::new(Mutex::new(conn));

    spawn_reader(
        app.clone(),
        reader_conn,
        conn.clone(),
        req.clone(),
        host.clone(),
        channels.clone(),
        store.clone(),
    );

    // 侧车意外退出时唤醒所有等待中的请求，避免前端永久挂起
    let child_wait = child.clone();
    let req_wait = req.clone();
    thread::spawn(move || {
        let mut guard = match child_wait.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        match guard.wait() {
            Ok(st) => eprintln!("[tauri] 侧车进程退出，状态: {st}"),
            Err(e) => eprintln!("[tauri] 等待侧车进程失败: {e}"),
        }
        let mut m = req_wait.lock().unwrap();
        for (_, tx) in m.drain() {
            let _ = tx.send(Err("侧车进程已退出".to_string()));
        }
    });

    app.manage(Bridge {
        conn,
        req,
        host,
        seq: AtomicU64::new(0),
        channels,
        store,
        flags,
        app: app.clone(),
        _child: child,
    });

    Ok(())
}

/// 侧车消息读取线程。
///
/// `host` 帧分流：
/// - `store.*` → 就地应答 `host-result`（不惊动前端）
/// - 其它（dialog.* 等）→ `emit('bm:host-request')`，由前端 `bm_host_result` 兑现
fn spawn_reader<R: Read + Send + 'static>(
    app: AppHandle,
    stream: R,
    conn: Arc<Mutex<TcpStream>>,
    req: Arc<Mutex<HashMap<u64, Resolver>>>,
    _host: Arc<Mutex<HashMap<u64, Resolver>>>,
    channels: Arc<Mutex<Vec<String>>>,
    store: Arc<Store>,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(e) => {
                    eprintln!("[tauri] 读取侧车失败: {e}");
                    break;
                }
            }
            let text = line.trim();
            if text.is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            match msg.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "ready" => {
                    if let Some(arr) = msg.get("channels").and_then(|c| c.as_array()) {
                        let list: Vec<String> = arr
                            .iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect();
                        eprintln!("[tauri] 侧车就绪，已注册 {} 个 IPC 通道", list.len());
                        *channels.lock().unwrap() = list;
                    }
                    let _ = app.emit("bm:sidecar-ready", msg.clone());
                    // 预热已接管域的缓存：后台线程读盘，不阻塞启动
                    let warm_store = store.clone();
                    thread::spawn(move || warm_store.warm());
                }
                "event" => {
                    let _ = app.emit("bm:event", msg.clone());
                }
                "host" => {
                    let id = msg.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
                    let method = msg
                        .get("method")
                        .and_then(|m| m.as_str())
                        .unwrap_or("")
                        .to_string();
                    let params = msg.get("params").cloned().unwrap_or(Value::Null);
                    match crate::cmds::handle_host(&store, &method, &params) {
                        Some(Ok(result)) => {
                            let _ = write_frame(
                                &conn,
                                &json!({ "type": "host-result", "id": id, "result": result }),
                            );
                        }
                        Some(Err(error)) => {
                            eprintln!("[tauri] 宿主方法 {method} 失败: {error}");
                            let _ = write_frame(
                                &conn,
                                &json!({ "type": "host-result", "id": id, "error": error }),
                            );
                        }
                        None => {
                            // 非 store.* 方法：仍由前端兑现（dialog 等必须有真实窗口）
                            let _ = app.emit("bm:host-request", msg.clone());
                        }
                    }
                }
                // Rust 自己发出的 host-result（store.* 就地应答），不会从侧车回流；
                // 这里显式忽略，避免误入「按 id 找请求兑现器」的分支。
                "host-result" => {}
                _ => {
                    if let Some(id) = msg.get("id").and_then(|i| i.as_u64()) {
                        let outcome = match msg.get("ok").and_then(|o| o.as_bool()) {
                            Some(true) => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                            _ => Err(msg
                                .get("error")
                                .and_then(|e| e.as_str())
                                .unwrap_or("侧车返回未知错误")
                                .to_string()),
                        };
                        if let Some(tx) = req.lock().unwrap().remove(&id) {
                            let _ = tx.send(outcome);
                        }
                    }
                }
            }
        }
        eprintln!("[tauri] 侧车连接已断开");
        let mut m = req.lock().unwrap();
        for (_, tx) in m.drain() {
            let _ = tx.send(Err("侧车进程已退出".to_string()));
        }
    });
}
