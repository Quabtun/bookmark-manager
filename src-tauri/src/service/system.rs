//! 系统交互：打开浏览器、探测已安装浏览器、读取系统代理。

use serde_json::{json, Value};

use crate::db::kv;
use crate::state::AppState;

use super::{arg, as_error};

const BROWSER_PATHS: [(&str, &[&str]); 3] = [
    (
        "chrome",
        &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ],
    ),
    (
        "edge",
        &[
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ],
    ),
    (
        "firefox",
        &[
            r"C:\Program Files\Mozilla Firefox\firefox.exe",
            r"C:\Program Files (x86)\Mozilla Firefox\firefox.exe",
        ],
    ),
];

fn find_browser(key: &str) -> Option<String> {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let mut candidates: Vec<String> = BROWSER_PATHS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, paths)| paths.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    match key {
        "chrome" => candidates.push(format!(r"{local}\Google\Chrome\Application\chrome.exe")),
        "edge" => candidates.push(format!(r"{local}\Microsoft\Edge\Application\msedge.exe")),
        "firefox" => candidates.push(format!(r"{local}\Mozilla Firefox\firefox.exe")),
        _ => {}
    }
    candidates.into_iter().find(|path| std::path::Path::new(path).exists())
}

/// 只允许 http/https，拒绝控制字符、空白与 `-` 开头参数注入。
fn validate_external_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL 为空".to_string());
    }
    if trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL 含非法字符".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "URL 格式无效".to_string())?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err("仅允许打开 http/https 链接".to_string()),
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        return Err("URL 缺少主机名".to_string());
    }
    Ok(parsed.to_string())
}

/// 自定义浏览器路径不得指向脚本解释器 / LOLBins，避免变成任意程序执行。
fn is_forbidden_interpreter(path: &str) -> bool {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or("");
    const FORBIDDEN_NAMES: &[&str] = &[
        "cmd", "powershell", "pwsh", "wscript", "cscript", "mshta", "explorer", "bash", "sh",
        "zsh", "dash", "ksh", "python", "python3", "py", "node", "nodejs", "deno", "bun",
        "osascript", "rundll32", "regsvr32", "certutil", "wt", "conhost", "msiexec", "wmic",
        "installutil", "msbuild", "forfiles", "pcalua", "curl", "bitsadmin",
    ];
    if FORBIDDEN_NAMES.contains(&stem) {
        return true;
    }
    const FORBIDDEN_EXT: &[&str] = &[
        "bat", "cmd", "vbs", "vbe", "js", "jse", "ps1", "psm1", "hta", "scr", "com", "pif",
        "wsf", "wsh", "msi", "reg", "cpl", "jar",
    ];
    std::path::Path::new(path)
        .extension()
        .and_then(|v| v.to_str())
        .map(|ext| FORBIDDEN_EXT.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// 自定义浏览器路径校验：拒绝 UNC、相对路径、脚本解释器与非 exe。
fn validate_browser_path(path: &str) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("路径为空".to_string());
    }
    if path.starts_with(r"\\") || path.starts_with("//") {
        return Err("不允许 UNC 网络路径".to_string());
    }
    let target = std::path::Path::new(path);
    if !target.is_absolute() {
        return Err("必须是绝对路径".to_string());
    }
    if !target.is_file() {
        return Err("文件不存在".to_string());
    }
    if is_forbidden_interpreter(path) {
        return Err("指向脚本解释器或 LOLBin".to_string());
    }
    #[cfg(windows)]
    {
        let ok = target
            .extension()
            .and_then(|v| v.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !ok {
            return Err("Windows 浏览器必须是 .exe".to_string());
        }
    }
    Ok(())
}

fn open_url(state: &AppState, url: &str) -> Result<Value, String> {
    let url = match validate_external_url(url) {
        Ok(url) => url,
        Err(err) => return Ok(as_error(&err)),
    };
    let settings = state.root_db().ok().and_then(|db| kv::settings(&db).ok());
    let browser = settings
        .as_ref()
        .and_then(|s| s.get("defaultBrowser"))
        .cloned()
        .unwrap_or_else(|| json!({ "preset": "system", "path": "" }));
    let preset = browser.get("preset").and_then(|v| v.as_str()).unwrap_or("system");
    let custom = browser.get("path").and_then(|v| v.as_str()).unwrap_or("");

    if preset != "system" {
        let exe = if preset == "custom" {
            custom.trim().to_string()
        } else {
            // 预设浏览器只使用可信安装路径，绝不回退到用户自定义路径
            find_browser(preset).unwrap_or_default()
        };
        let exe_path = if preset == "custom" {
            if let Err(err) = validate_browser_path(&exe) {
                return Ok(as_error(&format!("自定义浏览器不可用: {err}")));
            }
            match state.authorized_path(std::path::Path::new(&exe)) {
                Some(path) => path,
                None => {
                    return Ok(as_error(
                        "自定义浏览器路径未授权，请在设置中重新选择浏览器文件",
                    ))
                }
            }
        } else {
            std::path::PathBuf::from(&exe)
        };
        let valid = !exe.is_empty()
            && exe_path.is_file()
            && !is_forbidden_interpreter(&exe);
        if valid {
            // `--` 之后的参数不会被浏览器当作命令行开关解析
            match std::process::Command::new(&exe_path)
                .arg("--")
                .arg(&url)
                .spawn()
            {
                Ok(_) => return Ok(json!(true)),
                Err(err) => {
                    eprintln!("[browser] 启动 {} 失败: {err}，回退系统默认", exe_path.display());
                }
            }
        } else if preset == "custom" {
            return Ok(as_error("自定义浏览器路径不可用或指向脚本解释器"));
        }
    }
    match open::that(&url) {
        Ok(()) => Ok(json!(true)),
        Err(err) => Ok(as_error(&format!("打开链接失败: {err}"))),
    }
}

fn detect_browsers() -> Value {
    let mut out = serde_json::Map::new();
    for (key, _) in BROWSER_PATHS {
        let path = find_browser(key);
        out.insert(
            key.to_string(),
            json!({ "installed": path.is_some(), "path": path }),
        );
    }
    out.insert("system".into(), json!({ "installed": true, "path": "(系统默认)" }));
    Value::Object(out)
}

/// 系统 / 环境变量代理探测：实现统一收敛到 `diagnose::detect_system_proxy`，
/// 保证「设置页显示的系统代理」与「诊断引擎用于双路复核的代理」完全同源。
fn detect_proxy() -> Value {
    match crate::diagnose::detect_system_proxy() {
        Some(hint) => json!({
            "found": true,
            // 展示用纯主机名：Windows 分协议串解析出的 host 可能带 `socks5://`
            "host": hint.bare_host(),
            "port": hint.port,
            "type": hint.kind,
            "source": hint.source
        }),
        None => json!({ "found": false, "host": "", "port": "", "type": "http", "source": "" }),
    }
}

/// 读取系统剪贴板纯文本（Windows 原生，避免 WebView 的剪贴板权限限制）。
#[cfg(windows)]
fn read_clipboard_text() -> Result<String, String> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(String::new());
        }
        let mut opened = false;
        // 剪贴板可能被其它进程短暂占用，最多重试 5 次
        for _ in 0..5 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if !opened {
            return Err("剪贴板正被其它程序占用".to_string());
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            let _ = CloseClipboard();
            return Ok(String::new());
        }
        let ptr = GlobalLock(handle);
        let mut text = String::new();
        if !ptr.is_null() {
            let units = GlobalSize(handle) / 2;
            if units > 0 {
                let slice = std::slice::from_raw_parts(ptr as *const u16, units);
                let len = slice.iter().position(|c| *c == 0).unwrap_or(slice.len());
                text = String::from_utf16_lossy(&slice[..len]);
            }
            let _ = GlobalUnlock(handle);
        }
        let _ = CloseClipboard();
        Ok(text)
    }
}

#[cfg(not(windows))]
fn read_clipboard_text() -> Result<String, String> {
    Ok(String::new())
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "browser:open" => {
            let url = arg(args, 0);
            open_url(state, url.as_str().unwrap_or(""))
        }
        "clipboard:read" => read_clipboard_text().map(|text| json!({ "text": text })),
        "browser:detect" => Ok(detect_browsers()),
        "browser:pick" => {
            match super::io::pick_file(state, "选择浏览器可执行文件", Vec::new()).await {
                Some(path) => {
                    state.authorize_path(&path);
                    Ok(json!({ "canceled": false, "path": path.to_string_lossy() }))
                }
                None => Ok(json!({ "canceled": true, "path": "" })),
            }
        }
        "proxy:detect" => Ok(detect_proxy()),
        "bm:qrcode" => {
            let text_value = arg(args, 0);
            let text = text_value.as_str().unwrap_or("");
            let size = arg(args, 1)
                .as_u64()
                .unwrap_or(256)
                .clamp(96, 1024) as u32;
            if text.trim().is_empty() {
                Ok(as_error("二维码内容为空"))
            } else {
                match qrcode::QrCode::new(text.as_bytes()) {
                    Ok(code) => {
                        use base64::Engine;
                        let svg = code
                            .render::<qrcode::render::svg::Color>()
                            .min_dimensions(size, size)
                            .build();
                        let encoded = base64::engine::general_purpose::STANDARD.encode(svg);
                        Ok(json!({
                            "dataUrl": format!("data:image/svg+xml;base64,{encoded}"),
                            "size": size
                        }))
                    }
                    Err(err) => Ok(as_error(&format!("生成二维码失败: {err}"))),
                }
            }
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_url_rejects_dangerous_schemes_and_flags() {
        assert!(validate_external_url("https://example.com/a?b=1").is_ok());
        assert!(validate_external_url("http://example.com").is_ok());
        assert!(validate_external_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("-Start-Process calc").is_err());
        assert!(validate_external_url("https://example.com/ calc").is_err());
        assert!(validate_external_url("https://example.com/\n--flag").is_err());
        assert!(validate_external_url("").is_err());
    }

    #[test]
    fn script_interpreters_are_rejected_for_custom_browser() {
        assert!(is_forbidden_interpreter(r"C:\Windows\System32\cmd.exe"));
        assert!(is_forbidden_interpreter(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        assert!(is_forbidden_interpreter(r"C:\Windows\System32\mshta.exe"));
        for name in [
            "browser.bat",
            "browser.cmd",
            "browser.vbs",
            "browser.js",
            "browser.ps1",
            "browser.hta",
            "browser.scr",
            "rundll32.exe",
            "regsvr32.exe",
            "certutil.exe",
            "wt.exe",
            "conhost.exe",
            "/bin/sh",
            "/usr/bin/python3",
            "/usr/bin/osascript",
        ] {
            assert!(
                is_forbidden_interpreter(name),
                "{name} 必须被识别为脚本解释器/LOLBin"
            );
        }
        assert!(!is_forbidden_interpreter(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ));
    }

    #[test]
    fn browser_path_rejects_unc_relative_and_script_files() {
        assert!(validate_browser_path(r"\\evil-host\share\chrome.exe").is_err());
        assert!(validate_browser_path("chrome.exe").is_err());
        let dir = std::env::temp_dir().join(format!(
            "bm-browser-test-{}-{}",
            std::process::id(),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bat = dir.join("evil.bat");
        std::fs::write(&bat, b"@echo off").unwrap();
        assert!(validate_browser_path(bat.to_string_lossy().as_ref()).is_err());
    }
}
