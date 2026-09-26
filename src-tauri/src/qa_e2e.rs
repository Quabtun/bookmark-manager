//! QA 独立端到端回归（P0-2 / P0-3 / P1-6）。
//!
//! 与 `scripts/verify-phase2.mjs` 的本质区别：**宿主这一侧跑的是真实 Rust 代码**
//! （`cmds::handle_host` → `Store::set` → `jsonio::write_json`），而不是用 Node 模拟的
//! 等价实现。只有这样才能证明「Node 侧写 → Rust 落盘 → Node fs 读回」整条链路无损。
//!
//! 本模块由 QA 添加，仅 `cargo test` 时编译。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cmds;
use crate::models::DomainFlags;
use crate::store::Store;

type ReqTable = Arc<Mutex<HashMap<u64, std::sync::mpsc::Sender<Value>>>>;
type FrameLog = Arc<Mutex<Vec<(String, Value)>>>;

/// 宿主会话：向侧车发 `req` 帧并等待回执；`store.*` 的 `host` 帧由真实 Rust 就地应答。
///
/// `pub(crate)`：T04 的差分用例（cmds::tests）复用它拉起真实侧车，
/// 以便拿 Rust 分发表的返回值和 Node 侧 fs 读做逐字段比对。
pub(crate) struct Host {
    conn: Arc<Mutex<TcpStream>>,
    req: ReqTable,
    seq: AtomicU64,
    frames: FrameLog,
    /// 宿主这一侧**真实**的 `Store`（与 `cmds::handle_host` 用的是同一个实例）。
    ///
    /// 暴露它是为了验证「宿主路径」与「前端复合操作路径」的并发分叉：
    /// 两条路径共用这一个对象，才能真实复现生产形态（只有一把域事务锁）。
    /// 若各自 new 一个 Store，锁就是两把，测出来的分叉是假的。
    store: Arc<Store>,
    /// 侧车 ready 帧上报的通道清单 —— 与 `bm_status.channels` 同源
    /// （T05-b 用它断言新通道 `bm:enrich` 确实注册进了侧车）。
    channels: Vec<String>,
    /// 串行化本模块的用例：`Store::new()` 读进程级环境变量 `BM_USER_DATA`，
    /// 并行执行会互相踩目录。持锁到 Host 析构为止。
    _guard: QaGuard,
    _child: std::process::Child,
}

thread_local! {
    /// 当前线程是否已持有共享锁（`test_env_lock` 是**不可重入**的 `std::sync::Mutex`）。
    static HOLDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `qa_lock()` 的守卫：析构时先清标记再放锁，保证 panic 路径也不会漏解锁。
pub(crate) struct QaGuard(Option<MutexGuard<'static, ()>>);

impl Drop for QaGuard {
    fn drop(&mut self) {
        HOLDING.with(|h| h.set(false));
        drop(self.0.take());
    }
}

/// 本模块用例共用的串行锁。
///
/// 必须用 crate 级共享锁（models::test_env_lock）：
/// 只在本模块内串行的话，仍会与 store::tests 的用例并发 `set_var("BM_USER_DATA")`
/// 互踩数据目录 → 差分用例随机失败（单独跑过、一起跑挂）。
///
/// **不可重入**：`start()` / `start_with()` 内部已持锁到 Host 析构，
/// 调用它们的用例**不得**再自行取锁 —— 同线程二次加锁直接死锁。
///
/// 死锁在 CI 上的表现是「跑十几分钟没有任何输出」，极难定位（QA 实测踩过一次，
/// 三个新用例同时死锁，排查花了 11 分钟）。这里用线程局部标记把它变成
/// **立刻失败的 panic + 明确修法提示**。
fn qa_lock() -> QaGuard {
    if HOLDING.with(|h| h.get()) {
        panic!(
            "qa_lock() 已被当前线程持有，二次加锁必然死锁（models::test_env_lock 不可重入）。\n\
             修法：调用 qa_e2e::start() / start_with() 的用例不要再自行取锁 —— \
             start() 内部已持锁到 Host 析构；只有自己直接 `Store::new` 的用例才需要取锁。"
        );
    }
    HOLDING.with(|h| h.set(true));
    QaGuard(Some(crate::models::test_env_lock()))
}

impl Host {
    /// 宿主这一侧真实的 `Store`（与 `handle_host` 共用同一实例）。
    pub(crate) fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// 侧车 ready 帧上报的通道清单（`bm_status.channels` 同源）。
    ///
    /// 用来断言「新增的侧车通道已注册」：未注册的通道被请求时侧车会直接回
    /// `未注册的 IPC 通道: xxx`，这条断言能在通道名拼错时立刻失败。
    pub(crate) fn channels(&self) -> &[String] {
        &self.channels
    }

    pub(crate) fn ask(&self, channel: &str, args: Vec<Value>) -> Value {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = std::sync::mpsc::channel();
        self.req.lock().unwrap().insert(id, tx);
        let frame = json!({ "type": "req", "id": id, "channel": channel, "args": args });
        {
            let mut g = self.conn.lock().unwrap();
            writeln!(g, "{frame}").expect("写 req 帧失败");
            g.flush().expect("flush 失败");
        }
        rx.recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("通道 {channel} 无响应（超时 60s）"))
    }

    /// 并发发 N 个请求（先把所有帧写完再收响应），用于暴露
    /// 「load → mutate → await save」这个读-改-写序列里的丢更新竞态。
    fn ask_many(&self, channel: &str, arg_lists: Vec<Vec<Value>>) -> Vec<Value> {
        let mut rxs = Vec::with_capacity(arg_lists.len());
        {
            let mut g = self.conn.lock().unwrap();
            for args in &arg_lists {
                let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
                let (tx, rx) = std::sync::mpsc::channel();
                self.req.lock().unwrap().insert(id, tx);
                let frame = json!({ "type": "req", "id": id, "channel": channel, "args": args });
                writeln!(g, "{frame}").expect("写 req 帧失败");
                rxs.push(rx);
            }
            g.flush().expect("flush 失败");
        }
        rxs.iter()
            .map(|rx| {
                rx.recv_timeout(Duration::from_secs(60))
                    .unwrap_or_else(|_| panic!("通道 {channel} 并发请求无响应"))
            })
            .collect()
    }

    fn frames_named(&self, method: &str) -> Vec<Value> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn frame_methods(&self) -> Vec<String> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self._child.kill();
    }
}

pub(crate) fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bm-qa-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn node_bin() -> String {
    if let Ok(v) = std::env::var("BM_NODE_BIN") {
        if !v.trim().is_empty() {
            return v;
        }
    }
    "node".to_string()
}

/// 宿主对 `store.write` 的处理模式。
#[derive(Clone, Copy, PartialEq)]
enum WriteMode {
    /// 走真实 Rust（cmds::handle_host → Store::set → jsonio::write_json）
    Real,
    /// 只回 `{owned:true, ok:true}` 但**不落盘** —— 反证 Node 侧没有 fs 双写
    Sink,
    /// 回 `{owned:true, ok:false}` —— 验证写失败的错误语义
    Fail,
}

pub(crate) fn start(domains: &str, user_data: &Path) -> Host {
    start_with(domains, user_data, WriteMode::Real)
}

fn start_with(domains: &str, user_data: &Path, mode: WriteMode) -> Host {
    // 持 crate 级共享锁到 Host 析构：Store::new() 读进程级环境变量 BM_USER_DATA
    let guard = qa_lock();
    let flags = DomainFlags::from_spec(domains);
    // 必须在 Store::new 之前设置：DataPaths::resolve() 读该变量
    std::env::set_var("BM_USER_DATA", user_data);
    let store = Arc::new(Store::new(flags.clone()).expect("构造 Store 失败"));

    let listener = TcpListener::bind("127.0.0.1:0").expect("监听失败");
    let port = listener.local_addr().unwrap().port();

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap().to_path_buf();
    let script = root.join("sidecar").join("node-host.mjs");
    assert!(script.exists(), "侧车脚本不存在: {}", script.display());

    let child = Command::new(node_bin())
        .arg(&script)
        .current_dir(&root)
        .env("BM_PORT", port.to_string())
        .env("BM_USER_DATA", user_data)
        .env("BM_RUST_DOMAINS", flags.raw())
        .env("BM_RUST_DOMAINS_OWNED", flags.spec())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("启动侧车失败");

    listener.set_nonblocking(true).expect("设置非阻塞失败");
    let deadline = Instant::now() + Duration::from_secs(60);
    let conn = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) => {
                assert!(Instant::now() < deadline, "等待侧车连接超时");
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    conn.set_nonblocking(false).unwrap();
    let conn = Arc::new(Mutex::new(conn));

    let req: ReqTable = Arc::new(Mutex::new(HashMap::new()));
    let frames: FrameLog = Arc::new(Mutex::new(Vec::new()));

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let reader_conn = conn.lock().unwrap().try_clone().unwrap();
    let write_conn = conn.clone();
    let r_req = req.clone();
    let r_frames = frames.clone();
    // 必须在 spawn 之前克隆：下面的闭包是 move，会把 `store` 移进读线程。
    // 保留这一份给 Host，才能让「宿主路径」和「前端复合操作」共用同一个 Store
    // —— 生产形态只有一个 Store、只有一把域事务锁，各自 new 会测出假的分叉。
    let host_store = Arc::clone(&store);

    thread::spawn(move || {
        let mut reader = BufReader::new(reader_conn);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => break,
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
                    let _ = ready_tx.send(msg.clone());
                }
                "host" => {
                    let id = msg.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
                    let method = msg
                        .get("method")
                        .and_then(|m| m.as_str())
                        .unwrap_or("")
                        .to_string();
                    let params = msg.get("params").cloned().unwrap_or(Value::Null);
                    r_frames
                        .lock()
                        .unwrap()
                        .push((method.clone(), params.clone()));
                    let out = match mode {
                        WriteMode::Sink if method == "store.write" => {
                            // 只应答、不落盘 —— 用于反证 Node 侧没有 fs 双写
                            json!({ "type":"host-result","id":id,"result":{"owned":true,"ok":true} })
                        }
                        WriteMode::Fail if method == "store.write" => {
                            // 模拟 Rust 写盘失败
                            json!({ "type":"host-result","id":id,"result":{"owned":true,"ok":false} })
                        }
                        _ => match cmds::handle_host(&store, &method, &params) {
                            Some(Ok(result)) => {
                                json!({ "type":"host-result","id":id,"result":result })
                            }
                            Some(Err(error)) => {
                                json!({ "type":"host-result","id":id,"error":error })
                            }
                            // 非 store.*（dialog 等）：模拟用户取消
                            None => json!({
                                "type":"host-result","id":id,
                                "result":{"canceled":true,"filePaths":[]}
                            }),
                        },
                    };
                    let mut g = write_conn.lock().unwrap();
                    let _ = writeln!(g, "{out}");
                    let _ = g.flush();
                }
                _ => {
                    if let Some(id) = msg.get("id").and_then(|i| i.as_u64()) {
                        if let Some(tx) = r_req.lock().unwrap().remove(&id) {
                            let _ = tx.send(msg.clone());
                        }
                    }
                }
            }
        }
    });

    let ready: Value = ready_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("侧车未上报 ready");
    let channels = ready
        .get("channels")
        .and_then(|list| list.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    Host {
        conn,
        req,
        seq: AtomicU64::new(0),
        frames,
        channels,
        store: host_store,
        _guard: guard,
        _child: child,
    }
}

/// 真实数据里的「大整数」基准值（13216312592000000，f64 可精确表示）。
const BIG: u64 = 13216312592000000;

fn sample_bookmarks(n: usize) -> Value {
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        items.push(json!({
            "id": format!("bm-{i}"),
            "url": format!("https://example.com/{i}"),
            "title": format!("示例 {i}"),
            "description": "",
            "categoryId": "cat-dev",
            "manualCategoryId": "cat-dev",
            "manualSet": false,
            "autoCategorySuggested": null,
            "tags": ["a","b"],
            "notes": "",
            "favicon": null,
            "previewHash": null,
            "status": "unknown",
            "statusCheckedAt": null,
            "geo": { "country": "CN", "city": "Beijing", "asn": BIG },
            "whois": { "registrar": "Test", "expiry": null },
            "openCount": i,
            "lastOpenedAt": null,
            "screenshot": null,
            "recycled": false,
            "recycledAt": null,
            "readStatus": null,
            "archived": false,
            "pinned": false,
            // 注意：> 2^53 的整数在 JS 侧只能以 f64 表示（步长 2），
            // 因此这里用 +2i 保证是 f64 可精确表示的值，避免把「JS 数值模型的固有
            // 精度」误判成产品 Bug。真实数据里的 13216312592000000 本身就是偶数。
            "createdAt": BIG + 2 * i as u64,
            "addedAt": BIG + 2 * i as u64
        }));
    }
    Value::Array(items)
}

/// 首个差异点摘要（避免断言失败时打印上百 KB 的 JSON）。
fn first_diff(expected: &Value, actual: &Value) -> String {
    match (expected, actual) {
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return format!("数组长度 {} != {}", a.len(), b.len());
            }
            for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                if x != y {
                    return format!("[{i}] {}", first_diff(x, y));
                }
            }
            "数组逐项相等（不应出现）".to_string()
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a {
                match b.get(k) {
                    None => return format!(".{k} 缺失（期望 {v}）"),
                    Some(w) if w != v => return format!(".{k} 期望 {v} 实际 {w}"),
                    _ => {}
                }
            }
            for k in b.keys() {
                if !a.contains_key(k) {
                    return format!(".{k} 多出（值 {}）", b[k]);
                }
            }
            "对象逐键相等（不应出现）".to_string()
        }
        _ => format!("期望 {expected} 实际 {actual}"),
    }
}

fn leftovers(dir: &Path, needle: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.contains(needle))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 用例
// ---------------------------------------------------------------------------

/// P0-2 + P0-3：三域交接时，Node 的写必须全部改道 host 帧（零 fs 双写），
/// 且经**真实 Rust** 落盘后无损。
#[test]
fn e2e_owned_domains_roundtrip_via_real_rust() {
    let dir = temp_dir("owned");
    let host = start("bookmarks,categories,settings", &dir);

    // ---- bookmarks：996 条 ----
    let bookmarks = sample_bookmarks(996);
    let r = host.ask("bm:save", vec![bookmarks.clone()]);
    assert_eq!(r["ok"], json!(true), "bm:save 失败: {r}");
    assert_eq!(r["result"], json!(true), "bm:save 返回值异常: {r}");

    let writes = host.frames_named("store.write");
    assert!(
        !writes.is_empty(),
        "必须产生 store.write host 帧，实际帧: {:?}",
        host.frame_methods()
    );
    assert_eq!(writes[0]["kind"], json!("bookmarks"));

    // Node fs 读回（loadBookmarks 保持 fs 读）
    let r = host.ask("bm:list", vec![]);
    assert_eq!(r["ok"], json!(true), "bm:list 失败: {r}");
    let back = r["result"].clone();
    assert_eq!(back.as_array().map(|a| a.len()), Some(996), "读回条数不对");
    assert!(
        back == bookmarks,
        "bookmarks 往返后必须逐字段深度相等 — 首个差异: {}",
        first_diff(&bookmarks, &back)
    );

    // 大整数必须由真实 Rust 落成整数（不是 …0.0 / …e15）
    let on_disk = std::fs::read_to_string(dir.join("bookmarks.json")).expect("读盘失败");
    assert!(
        on_disk.contains("13216312592000000"),
        "磁盘上大整数被改写: {}",
        &on_disk[..on_disk.len().min(400)]
    );
    assert!(
        !on_disk.contains("13216312592000000.0") && !on_disk.contains("1.3216312592"),
        "磁盘上大整数被写成浮点: {}",
        &on_disk[..on_disk.len().min(400)]
    );
    assert!(back[0]["createdAt"].is_u64(), "createdAt 必须是 u64");

    // ---- settings：7 个未知键 ----
    let settings = json!({
        "theme": "dark",
        "lockEnabled": true,
        "lockPassword": "p@ss",
        "organizer": { "layout": "grid" },
        "workspaces": [1, 2, 3],
        "smartFolders": { "x": true },
        "currentWorkspace": "w1",
        "customAccentColor": "#ff0000",
        "previewCacheLimitMB": 512
    });
    let r = host.ask("settings:save", vec![settings.clone()]);
    assert_eq!(r["ok"], json!(true), "settings:save 失败: {r}");

    let disk_settings_raw =
        std::fs::read_to_string(dir.join("settings.json")).expect("读 settings 失败");
    let disk_settings: Value =
        serde_json::from_str(&disk_settings_raw).expect("settings.json 必须是合法 JSON");
    for key in [
        "lockEnabled",
        "lockPassword",
        "organizer",
        "workspaces",
        "smartFolders",
        "currentWorkspace",
        "customAccentColor",
    ] {
        assert_eq!(
            disk_settings.get(key),
            settings.get(key),
            "未知键 {key} 未原样保留（Rust 落盘后）"
        );
    }

    let r = host.ask("settings:get", vec![]);
    let got = r["result"].clone();
    assert_eq!(got["previewCacheLimitMB"], json!(512));
    assert_eq!(got["autoCheckUpdate"], json!(true), "默认值必须补齐");

    // ---- categories：manual / origin ----
    let cats = json!([
        { "id": "cat-dev", "name": "开发", "icon": "💻", "color": "#3563ff", "order": 0, "parentId": null, "tags": ["GitHub"], "manual": true, "origin": "imported" },
        { "id": "cat-x", "name": "自定义", "icon": "📁", "color": "#64748b", "order": 1, "parentId": null, "tags": ["t"] }
    ]);
    let r = host.ask("cat:save", vec![cats.clone()]);
    assert_eq!(r["ok"], json!(true), "cat:save 失败: {r}");
    let r = host.ask("cat:list", vec![]);
    let got_cats = r["result"].clone();
    assert_eq!(got_cats[0]["manual"], json!(true), "分类 extra 键 manual 丢失");
    assert_eq!(got_cats[0]["origin"], json!("imported"), "分类 extra 键 origin 丢失");

    // ---- bm:add 单次写 → 立即可读 ----
    let r = host.ask(
        "bm:add",
        vec![json!({ "url": "https://qa.example.com/", "title": "QA 新增" })],
    );
    assert_eq!(r["ok"], json!(true), "bm:add 失败: {r}");
    let added_id = r["result"]["id"].clone();
    assert!(added_id.is_string(), "bm:add 未返回 id: {r}");
    let r = host.ask("bm:list", vec![]);
    assert_eq!(
        r["result"].as_array().map(|a| a.len()),
        Some(997),
        "bm:add 后应可读到 997 条"
    );
    assert!(
        r["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == added_id),
        "新增记录未落盘"
    );

    // ---- 原子写：无 .tmp-* 残留 ----
    let tmp = leftovers(&dir, ".tmp-");
    assert!(tmp.is_empty(), "原子写残留临时文件: {tmp:?}");

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

/// P0-2 / P0-4：未接管域（none）时不得产生任何 store.write host 帧 —— 零双写。
#[test]
fn e2e_none_domains_never_touch_host() {
    let dir = temp_dir("none");
    let host = start("none", &dir);

    let bookmarks = sample_bookmarks(50);
    let r = host.ask("bm:save", vec![bookmarks.clone()]);
    assert_eq!(r["ok"], json!(true), "bm:save 失败: {r}");
    assert!(
        host.frames_named("store.write").is_empty(),
        "未接管时不得产生 store.write host 帧，实际: {:?}",
        host.frame_methods()
    );
    assert!(
        dir.join("bookmarks.json").exists(),
        "未接管时必须由 Node fs 写出"
    );
    let r = host.ask("bm:list", vec![]);
    assert!(
        r["result"] == bookmarks,
        "未接管时读回必须深度相等 — 首个差异: {}",
        first_diff(&bookmarks, &r["result"])
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

/// P0-2（决定性反证）：三域交接时宿主「应答但不落盘」，则磁盘上**不得**出现文件。
/// 若 Node 侧仍偷偷 fs 写了一遍，文件就会出现 —— 双写即刻暴露。
#[test]
fn e2e_owned_mode_node_does_not_write_fs() {
    let dir = temp_dir("nodoublewrite");
    let host = start_with("bookmarks,categories,settings", &dir, WriteMode::Sink);

    let r = host.ask("bm:save", vec![sample_bookmarks(20)]);
    assert_eq!(r["ok"], json!(true), "bm:save 失败: {r}");
    assert!(
        !host.frames_named("store.write").is_empty(),
        "交接模式下必须发 store.write host 帧"
    );
    assert!(
        !dir.join("bookmarks.json").exists(),
        "宿主未落盘但文件出现了 → Node 侧存在 fs 双写！"
    );

    let r = host.ask("cat:save", vec![json!([{ "id": "c1", "name": "n" }])]);
    assert_eq!(r["ok"], json!(true), "cat:save 失败: {r}");
    assert!(
        !dir.join("categories.json").exists(),
        "宿主未落盘但 categories.json 出现了 → Node 侧存在 fs 双写！"
    );

    let r = host.ask("settings:save", vec![json!({ "theme": "dark" })]);
    assert_eq!(r["ok"], json!(true), "settings:save 失败: {r}");
    assert!(
        !dir.join("settings.json").exists(),
        "宿主未落盘但 settings.json 出现了 → Node 侧存在 fs 双写！"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

/// P1-6：Rust 写盘失败时，IPC 必须返回 `{error: msg}`（invoke 不 reject），
/// 因为前端业务代码没有 catch —— reject 会静默失效。
#[test]
fn e2e_write_failure_returns_error_value_not_reject() {
    let dir = temp_dir("writefail");
    let host = start_with("bookmarks", &dir, WriteMode::Fail);

    let r = host.ask("bm:save", vec![sample_bookmarks(3)]);
    // 通道本身必须应答成功（不是 reject / 不是无响应）
    assert_eq!(r["ok"], json!(true), "bm:save 不应 reject: {r}");
    let err = r["result"]["error"]
        .as_str()
        .unwrap_or("<无 error 字段>")
        .to_string();
    assert!(
        !err.is_empty() && err != "<无 error 字段>",
        "写失败必须返回 {{error:'...'}}，实际: {r}"
    );
    assert!(
        err.contains("Rust 写入失败"),
        "错误信息应包含来源说明，实际: {err}"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

/// P1-6：数据文件损坏时，必须备份为 `.corrupt-<ts>` 并回退到 fallback，
/// 而不是崩溃或静默清空用户数据。
#[test]
fn e2e_corrupt_file_is_backed_up_not_silently_dropped() {
    let dir = temp_dir("corrupt");
    std::fs::write(
        dir.join("bookmarks.json"),
        "{ 这不是合法 JSON ][,,",
    )
    .expect("写入损坏文件失败");

    let host = start("bookmarks,categories,settings", &dir);
    let r = host.ask("bm:list", vec![]);
    assert_eq!(r["ok"], json!(true), "bm:list 不应失败: {r}");
    assert_eq!(
        r["result"].as_array().map(|a| a.len()),
        Some(0),
        "损坏文件应回退为空列表，实际: {}",
        r["result"]
    );
    let backups = leftovers(&dir, ".corrupt-");
    assert!(
        !backups.is_empty(),
        "损坏文件必须备份为 .corrupt-<ts>，目录内容: {:?}",
        std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string())).collect::<Vec<_>>())
            .unwrap_or_default()
    );

    // 损坏后仍能正常写入并读回（不因单点失败卡死）
    let r = host.ask("bm:save", vec![sample_bookmarks(2)]);
    assert_eq!(r["ok"], json!(true), "损坏后应仍可写: {r}");
    let r = host.ask("bm:list", vec![]);
    assert_eq!(
        r["result"].as_array().map(|a| a.len()),
        Some(2),
        "损坏恢复后写入必须可读"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

/// P1-6：切换自定义 dataDir 后，Rust 与 Node 必须指向**同一个**目录。
#[test]
fn e2e_data_dir_switch_is_synced_to_rust() {
    let dir = temp_dir("dirswitch");
    let host = start("bookmarks,categories,settings", &dir);

    let custom = dir.join("custom-data");

    let r = host.ask(
        "dataDir:set",
        vec![json!(custom.to_string_lossy().replace('\\', "/"))],
    );
    assert_eq!(r["result"]["ok"], json!(true), "dataDir:set 失败: {r}");

    // Rust 侧当前目录必须已同步：直接校验 store.setDataDir 的 host 帧
    let set_dirs = host.frames_named("store.setDataDir");
    assert!(
        !set_dirs.is_empty(),
        "切换 dataDir 必须向 Rust 同步（store.setDataDir），实际帧: {:?}",
        host.frame_methods()
    );
    assert!(
        set_dirs[0]["path"]
            .as_str()
            .unwrap_or("")
            .contains("custom-data"),
        "同步给 Rust 的路径不含 custom-data: {}",
        set_dirs[0]
    );

    // 切目录后写入：文件必须落在**新**目录（由 Rust 写）
    let r = host.ask("bm:save", vec![sample_bookmarks(3)]);
    assert_eq!(r["ok"], json!(true), "切目录后 bm:save 失败: {r}");
    assert!(
        custom.join("bookmarks.json").exists(),
        "切目录后 bookmarks.json 必须落在自定义目录（Rust 写）"
    );
    let r = host.ask("bm:list", vec![]);
    assert_eq!(
        r["result"].as_array().map(|a| a.len()),
        Some(3),
        "切目录后 Node 必须能读到新目录的数据 → 两侧同目录"
    );
    // 默认目录下的指针文件必须记录 dataDir
    let pointer_raw =
        std::fs::read_to_string(dir.join("settings.json")).expect("默认目录指针文件缺失");
    assert!(
        pointer_raw.contains("custom-data"),
        "默认目录 settings.json 未记录 dataDir: {pointer_raw}"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}


// ---------------------------------------------------------------------------
// 并发读-改-写竞态探测（QA 独立设计）
// ---------------------------------------------------------------------------

/// 并发对 N 条不同书签做 `bm:update`，检查是否有更新被静默丢弃。
///
/// 背景：本批把 `saveXxx()` 改成 async 后，`load → mutate → await save` 这个
/// 读-改-写序列里出现了一个 yield 点。若两个请求在此交错，后写的会覆盖
/// 先写的（读到的都是同一份旧快照）→ **丢更新**。
fn concurrent_update_probe(mode_label: &str, domains: &str) -> usize {
    let dir = temp_dir(&format!("race-{}", mode_label.replace('/', "-")));
    let host = start(domains, &dir);

    // 种子：20 条书签
    host.ask("bm:save", vec![sample_bookmarks(20)]);

    // 并发 20 个 bm:update，各改一条不同的书签
    let mut arg_lists = Vec::new();
    for i in 0..20usize {
        arg_lists.push(vec![
            json!(format!("bm-{i}")),
            json!({ "notes": format!("updated-{i}") }),
        ]);
    }
    let replies = host.ask_many("bm:update", arg_lists);
    for (i, r) in replies.iter().enumerate() {
        assert_eq!(r["ok"], json!(true), "[{mode_label}] bm:update#{i} 失败: {r}");
    }

    // 读回，统计有多少条 notes 真的落盘了
    let r = host.ask("bm:list", vec![]);
    let list = r["result"].as_array().expect("bm:list 未返回数组");
    let applied = list
        .iter()
        .filter(|b| {
            let id = b["id"].as_str().unwrap_or("");
            let want = id.strip_prefix("bm-").unwrap_or("");
            b["notes"].as_str().unwrap_or("") == format!("updated-{want}")
        })
        .count();

    println!(
        "[QA race probe] mode={mode_label} 期望落盘 20 条，实际 {applied} 条"
    );
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
    applied
}

/// 阶段一基线（BM_RUST_DOMAINS=none）：写是同步的，读-改-写不会交错 → 20 条全落盘。
#[test]
fn concurrent_updates_all_persisted_none_mode() {
    let n = concurrent_update_probe("none", "none");
    assert_eq!(n, 20, "阶段一基线下并发更新必须全部落盘");
}

/// 【QA 发现的 BLOCKER】交接模式下并发更新会静默丢失。
///
/// 复现：20 个并发 bm:update 各改一条书签；owned 模式只落盘 2 条。
/// 本用例目前是红的 —— 它就是这个 Bug 的可执行证据。修复后应转绿。
#[test]
fn concurrent_updates_all_persisted_owned_mode() {
    let n = concurrent_update_probe("owned", "bookmarks,categories,settings");
    assert_eq!(n, 20, "交接模式下并发更新被静默丢弃（只落盘 {n}/20）");
}

/// 对照组：与上面完全相同的 20 个更新，但**串行**发出。
/// 若串行能 20/20、并发只有 2/20，即可确认是「await 引入的 yield 点导致
/// 读-改-写交错」，而不是测试宿主本身的问题。
#[test]
fn sequential_updates_all_persisted_owned_mode_control() {
    let dir = temp_dir("seq-control");
    let host = start("bookmarks,categories,settings", &dir);
    host.ask("bm:save", vec![sample_bookmarks(20)]);

    for i in 0..20usize {
        let r = host.ask(
            "bm:update",
            vec![json!(format!("bm-{i}")), json!({ "notes": format!("updated-{i}") })],
        );
        assert_eq!(r["ok"], json!(true), "串行 bm:update#{i} 失败: {r}");
    }

    let r = host.ask("bm:list", vec![]);
    let list = r["result"].as_array().expect("bm:list 未返回数组");
    let applied = list
        .iter()
        .filter(|b| {
            let id = b["id"].as_str().unwrap_or("");
            let want = id.strip_prefix("bm-").unwrap_or("");
            b["notes"].as_str().unwrap_or("") == format!("updated-{want}")
        })
        .count();
    println!("[QA control] owned 串行：期望 20，实际 {applied}");
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(applied, 20, "对照组：串行更新必须全部落盘");
}

// ---------------------------------------------------------------------------
// Round-2 差分验证：Rust normalize() 必须逐字等价于 Node 的 loadXxx()
//
// 工程师用自己写的单元测试断言了 spread_merge 的行为；但真正的验收标准是
// 「与 Node 侧真实实现等价」。这里直接拉取 Rust 的 store.read（归一化结果）
// 与 Node 的 settings:get / cat:list 做深度比对。
// ---------------------------------------------------------------------------

fn rust_view(store: &Arc<Store>, kind: crate::models::Kind) -> Value {
    let params = json!({ "kind": kind.as_str() });
    match crate::cmds::handle_host(store, "store.read", &params) {
        Some(Ok(v)) => v["data"].clone(),
        other => panic!("store.read({}) 失败: {:?}", kind.as_str(), other),
    }
}

#[test]
fn differential_rust_normalize_equals_node_load_settings() {
    let dir = temp_dir("diff-settings");
    let host = start("bookmarks,categories,settings", &dir);
    // 注意：start() 内部构造的 Store 与这里会话共用同一个 Arc<Store>，
    // 需要再单独构造一个只读 view（同目录、同缓存起点）。
    std::env::set_var("BM_USER_DATA", &dir);
    let view = Arc::new(Store::new(DomainFlags::from_spec("settings")).unwrap());

    // 一组「专打合并语义」的 fixtures
    let cases: Vec<(&str, Value)> = vec![
        (
            "backup 只有 enabled → 浅覆盖，不得补回 intervalMinutes/dir",
            json!({ "backup": { "enabled": true } }),
        ),
        (
            "whois 只有 onlineFallback:false → 浅覆盖",
            json!({ "whois": { "onlineFallback": false } }),
        ),
        (
            "proxy 部分键 → 深一层合并（默认键保留）",
            json!({ "proxy": { "host": "127.0.0.1", "port": "8080" } }),
        ),
        (
            "proxy 为 null → Node 那行 { ...DEFAULT.proxy, ...(s.proxy||{}) } 会恢复默认",
            json!({ "proxy": null }),
        ),
        (
            "geoip 为 null → 恢复默认",
            json!({ "geoip": null }),
        ),
        (
            "defaultBrowser 为字符串（类型不一致）→ spread 直接覆盖",
            json!({ "defaultBrowser": "not-an-object" }),
        ),
        (
            "autoValidate 部分键 → 深一层合并",
            json!({ "autoValidate": { "onStartup": true } }),
        ),
        (
            "未知键 + 嵌套未知对象必须原样保留",
            json!({
                "lockPassword": "p@ss",
                "organizer": { "layout": "grid", "nested": { "deep": [1, 2, 3] } },
                "workspaces": [1, 2, 3],
                "theme": null
            }),
        ),
        (
            "空对象 → 全部默认值",
            json!({}),
        ),
        (
            "数组值不得被深合并（spread 语义：整体覆盖）",
            json!({ "workspaces": ["a"], "backup": { "dir": "/tmp" } }),
        ),
    ];

    let mut failures = Vec::new();
    for (label, fixture) in cases {
        // 落盘
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_string_pretty(&fixture).unwrap(),
        )
        .expect("写 fixture 失败");
        // Rust 归一化视图（每次重新构造 Store 以清空缓存）
        let view = Arc::new(Store::new(DomainFlags::from_spec("settings")).unwrap());
        let r = rust_view(&view, crate::models::Kind::Settings);
        // Node 侧视图
        let n = host.ask("settings:get", vec![])["result"].clone();
        if r != n {
            failures.push(format!(
                "  ✗ {label}\n     Rust: {}\n     Node: {}",
                serde_json::to_string(&r).unwrap_or_default(),
                serde_json::to_string(&n).unwrap_or_default()
            ));
        }
    }
    let _ = view;
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "Rust 归一化与 Node loadSettings() 不等价（{} 处）：\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn differential_rust_normalize_equals_node_load_categories() {
    let dir = temp_dir("diff-categories");
    let host = start("categories", &dir);

    let cases: Vec<(&str, Value)> = vec![
        (
            "缺 tags → 补预设",
            json!([{ "id": "cat-dev", "name": "开发" }]),
        ),
        (
            "tags 为空数组 → JS 里 [] 是真值，不得被覆盖",
            json!([{ "id": "cat-dev", "tags": [] }]),
        ),
        (
            "tags 为 null → 补预设",
            json!([{ "id": "cat-dev", "tags": null }]),
        ),
        (
            "tags 为 false / 0 / 空串 → JS 假值，补预设",
            json!([
                { "id": "cat-dev", "tags": false },
                { "id": "cat-design", "tags": 0 },
                { "id": "cat-study", "tags": "" }
            ]),
        ),
        (
            "已有 tags → 不得被覆盖；额外键 manual/origin 保留",
            json!([{ "id": "cat-dev", "tags": ["t"], "manual": true, "origin": "imported" }]),
        ),
        (
            "非默认 id 且缺 tags → 补空数组（无预设）",
            json!([{ "id": "cat-custom", "name": "x" }]),
        ),
        (
            "空 legitimate 数组 → 尊重用户清空选择，返回空数组而非默认分类",
            json!([]),
        ),
    ];

    let mut failures = Vec::new();
    for (label, fixture) in cases {
        std::fs::write(
            dir.join("categories.json"),
            serde_json::to_string_pretty(&fixture).unwrap(),
        )
        .expect("写 fixture 失败");
        let view = Arc::new(Store::new(DomainFlags::from_spec("categories")).unwrap());
        let r = rust_view(&view, crate::models::Kind::Categories);
        let n = host.ask("cat:list", vec![])["result"].clone();
        if r != n {
            failures.push(format!(
                "  ✗ {label}\n     Rust: {}\n     Node: {}",
                serde_json::to_string(&r).unwrap_or_default(),
                serde_json::to_string(&n).unwrap_or_default()
            ));
        }
    }
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "Rust 归一化与 Node loadCategories() 不等价（{} 处）：\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Round-2 压力/死锁 smoke：混合并发写。若 AsyncMutex 实现有死锁，
/// 这里会以「60s 无响应」的形式挂住并 panic。
#[test]
fn stress_concurrent_mixed_writes_no_deadlock_no_loss() {
    let dir = temp_dir("stress");
    let host = start("bookmarks,categories,settings", &dir);
    host.ask("bm:save", vec![sample_bookmarks(30)]);

    // 混合：并发 bm:update + bm:add + settings:save
    let mut arg_lists = Vec::new();
    for i in 0..30usize {
        arg_lists.push(vec![
            json!(format!("bm-{i}")),
            json!({ "notes": format!("u-{i}") }),
        ]);
    }
    let replies = host.ask_many("bm:update", arg_lists);
    for (i, r) in replies.iter().enumerate() {
        assert_eq!(r["ok"], json!(true), "stress bm:update#{i} 失败: {r}");
    }
    let mut adds = Vec::new();
    for i in 0..10usize {
        adds.push(vec![json!({ "url": format!("https://s.example.com/{i}"), "title": format!("s{i}") })]);
    }
    let add_replies = host.ask_many("bm:add", adds);
    for (i, r) in add_replies.iter().enumerate() {
        assert_eq!(r["ok"], json!(true), "stress bm:add#{i} 失败（可能死锁）: {r}");
    }

    let r = host.ask("bm:list", vec![]);
    let list = r["result"].as_array().expect("bm:list 未返回数组");
    let updated = list
        .iter()
        .filter(|b| {
            let id = b["id"].as_str().unwrap_or("");
            let want = id.strip_prefix("bm-").unwrap_or("");
            b["notes"].as_str().unwrap_or("") == format!("u-{want}")
        })
        .count();
    println!("[QA stress] 并发 bm:update 落盘 {updated}/30，bm:list 总数 {}", list.len());
    assert_eq!(updated, 30, "应力测试下并发更新不得丢");
    assert!(list.len() >= 40, "新增书签必须落盘，实际 {}", list.len());
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// T04 复验（QA 独立设计）
// ---------------------------------------------------------------------------

/// 判断某开关下、某通道是「Rust 就地执行」还是「转发侧车」。
fn routed(store: &Arc<Store>, channel: &str) -> &'static str {
    match crate::cmds::dispatch_store(store, channel, &[]) {
        Some(_) => "Rust",
        None => "forward",
    }
}

/// T04 门控矩阵：`none` / `bookmarks` / `bookmarks,categories,settings` / `all`。
/// 覆盖工程师未断言的 `all` 与「部分接管」的差异。
#[test]
fn t04_gating_matrix_all_vs_partial() {
    // 必须持 crate 级共享锁：`Store::new()` 读进程级 `BM_USER_DATA`，
    // 与 store.rs / cmds.rs 的用例并发 set_var 会互踩目录（与 env_guard 同源）。
    // 这条用例原先漏了锁，单跑能过、全量跑随机挂 —— 与之前 25/25 flaky 同源。
    let _guard = qa_lock();
    let dir = temp_dir("t04-gate");
    std::env::set_var("BM_USER_DATA", &dir);

    let matrix: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "none",
            vec![
                ("bm:list", "forward"),
                ("cat:list", "forward"),
                ("settings:get", "forward"),
                ("dataDir:get", "forward"),
            ],
        ),
        (
            "bookmarks",
            vec![
                ("bm:list", "Rust"),
                ("cat:list", "forward"),
                ("settings:get", "forward"),
                ("dataDir:get", "forward"),
            ],
        ),
        (
            "bookmarks,categories,settings",
            vec![
                ("bm:list", "Rust"),
                ("cat:list", "Rust"),
                ("settings:get", "Rust"),
                ("dataDir:get", "Rust"),
            ],
        ),
        (
            "all",
            vec![
                ("bm:list", "Rust"),
                ("cat:list", "Rust"),
                ("settings:get", "Rust"),
                ("dataDir:get", "Rust"),
            ],
        ),
    ];

    let mut failures = Vec::new();
    for (spec, expect) in matrix {
        let store = Arc::new(Store::new(DomainFlags::from_spec(spec)).unwrap());
        for (channel, want) in expect {
            let got = routed(&store, channel);
            if got != want {
                failures.push(format!(
                    "  ✗ 开关[{spec}] 通道 {channel}: 期望 {want}，实际 {got}"
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "T04 门控矩阵不符：\n{}", failures.join("\n"));
}

/// T04 引入读缓存后的行为变化（记录事实，不是断言对错）。
///
/// **前置认识（第一版写错后查出来的，务必保留）**：
/// `Host::ask()` 发出的是 `req` 帧，由 **Node 侧 ipc.js** 应答，走 `loadXxx()` 的 fs 读，
/// **永远碰不到 Rust 读缓存**。T04 的缓存只在
/// **前端 `bm_call` → `lib.rs::bm_call` → `cmds::dispatch_store`** 这条路上生效。
/// 所以验证缓存必须直接调分发表；经由侧车问 `settings:get` 只能验证 Node 的 fs 读
/// （第一版就是错在这里：拿到 light 就误判成缓存失效）。
///
/// 因此本用例断言四件事：
/// 1. 前端路径 + 已接管：外部改盘后读到的仍是缓存值（**阶段一语义已变**）。
/// 2. 磁盘确实被改成了 light —— 反证，排除「外部写入没生效」导致的误判。
/// 3. 切换 dataDir 会清空缓存并重新读盘 —— 证明失效通道存在，不是永久失真。
/// 4. 开关 `none` 时前端路径一律转发（`None`），与阶段一逐字一致。
#[test]
fn t04_external_file_edit_visibility_is_documented() {
    let _guard = qa_lock();
    let dir = temp_dir("t04-stale");
    std::env::set_var("BM_USER_DATA", &dir);

    // 走前端路径：bm_call → cmds::dispatch_store
    let frontend_read = |s: &Arc<Store>| match crate::cmds::dispatch_store(s, "settings:get", &[])
    {
        Some(Ok(v)) => v["theme"].clone(),
        other => panic!("已接管时 settings:get 应由 Rust 应答，实际 {other:?}"),
    };

    // ---- 已接管：Rust 缓存应答 → 外部改盘本次运行内不可见 ----
    {
        let store = Arc::new(
            Store::new(DomainFlags::from_spec("bookmarks,categories,settings")).unwrap(),
        );
        store
            .set(crate::models::Kind::Settings, json!({ "theme": "dark" }))
            .unwrap();
        assert_eq!(
            frontend_read(&store),
            json!("dark"),
            "接管后首次读应为 dark"
        );

        // 进程外部直接改盘
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_string_pretty(&json!({ "theme": "light" })).unwrap(),
        )
        .unwrap();

        // 反证：磁盘上真的是 light，否则「读回 dark」只说明外部写入没生效，本用例就失去意义
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            on_disk["theme"],
            json!("light"),
            "外部改盘必须真的落到磁盘上，否则本用例无法区分「缓存未失效」与「外部写入失败」"
        );

        let after = frontend_read(&store);
        println!("[QA T04] 前端路径（已接管）：外部改盘前 dark → 改盘后 {after}（缓存未失效）");
        assert_eq!(
            after,
            json!("dark"),
            "接管后由 Rust 缓存应答，外部改盘本次运行内不可见（若此断言开始失败，说明改了缓存失效策略，需同步更新文档）"
        );

        // 失效通道：切 dataDir 会 clear 缓存 → 下次读重新读盘（store.rs::set_data_dir）
        let dir2 = temp_dir("t04-stale-2");
        store
            .set_data_dir(&dir2.to_string_lossy().replace('\\', "/"))
            .unwrap();
        std::fs::write(
            dir2.join("settings.json"),
            serde_json::to_string_pretty(&json!({ "theme": "light" })).unwrap(),
        )
        .unwrap();
        assert_eq!(
            frontend_read(&store),
            json!("light"),
            "切换 dataDir 必须清空缓存并重新读盘，否则会跨目录串数据"
        );
        let _ = std::fs::remove_dir_all(&dir2);
    }

    // ---- 开关 none：前端路径一律转发，语义与阶段一一致 ----
    {
        let store = Arc::new(Store::new(DomainFlags::from_spec("none")).unwrap());
        for ch in ["bm:list", "cat:list", "settings:get", "dataDir:get"] {
            assert!(
                crate::cmds::dispatch_store(&store, ch, &[]).is_none(),
                "开关 none 时 {ch} 必须返回 None 转发侧车，与阶段一逐字一致"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// 侧车内部通道（`req` 帧 → ipc.js）**不走** Rust 读缓存，永远读 fs。
///
/// 这条把上面用例踩过的坑钉死：T04 的加速只覆盖前端 `bm_call` 路径，
/// Node 侧 `loadXxx()` 仍是每次 fs 读。若以后有人把 `settings:get` 也接到 Rust 缓存上，
/// 而 Node 还在 fs 读，两侧会出现「同一次会话内同一通道两个答案」的分叉。
///
/// ⚠️ 不要在这里再取 `qa_lock()`：`start()` 内部已经持锁到 Host 析构，
/// 而 `models::test_env_lock()` 是**不可重入**的 `std::sync::Mutex`，同线程二次加锁直接死锁。
#[test]
fn t04_sidecar_path_still_reads_fs_not_rust_cache() {
    let dir = temp_dir("t04-sidecar-fs");

    // 已接管 + 侧车路径：外部改盘必须**立刻**可见（证明侧车读的是 fs，不是 Rust 缓存）
    let host = start("bookmarks,categories,settings", &dir);
    host.ask("settings:save", vec![json!({ "theme": "dark" })]);
    let before = host.ask("settings:get", vec![])["result"]["theme"].clone();
    std::fs::write(
        dir.join("settings.json"),
        serde_json::to_string_pretty(&json!({ "theme": "light" })).unwrap(),
    )
    .unwrap();
    let after = host.ask("settings:get", vec![])["result"]["theme"].clone();
    println!("[QA T04] 侧车路径（已接管）：外部改盘前 {before} → 改盘后 {after}（读 fs，非 Rust 缓存）");
    assert_eq!(before, json!("dark"));
    assert_eq!(
        after,
        json!("light"),
        "侧车内部通道由 ipc.js 应答、走 fs 读；外部改盘应立刻可见"
    );
    drop(host);

    let _ = std::fs::remove_dir_all(&dir);
}

/// T04 新增 `dataDir:get` 分支后，工程师三个用例没覆盖的组合：**已接管 + 自定义 dataDir**。
///
/// 风险点：`dataDir:get` 的 `current` 来自 Rust `DataPaths::current()`，Node 侧来自
/// `store.js::getDataDir()`。切换目录后 Rust **只能**靠 `syncDataDirToHost` 知道新目录；
/// 漏同步的后果不是「显示错」，而是 **Rust 继续往旧目录写** —— 前端 `dataDir:get` 报新目录，
/// 数据却落在旧目录，属于静默数据错位（比断言失败更难发现）。
///
/// 所以这里不比对元数据，直接查**数据落在哪个目录**。
///
/// ⚠️ 不要在这里取 `qa_lock()`：`start()` 内部已持锁，二次加锁会死锁（锁不可重入）。
#[test]
fn t04_data_dir_switch_lands_writes_in_new_dir_owned_mode() {
    let default_dir = temp_dir("t04-dd-default");
    let custom_dir = temp_dir("t04-dd-custom");
    let custom = custom_dir.to_string_lossy().replace('\\', "/");

    let host = start("bookmarks,categories,settings", &default_dir);
    let r = host.ask("dataDir:set", vec![json!(custom)]);
    println!("[QA T04] dataDir:set → {}", r["result"]);
    assert_eq!(r["result"]["ok"], json!(true), "dataDir:set 应成功：{r}");

    // 已接管 → 由 Rust 落盘。写入必须出现在**新**目录
    let payload = json!([{
        "id": "bm-moved",
        "url": "https://example.com/moved",
        "title": "搬家验证"
    }]);
    let saved = host.ask("bm:save", vec![payload]);
    assert!(saved["error"].is_null(), "bm:save 失败：{saved}");

    let in_custom = custom_dir.join("bookmarks.json");
    let in_default = default_dir.join("bookmarks.json");
    assert!(in_custom.exists(), "Rust 必须写到新目录：{}", in_custom.display());
    let moved: Value =
        serde_json::from_str(&std::fs::read_to_string(&in_custom).unwrap()).unwrap();
    assert_eq!(moved[0]["id"], json!("bm-moved"));
    if in_default.exists() {
        let old: Value =
            serde_json::from_str(&std::fs::read_to_string(&in_default).unwrap()).unwrap();
        assert_ne!(
            old[0]["id"],
            json!("bm-moved"),
            "旧目录不得再收到数据：Rust 没有跟随 dataDir 切换（syncDataDirToHost 漏了）"
        );
    }

    // dataDir:get：Rust 分支（前端路径）与 Node 侧必须指向同一目录
    let node_view = host.ask("dataDir:get", vec![])["result"].clone();
    let store = Arc::new(
        Store::new(DomainFlags::from_spec("bookmarks,categories,settings")).unwrap(),
    );
    let rust_view = match crate::cmds::dispatch_store(&store, "dataDir:get", &[]) {
        Some(Ok(v)) => v,
        other => panic!("已接管时 dataDir:get 应由 Rust 应答，实际 {other:?}"),
    };
    // 只比「是不是同一个目录」，不比字符串形式（两侧对分隔符的写法可能不同）
    let norm = |v: &Value| v.as_str().unwrap_or("").replace('\\', "/");
    println!(
        "[QA T04] dataDir:get  Rust.current={}  Node.current={}",
        norm(&rust_view["current"]),
        norm(&node_view["current"])
    );
    assert_eq!(
        norm(&rust_view["current"]),
        norm(&node_view["current"]),
        "Rust 与 Node 的当前数据目录必须一致"
    );
    assert_eq!(
        norm(&rust_view["default"]),
        norm(&node_view["default"]),
        "Rust 与 Node 的默认数据目录必须一致"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&default_dir);
    let _ = std::fs::remove_dir_all(&custom_dir);
}

/// 用**真实量级**数据（996 条书签 / 7 个未知设置键 / `manual`+`origin` 分类 / 大整数）
/// 走**生产写入链路**（Node `bm:save` → host 帧 → Rust `Store::set` → `jsonio::write_json` 落盘），
/// 再比对「Rust 侧读（前端路径 `dispatch_store`）」与「Node 侧 fs 读」是否逐字段一致。
///
/// 与工程师 `t04_readonly_handlers_equal_node_fs_reads` 的差别（补他没做的两处）：
/// 1. 他是用 `std::fs::write` **绕过生产写路径**直接落盘；这里让数据真的过 Rust 写盘器，
///    覆盖 `jsonio::write_json` 的序列化差异（缩进 / 数字格式 / 键序）。
/// 2. 他用量级 50；这里用 996，贴近真实数据规模。
///
/// ⚠️ 不要在这里取 `qa_lock()`：`start()` 内部已持锁，二次加锁会死锁（锁不可重入）。
#[test]
fn t04_production_write_path_matches_node_fs_read_real_profile() {
    let dir = temp_dir("t04-real");
    let host = start("bookmarks,categories,settings", &dir);

    // ---- 生产写链路：Node 侧 save* → Rust 落盘 ----
    let bookmarks = sample_bookmarks(996);
    let saved = host.ask("bm:save", vec![bookmarks.clone()]);
    assert!(saved["error"].is_null(), "bm:save 失败：{saved}");

    let cats = json!([
        { "id": "cat-dev", "name": "开发", "manual": true, "origin": "imported" },
        { "id": "cat-x", "name": "自定义", "tags": ["t"] }
    ]);
    let cs = host.ask("cat:save", vec![cats]);
    assert!(cs["error"].is_null(), "cat:save 失败：{cs}");

    let settings = json!({
        "theme": "ocean",
        "lockEnabled": true,
        "lockPassword": "p@ss",
        "organizer": { "layout": "grid" },
        "workspaces": [1, 2, 3],
        "smartFolders": { "x": true },
        "currentWorkspace": "w1",
        "customAccentColor": "#ff0000",
        "bigInt": BIG,
        "geoip": { "cityMmdbPath": "D:/x.mmdb" }
    });
    let ss = host.ask("settings:save", vec![settings.clone()]);
    assert!(ss["error"].is_null(), "settings:save 失败：{ss}");

    // ---- 两侧独立读，逐字段比对 ----
    let mut failures: Vec<String> = Vec::new();
    for channel in ["bm:list", "cat:list", "settings:get"] {
        // 每次用全新 Store：缓存为空 → 走「读盘 → 归一化」，与生产冷启动一致
        let store = Arc::new(
            Store::new(DomainFlags::from_spec("bookmarks,categories,settings")).unwrap(),
        );
        let rust_v = match crate::cmds::dispatch_store(&store, channel, &[]) {
            Some(Ok(v)) => v,
            other => {
                failures.push(format!("  ✗ {channel}: Rust 返回非预期 {other:?}"));
                continue;
            }
        };
        let node_v = host.ask(channel, vec![])["result"].clone();
        if rust_v != node_v {
            failures.push(format!(
                "  ✗ {channel} 不一致，首个差异：{}",
                first_diff(&rust_v, &node_v)
            ));
        }
    }

    // ---- 数据保真：大整数 / 未知键 / manual / origin ----
    let store = Arc::new(
        Store::new(DomainFlags::from_spec("bookmarks,categories,settings")).unwrap(),
    );
    let bm = crate::cmds::dispatch_store(&store, "bm:list", &[])
        .unwrap()
        .unwrap();
    assert_eq!(bm.as_array().map(|a| a.len()), Some(996), "996 条书签必须全部保住");
    assert!(
        bm[0]["createdAt"].is_u64(),
        "大整数必须保真为 u64，实际：{}",
        bm[0]["createdAt"]
    );
    let on_disk = std::fs::read_to_string(dir.join("bookmarks.json")).unwrap();
    assert!(
        !on_disk.contains("13216312592000000.0"),
        "磁盘上大整数不得写成 …0.0（f64 精度丢失）"
    );

    let cats_r = crate::cmds::dispatch_store(&store, "cat:list", &[])
        .unwrap()
        .unwrap();
    assert_eq!(cats_r[0]["manual"], json!(true), "分类额外键 manual 必须保留");
    assert_eq!(cats_r[0]["origin"], json!("imported"), "分类额外键 origin 必须保留");

    let st = crate::cmds::dispatch_store(&store, "settings:get", &[])
        .unwrap()
        .unwrap();
    for key in [
        "lockEnabled",
        "lockPassword",
        "organizer",
        "workspaces",
        "smartFolders",
        "currentWorkspace",
        "customAccentColor",
    ] {
        assert_eq!(
            st.get(key),
            settings.get(key),
            "未知设置键 {key} 必须原样保留"
        );
    }
    assert!(st["bigInt"].is_u64(), "设置里的大整数必须保真为 u64");

    drop(host);
    assert!(
        failures.is_empty(),
        "生产写路径下 Rust 读与 Node fs 读不一致（{} 处）：\n{}",
        failures.len(),
        failures.join("\n")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// T05-a 并发正确性探针 —— 补工程师点名留下的缺口。
///
/// 他的差分（`t05_write_channels_match_node`）是**单通道、串行**执行的，
/// 只证明「语义等价」，**不证明并发正确**。这条验并发下是否丢更新。
///
/// 先验判断（读代码得出，必须实测确认）：
/// `owned_write` 的读-改-写是 `store.get()` → 纯计算 → `store.set()`，
/// 而 `store.get/set` 里的锁都是**用完即放**（store.rs:145 / store.rs:162），
/// **没有任何锁跨越「读 → 改 → 写」这一段**。所以 cmds.rs:80 那句
/// 「读-改-写在临界区内一次完成，天然原子」在代码层面并不成立。
///
/// 若这条用例失败，说明并发下会丢更新 —— **与第 1 轮 B1 同一形状**，
/// 只是这次 Node 侧的 `withDomainTx` 不在路径上（这些通道已不转发侧车），救不了。
#[test]
fn t05a_concurrent_writes_are_atomic() {
    let _guard = qa_lock();
    let dir = temp_dir("t05a-conc");
    std::env::set_var("BM_USER_DATA", &dir);
    let store = Arc::new(Store::new(DomainFlags::from_spec("bookmarks")).unwrap());

    let total = 100usize;
    let deletes = 20usize;
    let seed: Vec<Value> = (0..total)
        .map(|i| {
            json!({
                "id": format!("bm-{i}"),
                "url": format!("https://example.com/{i}"),
                "title": format!("t{i}")
            })
        })
        .collect();
    store
        .set(crate::models::Kind::Bookmarks, Value::Array(seed.clone()))
        .unwrap();

    // ---- 对照组：串行跑同样 20 次删除 ----
    // 没有这一组，别人可以反驳「是 bm:delete 本身就坏了，不是并发」。
    // 串行必须 20/20 全过，才能把并发组的失败归因到「缺少序列化」。
    {
        store
            .set(crate::models::Kind::Bookmarks, Value::Array(seed.clone()))
            .unwrap();
        for i in 0..deletes {
            let r = crate::cmds::dispatch_store(
                &store,
                "bm:delete",
                &[json!(format!("bm-{i}"))],
            );
            assert!(
                matches!(r, Some(Ok(_))),
                "串行 bm:delete 第 {i} 次失败：{r:?}"
            );
        }
        let serial_left = store
            .get(crate::models::Kind::Bookmarks)
            .unwrap()
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        println!("[QA T05-a] 对照组：串行 {deletes} 次删除 → 剩 {serial_left} 条");
        assert_eq!(
            serial_left,
            total - deletes,
            "串行必须 20/20 全过；否则并发组的失败不能归因到并发"
        );
    }

    // ---- 实验组：并发跑同样 20 次删除 ----
    store
        .set(crate::models::Kind::Bookmarks, Value::Array(seed.clone()))
        .unwrap();
    // N 个线程并发各删一条：每条 bm:delete 都是「读全量 → 按 id 过滤 → 回写全量」
    let barrier = Arc::new(std::sync::Barrier::new(deletes));
    let handles: Vec<_> = (0..deletes)
        .map(|i| {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                b.wait(); // 尽量对齐起跑，放大碰撞概率
                crate::cmds::dispatch_store(&s, "bm:delete", &[json!(format!("bm-{i}"))])
            })
        })
        .collect();

    let mut errs: Vec<String> = Vec::new();
    for h in handles {
        match h.join() {
            Ok(Some(Err(e))) => errs.push(e),
            Ok(None) => errs.push("bm:delete 返回 None（未接管？）".to_string()),
            Ok(Some(Ok(_))) => {}
            Err(_) => errs.push("线程 panic".to_string()),
        }
    }
    assert!(errs.is_empty(), "并发 bm:delete 不应报错：{errs:?}");

    let after = store.get(crate::models::Kind::Bookmarks).unwrap();
    let got = after.as_array().map(|a| a.len()).unwrap_or(0);
    // 实际生效的删除次数 = total - got；丢更新 = 应生效(deletes) - 实际生效
    let applied = total.saturating_sub(got);
    let lost = deletes.saturating_sub(applied);
    println!(
        "[QA T05-a] 实验组：{deletes} 线程并发 bm:delete → 剩 {got} 条（期望 {})，实际生效 {applied} 次，丢更新 {lost} 次",
        total - deletes
    );

    // 磁盘必须与缓存一致（INV-2），且同样是 80 条
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("bookmarks.json")).unwrap())
            .unwrap();
    let disk_len = on_disk.as_array().map(|a| a.len()).unwrap_or(0);
    println!("[QA T05-a] 磁盘上 {disk_len} 条（INV-2 磁盘==缓存）");

    assert_eq!(
        got,
        total - deletes,
        "{deletes} 次并发删除必须全部生效；实际只生效 {applied} 次，丢更新 {lost} 次 \
         （根因：store.get/set 的锁用完即放，没有锁跨越读-改-写；见 cmds.rs:190/195）"
    );
    assert_eq!(disk_len, total - deletes, "磁盘必须与缓存一致");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 证明「Node 未迁移复合通道」与「Rust 原生复合通道」的**锁不相交**（T05-b 后仍存活的分叉）。
///
/// ## 为什么必须换掉原来驱动 `bm:update` 的写法
/// T05-a 时本用例用 `bm:update` 代表「Node 侧路径」，因为当时它确实还由 Node 处理。
/// **T05-b 把 `bm:add` / `bm:update` / `bm:updateBatch` 迁到了 Rust**，生产形态下
/// `bm_call('bm:update')` 直接命中 `cmds::dispatch_store`，Node 同名 handler **不再执行**。
/// 继续用 `bm:update` 驱动，测的就是一条生产上已经死的路径 —— 结论会失真。
///
/// 本轮改用 **`snap:restore`**：它是 T05-b 之后**仍未迁移**、生产上**仍然活跃**的
/// Node 复合通道（读全量 → 改 → 写全量），形态与 `io:import*` / `classify:apply` 同类。
///
/// ## 分叉的形状（两把锁在两个进程里，互不知情）
/// - **Rust 原生复合通道**：`owned_write` 持 `store.lock_domain(kind)` 跨越「读 → 改 → 写」。
/// - **Node 未迁移复合通道**：`safeHandleTx` 持 **Node 进程内** 的 `AsyncMutex`，
///   末端 `saveBookmarks()` → `store.write` 一次宿主 RPC。`store.write` **不拿 Rust 的域事务锁**
///   （store.rs 顶部文档明确禁止 —— `std::sync::Mutex` 不可重入，复合操作持锁期间再调会自锁）。
///
/// 于是：**Rust↔Rust 串行、Node↔Node 串行，但 Rust↔Node 完全不串行**。
/// 又因为 Node 侧读的是 fs、Rust 侧读的是缓存，同一域存在两个互相看不见的临界区。
///
/// ## 判据（确定性，不依赖时序）
/// 测试线程持有 Rust 域事务锁期间：
/// - `snap:restore`（Node 复合）**仍能完成，且改动真的落盘** ⇒ 它绕过了 Rust 那把锁；
/// - `bm:delete`（Rust 复合）**被阻塞** ⇒ 它确实需要那把锁。
///
/// 两者同时成立 ⇒ 两类临界区可互相覆盖，是**实测确认**而非「理论上」。
///
/// ## 可达性
/// 默认 `BM_RUST_DOMAINS=none` 下不可达（Rust 不接管，所有写都走 Node 那把锁，自洽）。
/// 文档 `docs/TAURI_MIGRATION.md:137` 已记为「翻转开关前需处理」，本用例为该结论留证。
#[test]
#[ignore] // 记录已知分叉，不是回归失败；翻转域开关前根治后才应转绿
fn t05b_host_path_fork_is_real() {
    let dir = temp_dir("t05b-fork");
    let host = start("bookmarks", &dir);
    let store = Arc::clone(host.store());

    let seed: Vec<Value> = (0..100)
        .map(|i| {
            json!({
                "id": format!("bm-{i}"),
                "url": format!("https://example.com/{i}"),
                "title": format!("t{i}"),
                "categoryId": "cat-0"
            })
        })
        .collect();
    let saved = host.ask("bm:save", vec![Value::Array(seed.clone())]);
    assert_eq!(saved["result"], json!(true), "播种失败：{saved}");

    // 造一个可观察的改动目标：把 bm-0 的分类改成 cat-9，稍后由 snap:restore 还原回 cat-0
    let snap = host.ask("snap:create", vec![Value::Array(seed), json!({ "name": "qa", "kind": "manual" })]);
    // 注意：ask 返回的是整帧 `{"id":..,"ok":..,"result":..}`，业务值在 `result` 里
    let snap_id = snap
        .get("result")
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("snap:create 未返回 id：{snap}"))
        .to_string();
    println!("[QA T05-b 分叉] 快照 {snap_id} 已建");

    let moved = crate::cmds::dispatch_store(
        &store,
        "bm:update",
        &[json!("bm-0"), json!({ "categoryId": "cat-9" })],
    );
    let moved = moved.expect("owned=bookmarks 时 bm:update 必须由 Rust 处理");
    assert!(
        moved.as_ref().map(|v| v["error"].is_null()).unwrap_or(false),
        "Rust 侧 bm:update 失败：{moved:?}"
    );
    let cat_now = |s: &Arc<crate::store::Store>| -> String {
        s.get(crate::models::Kind::Bookmarks)
            .unwrap()
            .as_array()
            .and_then(|a| a.first())
            .and_then(|b| b.get("categoryId"))
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string()
    };
    assert_eq!(cat_now(&store), "cat-9", "前置改动未生效，后续判据无意义");

    // ---- 测试线程持有 Rust 域事务锁 ----
    let guard = store
        .lock_domain(crate::models::Kind::Bookmarks)
        .expect("取域事务锁失败");

    // A. Node 未迁移复合通道：主线程直接问即可（判据是「能不能过锁」而非时序）。
    let restored = host.ask("snap:restore", vec![json!(snap_id)]);
    let restored_value = restored["result"].clone();
    let node_label = if restored_value["error"].is_null() {
        format!("完成 {restored_value}")
    } else {
        format!("异常 {restored_value}")
    };
    println!("[QA T05-b 分叉] 持锁期间 → Node 复合通道(snap:restore): {node_label}");
    assert!(
        restored_value["error"].is_null(),
        "Node 复合通道只拿 Node 进程内的 AsyncMutex，拿不到 Rust 的域事务锁，\
         持锁期间应仍能完成。若它也被阻塞，说明两侧锁已打通、分叉已根治 —— 应更新本用例与结论"
    );
    // 关键：不只是「调用返回了」，而是**改动真的落盘了** —— 证明写确实绕过了 Rust 那把锁
    assert_eq!(
        cat_now(&store),
        "cat-0",
        "持锁期间 Node 复合通道的写必须真的落盘；若没落盘，本用例证明不了分叉"
    );

    // B. Rust 原生复合通道：另一线程发起，持锁期间应被阻塞。
    //    注意不能把 `host` 传进线程 —— Host 持有 `MutexGuard`，不是 Send。
    let (tx_rust, rx_rust) = std::sync::mpsc::channel();
    let st = Arc::clone(&store);
    let handle = std::thread::spawn(move || {
        let r = crate::cmds::dispatch_store(&st, "bm:delete", &[json!("bm-1")]);
        let _ = tx_rust.send(r);
    });

    let rust_done = rx_rust.recv_timeout(Duration::from_secs(2));
    println!(
        "[QA T05-b 分叉] 持锁期间 → Rust 复合通道(bm:delete): {}",
        if rust_done.is_ok() { "完成" } else { "阻塞" }
    );
    assert!(
        rust_done.is_err(),
        "Rust 复合通道必须持域事务锁，持锁期间应被阻塞。\
         若它完成了，说明锁没有跨越整个复合操作 —— T05-a 的并发 bug 又回来了"
    );

    drop(guard); // 放锁，让被阻塞的 B 跑完
    assert!(
        rx_rust.recv_timeout(Duration::from_secs(5)).is_ok(),
        "放锁后 bm:delete 应能立即完成（否则是死锁，不是串行化）"
    );
    let _ = handle.join();

    // 放锁后 B 必须能跑完，且两条路径的改动都应生效：还原回 cat-0 + 删掉 bm-1
    let final_list = store.get(crate::models::Kind::Bookmarks).unwrap();
    let arr = final_list.as_array().unwrap();
    println!(
        "[QA T05-b 分叉] 放锁后：剩 {} 条（还原 1 条 + 原生删 1 条，均无损时 99）",
        arr.len()
    );
    assert_eq!(arr.len(), 99, "放锁后两条路径的改动都应生效");
    assert_eq!(
        arr.first().and_then(|b| b.get("categoryId")).and_then(|v| v.as_str()),
        Some("cat-0"),
        "Node 侧的还原不能被 Rust 侧的删除覆盖"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// `bm:updateBatch` 的**语义**在 Rust 原生路径与 Node 路径下必须逐字段一致（T05-b 差分）。
///
/// 工程师在 T05-b 里改了 Node 侧 `bm:updateBatch` 的富化分组：
/// 旧实现「按 url 反查第一条」，同一 url 命中多条时只有一条拿到 favicon；
/// 新实现改成 `idsByUrl: Map<url, ids[]>`，与 Rust 侧 `bm_update_batch` 的分组方式对齐。
/// 他明确要求确认**这不是回归**，且 Electron 路径（`BM_RUST_DOMAINS=none`）也会受影响。
///
/// 本用例的做法：同一份种子 + 同一组输入，分别在
/// - `owned=none`      → `Host::ask` 打到 Node handler（生产未接管时的真实路径，也是 Electron 路径）
/// - `owned=bookmarks` → `cmds::dispatch_store` 打到 Rust（生产接管后的真实路径）
/// 下各跑一次，读回磁盘 JSON 逐字段比对。
///
/// 覆盖两组被点名的语义：
/// 1. `categoryId: null` + `_isManual: true` → JS 里 `null !== undefined` 为真，
///    因此**必须**写出 `manualCategoryId: null, manualSet: true`（而不是跳过）；
/// 2. 多条同 url → 富化分组必须覆盖每一条（`idsByUrl` 语义，而不是「反查第一条」）。
///
/// 归一化说明：两次运行的 `updatedAt` 是各自 `Date.now()` / `now_millis()`，必然不同，
/// 比对前剔除该字段；其余字段（含键的存在性、null 与缺失的区别）一律严格比对。
#[test]
fn t05b_update_batch_semantics_match_node_owned_vs_none() {
    // 同一份种子：两条路径都用 host.ask("bm:save") 播种，保证唯一变量是 updateBatch 的处理器
    let seed: Vec<Value> = (0..6)
        .map(|i| {
            json!({
                "id": format!("bm-{i}"),
                "url": format!("https://example.com/{i}"),
                "title": format!("t{i}"),
                "categoryId": "cat-0",
                "createdAt": 13216312592000000u64
            })
        })
        .collect();

    // items 覆盖：① 两条改成同一个新 url（idsByUrl 分组）
    //            ② categoryId: null + _isManual（JS null !== undefined）
    //            ③ categoryId 有值但**不带** _isManual（不应写 manual*）
    //            ④ 非法 url（应整项跳过，且不计入 count）
    //            ⑤ 白名单外字段 id / createdAt（必须被过滤）
    //            ⑥ _isManual 自身不得落盘
    let items = json!([
        { "id": "bm-0", "data": { "url": "https://shared.example/x", "_isManual": true } },
        { "id": "bm-1", "data": { "url": "https://shared.example/x", "_isManual": true } },
        { "id": "bm-2", "data": { "categoryId": null, "_isManual": true } },
        { "id": "bm-3", "data": { "categoryId": "cat-7" } },
        { "id": "bm-4", "data": { "url": "javascript:alert(1)" } },
        { "id": "bm-5", "data": { "id": "hack", "createdAt": 1, "title": "改过了" } },
        { "id": "not-exist", "data": { "title": "不存在" } }
    ]);

    // ---- 路径 A：owned=none → Node handler（Electron 路径同理） ----
    let dir_a = temp_dir("t05b-ub-node");
    let (a_count, a_disk) = {
        let host = start("none", &dir_a);
        let s = host.ask("bm:save", vec![Value::Array(seed.clone())]);
        assert_eq!(s["result"], json!(true), "A 播种失败：{s}");
        let r = host.ask("bm:updateBatch", vec![items.clone()]);
        // ask 返回整帧，业务值在 `result` 里（Rust 侧 dispatch_store 直接返回业务值）
        let r_value = r["result"].clone();
        println!("[QA T05-b updateBatch] Node 路径返回 {r_value}");
        let count = r_value.get("count").and_then(|v| v.as_u64());
        let raw = std::fs::read_to_string(dir_a.join("bookmarks.json"))
            .expect("A 侧 bookmarks.json 应存在");
        let disk: Value = serde_json::from_str(&raw).expect("A 侧 JSON 解析失败");
        (count, disk)
    }; // host 在此 drop，释放 crate 级环境锁，才能起第二个 Host

    // ---- 路径 B：owned=bookmarks → Rust 原生 ----
    let dir_b = temp_dir("t05b-ub-rust");
    let (b_count, b_disk) = {
        let host = start("bookmarks", &dir_b);
        let store = Arc::clone(host.store());
        let s = host.ask("bm:save", vec![Value::Array(seed.clone())]);
        assert_eq!(s["result"], json!(true), "B 播种失败：{s}");
        let dispatched = crate::cmds::dispatch_store(&store, "bm:updateBatch", &[items.clone()]);
        assert!(
            dispatched.is_some(),
            "owned=bookmarks 时 bm:updateBatch 必须由 Rust 处理"
        );
        let r = dispatched.unwrap().expect("Rust 侧 dispatch 出错");
        println!("[QA T05-b updateBatch] Rust 路径返回 {r}");
        let count = r.get("count").and_then(|v| v.as_u64());
        let raw = std::fs::read_to_string(dir_b.join("bookmarks.json"))
            .expect("B 侧 bookmarks.json 应存在");
        let disk: Value = serde_json::from_str(&raw).expect("B 侧 JSON 解析失败");
        (count, disk)
    };

    // ---- 1) count 必须一致，且等于「合法且命中的条目数」= 5 ----
    //   bm-0 / bm-1 / bm-2 / bm-3 / bm-5 命中且合法；bm-4 非法 url 跳过；
    //   not-exist 找不到跳过。bm-5 虽然带了白名单外的 id/createdAt，但 title 合法 → 仍计数。
    assert_eq!(a_count, Some(5), "Node 路径 count 不符：{a_count:?}");
    assert_eq!(b_count, Some(5), "Rust 路径 count 不符：{b_count:?}");

    // ---- 2) 逐字段比对落盘结果（剔除 updatedAt） ----
    let strip = |v: &Value| -> Value {
        match v {
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|item| match item {
                        Value::Object(m) => Value::Object(
                            m.iter()
                                .filter(|(k, _)| k.as_str() != "updatedAt")
                                .map(|(k, w)| (k.clone(), w.clone()))
                                .collect(),
                        ),
                        other => other.clone(),
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    };
    let a_norm = strip(&a_disk);
    let b_norm = strip(&b_disk);
    if a_norm != b_norm {
        panic!(
            "bm:updateBatch 的 Rust 路径与 Node 路径落盘结果不一致：{}",
            first_diff(&a_norm, &b_norm)
        );
    }
    println!("[QA T05-b updateBatch] Rust 与 Node 落盘结果逐字段一致");

    // ---- 3) 两组被点名的语义，各自钉住绝对值（不依赖两条路径互比） ----
    let list = b_norm.as_array().unwrap();
    let by_id = |id: &str| -> Value {
        list.iter()
            .find(|b| b.get("id").and_then(|v| v.as_str()) == Some(id))
            .unwrap_or_else(|| panic!("找不到 {id}"))
            .clone()
    };

    // (a) categoryId: null + _isManual → 必须写出 manualCategoryId: null + manualSet: true
    let bm2 = by_id("bm-2");
    assert_eq!(
        bm2.get("manualCategoryId"),
        Some(&Value::Null),
        "categoryId:null + _isManual 时，JS 的 `null !== undefined` 为真，\
         必须写出 manualCategoryId:null（写漏了就是与 Node 语义不一致）：{bm2}"
    );
    assert_eq!(bm2.get("manualSet"), Some(&json!(true)), "manualSet 必须为 true：{bm2}");

    // (b) categoryId 有值但不带 _isManual → 不得写 manual*
    let bm3 = by_id("bm-3");
    assert_eq!(bm3.get("categoryId"), Some(&json!("cat-7")), "categoryId 应更新：{bm3}");
    assert!(
        bm3.get("manualCategoryId").is_none() && bm3.get("manualSet").is_none(),
        "不带 _isManual 时不得写 manual* 字段：{bm3}"
    );

    // (c) idsByUrl 语义：bm-0 与 bm-1 都改成了同一个新 url，两条都必须生效
    assert_eq!(
        by_id("bm-0").get("url"),
        Some(&json!("https://shared.example/x")),
        "bm-0 的 url 应已更新"
    );
    assert_eq!(
        by_id("bm-1").get("url"),
        Some(&json!("https://shared.example/x")),
        "bm-1 的 url 应已更新 —— 同 url 多条必须**都**命中，\
         这是 `idsByUrl` 相对旧「反查第一条」的差别所在"
    );

    // (d) 非法 url 整项跳过：bm-4 原样不动
    assert_eq!(
        by_id("bm-4").get("url"),
        Some(&json!("https://example.com/4")),
        "非法 url 的条目必须整项跳过（url 与 title 都不变）：{}",
        by_id("bm-4")
    );

    // (e) 白名单外字段被过滤：id / createdAt 不得被覆盖
    assert_eq!(by_id("bm-5").get("id"), Some(&json!("bm-5")), "id 不可被覆盖");
    assert_eq!(
        by_id("bm-5").get("createdAt"),
        Some(&json!(13216312592000000u64)),
        "createdAt 不可被覆盖"
    );
    assert_eq!(by_id("bm-5").get("title"), Some(&json!("改过了")), "title 应更新");

    // (f) _isManual 自身不得落盘
    for id in ["bm-0", "bm-1", "bm-2", "bm-3"] {
        assert!(
            by_id(id).get("_isManual").is_none(),
            "{id} 不应带 _isManual 字段：{}",
            by_id(id)
        );
    }

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}
