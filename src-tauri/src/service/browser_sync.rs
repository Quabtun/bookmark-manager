//! 常用浏览器同步：自动探测、一键扫描导入、防重复结构化导出与备份还原。
//!
//! 安全约束：
//! - 前端只能拿到服务端签发的**不透明 `profileId`**，真实路径只存在于本模块缓存；
//! - 直写 Chromium `Bookmarks` 前必须确认浏览器未运行，并先生成同目录备份；
//! - 所有写盘都走 `io::write_atomic`，所有 URL 去重都走 `importer::canonical_url`。
//!
//! 零新增依赖：MD5 / UUIDv4 / 进程探测全部用现有 crate 自包含实现。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv};
use crate::state::AppState;

use super::importer;
use super::io;
use super::netscape;
use super::{arg, as_error};

const BACKUP_PREFIX: &str = "Bookmarks.bmpro.bak.";
const MAX_BACKUPS: usize = 5;
const DEFAULT_SUBFOLDER: &str = "BookmarkPro 导出";
const SAMPLE_LIMIT: usize = 20;

/// 串行化浏览器写盘：导出直写与备份还原绝不能并发覆盖同一个 Bookmarks。
static BROWSER_WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// ---------------------------------------------------------------------------
// 探测结果缓存（profileId → 真实路径）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct DetectedProfile {
    id: String,
    browser_key: String,
    browser_name: String,
    engine: &'static str,
    profile_name: String,
    dir: PathBuf,
    exe_names: Vec<&'static str>,
    can_direct_write: bool,
    bookmark_count: usize,
    running: bool,
    backups: Vec<String>,
}

fn profile_registry() -> &'static Mutex<HashMap<String, DetectedProfile>> {
    static CELL: OnceLock<Mutex<HashMap<String, DetectedProfile>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lookup_profile(payload: &Value) -> Result<DetectedProfile, String> {
    let id = payload
        .get("profileId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "缺少 profileId，请先检测浏览器配置".to_string())?;
    let registry = profile_registry()
        .lock()
        .map_err(|e| format!("浏览器配置缓存锁失败: {e}"))?;
    registry
        .get(id)
        .cloned()
        .ok_or_else(|| "浏览器配置不存在或已过期，请重新检测".to_string())
}

// ---------------------------------------------------------------------------
// 自包含 MD5（RFC 1321）+ Chromium 书签校验和
// ---------------------------------------------------------------------------

const MD5_S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_K: [u32; 64] = [
    0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, 0xf57c_0faf, 0x4787_c62a, 0xa830_4613,
    0xfd46_9501, 0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be, 0x6b90_1122, 0xfd98_7193,
    0xa679_438e, 0x49b4_0821, 0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa, 0xd62f_105d,
    0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8, 0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed,
    0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a, 0xfffa_3942, 0x8771_f681, 0x6d9d_6122,
    0xfde5_380c, 0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70, 0x289b_7ec6, 0xeaa1_27fa,
    0xd4ef_3085, 0x0488_1d05, 0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665, 0xf429_2244,
    0x432a_ff97, 0xab94_23a7, 0xfc93_a039, 0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
    0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1, 0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb,
    0xeb86_d391,
];

fn md5_digest(input: &[u8]) -> [u8; 16] {
    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut data = input.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in data.chunks_exact(64) {
        let mut words = [0u32; 16];
        for (index, word) in chunk.chunks_exact(4).enumerate() {
            words[index] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for index in 0..64 {
            let (f, g) = match index / 16 {
                0 => ((b & c) | (!b & d), index),
                1 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                2 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let next_d = c;
            let next_c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(MD5_K[index])
                .wrapping_add(words[g]);
            let next_b = b.wrapping_add(sum.rotate_left(MD5_S[index]));
            a = d;
            b = next_b;
            c = next_c;
            d = next_d;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

fn md5_hex(input: &[u8]) -> String {
    let mut out = String::with_capacity(32);
    for byte in md5_digest(input) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Chromium `BookmarkCodec::UpdateChecksum` 同款校验和。
///
/// 依次递归 `roots.bookmark_bar` / `roots.other` / `roots.synced`：
/// - url 节点：`id` UTF-8、`name` UTF-16LE、`"url"`、`url` UTF-8；
/// - folder 节点：`id` UTF-8、`name` UTF-16LE、`"folder"`、再递归 children。
fn compute_bookmarks_checksum(document: &Value) -> String {
    let mut buffer = Vec::new();
    if let Some(roots) = document.get("roots") {
        for key in ["bookmark_bar", "other", "synced"] {
            // Chrome 可能写入 "synced": null；只有对象节点才参与校验和
            if let Some(node) = roots.get(key).filter(|value| value.is_object()) {
                feed_checksum_node(node, &mut buffer);
            }
        }
    }
    md5_hex(&buffer)
}

fn feed_checksum_node(node: &Value, out: &mut Vec<u8>) {
    let id = node.get("id").and_then(|v| v.as_str()).unwrap_or("");
    out.extend_from_slice(id.as_bytes());
    let name = node.get("name").and_then(|v| v.as_str()).unwrap_or("");
    for unit in name.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    let is_url = node.get("type").and_then(|v| v.as_str()) == Some("url")
        || node.get("url").and_then(|v| v.as_str()).is_some();
    if is_url {
        out.extend_from_slice(b"url");
        out.extend_from_slice(
            node.get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .as_bytes(),
        );
    } else {
        out.extend_from_slice(b"folder");
        if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
            for child in children {
                feed_checksum_node(child, out);
            }
        }
    }
}

/// RFC 4122 UUIDv4，复用已有 `getrandom`。
fn uuid_v4() -> String {
    let mut buffer = [0u8; 16];
    let _ = getrandom::getrandom(&mut buffer);
    buffer[6] = (buffer[6] & 0x0f) | 0x40;
    buffer[8] = (buffer[8] & 0x3f) | 0x80;
    let mut hex = String::with_capacity(32);
    for byte in buffer {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// ---------------------------------------------------------------------------
// 时间 / 备份
// ---------------------------------------------------------------------------

/// Unix 毫秒 → `YYYYMMDD-HHMMSS`（本地时区不可得，按系统时钟纪元日换算）。
fn timestamp_compact(millis: i64) -> String {
    let seconds = millis.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = crate::util::civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

fn backup_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(BACKUP_PREFIX))
        .collect()
}

/// 轮转备份：按文件名（时间戳）升序保留最新 `keep` 份。
fn rotate_backups(dir: &Path, keep: usize) {
    let mut names = backup_names(dir);
    if names.len() <= keep {
        return;
    }
    names.sort();
    let remove_count = names.len() - keep;
    for name in names.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

fn create_backup_with_stamp(path: &Path, stamp: &str) -> Result<String, String> {
    let dir = path.parent().ok_or_else(|| "书签文件缺少父目录".to_string())?;
    let name = format!("{BACKUP_PREFIX}{stamp}");
    std::fs::copy(path, dir.join(&name)).map_err(|e| format!("创建浏览器备份失败: {e}"))?;
    rotate_backups(dir, MAX_BACKUPS);
    Ok(name)
}

fn create_backup(path: &Path) -> Result<String, String> {
    let now = kv::now_millis();
    // 秒级时间戳同一秒内连续导出会互相覆盖：再拼三位毫秒，保证每份备份独立
    let stamp = format!("{}-{:03}", timestamp_compact(now), now.rem_euclid(1000));
    create_backup_with_stamp(path, &stamp)
}

fn validate_backup_name(name: &str) -> Result<(), String> {
    if !name.starts_with(BACKUP_PREFIX) {
        return Err(format!("备份文件名必须为 {BACKUP_PREFIX}*"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err("备份文件名包含非法路径片段".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 进程探测（tasklist 参数数组，绝不拼接 Shell 字符串）
// ---------------------------------------------------------------------------

/// 3 秒内轮询 `tasklist`；超时、启动失败或非零退出一律返回 `Err`。
///
/// 调用方必须 fail-closed：探测失败时不允许直写浏览器文件。
fn running_processes() -> Result<HashSet<String>, String> {
    #[cfg(not(windows))]
    {
        Err("当前平台不支持 tasklist 进程探测".to_string())
    }
    #[cfg(windows)]
    {
        use std::io::Read;
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        use std::time::{Duration, Instant};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const TIMEOUT: Duration = Duration::from_secs(3);

        let mut child = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 tasklist 失败: {e}"))?;

        // 真实 Windows 桌面 tasklist 输出可达 15–40KB，远超 4KB 匿名管道缓冲。
        // 必须在等待期间并发读走 stdout，否则子进程会永远卡在 WriteFile。
        let mut stdout_pipe = child.stdout.take();
        let reader = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buffer = Vec::new();
            if let Some(pipe) = stdout_pipe.as_mut() {
                pipe.read_to_end(&mut buffer)?;
            }
            Ok(buffer)
        });

        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        return Err("tasklist 检测超时（3 秒），请重试".to_string());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(format!("等待 tasklist 失败: {err}"));
                }
            }
        };
        let stdout = reader
            .join()
            .map_err(|_| "读取 tasklist 输出线程异常".to_string())?
            .map_err(|e| format!("读取 tasklist 输出失败: {e}"))?;
        let _ = child.wait();
        if !status.success() {
            return Err(format!("tasklist 退出码异常: {status}"));
        }

        let text = String::from_utf8_lossy(&stdout);
        let mut set = HashSet::new();
        for line in text.lines() {
            // CSV 形如 "chrome.exe","1234","Console","1","123,456 K"
            if let Some(name) = line.split('"').nth(1) {
                let name = name.trim().to_ascii_lowercase();
                if !name.is_empty() {
                    set.insert(name);
                }
            }
        }
        Ok(set)
    }
}

/// 目标浏览器是否正在运行；探测失败返回 `Err`，由调用方按安全失败处理。
fn is_browser_running(exe_names: &[&'static str]) -> Result<bool, String> {
    let running = running_processes()?;
    Ok(exe_names
        .iter()
        .any(|name| running.contains(&name.to_ascii_lowercase())))
}

// ---------------------------------------------------------------------------
// 浏览器探测
// ---------------------------------------------------------------------------

struct ChromiumRoot {
    key: &'static str,
    name: &'static str,
    root: PathBuf,
    exes: Vec<&'static str>,
    /// Opera 系把 `Bookmarks` 直接放在 User Data 根目录
    direct: bool,
}

fn chromium_roots() -> Vec<ChromiumRoot> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(local) = &local {
        out.push(ChromiumRoot {
            key: "chrome",
            name: "Google Chrome",
            root: local.join("Google").join("Chrome").join("User Data"),
            exes: vec!["chrome.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "edge",
            name: "Microsoft Edge",
            root: local.join("Microsoft").join("Edge").join("User Data"),
            exes: vec!["msedge.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "brave",
            name: "Brave",
            root: local.join("BraveSoftware").join("Brave-Browser").join("User Data"),
            exes: vec!["brave.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "vivaldi",
            name: "Vivaldi",
            root: local.join("Vivaldi").join("User Data"),
            exes: vec!["vivaldi.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "360chrome",
            name: "360 极速浏览器",
            root: local.join("360Chrome").join("Chrome").join("User Data"),
            exes: vec!["360chrome.exe", "360chromex.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "360chrome",
            name: "360 极速浏览器",
            root: local.join("360ChromeX").join("Chrome").join("User Data"),
            exes: vec!["360chrome.exe", "360chromex.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "360se",
            name: "360 安全浏览器",
            root: local.join("360se6").join("User Data"),
            exes: vec!["360se.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "qqbrowser",
            name: "QQ 浏览器",
            root: local.join("Tencent").join("QQBrowser").join("User Data"),
            exes: vec!["QQBrowser.exe"],
            direct: false,
        });
        out.push(ChromiumRoot {
            key: "cent",
            name: "Cent Browser",
            root: local.join("CentBrowser").join("User Data"),
            exes: vec!["chrome.exe"],
            direct: false,
        });
    }
    if let Some(roaming) = &roaming {
        out.push(ChromiumRoot {
            key: "opera",
            name: "Opera",
            root: roaming.join("Opera Software").join("Opera Stable"),
            exes: vec!["opera.exe"],
            direct: true,
        });
        out.push(ChromiumRoot {
            key: "opera_gx",
            name: "Opera GX",
            root: roaming.join("Opera Software").join("Opera GX Stable"),
            exes: vec!["opera.exe"],
            direct: true,
        });
    }
    out
}

fn profile_id(browser_key: &str, dir: &Path) -> String {
    let key = format!("{}|{}", browser_key, dir.to_string_lossy().to_ascii_lowercase());
    let digest = md5_hex(key.as_bytes());
    format!("{}-{}", browser_key, &digest[..12])
}

fn chromium_profile_names(user_data: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let Ok(text) = std::fs::read_to_string(user_data.join("Local State")) else {
        return names;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return names;
    };
    let Some(cache) = value
        .get("profile")
        .and_then(|profile| profile.get("info_cache"))
        .and_then(|cache| cache.as_object())
    else {
        return names;
    };
    for (dir_name, info) in cache {
        if let Some(name) = info.get("name").and_then(|v| v.as_str()) {
            let name = name.trim();
            if !name.is_empty() {
                names.insert(dir_name.clone(), name.to_string());
            }
        }
    }
    names
}

fn chromium_profile_dirs(user_data: &Path) -> Vec<(PathBuf, String)> {
    let names = chromium_profile_names(user_data);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(user_data) else {
        return out;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if !path.is_dir() || !path.join("Bookmarks").is_file() {
            continue;
        }
        let dir_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let display = names
            .get(&dir_name)
            .cloned()
            .unwrap_or_else(|| dir_name.clone());
        out.push((path, display));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn count_chromium_bookmarks(path: &Path) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return 0;
    };
    let mut total = 0usize;
    if let Some(roots) = value.get("roots") {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(node) = roots.get(key) {
                total += count_url_nodes(node);
            }
        }
    }
    total
}

fn count_url_nodes(node: &Value) -> usize {
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        return children.iter().map(count_url_nodes).sum();
    }
    usize::from(
        node.get("type").and_then(|v| v.as_str()) == Some("url")
            || node.get("url").and_then(|v| v.as_str()).is_some(),
    )
}

fn list_backups(dir: &Path) -> Vec<String> {
    let mut names = backup_names(dir);
    // 文件名内嵌 YYYYMMDD-HHMMSS，字典序即时间序
    names.sort();
    names.reverse();
    names
}

fn count_firefox_bookmarks(profile_dir: &Path) -> usize {
    // 与 plan_from_firefox 同源：临时快照 + 同一套 tags 排除与非 http(s) 过滤，
    // 既不直连活动库（Firefox 运行时可能读不到），也不会把 tags 子树重复计入。
    let Ok(rows) = read_firefox_rows(profile_dir) else {
        return 0;
    };
    let by_id: HashMap<i64, FirefoxRow> = rows.iter().map(|row| (row.id, row.clone())).collect();
    rows.iter()
        .filter(|row| {
            row.node_type == 1
                && row
                    .url
                    .as_deref()
                    .map(|url| importer::is_valid_http_url(url.trim()))
                    .unwrap_or(false)
                && firefox_path(row.id, &by_id).is_some()
        })
        .count()
}

fn detect_profiles() -> Vec<DetectedProfile> {
    // 探测失败一律按「运行中」展示：宁可多拦一次，也不能误导用户直接写盘
    let (running, probe_failed) = match running_processes() {
        Ok(set) => (set, false),
        Err(_) => (HashSet::new(), true),
    };
    let mut out = Vec::new();
    for candidate in chromium_roots() {
        if !candidate.root.is_dir() {
            continue;
        }
        let is_running = probe_failed
            || candidate
                .exes
                .iter()
                .any(|exe| running.contains(&exe.to_ascii_lowercase()));
        let profiles: Vec<(PathBuf, String)> = if candidate.direct {
            if candidate.root.join("Bookmarks").is_file() {
                vec![(candidate.root.clone(), "默认".to_string())]
            } else {
                Vec::new()
            }
        } else {
            chromium_profile_dirs(&candidate.root)
        };
        for (dir, profile_name) in profiles {
            let bookmark_count = count_chromium_bookmarks(&dir.join("Bookmarks"));
            out.push(DetectedProfile {
                id: profile_id(candidate.key, &dir),
                browser_key: candidate.key.to_string(),
                browser_name: candidate.name.to_string(),
                engine: "chromium",
                profile_name,
                backups: list_backups(&dir),
                dir,
                exe_names: candidate.exes.clone(),
                can_direct_write: true,
                bookmark_count,
                running: is_running,
            });
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(appdata)
            .join("Mozilla")
            .join("Firefox")
            .join("Profiles");
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let dir = entry.path();
                if !dir.is_dir() || !dir.join("places.sqlite").is_file() {
                    continue;
                }
                let profile_name = dir
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default();
                out.push(DetectedProfile {
                    id: profile_id("firefox", &dir),
                    browser_key: "firefox".to_string(),
                    browser_name: "Mozilla Firefox".to_string(),
                    engine: "firefox",
                    profile_name,
                    bookmark_count: count_firefox_bookmarks(&dir),
                    running: probe_failed || running.contains("firefox.exe"),
                    backups: Vec::new(),
                    dir,
                    exe_names: vec!["firefox.exe"],
                    can_direct_write: false,
                });
            }
        }
    }
    out
}

async fn list_profiles() -> Result<Value, String> {
    let profiles = crate::netcore::run_blocking(detect_profiles).await?;
    let mut registry = profile_registry()
        .lock()
        .map_err(|e| format!("浏览器配置缓存锁失败: {e}"))?;
    registry.clear();
    let mut list = Vec::with_capacity(profiles.len());
    for profile in &profiles {
        registry.insert(profile.id.clone(), profile.clone());
        list.push(json!({
            "id": profile.id,
            "browserKey": profile.browser_key,
            "browserName": profile.browser_name,
            "engine": profile.engine,
            "profileName": profile.profile_name,
            "bookmarkCount": profile.bookmark_count,
            "running": profile.running,
            "canDirectWrite": profile.can_direct_write,
            "backups": profile.backups,
        }));
    }
    Ok(json!({ "ok": true, "profiles": list }))
}

// ---------------------------------------------------------------------------
// 扫描导入：Chromium
// ---------------------------------------------------------------------------

fn read_chromium_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取浏览器书签失败: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("浏览器书签 JSON 解析失败: {e}"))
}

fn chromium_date_to_millis(value: Option<&Value>) -> Option<i64> {
    let raw = match value? {
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        Value::Number(number) => number.as_i64()?,
        _ => return None,
    };
    if raw <= 0 {
        return None;
    }
    // WebKit 微秒（1601-01-01 起）→ Unix 毫秒
    let millis = raw / 1000 - 11_644_473_600_000;
    (millis > 0).then_some(millis)
}

/// Unix 毫秒 → Chromium 使用的 WebKit 微秒（1601-01-01 起）。
fn unix_millis_to_chromium(millis: i64) -> i64 {
    millis.saturating_add(11_644_473_600_000).saturating_mul(1000)
}

fn plan_from_chromium(dir: &Path, suggested_env_name: &str) -> Result<importer::ImportPlan, String> {
    let document = read_chromium_json(&dir.join("Bookmarks"))?;
    let roots = document.get("roots").cloned().unwrap_or_else(|| json!({}));
    let mut builder = importer::CategoryBuilder::new(Vec::new());
    let mut items = Vec::new();
    let mut skipped_invalid = 0usize;
    let now = kv::now_millis();
    for key in ["bookmark_bar", "other", "synced"] {
        let Some(node) = roots.get(key) else {
            continue;
        };
        let children = node
            .get("children")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if children.is_empty() {
            continue;
        }
        let base = node
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(key)
            .trim()
            .to_string();
        walk_chromium_children(
            &children,
            &base,
            &mut builder,
            &mut items,
            &mut skipped_invalid,
            now,
        );
    }
    if items.is_empty() {
        return Err("该浏览器配置中没有可导入的书签".to_string());
    }
    Ok(importer::plan_from_browser_items(
        "chromium",
        items,
        builder.new,
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

fn walk_chromium_children(
    children: &[Value],
    path: &str,
    builder: &mut importer::CategoryBuilder,
    items: &mut Vec<Value>,
    skipped_invalid: &mut usize,
    now: i64,
) {
    for node in children {
        let name = node.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
        let is_url = node.get("type").and_then(|v| v.as_str()) == Some("url")
            || node.get("url").and_then(|v| v.as_str()).is_some();
        if is_url {
            let url = node.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !importer::is_valid_http_url(url) {
                *skipped_invalid += 1;
                continue;
            }
            let category_id = builder.ensure_path(path);
            let added_at = chromium_date_to_millis(node.get("date_added")).unwrap_or(now);
            items.push(json!({
                "id": format!("imp-bm-{}", items.len()),
                "url": url,
                // 空标题兜底用 URL：绝不能落库一条没有可读名称的书签
                "title": if name.is_empty() { url } else { name },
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
                "createdAt": added_at,
                "addedAt": added_at,
                "updatedAt": added_at
            }));
        } else if let Some(grand_children) = node.get("children").and_then(|v| v.as_array()) {
            let child_path = if name.is_empty() {
                path.to_string()
            } else {
                format!("{path} / {name}")
            };
            walk_chromium_children(
                grand_children,
                &child_path,
                builder,
                items,
                skipped_invalid,
                now,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 扫描导入：Firefox（临时快照 + 只读 SQLite）
// ---------------------------------------------------------------------------

struct TempSnapshot {
    dir: PathBuf,
}

impl TempSnapshot {
    fn for_profile(profile_dir: &Path) -> Result<Self, String> {
        let source = profile_dir.join("places.sqlite");
        if !source.is_file() {
            return Err("该配置目录缺少 places.sqlite".to_string());
        }
        let dir = std::env::temp_dir().join(crate::util::gen_id("bmpro-firefox"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
        if let Err(err) = std::fs::copy(&source, dir.join("places.sqlite")) {
            // 复制失败必须立刻回收已建的空临时目录，避免堆垃圾
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("复制 Firefox 书签库失败: {err}"));
        }
        for suffix in ["-wal", "-shm"] {
            let extra = profile_dir.join(format!("places.sqlite{suffix}"));
            if extra.is_file() {
                let _ = std::fs::copy(&extra, dir.join(format!("places.sqlite{suffix}")));
            }
        }
        Ok(Self { dir })
    }

    fn db_path(&self) -> PathBuf {
        self.dir.join("places.sqlite")
    }
}

impl Drop for TempSnapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Clone, Debug)]
struct FirefoxRow {
    id: i64,
    parent: i64,
    node_type: i64,
    title: String,
    url: Option<String>,
    date_added: i64,
}

fn read_firefox_rows(profile_dir: &Path) -> Result<Vec<FirefoxRow>, String> {
    let snapshot = TempSnapshot::for_profile(profile_dir)?;
    // 只操作私有临时副本：读写模式才能让未 checkpoint 的 -wal 正常回放
    let conn = Connection::open_with_flags(
        snapshot.db_path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("打开 Firefox 书签库失败: {e}"))?;
    let mut statement = conn
        .prepare(
            "SELECT b.id, COALESCE(b.parent, 0), COALESCE(b.type, 0), \
                    COALESCE(b.title, ''), p.url, COALESCE(b.dateAdded, 0) \
               FROM moz_bookmarks b LEFT JOIN moz_places p ON b.fk = p.id \
              ORDER BY b.parent ASC, b.position ASC, b.id ASC",
        )
        .map_err(|e| format!("查询 Firefox 书签失败: {e}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(FirefoxRow {
                id: row.get(0)?,
                parent: row.get(1)?,
                node_type: row.get(2)?,
                title: row.get(3)?,
                url: row.get(4)?,
                date_added: row.get(5)?,
            })
        })
        .map_err(|e| format!("读取 Firefox 书签失败: {e}"))?;
    let mut out = Vec::new();
    for row in rows.flatten() {
        out.push(row);
    }
    Ok(out)
}

/// 沿 parent 链回溯文件夹路径；命中 tags 根（id=4）返回 `None`（整棵跳过）。
fn firefox_path(id: i64, by_id: &HashMap<i64, FirefoxRow>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut current = by_id.get(&id)?.parent;
    let mut guard = 0;
    while current > 0 && guard < 256 {
        if current == 4 {
            return None;
        }
        let Some(node) = by_id.get(&current) else {
            break;
        };
        if node.node_type == 2 && current != 1 {
            let title = node.title.trim();
            if !title.is_empty() {
                names.push(title.to_string());
            }
        }
        current = node.parent;
        guard += 1;
    }
    names.reverse();
    Some(names)
}

fn plan_from_firefox(dir: &Path, suggested_env_name: &str) -> Result<importer::ImportPlan, String> {
    let rows = read_firefox_rows(dir)?;
    let by_id: HashMap<i64, FirefoxRow> = rows.iter().map(|row| (row.id, row.clone())).collect();
    let mut builder = importer::CategoryBuilder::new(Vec::new());
    let mut items = Vec::new();
    let mut skipped_invalid = 0usize;
    let now = kv::now_millis();
    for row in &rows {
        if row.node_type != 1 {
            continue;
        }
        let Some(url) = row.url.as_deref().map(str::trim) else {
            skipped_invalid += 1;
            continue;
        };
        if !importer::is_valid_http_url(url) {
            skipped_invalid += 1;
            continue;
        }
        let Some(segments) = firefox_path(row.id, &by_id) else {
            continue;
        };
        let category_id = builder.ensure_path(&segments.join(" / "));
        let title = if row.title.trim().is_empty() {
            url.to_string()
        } else {
            row.title.trim().to_string()
        };
        let added_at = if row.date_added > 0 {
            row.date_added / 1000
        } else {
            now
        };
        items.push(json!({
            "id": format!("imp-bm-{}", items.len()),
            "url": url,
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
            "createdAt": added_at,
            "addedAt": added_at,
            "updatedAt": added_at
        }));
    }
    if items.is_empty() {
        return Err("该 Firefox 配置中没有可导入的书签".to_string());
    }
    Ok(importer::plan_from_browser_items(
        "firefox",
        items,
        builder.new,
        skipped_invalid,
        suggested_env_name.to_string(),
    ))
}

async fn preview_import(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let payload = arg(args, 0);
    let profile = lookup_profile(&payload)?;
    let env_name = io::suggest_env_name(&format!(
        "{} ({})",
        profile.browser_name, profile.profile_name
    ));
    let dir = profile.dir.clone();
    let engine = profile.engine;
    // 会话作用域必须在进入阻塞线程池之前快照：解析大配置可能耗时数秒
    let (_preview_env, data_dir) = io::session_scope(state);
    let plan = crate::netcore::run_blocking(move || match engine {
        "firefox" => plan_from_firefox(&dir, &env_name),
        _ => plan_from_chromium(&dir, &env_name),
    })
    .await??;
    Ok(io::preview_with_token(plan, &data_dir))
}

// ---------------------------------------------------------------------------
// 导出参数 / 选书签
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ExportParams {
    scope: String,
    ids: Vec<String>,
    category_id: String,
    target_root: String,
    mode: String,
    subfolder_name: String,
    update_title: bool,
    /// 浏览器运行中时的降级：只读解析现有书签，生成真正去重的 HTML
    force_html: bool,
}

fn parse_export_params(payload: &Value) -> Result<ExportParams, String> {
    let scope = payload
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("all")
        .to_string();
    if !matches!(scope.as_str(), "all" | "selection" | "category" | "view") {
        return Err("未知的导出范围".to_string());
    }
    let target_root = payload
        .get("targetRoot")
        .and_then(|v| v.as_str())
        .unwrap_or("bookmark_bar")
        .to_string();
    if !matches!(target_root.as_str(), "bookmark_bar" | "other") {
        return Err("目标根目录只能是 bookmark_bar 或 other".to_string());
    }
    let mode = payload
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("merge_dedup")
        .to_string();
    if !matches!(
        mode.as_str(),
        "merge_dedup" | "subfolder_dedup" | "replace_root"
    ) {
        return Err("未知的导出模式".to_string());
    }
    let subfolder_name = payload
        .get("subfolderName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_SUBFOLDER)
        .to_string();
    let update_title = payload.get("onTitleDiff").and_then(|v| v.as_str()) == Some("update_title");
    let force_html = payload
        .get("forceHtml")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let ids = payload
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let category_id = payload
        .get("categoryId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(ExportParams {
        scope,
        ids,
        category_id,
        target_root,
        mode,
        subfolder_name,
        update_title,
        force_html,
    })
}

fn category_scope_ids(cats: &[Value], root_id: &str) -> HashSet<String> {
    let mut scope = HashSet::new();
    scope.insert(root_id.to_string());
    let mut grew = true;
    while grew {
        grew = false;
        for cat in cats {
            let Some(id) = cat.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(parent) = cat.get("parentId").and_then(|v| v.as_str()) else {
                continue;
            };
            if !scope.contains(id) && scope.contains(parent) {
                scope.insert(id.to_string());
                grew = true;
            }
        }
    }
    scope
}

fn load_selection(
    state: &AppState,
    params: &ExportParams,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let db = state.db()?;
    let cats = categories::list(&db)?;
    let raw = bookmarks::list_all(&db)?;
    let all = raw.as_array().cloned().unwrap_or_default();
    let active = io::filter_active(all, false);
    let selected: Vec<Value> = match params.scope.as_str() {
        "selection" | "view" => {
            let wanted: HashSet<&str> = params.ids.iter().map(String::as_str).collect();
            active
                .into_iter()
                .filter(|item| {
                    item.get("id")
                        .and_then(|v| v.as_str())
                        .map(|id| wanted.contains(id))
                        .unwrap_or(false)
                })
                .collect()
        }
        "category" => {
            if params.category_id.is_empty() {
                Vec::new()
            } else {
                let scope = category_scope_ids(&cats, &params.category_id);
                active
                    .into_iter()
                    .filter(|item| {
                        item.get("categoryId")
                            .and_then(|v| v.as_str())
                            .map(|id| scope.contains(id))
                            .unwrap_or(false)
                    })
                    .collect()
            }
        }
        _ => active,
    };
    let pruned = io::prune_categories_for_bookmarks(&cats, &selected);
    Ok((selected, pruned))
}

// ---------------------------------------------------------------------------
// Chromium 结构辅助
// ---------------------------------------------------------------------------

struct IdAllocator {
    next: u64,
}

impl IdAllocator {
    fn new(next: u64) -> Self {
        Self { next }
    }

    fn take(&mut self) -> u64 {
        let value = self.next;
        self.next += 1;
        value
    }
}

fn max_node_id(document: &Value) -> u64 {
    fn walk(node: &Value, max: &mut u64) {
        if let Some(id) = node
            .get("id")
            .and_then(|v| v.as_str())
            .and_then(|text| text.parse::<u64>().ok())
        {
            if id > *max {
                *max = id;
            }
        }
        if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
            for child in children {
                walk(child, max);
            }
        }
    }
    let mut max = 0u64;
    if let Some(roots) = document.get("roots") {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(node) = roots.get(key) {
                walk(node, &mut max);
            }
        }
    }
    max
}

fn browser_url_index(document: &Value) -> HashMap<String, String> {
    fn walk(node: &Value, index: &mut HashMap<String, String>) {
        if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
            for child in children {
                walk(child, index);
            }
            return;
        }
        if let Some(url) = node.get("url").and_then(|v| v.as_str()) {
            index
                .entry(importer::canonical_url(url))
                .or_insert_with(|| {
                    node.get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                });
        }
    }
    let mut index = HashMap::new();
    if let Some(roots) = document.get("roots") {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(node) = roots.get(key) {
                walk(node, &mut index);
            }
        }
    }
    index
}

fn count_index_urls(document: &Value) -> usize {
    browser_url_index(document).len()
}

fn folder_paths(document: &Value, target_root: &str) -> HashSet<String> {
    fn walk(node: &Value, prefix: &str, out: &mut HashSet<String>) {
        if node.get("type").and_then(|v| v.as_str()) == Some("url")
            || node.get("children").and_then(|v| v.as_array()).is_none()
        {
            return;
        }
        let name = node.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix} / {name}")
        };
        out.insert(path.clone());
        if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
            for child in children {
                walk(child, &path, out);
            }
        }
    }
    let mut out = HashSet::new();
    if let Some(children) = document
        .get("roots")
        .and_then(|roots| roots.get(target_root))
        .and_then(|node| node.get("children"))
        .and_then(|v| v.as_array())
    {
        for child in children {
            walk(child, "", &mut out);
        }
    }
    out
}

fn category_path_names(cats: &[Value], id: &str) -> Vec<String> {
    let by_id: HashMap<&str, &Value> = cats
        .iter()
        .filter_map(|cat| {
            cat.get("id")
                .and_then(|v| v.as_str())
                .map(|cat_id| (cat_id, cat))
        })
        .collect();
    let mut names = Vec::new();
    let mut current = Some(id);
    let mut guard = 0;
    while let Some(cat_id) = current {
        if guard > 128 {
            break;
        }
        let Some(cat) = by_id.get(cat_id) else {
            break;
        };
        let name = cat.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
        if !name.is_empty() {
            names.push(name.to_string());
        }
        current = cat
            .get("parentId")
            .and_then(|v| v.as_str())
            .filter(|parent| !parent.is_empty());
        guard += 1;
    }
    names.reverse();
    names
}

fn category_segments(cats: &[Value], item: &Value) -> Vec<String> {
    let Some(cat_id) = item.get("categoryId").and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    if cat_id.is_empty() {
        return Vec::new();
    }
    category_path_names(cats, cat_id)
}

fn ensure_children(node: &mut Value) {
    if !node.get("children").map(Value::is_array).unwrap_or(false) {
        node["children"] = json!([]);
    }
}

fn new_folder_node(name: &str, ids: &mut IdAllocator, now_micros: i64) -> Value {
    json!({
        "children": [],
        "date_added": now_micros.to_string(),
        "date_last_used": "0",
        "date_modified": now_micros.to_string(),
        "guid": uuid_v4(),
        "id": ids.take().to_string(),
        "name": name,
        "type": "folder"
    })
}

fn new_url_node(url: &str, title: &str, ids: &mut IdAllocator, added_at: i64) -> Value {
    let added_micros = unix_millis_to_chromium(added_at.max(0));
    json!({
        "date_added": added_micros.to_string(),
        "date_last_used": "0",
        "guid": uuid_v4(),
        "id": ids.take().to_string(),
        "name": if title.is_empty() { url } else { title },
        "type": "url",
        "url": url
    })
}

fn ensure_folder_path<'a>(
    node: &'a mut Value,
    segments: &[String],
    ids: &mut IdAllocator,
    now_micros: i64,
    folders_created: &mut usize,
) -> Option<&'a mut Value> {
    if segments.is_empty() {
        return Some(node);
    }
    ensure_children(node);
    let name = segments[0].as_str();
    let index = {
        let children = node.get_mut("children").and_then(|v| v.as_array_mut())?;
        match children.iter().position(|child| {
            child.get("type").and_then(|v| v.as_str()) == Some("folder")
                && child.get("name").and_then(|v| v.as_str()) == Some(name)
        }) {
            Some(index) => index,
            None => {
                children.push(new_folder_node(name, ids, now_micros));
                *folders_created += 1;
                children.len() - 1
            }
        }
    };
    let child = node
        .get_mut("children")
        .and_then(|v| v.as_array_mut())?
        .get_mut(index)?;
    ensure_folder_path(child, &segments[1..], ids, now_micros, folders_created)
}

fn rename_url_in_roots(document: &mut Value, canonical: &str, title: &str) {
    if let Some(roots) = document.get_mut("roots").and_then(|v| v.as_object_mut()) {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(node) = roots.get_mut(key) {
                if rename_url_node(node, canonical, title) {
                    return;
                }
            }
        }
    }
}

fn rename_url_node(node: &mut Value, canonical: &str, title: &str) -> bool {
    if let Some(children) = node.get_mut("children").and_then(|v| v.as_array_mut()) {
        for child in children {
            if rename_url_node(child, canonical, title) {
                return true;
            }
        }
        return false;
    }
    if let Some(url) = node.get("url").and_then(|v| v.as_str()) {
        if importer::canonical_url(url) == canonical {
            node["name"] = json!(title);
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 导出预览（Dry-Run）
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ExportSimulation {
    total_selected: usize,
    to_add: usize,
    duplicate_skipped: usize,
    title_updated: usize,
    new_folders: usize,
    existing_browser_count: usize,
    add_samples: Vec<Value>,
    duplicate_samples: Vec<Value>,
}

fn required_folder_paths(paths: &HashSet<String>) -> HashSet<String> {
    let mut required = HashSet::new();
    for path in paths {
        let mut accumulated = String::new();
        for part in path.split(" / ") {
            accumulated = if accumulated.is_empty() {
                part.to_string()
            } else {
                format!("{accumulated} / {part}")
            };
            required.insert(accumulated.clone());
        }
    }
    required
}

fn export_folder_label(params: &ExportParams, segments: &[String]) -> String {
    if params.mode == "subfolder_dedup" {
        if segments.is_empty() {
            params.subfolder_name.clone()
        } else {
            format!("{} / {}", params.subfolder_name, segments.join(" / "))
        }
    } else {
        segments.join(" / ")
    }
}

fn simulate_export(
    selected: &[Value],
    cats: &[Value],
    existing_urls: &HashMap<String, String>,
    existing_folders: &HashSet<String>,
    params: &ExportParams,
    existing_browser_count: usize,
    allow_title_update: bool,
) -> ExportSimulation {
    let replace = params.mode == "replace_root";
    // 浏览器原有 URL 与本批已处理 URL 必须分开：批次内重复绝不是「标题差异」，
    // 否则同一 URL 的第二条会虚增 titleUpdated 并触发无效改名。
    let mut batch_seen: HashSet<String> = HashSet::new();
    let mut sim = ExportSimulation {
        total_selected: selected.len(),
        existing_browser_count,
        ..ExportSimulation::default()
    };
    let mut folder_paths_used: HashSet<String> = HashSet::new();
    for item in selected {
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        if url.is_empty() {
            continue;
        }
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(url).trim();
        let canonical = importer::canonical_url(url);
        if !batch_seen.insert(canonical.clone()) {
            // 本批后续重复项：直接跳过，绝不入队改名
            sim.duplicate_skipped += 1;
            if sim.duplicate_samples.len() < SAMPLE_LIMIT {
                sim.duplicate_samples.push(json!({ "title": title, "url": url }));
            }
            continue;
        }
        if !replace {
            if let Some(existing_title) = existing_urls.get(&canonical) {
                sim.duplicate_skipped += 1;
                if allow_title_update
                    && params.update_title
                    && !title.is_empty()
                    && existing_title != title
                {
                    sim.title_updated += 1;
                }
                if sim.duplicate_samples.len() < SAMPLE_LIMIT {
                    sim.duplicate_samples.push(json!({ "title": title, "url": url }));
                }
                continue;
            }
        }
        sim.to_add += 1;
        let segments = category_segments(cats, item);
        let folder_label = export_folder_label(params, &segments);
        if !folder_label.is_empty() {
            folder_paths_used.insert(folder_label.clone());
        }
        if sim.add_samples.len() < SAMPLE_LIMIT {
            sim.add_samples.push(json!({
                "title": title,
                "url": url,
                "folder": folder_label
            }));
        }
    }
    let required = required_folder_paths(&folder_paths_used);
    sim.new_folders = if replace {
        required.len()
    } else {
        required
            .iter()
            .filter(|path| !existing_folders.contains(*path))
            .count()
    };
    sim
}

async fn preview_export(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let payload = arg(args, 0);
    let profile = lookup_profile(&payload)?;
    let params = parse_export_params(&payload)?;
    let (selected, cats) = load_selection(state, &params)?;
    // 预览探测失败按「运行中」保守提示（列表与预览都不可直写）
    let exe_names = profile.exe_names.clone();
    let running = match crate::netcore::run_blocking(move || is_browser_running(&exe_names)).await {
        Ok(Ok(value)) => value,
        _ => true,
    };
    let engine = profile.engine;
    let dir = profile.dir.clone();
    let params_for_task = params.clone();
    let simulation = crate::netcore::run_blocking(move || -> Result<ExportSimulation, String> {
        if engine == "firefox" {
            let data = load_firefox_data(&dir)?;
            Ok(simulate_export(
                &selected,
                &cats,
                &data.urls,
                &data.folders,
                &params_for_task,
                data.total,
                false,
            ))
        } else {
            let document = read_chromium_json(&dir.join("Bookmarks"))?;
            let existing = browser_url_index(&document);
            let existing_folders = folder_paths(&document, &params_for_task.target_root);
            let total = count_index_urls(&document);
            Ok(simulate_export(
                &selected,
                &cats,
                &existing,
                &existing_folders,
                &params_for_task,
                total,
                true,
            ))
        }
    })
    .await??;
    Ok(json!({
        "ok": true,
        "engine": profile.engine,
        "running": running,
        "totalSelected": simulation.total_selected,
        "toAdd": simulation.to_add,
        "duplicateSkipped": simulation.duplicate_skipped,
        "titleUpdated": simulation.title_updated,
        "newFolders": simulation.new_folders,
        "existingBrowserCount": simulation.existing_browser_count,
        "addSamples": simulation.add_samples,
        "duplicateSamples": simulation.duplicate_samples,
    }))
}

// ---------------------------------------------------------------------------
// Chromium 导出写盘
// ---------------------------------------------------------------------------

#[derive(Default, Debug)]
struct ApplyCounts {
    added: usize,
    skipped_duplicates: usize,
    updated: usize,
    folders_created: usize,
}

struct PlannedInsert {
    url: String,
    title: String,
    segments: Vec<String>,
    category_id: Option<String>,
    added_at: i64,
}

fn mutate_chromium(
    document: &mut Value,
    selected: &[Value],
    cats: &[Value],
    params: &ExportParams,
) -> Result<ApplyCounts, String> {
    let replace = params.mode == "replace_root";
    // 浏览器原有 URL 只用于「是否已存在 + 标题差异」；批内重复另用 batch_seen 拦截
    let existing_urls: HashMap<String, String> = if replace {
        HashMap::new()
    } else {
        browser_url_index(document)
    };
    let mut batch_seen: HashSet<String> = HashSet::new();
    let known_categories: HashSet<&str> = cats
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()))
        .collect();
    let mut ids = IdAllocator::new(max_node_id(document) + 1);
    let now = kv::now_millis();
    let now_micros = unix_millis_to_chromium(now);
    let mut counts = ApplyCounts::default();
    let mut inserts = Vec::new();
    let mut renames: Vec<(String, String)> = Vec::new();

    for item in selected {
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        if url.is_empty() {
            continue;
        }
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(url).trim();
        let canonical = importer::canonical_url(url);
        if !batch_seen.insert(canonical.clone()) {
            // 本批后续重复项：直接跳过，不参与标题更新
            counts.skipped_duplicates += 1;
            continue;
        }
        if !replace {
            if let Some(existing_title) = existing_urls.get(&canonical) {
                counts.skipped_duplicates += 1;
                // 空标题绝不覆盖浏览器原标题；仅真正不同的非空标题才改名
                if params.update_title && !title.is_empty() && existing_title != title {
                    renames.push((canonical, title.to_string()));
                    counts.updated += 1;
                }
                continue;
            }
        }
        counts.added += 1;
        let category_id = item
            .get("categoryId")
            .and_then(|v| v.as_str())
            .filter(|id| known_categories.contains(*id))
            .map(str::to_string);
        let mut segments = category_id
            .as_deref()
            .map(|id| category_path_names(cats, id))
            .unwrap_or_default();
        if params.mode == "subfolder_dedup" {
            segments.insert(0, params.subfolder_name.clone());
        }
        let added_at = item
            .get("addedAt")
            .and_then(|v| v.as_i64())
            .filter(|value| *value > 0)
            .unwrap_or(now);
        inserts.push(PlannedInsert {
            url: url.to_string(),
            title: title.to_string(),
            segments,
            category_id,
            added_at,
        });
    }

    for (canonical, title) in &renames {
        rename_url_in_roots(document, canonical, title);
    }

    let roots = document
        .get_mut("roots")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| "浏览器书签缺少 roots".to_string())?;
    let root_node = roots
        .get_mut(params.target_root.as_str())
        .ok_or_else(|| format!("浏览器书签缺少 roots.{}", params.target_root))?;
    if !root_node.is_object() {
        // 非对象根节点绝不能进入索引赋值路径（否则会 panic）
        return Err(format!(
            "浏览器书签 roots.{} 不是合法对象",
            params.target_root
        ));
    }

    if replace {
        let mut uncategorized = Vec::new();
        let mut by_category: HashMap<String, Vec<Value>> = HashMap::new();
        for insert in inserts {
            let node = new_url_node(&insert.url, &insert.title, &mut ids, insert.added_at);
            match insert.category_id {
                Some(category_id) => by_category.entry(category_id).or_default().push(node),
                None => uncategorized.push(node),
            }
        }
        let mut children = uncategorized;
        children.extend(build_replace_children(
            cats,
            None,
            &mut by_category,
            &mut ids,
            now_micros,
            &mut counts.folders_created,
        ));
        root_node["children"] = Value::Array(children);
        root_node["date_modified"] = json!(now_micros.to_string());
    } else {
        for insert in inserts {
            let Some(folder) = ensure_folder_path(
                root_node,
                &insert.segments,
                &mut ids,
                now_micros,
                &mut counts.folders_created,
            ) else {
                continue;
            };
            let node = new_url_node(&insert.url, &insert.title, &mut ids, insert.added_at);
            if let Some(children) = folder.get_mut("children").and_then(|v| v.as_array_mut()) {
                children.push(node);
            }
        }
        root_node["date_modified"] = json!(now_micros.to_string());
    }
    Ok(counts)
}

fn build_replace_children(
    cats: &[Value],
    parent: Option<&str>,
    by_category: &mut HashMap<String, Vec<Value>>,
    ids: &mut IdAllocator,
    now_micros: i64,
    folders_created: &mut usize,
) -> Vec<Value> {
    let known: HashSet<&str> = cats
        .iter()
        .filter_map(|cat| cat.get("id").and_then(|v| v.as_str()))
        .collect();
    let mut list: Vec<&Value> = cats
        .iter()
        .filter(|cat| {
            // 孤儿 parentId（父分类已不存在）按根分类挂载，绝不静默丢书签
            let effective_parent = cat
                .get("parentId")
                .and_then(|v| v.as_str())
                .filter(|value| !value.is_empty() && known.contains(*value));
            effective_parent == parent
        })
        .collect();
    list.sort_by_key(|cat| cat.get("order").and_then(|v| v.as_i64()).unwrap_or(0));
    let mut out = Vec::new();
    for cat in list {
        let Some(cat_id) = cat.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = cat.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let mut node = new_folder_node(name, ids, now_micros);
        let mut children: Vec<Value> = by_category.remove(cat_id).unwrap_or_default();
        children.extend(build_replace_children(
            cats,
            Some(cat_id),
            by_category,
            ids,
            now_micros,
            folders_created,
        ));
        node["children"] = Value::Array(children);
        *folders_created += 1;
        out.push(node);
    }
    out
}

fn apply_chromium_file(
    path: &Path,
    selected: &[Value],
    cats: &[Value],
    params: &ExportParams,
) -> Result<ApplyCounts, String> {
    let mut document = read_chromium_json(path)?;
    let counts = mutate_chromium(&mut document, selected, cats, params)?;
    let checksum = compute_bookmarks_checksum(&document);
    document["checksum"] = json!(checksum);
    let text = serde_json::to_string_pretty(&document)
        .map_err(|e| format!("序列化浏览器书签失败: {e}"))?;
    io::write_atomic(path, text.as_bytes())?;
    Ok(counts)
}

// ---------------------------------------------------------------------------
// Firefox 导出
// ---------------------------------------------------------------------------

struct FirefoxData {
    urls: HashMap<String, String>,
    folders: HashSet<String>,
    total: usize,
}

fn load_firefox_data(profile_dir: &Path) -> Result<FirefoxData, String> {
    let rows = read_firefox_rows(profile_dir)?;
    let by_id: HashMap<i64, FirefoxRow> = rows.iter().map(|row| (row.id, row.clone())).collect();
    let mut urls = HashMap::new();
    let mut folders = HashSet::new();
    let mut total = 0usize;
    for row in &rows {
        match row.node_type {
            1 => {
                let Some(url) = row.url.as_deref().map(str::trim) else {
                    continue;
                };
                if !importer::is_valid_http_url(url) {
                    continue;
                }
                if firefox_path(row.id, &by_id).is_none() {
                    continue;
                }
                total += 1;
                urls.entry(importer::canonical_url(url))
                    .or_insert_with(|| row.title.trim().to_string());
            }
            2 => {
                if let Some(mut segments) = firefox_path(row.id, &by_id) {
                    // firefox_path 只回溯祖先：文件夹自身标题也要拼入路径
                    let title = row.title.trim();
                    if !title.is_empty() {
                        segments.push(title.to_string());
                    }
                    if !segments.is_empty() {
                        folders.insert(segments.join(" / "));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(FirefoxData {
        urls,
        folders,
        total,
    })
}

async fn apply_export(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let payload = arg(args, 0);
    let profile = lookup_profile(&payload)?;
    let params = parse_export_params(&payload)?;
    let (selected, cats) = load_selection(state, &params)?;

    // 所有写盘路径串行化：两个导出 / 还原绝不能并发覆盖同一个 Bookmarks
    let _write_guard = BROWSER_WRITE_LOCK.lock().await;

    // Firefox 或显式 forceHtml：只读解析现有书签做全库去重，生成真正的无重复 HTML。
    // 该路径不写浏览器文件，因此浏览器运行中同样可用。
    if profile.engine == "firefox" || params.force_html {
        let engine = profile.engine;
        let dir = profile.dir.clone();
        let existing =
            crate::netcore::run_blocking(move || -> Result<HashMap<String, String>, String> {
                if engine == "firefox" {
                    Ok(load_firefox_data(&dir)?.urls)
                } else {
                    Ok(browser_url_index(&read_chromium_json(
                        &dir.join("Bookmarks"),
                    )?))
                }
            })
            .await??;
        let mut seen = existing;
        let mut kept = Vec::new();
        let mut skipped = 0usize;
        for item in &selected {
            let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
            if url.is_empty() {
                continue;
            }
            let canonical = importer::canonical_url(url);
            if seen.contains_key(&canonical) {
                skipped += 1;
                continue;
            }
            seen.insert(
                canonical,
                item.get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or(url)
                    .to_string(),
            );
            kept.push(item.clone());
        }
        let pruned = io::prune_categories_for_bookmarks(&cats, &kept);
        let html = netscape::export(&pruned, &kept);
        let (title, default_name) = if profile.engine == "firefox" {
            ("导出 Firefox 去重书签", "firefox-bookmarks-dedup.html")
        } else {
            ("导出浏览器去重书签", "browser-bookmarks-dedup.html")
        };
        let Some(path) = io::pick_save(state, title, default_name, vec!["html"]).await else {
            return Ok(json!({ "ok": false, "canceled": true }));
        };
        let write_path = path.clone();
        crate::netcore::run_blocking(move || io::write_atomic(&write_path, html.as_bytes()))
            .await??;
        return Ok(json!({
            "ok": true,
            "mode": "html_guided",
            "path": path.to_string_lossy(),
            "added": kept.len(),
            "skippedDuplicates": skipped,
        }));
    }

    // Chromium 直写：运行态探测失败也拒绝（fail-closed）
    let exe_names = profile.exe_names.clone();
    match crate::netcore::run_blocking(move || is_browser_running(&exe_names)).await {
        Ok(Ok(false)) => {}
        Ok(Ok(true)) => {
            return Ok(json!({
                "error": format!("检测到 {} 正在运行，请完全关闭后再导出", profile.browser_name),
                "browserRunning": true
            }));
        }
        Ok(Err(err)) | Err(err) => {
            return Ok(json!({
                "error": format!(
                    "无法确认 {} 是否正在运行，已安全拒绝写入：{err}",
                    profile.browser_name
                ),
                "browserRunning": true
            }));
        }
    }

    let path = profile.dir.join("Bookmarks");
    let (backup_name, counts) =
        crate::netcore::run_blocking(move || -> Result<(String, ApplyCounts), String> {
            let backup_name = create_backup(&path)?;
            let counts = apply_chromium_file(&path, &selected, &cats, &params)?;
            Ok((backup_name, counts))
        })
        .await??;
    Ok(json!({
        "ok": true,
        "mode": "direct",
        "added": counts.added,
        "skippedDuplicates": counts.skipped_duplicates,
        "updated": counts.updated,
        "foldersCreated": counts.folders_created,
        "backupName": backup_name,
    }))
}

// ---------------------------------------------------------------------------
// 备份还原
// ---------------------------------------------------------------------------

async fn restore_backup(args: &[Value]) -> Result<Value, String> {
    let payload = arg(args, 0);
    let profile = lookup_profile(&payload)?;
    if profile.engine != "chromium" || !profile.can_direct_write {
        return Ok(as_error("该浏览器不支持直接还原备份"));
    }
    let name = payload
        .get("backupName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if let Err(err) = validate_backup_name(name) {
        return Ok(as_error(&err));
    }
    let _write_guard = BROWSER_WRITE_LOCK.lock().await;
    let exe_names = profile.exe_names.clone();
    match crate::netcore::run_blocking(move || is_browser_running(&exe_names)).await {
        Ok(Ok(false)) => {}
        Ok(Ok(true)) => {
            return Ok(json!({
                "error": format!("检测到 {} 正在运行，请完全关闭后再还原", profile.browser_name),
                "browserRunning": true
            }));
        }
        Ok(Err(err)) | Err(err) => {
            return Ok(json!({
                "error": format!(
                    "无法确认 {} 是否正在运行，已安全拒绝还原：{err}",
                    profile.browser_name
                ),
                "browserRunning": true
            }));
        }
    }
    let dir = profile.dir.clone();
    let name = name.to_string();
    crate::netcore::run_blocking(move || restore_backup_file(&dir, &name)).await??;
    Ok(json!({ "ok": true }))
}

/// 备份还原的纯文件实现：名称双重校验 + JSON 结构校验 + 原子写回。
fn restore_backup_file(dir: &Path, name: &str) -> Result<(), String> {
    validate_backup_name(name)?;
    let backup_path = dir.join(name);
    if backup_path.parent() != Some(dir) {
        return Err("备份文件路径非法".to_string());
    }
    let text = std::fs::read_to_string(&backup_path).map_err(|e| format!("读取备份失败: {e}"))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("备份内容不是合法 JSON: {e}"))?;
    if !value.is_object() || !value.get("roots").is_some_and(Value::is_object) {
        return Err("备份内容不是合法的书签 JSON（缺少 roots）".to_string());
    }
    io::write_atomic(&dir.join("Bookmarks"), text.as_bytes())
}

// ---------------------------------------------------------------------------
// 通道分发
// ---------------------------------------------------------------------------

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "browser:listProfiles" => Some(list_profiles().await),
        "browser:previewImport" => Some(preview_import(state, args).await),
        "browser:previewExport" => Some(preview_export(state, args).await),
        "browser:applyExport" => Some(apply_export(state, args).await),
        "browser:restoreBackup" => Some(restore_backup(args).await),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 定向单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bm-browser-sync-{tag}-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_categories() -> Vec<Value> {
        vec![
            json!({ "id": "cat-dev", "name": "开发", "parentId": null, "order": 0 }),
            json!({ "id": "cat-front", "name": "前端", "parentId": "cat-dev", "order": 0 }),
        ]
    }

    fn sample_bookmarks() -> Vec<Value> {
        vec![
            json!({
                "id": "b1",
                "url": "https://a.example/x",
                "title": "A",
                "categoryId": "cat-front",
                "addedAt": 1_700_000_000_000i64
            }),
            json!({
                "id": "b2",
                "url": "https://b.example/y",
                "title": "B",
                "categoryId": "cat-front",
                "addedAt": 1_700_000_000_000i64
            }),
        ]
    }

    fn empty_chromium() -> Value {
        json!({
            "checksum": "",
            "roots": {
                "bookmark_bar": {
                    "children": [], "date_added": "0", "date_modified": "0",
                    "guid": "00000000-0000-0000-0000-000000000001",
                    "id": "1", "name": "书签栏", "type": "folder"
                },
                "other": {
                    "children": [], "date_added": "0", "date_modified": "0",
                    "guid": "00000000-0000-0000-0000-000000000002",
                    "id": "2", "name": "其他书签", "type": "folder"
                },
                "synced": {
                    "children": [], "date_added": "0", "date_modified": "0",
                    "guid": "00000000-0000-0000-0000-000000000003",
                    "id": "3", "name": "移动设备书签", "type": "folder"
                }
            },
            "version": 1
        })
    }

    fn write_json(path: &Path, value: &Value) {
        fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn export_params(mode: &str) -> ExportParams {
        ExportParams {
            scope: "all".to_string(),
            ids: Vec::new(),
            category_id: String::new(),
            target_root: "bookmark_bar".to_string(),
            mode: mode.to_string(),
            subfolder_name: DEFAULT_SUBFOLDER.to_string(),
            update_title: false,
            force_html: false,
        }
    }

    // 1. RFC 1321 标准向量 + Chromium 校验和确定性
    #[test]
    fn md5_matches_rfc1321_vectors_and_checksum_is_deterministic() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");

        let document = empty_chromium();
        let first = compute_bookmarks_checksum(&document);
        let second = compute_bookmarks_checksum(&document);
        assert_eq!(first, second);
        assert_eq!(first.len(), 32);
        assert!(first
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

        let mut changed = document.clone();
        changed["roots"]["bookmark_bar"]["children"] = json!([{
            "date_added": "0",
            "guid": "00000000-0000-0000-0000-000000000004",
            "id": "50",
            "name": "X",
            "type": "url",
            "url": "https://x.example/"
        }]);
        assert_ne!(first, compute_bookmarks_checksum(&changed));
    }

    // 2. merge_dedup：保留多级目录，连续导出严格零重复
    #[test]
    fn merge_dedup_preserves_nested_folders_and_never_duplicates() {
        let dir = temp_dir("merge");
        let path = dir.join("Bookmarks");
        write_json(&path, &empty_chromium());
        let cats = sample_categories();
        let books = sample_bookmarks();
        let params = export_params("merge_dedup");

        let first = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(first.added, 2);
        assert_eq!(first.folders_created, 2);

        let saved = read_json(&path);
        let bar = saved["roots"]["bookmark_bar"]["children"].as_array().unwrap();
        assert_eq!(bar.len(), 1);
        assert_eq!(bar[0]["name"], json!("开发"));
        let front = bar[0]["children"].as_array().unwrap();
        assert_eq!(front[0]["name"], json!("前端"));
        assert_eq!(front[0]["children"].as_array().unwrap().len(), 2);
        assert_eq!(saved["checksum"].as_str().unwrap().len(), 32);

        let second = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(second.added, 0);
        assert_eq!(second.skipped_duplicates, 2);
        assert_eq!(second.folders_created, 0);
        assert_eq!(browser_url_index(&read_json(&path)).len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    // 3. onTitleDiff=update_title 原地更新，不新增重复项
    #[test]
    fn update_title_updates_in_place_without_duplicating() {
        let dir = temp_dir("title");
        let path = dir.join("Bookmarks");
        write_json(&path, &empty_chromium());
        let cats = sample_categories();
        let mut books = vec![json!({
            "id": "b1",
            "url": "https://a.example/x",
            "title": "旧标题",
            "categoryId": null
        })];
        let mut params = export_params("merge_dedup");
        let first = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(first.added, 1);

        books[0]["title"] = json!("新标题");
        params.update_title = true;
        let second = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(second.added, 0);
        assert_eq!(second.skipped_duplicates, 1);
        assert_eq!(second.updated, 1);

        let saved = read_json(&path);
        let index = browser_url_index(&saved);
        assert_eq!(index.len(), 1);
        assert_eq!(
            index[&importer::canonical_url("https://a.example/x")],
            "新标题"
        );
        let _ = fs::remove_dir_all(dir);
    }

    // 4. subfolder_dedup 与 replace_root 结构
    #[test]
    fn subfolder_and_replace_modes_build_expected_structures() {
        let dir = temp_dir("modes");
        let path = dir.join("Bookmarks");
        let cats = sample_categories();
        let books = sample_bookmarks();

        write_json(&path, &empty_chromium());
        let mut params = export_params("subfolder_dedup");
        params.subfolder_name = "BookmarkPro 导出".to_string();
        let first = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(first.added, 2);
        assert_eq!(first.folders_created, 3, "子文件夹 + 开发 + 前端");
        let saved = read_json(&path);
        let base = &saved["roots"]["bookmark_bar"]["children"][0];
        assert_eq!(base["name"], json!("BookmarkPro 导出"));
        assert_eq!(base["children"][0]["name"], json!("开发"));
        let second = apply_chromium_file(&path, &books, &cats, &params).unwrap();
        assert_eq!(second.added, 0);
        assert_eq!(second.skipped_duplicates, 2);

        let mut initial = empty_chromium();
        initial["roots"]["bookmark_bar"]["children"] = json!([{
            "date_added": "0",
            "guid": "00000000-0000-0000-0000-0000000000aa",
            "id": "77",
            "name": "旧书签",
            "type": "url",
            "url": "https://old.example/"
        }]);
        write_json(&path, &initial);
        let counts =
            apply_chromium_file(&path, &books, &cats, &export_params("replace_root")).unwrap();
        assert_eq!(counts.added, 2);
        assert_eq!(counts.folders_created, 2);
        let saved = read_json(&path);
        let bar = saved["roots"]["bookmark_bar"]["children"].as_array().unwrap();
        assert_eq!(bar.len(), 1);
        assert_eq!(bar[0]["name"], json!("开发"));
        assert!(!serde_json::to_string(&saved).unwrap().contains("old.example"));
        let _ = fs::remove_dir_all(dir);
    }

    // 5. 备份轮转最多 5 份 + 还原拒绝路径穿越
    #[test]
    fn backup_rotation_keeps_latest_five_and_rejects_traversal() {
        let dir = temp_dir("backup");
        let path = dir.join("Bookmarks");
        fs::write(&path, "{}").unwrap();
        for index in 1..=7 {
            create_backup_with_stamp(&path, &format!("20260101-00000{index}")).unwrap();
        }
        let names = backup_names(&dir);
        assert_eq!(names.len(), 5);
        for index in 3..=7 {
            assert!(names.contains(&format!("{BACKUP_PREFIX}20260101-00000{index}")));
        }
        for index in 1..=2 {
            assert!(!names.contains(&format!("{BACKUP_PREFIX}20260101-00000{index}")));
        }

        assert!(validate_backup_name("../Bookmarks").is_err());
        assert!(validate_backup_name("Bookmarks.bmpro.bak...\\evil").is_err());
        assert!(validate_backup_name("Bookmarks.bmpro.bak.20260101-000001/..").is_err());
        assert!(validate_backup_name("Bookmarks").is_err());
        assert!(validate_backup_name("Bookmarks.bmpro.bak.20260101-000001").is_ok());
        let _ = fs::remove_dir_all(dir);
    }

    // 6. Firefox 临时 SQLite：扫描保留目录树，导出预览准确跳过已有 URL
    fn create_firefox_db(dir: &Path) {
        let conn = Connection::open(dir.join("places.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT);
             CREATE TABLE moz_bookmarks (
                 id INTEGER PRIMARY KEY,
                 type INTEGER,
                 fk INTEGER,
                 parent INTEGER,
                 position INTEGER,
                 title TEXT,
                 dateAdded INTEGER
             );",
        )
        .unwrap();
        let roots = [
            (1i64, 0i64, "", 2i64),
            (2, 1, "书签菜单", 2),
            (3, 1, "书签工具栏", 2),
            (4, 1, "tags", 2),
            (5, 1, "未分类书签", 2),
            (6, 1, "移动设备书签", 2),
        ];
        for (id, parent, title, node_type) in roots {
            conn.execute(
                "INSERT INTO moz_bookmarks (id, type, fk, parent, position, title, dateAdded) \
                 VALUES (?1, ?2, NULL, ?3, 0, ?4, 0)",
                rusqlite::params![id, node_type, parent, title],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (10,2,NULL,3,0,'开发',0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (11,2,NULL,10,0,'前端',0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_places (id,url,title) VALUES (100,'https://a.example/x','A')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (20,1,100,11,0,'A',1700000000000000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_places (id,url,title) VALUES (101,'https://b.example/y','B')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (21,1,101,3,1,'B',1700000000000000)",
            [],
        )
        .unwrap();
        // tags 子树：必须被整体跳过
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (30,2,NULL,4,0,'tag-folder',0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_places (id,url,title) VALUES (102,'https://tagged.example/z','T')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id,type,fk,parent,position,title,dateAdded) \
             VALUES (31,1,102,30,0,'T',0)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn firefox_scan_keeps_tree_and_export_preview_skips_existing_urls() {
        let dir = temp_dir("firefox");
        create_firefox_db(&dir);

        let plan = plan_from_firefox(&dir, "Firefox (测试)").unwrap();
        assert_eq!(plan.total, 2, "tags 子树必须跳过");
        assert_eq!(plan.suggested_env_name, "Firefox (测试)");
        assert!(!plan
            .bookmarks
            .iter()
            .any(|item| item["url"] == json!("https://tagged.example/z")));
        let names: Vec<&str> = plan
            .new_categories
            .iter()
            .filter_map(|cat| cat["name"].as_str())
            .collect();
        assert!(names.contains(&"开发"), "目录树必须保留: {names:?}");
        assert!(names.contains(&"前端"), "多级目录必须保留: {names:?}");
        let front_id = plan
            .new_categories
            .iter()
            .find(|cat| cat["name"] == json!("前端"))
            .and_then(|cat| cat["id"].as_str())
            .unwrap();
        let first = plan
            .bookmarks
            .iter()
            .find(|item| item["url"] == json!("https://a.example/x"))
            .unwrap();
        assert_eq!(first["categoryId"], json!(front_id));

        let data = load_firefox_data(&dir).unwrap();
        assert_eq!(data.total, 2);
        let selected = vec![
            json!({ "id": "x1", "url": "https://a.example/x/", "title": "重复 A", "categoryId": null }),
            json!({ "id": "x2", "url": "https://c.example/new", "title": "新 C", "categoryId": null }),
        ];
        let simulation = simulate_export(
            &selected,
            &[],
            &data.urls,
            &data.folders,
            &export_params("merge_dedup"),
            data.total,
            false,
        );
        assert_eq!(simulation.duplicate_skipped, 1);
        assert_eq!(simulation.to_add, 1);
        assert_eq!(simulation.title_updated, 0);
        let _ = fs::remove_dir_all(dir);
    }

    // ---- E4-R：边界与安全加固 ----

    #[test]
    fn subfolder_dedup_counts_uncategorized_folder() {
        let mut params = export_params("subfolder_dedup");
        params.subfolder_name = "BookmarkPro 导出".to_string();
        let selected = vec![json!({
            "id": "u1",
            "url": "https://uncategorized.example/",
            "title": "未分类",
            "categoryId": null
        })];
        let simulation = simulate_export(
            &selected,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            &params,
            0,
            true,
        );
        assert_eq!(simulation.to_add, 1);
        assert!(
            simulation.new_folders >= 1,
            "未分类书签也必须先建子文件夹: {}",
            simulation.new_folders
        );
        assert_eq!(
            simulation.add_samples[0]["folder"],
            json!("BookmarkPro 导出")
        );
    }

    #[test]
    fn batch_duplicates_never_count_as_title_updates() {
        let dir = temp_dir("batch-dup");
        let path = dir.join("Bookmarks");
        write_json(&path, &empty_chromium());
        let mut params = export_params("merge_dedup");
        params.update_title = true;

        // 同一批里两条相同 URL、不同标题：只新增 1 条，第二条跳过且不触发改名
        let batch = vec![
            json!({ "id": "a", "url": "https://dup.example/x", "title": "标题一", "categoryId": null }),
            json!({ "id": "b", "url": "https://dup.example/x/", "title": "标题二", "categoryId": null }),
        ];
        let counts = apply_chromium_file(&path, &batch, &[], &params).unwrap();
        assert_eq!(counts.added, 1);
        assert_eq!(counts.updated, 0);
        assert_eq!(counts.skipped_duplicates, 1);
        let simulation = simulate_export(
            &batch,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            &params,
            0,
            true,
        );
        assert_eq!(simulation.to_add, 1);
        assert_eq!(simulation.title_updated, 0);
        assert_eq!(simulation.duplicate_skipped, 1);

        // 空标题绝不覆盖浏览器原标题
        let mut initial = empty_chromium();
        initial["roots"]["bookmark_bar"]["children"] = json!([{
            "date_added": "0",
            "guid": "00000000-0000-0000-0000-0000000000bb",
            "id": "70",
            "name": "浏览器原标题",
            "type": "url",
            "url": "https://dup.example/x"
        }]);
        write_json(&path, &initial);
        let blank = vec![json!({
            "id": "c",
            "url": "https://dup.example/x",
            "title": "",
            "categoryId": null
        })];
        let counts = apply_chromium_file(&path, &blank, &[], &params).unwrap();
        assert_eq!(counts.added, 0);
        assert_eq!(counts.updated, 0);
        assert_eq!(counts.skipped_duplicates, 1);
        let saved = read_json(&path);
        assert_eq!(
            browser_url_index(&saved)[&importer::canonical_url("https://dup.example/x")],
            "浏览器原标题"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn replace_root_keeps_orphan_category_bookmarks() {
        let dir = temp_dir("orphan");
        let path = dir.join("Bookmarks");
        write_json(&path, &empty_chromium());
        let cats = vec![json!({
            "id": "cat-orphan",
            "name": "孤儿分类",
            "parentId": "missing-parent",
            "order": 0
        })];
        let books = vec![json!({
            "id": "o1",
            "url": "https://orphan.example/",
            "title": "O",
            "categoryId": "cat-orphan",
            "addedAt": 1
        })];
        let counts =
            apply_chromium_file(&path, &books, &cats, &export_params("replace_root")).unwrap();
        assert_eq!(counts.added, 1);
        assert_eq!(counts.folders_created, 1);

        let saved = read_json(&path);
        let bar = saved["roots"]["bookmark_bar"]["children"].as_array().unwrap();
        assert_eq!(bar.len(), 1, "孤儿分类必须挂到根，不能静默丢弃");
        assert_eq!(bar[0]["name"], json!("孤儿分类"));
        let children = bar[0]["children"].as_array().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0]["url"], json!("https://orphan.example/"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn checksum_handles_unicode_emoji_and_null_synced() {
        let document = json!({
            "roots": {
                "bookmark_bar": {
                    "children": [{
                        "children": [{
                            "date_added": "0",
                            "guid": "00000000-0000-0000-0000-0000000000cc",
                            "id": "11",
                            "name": "中文 🚀 标题",
                            "type": "url",
                            "url": "https://a.example/中文"
                        }],
                        "id": "10",
                        "name": "文件夹 🚀",
                        "type": "folder"
                    }],
                    "id": "1",
                    "name": "书签栏 🚀",
                    "type": "folder"
                },
                "other": { "children": [], "id": "2", "name": "其他书签", "type": "folder" },
                "synced": null
            }
        });
        let first = compute_bookmarks_checksum(&document);
        assert_eq!(first, compute_bookmarks_checksum(&document));
        assert_eq!(first.len(), 32);
        assert!(first
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn restore_backup_validates_roots_and_restores() {
        let dir = temp_dir("restore");
        let bookmarks = dir.join("Bookmarks");
        fs::write(&bookmarks, r#"{"roots":{}}"#).unwrap();

        let valid_name = format!("{BACKUP_PREFIX}20260101-120000-001");
        fs::write(
            dir.join(&valid_name),
            r#"{"roots":{"bookmark_bar":{"children":[]}}}"#,
        )
        .unwrap();
        restore_backup_file(&dir, &valid_name).unwrap();
        let restored = fs::read_to_string(&bookmarks).unwrap();
        assert!(restored.contains("bookmark_bar"));

        let missing_roots = format!("{BACKUP_PREFIX}20260101-120001-002");
        fs::write(dir.join(&missing_roots), r#"{"version":1}"#).unwrap();
        let err = restore_backup_file(&dir, &missing_roots).unwrap_err();
        assert!(err.contains("roots"), "实际错误: {err}");

        // 路径穿越名称仍然被拒
        assert!(restore_backup_file(&dir, "../Bookmarks").is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(all(test, windows))]
    #[test]
    fn running_processes_succeeds_without_pipe_deadlock() {
        // 真实 Windows 桌面 tasklist 输出远超 4KB：验证并发读取后不再超时
        let processes = running_processes().expect("tasklist 探测应返回 Ok");
        assert!(
            !processes.is_empty(),
            "真实 Windows 至少应检测到一个系统进程"
        );
    }
}
