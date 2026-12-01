//! WebDAV 私有云同步（坚果云 / Nextcloud / 群晖 NAS）。
//!
//! 设计取舍：
//! - 配置里的密码用 Rust 侧 `security::seal` 加密（Windows DPAPI / 其它平台 AES-GCM）；
//! - 远端文件是 BookmarkPro 的 JSON 快照，不依赖任何第三方服务端；
//! - 合并策略是「按 id 取 updatedAt 更新的一份」的并集，删除不传播，避免误删本地数据。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, kv, Db};
use crate::state::AppState;

use super::arg;

const KEY_CONFIG: &str = "webdav:config";
const DEFAULT_REMOTE_FILE: &str = "bookmarkpro-sync.json";

fn default_config() -> Value {
    json!({
        "url": "",
        "username": "",
        "passwordSealed": "",
        "remotePath": DEFAULT_REMOTE_FILE,
        "enabled": false,
        "intervalMinutes": 30,
        "allowPrivateNetwork": false,
        "allowInsecureHttp": false,
        "lastSyncAt": 0,
        "lastSyncAtByEnv": {},
        "lastResult": ""
    })
}

fn load_raw(db: &Db) -> Value {
    kv::get(db, KEY_CONFIG)
        .ok()
        .flatten()
        .filter(|v| v.is_object())
        .unwrap_or_else(default_config)
}

fn masked_config(db: &Db) -> Value {
    let mut config = load_raw(db);
    let has_password = config
        .get("passwordSealed")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if let Some(map) = config.as_object_mut() {
        map.remove("passwordSealed");
        map.insert("hasPassword".into(), json!(has_password));
        map.insert("password".into(), json!(""));
    }
    config
}

fn save_config(
    db: &Db,
    key_dir: &std::path::Path,
    patch: &Value,
) -> Result<Value, String> {
    let mut config = load_raw(db);
    let Some(target) = config.as_object_mut() else {
        return Err("WebDAV 配置损坏".to_string());
    };
    for key in ["url", "username", "remotePath"] {
        if let Some(value) = patch.get(key) {
            target.insert(key.into(), value.clone());
        }
    }
    if let Some(value) = patch.get("enabled") {
        target.insert("enabled".into(), json!(value.as_bool().unwrap_or(false)));
    }
    if let Some(value) = patch.get("intervalMinutes") {
        target.insert(
            "intervalMinutes".into(),
            json!(value.as_i64().unwrap_or(30).clamp(5, 24 * 60)),
        );
    }
    for key in ["allowPrivateNetwork", "allowInsecureHttp"] {
        if let Some(value) = patch.get(key) {
            target.insert(key.into(), json!(value.as_bool().unwrap_or(false)));
        }
    }
    if let Some(password) = patch.get("password").and_then(|v| v.as_str()) {
        if !password.is_empty() {
            target.insert(
                "passwordSealed".into(),
                json!(super::security::seal(key_dir, password)?),
            );
        }
    }
    if patch.get("clearPassword").and_then(|v| v.as_bool()).unwrap_or(false) {
        target.insert("passwordSealed".into(), json!(""));
    }
    kv::set(db, KEY_CONFIG, &config)?;
    Ok(masked_config(db))
}

fn remote_url(config: &Value) -> Result<String, String> {
    let base = config.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
    if base.is_empty() {
        return Err("WebDAV 地址为空".to_string());
    }
    let parsed = url::Url::parse(base).map_err(|_| "WebDAV 地址格式无效".to_string())?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("WebDAV 地址必须是 http/https".to_string());
    }
    let is_local = match parsed.host() {
        Some(url::Host::Domain(domain)) => crate::netcore::is_local_hostname(domain),
        Some(url::Host::Ipv4(v4)) => v4.is_loopback(),
        Some(url::Host::Ipv6(v6)) => v6.is_loopback(),
        None => false,
    };
    if parsed.scheme() == "http"
        && !is_local
        && !config
            .get("allowInsecureHttp")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return Err("WebDAV 使用明文 HTTP，请改用 HTTPS 或显式允许不安全连接".to_string());
    }
    let path = config
        .get("remotePath")
        .and_then(|v| v.as_str())
        .unwrap_or("bookmarkpro-sync.json")
        .trim()
        .trim_start_matches('/');
    if path.is_empty()
        || path.contains("..")
        || path.contains('?')
        || path.contains('#')
        || path.contains('\\')
        || !path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
    {
        return Err("WebDAV 远程路径非法".to_string());
    }
    Ok(format!("{}/{}", base.trim_end_matches('/'), path))
}

fn auth(config: &Value, key_dir: &std::path::Path) -> Result<(String, String), String> {
    let username = config
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let sealed = config
        .get("passwordSealed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let password = if sealed.is_empty() {
        String::new()
    } else {
        // 解密失败必须报错，绝不能静默退回空密码
        super::security::unseal(key_dir, &sealed)?
    };
    Ok((username, password))
}

fn item_id(item: &Value) -> Option<String> {
    item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn item_updated(item: &Value) -> i64 {
    item.get("updatedAt")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
        .or_else(|| item.get("addedAt").and_then(|v| v.as_i64()))
        .unwrap_or(0)
}

/// 按 id 合并两份数组；同一 id 取 updatedAt 更新的一份。
pub fn merge_items(local: &[Value], remote: &[Value]) -> (Vec<Value>, usize, usize) {
    let mut map: HashMap<String, Value> = HashMap::new();
    for item in remote {
        if let Some(id) = item_id(item) {
            map.insert(id, item.clone());
        }
    }
    let mut pulled = 0usize;
    let mut pushed = 0usize;
    for item in local {
        let Some(id) = item_id(item) else {
            continue;
        };
        match map.get(&id) {
            Some(remote_item) => {
                if item_updated(item) >= item_updated(remote_item) {
                    map.insert(id, item.clone());
                    pushed += 1;
                } else {
                    pulled += 1;
                }
            }
            None => {
                map.insert(id, item.clone());
                pushed += 1;
            }
        }
    }
    (map.into_values().collect(), pulled, pushed)
}

async fn test_connection_with(
    client: &reqwest::Client,
    config: &Value,
    key_dir: &std::path::Path,
) -> Result<Value, String> {
    let file_url = remote_url(config)?;
    let mut base_url = config
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if base_url.is_empty() {
        return Err("WebDAV 地址为空".to_string());
    }
    if !base_url.ends_with('/') {
        base_url.push('/');
    }
    let allow_private = config
        .get("allowPrivateNetwork")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    super::net::validate_outbound_url(&base_url, allow_private)?;
    super::net::validate_outbound_url(&file_url, allow_private)?;
    let (username, password) = auth(config, key_dir)?;
    let mut request = client
        .request(
            reqwest::Method::from_bytes(b"PROPFIND").unwrap_or(reqwest::Method::OPTIONS),
            &base_url,
        )
        .header("Depth", "0")
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:allprop/></d:propfind>"#,
        );
    if !username.is_empty() {
        request = request.basic_auth(&username, Some(&password));
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("连接 WebDAV 失败: {e}"))?;
    let status = response.status().as_u16();
    Ok(json!({
        "ok": status == 207 || status == 200 || status == 301 || status == 302,
        "status": status,
        "url": base_url,
        "fileUrl": file_url
    }))
}

fn env_identity(state: &AppState) -> (String, String) {
    let env_id = state.active_env_id();
    let env_name = crate::environments::read_registry(&state.root_dir())
        .and_then(|registry| registry.find(&env_id).map(|meta| meta.name.clone()))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| env_id.clone());
    (env_id, env_name)
}

/// 非默认环境使用独立的远端文件名，避免切换空环境后覆盖主环境云端数据。
fn effective_remote_path(config: &Value, env_id: &str) -> String {
    let mut base = config
        .get("remotePath")
        .and_then(|v| v.as_str())
        .unwrap_or(DEFAULT_REMOTE_FILE)
        .trim()
        .trim_start_matches('/')
        .to_string();
    if base.is_empty() {
        // 空路径回退默认文件名（随后仍按环境追加后缀）
        base = DEFAULT_REMOTE_FILE.to_string();
    }
    if env_id == crate::environments::DEFAULT_ENV_ID || base.contains(env_id) {
        return base;
    }
    // 只对最后一段文件名做后缀拆分，含点的目录名（如 dir.v1/backup）不受影响
    let (dir, file) = match base.rsplit_once('/') {
        Some((dir, file)) => (format!("{}/", dir.trim_end_matches('/')), file.to_string()),
        None => (String::new(), base),
    };
    let file = if file.is_empty() {
        DEFAULT_REMOTE_FILE.to_string()
    } else {
        file
    };
    let renamed = match file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            format!("{stem}-{env_id}.{ext}")
        }
        _ => format!("{file}-{env_id}"),
    };
    format!("{dir}{renamed}")
}

/// 把按环境分键的 lastSyncAt 投影成当前环境的值，前端无需感知存储结构。
fn apply_env_sync_time(view: &mut Value, env_id: &str) {
    let per_env = view
        .get("lastSyncAtByEnv")
        .and_then(|value| value.get(env_id))
        .cloned()
        .unwrap_or_else(|| json!(0));
    if let Some(map) = view.as_object_mut() {
        map.insert("lastSyncAt".into(), per_env);
        map.remove("lastSyncAtByEnv");
    }
}

fn with_env_identity(config: &Value, env_id: &str, env_name: &str) -> Value {
    let path = effective_remote_path(config, env_id);
    let mut config = config.clone();
    if let Some(map) = config.as_object_mut() {
        map.insert("remotePath".into(), json!(path));
        map.insert("envId".into(), json!(env_id));
        map.insert("envName".into(), json!(env_name));
    }
    config
}

async fn test_connection(state: &AppState) -> Result<Value, String> {
    let root_db = state.root_db()?;
    let config = load_raw(&root_db);
    let (env_id, env_name) = env_identity(state);
    let config = with_env_identity(&config, &env_id, &env_name);
    let allow_private = config
        .get("allowPrivateNetwork")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // 显式允许私网时使用独立的宽松客户端；默认仍走严格 SSRF 防护
    let client = state.http_with(allow_private)?;
    test_connection_with(&client, &config, &state.root_dir()).await
}

/// 一次双向同步的核心（可脱离 Tauri 宿主直接测试真实 HTTP 行为）。
async fn sync_with(
    db: &Db,
    client: &reqwest::Client,
    config: &Value,
    key_dir: &std::path::Path,
) -> Result<Value, String> {
    let url = remote_url(config)?;
    let allow_private = config
        .get("allowPrivateNetwork")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    super::net::validate_outbound_url(&url, allow_private)?;
    let (username, password) = auth(config, key_dir)?;

    let mut get = client.get(&url);
    if !username.is_empty() {
        get = get.basic_auth(&username, Some(&password));
    }
    let response = get.send().await.map_err(|e| format!("拉取远端失败: {e}"))?;
    let status = response.status();
    let remote_payload = if status == reqwest::StatusCode::NOT_FOUND {
        // 仅 404 视为「远端尚无文件」，允许首次同步全量推送
        None
    } else if status.is_success() {
        let bytes = crate::netcore::read_body_limited(response, 32 * 1024 * 1024)
            .await
            .map_err(|e| format!("读取远端失败: {e}"))?;
        let text = String::from_utf8_lossy(&bytes);
        if text.trim().is_empty() {
            return Err("远端文件为空或损坏，已中止同步以保护云端数据".to_string());
        }
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => Some(value),
            Ok(_) => {
                return Err("远端数据格式非法（非对象），已中止同步以保护云端数据".to_string())
            }
            Err(err) => {
                return Err(format!(
                    "远端数据解析失败，已中止同步以保护云端数据: {err}"
                ))
            }
        }
    } else {
        // 401/403/429/5xx 等一律中止：任何非 2xx 都不能拿本地数据覆盖云端
        return Err(format!(
            "拉取远端失败: HTTP {}（已中止同步，未覆盖云端）",
            status.as_u16()
        ));
    };

    let local_bookmarks = bookmarks::list_all(db)?
        .as_array()
        .cloned()
        .unwrap_or_default();
    let local_categories = categories::list(db)?;

    let remote_bookmarks = remote_payload
        .as_ref()
        .and_then(|v| v.get("bookmarks"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let remote_categories = remote_payload
        .as_ref()
        .and_then(|v| v.get("categories"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let remote_count = remote_bookmarks.len();
    let (merged_bookmarks, pulled, pushed) = merge_items(&local_bookmarks, &remote_bookmarks);
    let (merged_categories, _, _) = merge_items(&local_categories, &remote_categories);

    // 远端存在但本地没有的分类/书签也要落库；save_all 的并集已包含二者。
    if !remote_categories.is_empty() {
        categories::replace_all(db, &merged_categories)?;
    }
    if !merged_bookmarks.is_empty() {
        bookmarks::save_all(db, &merged_bookmarks)?;
    }

    let payload = json!({
        "app": "BookmarkPro",
        "version": 1,
        "exportedAt": kv::now_millis(),
        "envId": config.get("envId").cloned().unwrap_or(Value::Null),
        "envName": config.get("envName").cloned().unwrap_or(Value::Null),
        "bookmarks": merged_bookmarks,
        "categories": merged_categories
    });
    let mut put = client
        .put(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .body(payload.to_string());
    if !username.is_empty() {
        put = put.basic_auth(&username, Some(&password));
    }
    let upload = put.send().await.map_err(|e| format!("上传远端失败: {e}"))?;
    if !upload.status().is_success() {
        return Err(format!("上传远端失败: HTTP {}", upload.status().as_u16()));
    }

    let now = kv::now_millis();
    let summary = format!(
        "合并 {} 条（拉取 {} / 推送 {}）",
        merged_bookmarks.len(),
        pulled,
        pushed
    );

    Ok(json!({
        "ok": true,
        "at": now,
        "envId": config.get("envId").cloned().unwrap_or(Value::Null),
        "envName": config.get("envName").cloned().unwrap_or(Value::Null),
        "localCount": local_bookmarks.len(),
        "remoteCount": remote_count,
        "mergedCount": merged_bookmarks.len(),
        "pulled": pulled,
        "pushed": pushed,
        "message": summary
    }))
}

async fn sync_once(state: &AppState) -> Result<Value, String> {
    let root_db = state.root_db()?;
    let config = load_raw(&root_db);
    let (env_id, env_name) = env_identity(state);
    let config = with_env_identity(&config, &env_id, &env_name);
    let allow_private = config
        .get("allowPrivateNetwork")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let client = state.http_with(allow_private)?;
    let db = state.db()?;
    let result = sync_with(&db, &client, &config, &state.root_dir()).await?;
    // 同步结果落到全局主库，切换环境不会丢失；lastSyncAt 按 env_id 分键，避免环境间互相节流
    let env_id = result
        .get("envId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let at = result.get("at").cloned().unwrap_or(json!(0));
    let mut updated = load_raw(&root_db);
    if let Some(map) = updated.as_object_mut() {
        map.insert("lastSyncAt".into(), at.clone());
        map.insert(
            "lastResult".into(),
            result.get("message").cloned().unwrap_or(json!("")),
        );
        if !env_id.is_empty() {
            let mut by_env = map
                .get("lastSyncAtByEnv")
                .and_then(|value| value.as_object())
                .cloned()
                .unwrap_or_default();
            by_env.insert(env_id, at);
            map.insert("lastSyncAtByEnv".into(), Value::Object(by_env));
        }
    }
    let _ = kv::set(&root_db, KEY_CONFIG, &updated);
    Ok(result)
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "webdav:get" => match state.root_db() {
            Ok(db) => {
                let mut view = masked_config(&db);
                let (env_id, env_name) = env_identity(state);
                apply_env_sync_time(&mut view, &env_id);
                let effective = effective_remote_path(&view, &env_id);
                let is_default = env_id == crate::environments::DEFAULT_ENV_ID;
                if let Some(map) = view.as_object_mut() {
                    map.insert("effectiveRemotePath".into(), json!(effective));
                    map.insert("envId".into(), json!(env_id));
                    map.insert("envName".into(), json!(env_name));
                    map.insert(
                        "isDefault".into(),
                        json!(is_default),
                    );
                }
                Ok(view)
            }
            Err(err) => Err(err),
        },
        "webdav:save" => match state.root_db() {
            Ok(db) => {
                let mut view = match save_config(&db, &state.root_dir(), &arg(args, 0)) {
                    Ok(view) => view,
                    Err(err) => return Some(Err(err)),
                };
                let (env_id, env_name) = env_identity(state);
                apply_env_sync_time(&mut view, &env_id);
                let effective = effective_remote_path(&view, &env_id);
                let is_default = env_id == crate::environments::DEFAULT_ENV_ID;
                if let Some(map) = view.as_object_mut() {
                    map.insert("effectiveRemotePath".into(), json!(effective));
                    map.insert("envId".into(), json!(env_id));
                    map.insert("envName".into(), json!(env_name));
                    map.insert(
                        "isDefault".into(),
                        json!(is_default),
                    );
                }
                Ok(view)
            }
            Err(err) => Err(err),
        },
        "webdav:test" => test_connection(state).await,
        "webdav:sync" => sync_once(state).await,
        "webdav:clear" => match state.root_db() {
            Ok(db) => kv::set(&db, KEY_CONFIG, &default_config())
                .map(|_| json!({ "ok": true })),
            Err(err) => Err(err),
        },
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    fn item(id: &str, updated: i64, title: &str) -> Value {
        json!({ "id": id, "updatedAt": updated, "title": title })
    }

    #[test]
    fn env_suffix_only_touches_last_path_segment() {
        let config = json!({ "remotePath": "backup.v1/bookmarks.json" });
        assert_eq!(
            effective_remote_path(&config, "env-abc"),
            "backup.v1/bookmarks-env-abc.json"
        );
        let config = json!({ "remotePath": "backup.v1/archive" });
        assert_eq!(
            effective_remote_path(&config, "env-abc"),
            "backup.v1/archive-env-abc"
        );
        // 空路径回退默认文件名，并为非默认环境追加后缀
        let config = json!({ "remotePath": "" });
        assert_eq!(
            effective_remote_path(&config, "env-abc"),
            "bookmarkpro-sync-env-abc.json"
        );
        assert_eq!(
            effective_remote_path(&config, crate::environments::DEFAULT_ENV_ID),
            "bookmarkpro-sync.json"
        );
    }

    #[test]
    fn merge_prefers_newer_and_unions() {
        let local = vec![item("a", 2, "local-a"), item("b", 1, "local-b")];
        let remote = vec![item("a", 1, "remote-a"), item("c", 1, "remote-c")];
        let (merged, pulled, pushed) = merge_items(&local, &remote);
        assert_eq!(merged.len(), 3);
        assert!(merged.iter().any(|v| v["id"] == "a" && v["title"] == "local-a"));
        assert!(merged.iter().any(|v| v["id"] == "c"));
        assert_eq!(pulled, 0);
        assert_eq!(pushed, 2);
    }

    #[test]
    fn merge_pulls_newer_remote() {
        let local = vec![item("a", 1, "local-a")];
        let remote = vec![item("a", 2, "remote-a")];
        let (merged, pulled, pushed) = merge_items(&local, &remote);
        assert_eq!(merged[0]["title"], "remote-a");
        assert_eq!(pulled, 1);
        assert_eq!(pushed, 0);
    }

    // -----------------------------------------------------------------------
    // 真实 HTTP 往返：本地起一个最小 WebDAV 服务端，验证 GET / PUT / PROPFIND
    // -----------------------------------------------------------------------

    struct MockDav {
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
        file: Arc<Mutex<Option<String>>>,
        /// 非 None 时 GET 直接返回指定状态码与响应体（模拟 5xx / 损坏响应）
        failure: Arc<Mutex<Option<(u16, String)>>>,
        puts: Arc<std::sync::atomic::AtomicUsize>,
        handle: Option<JoinHandle<()>>,
        dir: PathBuf,
    }

    impl MockDav {
        fn start(initial: Option<Value>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("绑定测试端口失败");
            let addr = listener.local_addr().expect("读取端口失败");
            listener.set_nonblocking(true).expect("设置非阻塞失败");
            let file = Arc::new(Mutex::new(initial.map(|v| v.to_string())));
            let stop = Arc::new(AtomicBool::new(false));
            let failure = Arc::new(Mutex::new(None));
            let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let shared = file.clone();
            let flag = stop.clone();
            let shared_failure = failure.clone();
            let shared_puts = puts.clone();
            let handle = std::thread::spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            handle_conn(stream, &shared, &shared_failure, &shared_puts)
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            let dir = std::env::temp_dir().join(format!(
                "bm-webdav-{}-{}",
                std::process::id(),
                kv::now_millis()
            ));
            std::fs::create_dir_all(&dir).expect("创建临时目录失败");
            Self {
                addr,
                stop,
                file,
                failure,
                puts,
                handle: Some(handle),
                dir,
            }
        }

        fn base_url(&self) -> String {
            format!("http://{}", self.addr)
        }

        fn stored(&self) -> Value {
            let text = self.file.lock().unwrap().clone().expect("远端还没有文件");
            serde_json::from_str(&text).expect("远端文件不是合法 JSON")
        }

        fn seed(&self, value: Value) {
            *self.file.lock().unwrap() = Some(value.to_string());
        }

        /// 直接写入任意原始文本（用于构造损坏 JSON 响应）。
        fn seed_raw(&self, text: &str) {
            *self.file.lock().unwrap() = Some(text.to_string());
        }

        /// 让后续 GET 返回指定错误状态（用于验证不会误覆盖云端）。
        fn fail_with(&self, code: u16, body: &str) {
            *self.failure.lock().unwrap() = Some((code, body.to_string()));
        }

        fn put_count(&self) -> usize {
            self.puts.load(Ordering::Relaxed)
        }
    }

    impl Drop for MockDav {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn read_http(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = find_bytes(&buffer, b"\r\n\r\n") {
                break pos + 4;
            }
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 || buffer.len() > 262_144 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let method = head.lines().next()?.split_whitespace().next()?.to_string();
        let mut content_length = 0usize;
        for line in head.lines() {
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
        let mut body = buffer[header_end..].to_vec();
        while body.len() < content_length {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Some((method, body))
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    fn handle_conn(
        mut stream: TcpStream,
        file: &Arc<Mutex<Option<String>>>,
        failure: &Arc<Mutex<Option<(u16, String)>>>,
        puts: &Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let Some((method, body)) = read_http(&mut stream) else {
            return;
        };
        // 模拟服务端错误：GET 直接返回配置的状态码，绝不能落成 404→PUT 覆盖
        if method == "GET" {
            if let Some((code, payload)) = failure.lock().unwrap().clone() {
                let status = match code {
                    500 => "500 Internal Server Error",
                    502 => "502 Bad Gateway",
                    429 => "429 Too Many Requests",
                    403 => "403 Forbidden",
                    _ => "500 Internal Server Error",
                };
                write_response(&mut stream, status, &payload);
                return;
            }
        }
        let (status, payload) = match method.as_str() {
            "PROPFIND" => (
                "207 Multi-Status",
                r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"></d:multistatus>"#.to_string(),
            ),
            "GET" => match file.lock().unwrap().clone() {
                Some(text) => ("200 OK", text),
                None => ("404 Not Found", String::new()),
            },
            "PUT" => {
                puts.fetch_add(1, Ordering::Relaxed);
                let text = String::from_utf8_lossy(&body).to_string();
                *file.lock().unwrap() = Some(text);
                ("201 Created", String::new())
            }
            _ => ("405 Method Not Allowed", String::new()),
        };
        write_response(&mut stream, status, &payload);
    }

    fn write_response(stream: &mut TcpStream, status: &str, payload: &str) {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }

    fn test_db() -> Db {
        let dir = std::env::temp_dir().join(format!(
            "bm-webdav-db-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时库目录失败");
        Db::open(&dir).expect("打开测试库失败")
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("创建 HTTP 客户端失败")
    }

    /// 本地回环偶发连接抖动时重试，避免把基础设施噪声当成业务失败。
    fn sync_with_retry(db: &Db, client: &reqwest::Client, config: &Value) -> Result<Value, String> {
        let mut last_err = String::new();
        for attempt in 0..3 {
            match tauri::async_runtime::block_on(sync_with(db, client, config, db.dir())) {
                Ok(value) => return Ok(value),
                Err(err) => {
                    last_err = err;
                    if attempt < 2 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
        Err(last_err)
    }

    /// 两条 live 测试都要驱动 Tauri 的全局异步运行时，串行执行避免互相干扰。
    static LIVE_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn live_sync_roundtrip_over_http() {
        let _guard = LIVE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let server = MockDav::start(None);
        let db = test_db();
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-local",
                "url": "https://local.example/page",
                "title": "Local page",
                "tags": ["本地"],
                "addedAt": 1,
                "updatedAt": 1
            }),
        )
        .expect("写入本地书签失败");

        let config = json!({
            "url": server.base_url(),
            "remotePath": "bookmarkpro-sync.json",
            "username": "",
            "passwordSealed": "",
            "allowPrivateNetwork": true,
            "allowInsecureHttp": true
        });
        let client = test_client();

        // 第一次：远端 404 → 全量推送
        let first = sync_with_retry(&db, &client, &config).expect("首次同步失败");
        assert_eq!(first["ok"], json!(true));
        assert_eq!(first["mergedCount"], json!(1));
        let stored = server.stored();
        assert!(
            stored["bookmarks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["id"] == "bm-local"),
            "远端应收到本地书签"
        );

        // 第二次：远端有更新更晚的同 id + 一条本地没有的书签 → 拉取合并
        server.seed(json!({
            "bookmarks": [
                { "id": "bm-local", "url": "https://local.example/page", "title": "Remote newer", "updatedAt": 999, "addedAt": 1 },
                { "id": "bm-remote", "url": "https://remote.example/x", "title": "From remote", "updatedAt": 500, "addedAt": 500 }
            ],
            "categories": []
        }));
        let second = sync_with_retry(&db, &client, &config).expect("二次同步失败");
        assert_eq!(second["ok"], json!(true));
        assert_eq!(second["pulled"], json!(1), "较新的远端同 id 应被拉取");
        assert_eq!(second["mergedCount"], json!(2));

        let all = bookmarks::list_all(&db).expect("读取本地书签失败");
        let list = all.as_array().unwrap();
        assert_eq!(list.len(), 2, "本地应合并进远端书签");
        let local = list.iter().find(|b| b["id"] == "bm-local").unwrap();
        assert_eq!(local["title"], json!("Remote newer"), "远端较新版本应覆盖本地");
        assert!(list.iter().any(|b| b["id"] == "bm-remote"));

        let uploaded = server.stored();
        assert_eq!(uploaded["bookmarks"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn live_connection_test_hits_propfind() {
        let _guard = LIVE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let server = MockDav::start(Some(json!({ "bookmarks": [], "categories": [] })));
        let db = test_db();
        let config = json!({
            "url": server.base_url(),
            "remotePath": "sync.json",
            "username": "demo",
            "passwordSealed": "",
            "allowPrivateNetwork": true,
            "allowInsecureHttp": true
        });
        let client = test_client();
        // 本地回环偶发连接抖动（端口刚绑定/线程调度）时重试，避免基础设施噪声
        let mut result = None;
        for attempt in 0..3 {
            match tauri::async_runtime::block_on(test_connection_with(&client, &config, db.dir())) {
                Ok(value) => {
                    result = Some(value);
                    break;
                }
                Err(err) if attempt < 2 => {
                    eprintln!("[webdav-test] 连接重试 {attempt}: {err}");
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(err) => panic!("连接测试失败: {err}"),
            }
        }
        let result = result.expect("连接测试失败");
        assert_eq!(result["ok"], json!(true));
        assert_eq!(result["status"], json!(207));
    }

    fn live_config(server: &MockDav) -> Value {
        json!({
            "url": server.base_url(),
            "remotePath": "bookmarkpro-sync.json",
            "username": "",
            "passwordSealed": "",
            "allowPrivateNetwork": true,
            "allowInsecureHttp": true
        })
    }

    fn seed_local_bookmark(db: &Db) {
        bookmarks::upsert(
            db,
            &json!({
                "id": "bm-local",
                "url": "https://local.example/page",
                "title": "Local page",
                "addedAt": 1,
                "updatedAt": 1
            }),
        )
        .expect("写入本地书签失败");
    }

    #[test]
    fn live_sync_aborts_on_server_error_without_put() {
        let _guard = LIVE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let server = MockDav::start(Some(json!({ "bookmarks": [], "categories": [] })));
        server.fail_with(500, "boom");
        let db = test_db();
        seed_local_bookmark(&db);
        let result =
            tauri::async_runtime::block_on(sync_with(&db, &test_client(), &live_config(&server), db.dir()));
        assert!(result.is_err(), "HTTP 500 必须中止同步");
        assert_eq!(server.put_count(), 0, "服务端错误时绝不允许 PUT 覆盖云端");
    }

    #[test]
    fn live_sync_aborts_on_corrupt_json_without_put() {
        let _guard = LIVE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let server = MockDav::start(None);
        server.seed_raw("{ this is not valid json");
        let db = test_db();
        seed_local_bookmark(&db);
        let result =
            tauri::async_runtime::block_on(sync_with(&db, &test_client(), &live_config(&server), db.dir()));
        assert!(result.is_err(), "损坏 JSON 必须中止同步");
        assert_eq!(server.put_count(), 0, "损坏远端数据时绝不允许 PUT 覆盖云端");
    }
}
