//! 凭证：本地加密存储。
//!
//! 加密策略：
//! - Windows：DPAPI（与 Electron `safeStorage` 等价，密钥绑定当前用户账户）；
//! - 其它平台：AES-256-GCM + `<数据目录>/.secret.key`。
//!
//! 明文只存在于进程内存，落盘一律密文。旧版 `credentials.enc`
//! 会在首次访问时解密并迁移进 SQLite。

use std::collections::BTreeMap;

use base64::Engine;
use serde_json::{json, Map, Value};

use crate::db::{kv, Db};
use crate::state::AppState;

use super::{arg, as_error};

const KEY_CREDENTIALS: &str = "secure:credentials";

// ---------------------------------------------------------------------------
// 加解密
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn dpapi(protect: bool, data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err("DPAPI 操作失败（可能不是创建数据的 Windows 账户）".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(output.pbData as *mut _);
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn aes_key(key_dir: &std::path::Path) -> Result<[u8; 32], String> {
    let path = key_dir.join(".secret.key");
    if let Ok(bytes) = std::fs::read(&path) {
        if bytes.len() >= 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes[..32]);
            return Ok(key);
        }
    }
    // 使用操作系统 CSPRNG，禁止用时间戳/PID 派生密钥
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|e| format!("生成本地密钥失败: {e}"))?;
    std::fs::write(&path, key).map_err(|e| format!("写入本地密钥失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("设置本地密钥权限失败: {e}"))?;
    }
    Ok(key)
}

pub(crate) fn seal(key_dir: &std::path::Path, plain: &str) -> Result<String, String> {
    let _ = key_dir;
    #[cfg(windows)]
    {
        let encrypted = dpapi(true, plain.as_bytes())?;
        Ok(json!({
            "v": 1,
            "mode": "dpapi",
            "data": base64::engine::general_purpose::STANDARD.encode(encrypted)
        })
        .to_string())
    }
    #[cfg(not(windows))]
    {
        use aes_gcm::aead::{Aead, KeyInit};
        use aes_gcm::{Aes256Gcm, Key, Nonce};
        let key_bytes = aes_key(key_dir)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));
        // 每次加密都必须使用新随机 Nonce，绝不能用时间戳哈希
        let mut nonce_bytes = [0u8; 12];
        getrandom::getrandom(&mut nonce_bytes).map_err(|e| format!("生成 Nonce 失败: {e}"))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let encrypted = cipher
            .encrypt(nonce, plain.as_bytes())
            .map_err(|_| "加密失败".to_string())?;
        return Ok(json!({
            "v": 1,
            "mode": "aes",
            "nonce": base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
            "data": base64::engine::general_purpose::STANDARD.encode(encrypted)
        })
        .to_string());
    }
}

pub(crate) fn unseal(key_dir: &std::path::Path, blob: &str) -> Result<String, String> {
    let _ = key_dir;
    let parsed: Value = serde_json::from_str(blob).map_err(|e| format!("密文格式无效: {e}"))?;
    let mode = parsed.get("mode").and_then(|v| v.as_str()).unwrap_or("");
    let data = parsed.get("data").and_then(|v| v.as_str()).unwrap_or("");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("密文解码失败: {e}"))?;
    match mode {
        "dpapi" => {
            #[cfg(windows)]
            {
                let plain = dpapi(false, &bytes)?;
                String::from_utf8(plain).map_err(|e| format!("解密结果不是 UTF-8: {e}"))
            }
            #[cfg(not(windows))]
            {
                Err("该数据由 Windows DPAPI 加密，当前平台无法解密".to_string())
            }
        }
        "aes" => {
            #[cfg(not(windows))]
            {
                use aes_gcm::aead::{Aead, KeyInit};
                use aes_gcm::{Aes256Gcm, Key, Nonce};
                let key_bytes = aes_key(key_dir)?;
                let nonce_b64 = parsed
                    .get("nonce")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let nonce_bytes = base64::engine::general_purpose::STANDARD
                    .decode(nonce_b64)
                    .map_err(|e| format!("nonce 解码失败: {e}"))?;
                if nonce_bytes.len() != 12 {
                    return Err("AES nonce 长度无效".to_string());
                }
                let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));
                let plain = cipher
                    .decrypt(Nonce::from_slice(&nonce_bytes), bytes.as_ref())
                    .map_err(|_| "解密失败".to_string())?;
                return String::from_utf8(plain).map_err(|e| format!("解密结果不是 UTF-8: {e}"));
            }
            #[cfg(windows)]
            {
                Err("AES 密文需要在原平台解密".to_string())
            }
        }
        _ => Err("未知的加密模式".to_string()),
    }
}

/// 读取加密文档（不存在返回空对象）。
fn load_doc(db: &Db, key_dir: &std::path::Path, key: &str) -> Result<Map<String, Value>, String> {
    let Some(blob) = kv::get(db, key)? else {
        return Ok(Map::new());
    };
    let Some(blob) = blob.as_str() else {
        return Ok(Map::new());
    };
    if blob.is_empty() {
        return Ok(Map::new());
    }
    let plain = unseal(key_dir, blob)?;
    match serde_json::from_str::<Value>(&plain) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Ok(Map::new()),
    }
}

fn save_doc(
    db: &Db,
    key_dir: &std::path::Path,
    key: &str,
    doc: &Map<String, Value>,
) -> Result<(), String> {
    let plain = serde_json::to_string(doc).map_err(|e| format!("序列化失败: {e}"))?;
    let blob = seal(key_dir, &plain)?;
    kv::set(db, key, &json!(blob))
}

/// 旧版加密文件迁移（一次性）。
fn migrate_legacy(db: &Db, key_dir: &std::path::Path, file_name: &str, key: &str) {
    let path = db.dir().join(file_name);
    if !path.exists() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(wrapper) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let Some(encoded) = wrapper.get("enc").and_then(|v| v.as_str()) else {
        return;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return;
    };
    #[cfg(windows)]
    {
        if let Ok(plain) = dpapi(false, &bytes) {
            if let Ok(text) = String::from_utf8(plain) {
                if let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) {
                    let _ = save_doc(db, key_dir, key, &doc);
                    let _ = std::fs::rename(&path, path.with_extension("enc.migrated"));
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (db, key_dir, key);
    }
}

// ---------------------------------------------------------------------------
// 凭证
// ---------------------------------------------------------------------------

fn credentials(db: &Db, key_dir: &std::path::Path) -> Result<Map<String, Value>, String> {
    migrate_legacy(db, key_dir, "credentials.enc", KEY_CREDENTIALS);
    load_doc(db, key_dir, KEY_CREDENTIALS)
}

fn mask_credentials(doc: &Map<String, Value>) -> Value {
    let mut out = BTreeMap::new();
    for (host, list) in doc {
        let masked: Vec<Value> = list
            .as_array()
            .map(|items| items.iter().map(mask_credential).collect())
            .unwrap_or_default();
        out.insert(host.clone(), Value::Array(masked));
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// 单个凭证脱敏：任何写操作返回值都不得携带明文密码。
fn mask_credential(item: &Value) -> Value {
    let mut item = item.clone();
    if let Some(map) = item.as_object_mut() {
        map.insert("password".into(), json!(""));
    }
    item
}

fn dispatch_credentials(
    db: &Db,
    key_dir: &std::path::Path,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    match channel {
        "cred:list" => Ok(mask_credentials(&credentials(db, key_dir)?)),
        "cred:add" => {
            let host = arg(args, 0).as_str().unwrap_or("").to_string();
            let entry = arg(args, 1);
            if host.is_empty() {
                return Ok(as_error("域名不能为空"));
            }
            let mut doc = credentials(db, key_dir)?;
            let list = doc
                .entry(host.clone())
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| "凭证数据结构损坏".to_string())?;
            let item = json!({
                "id": super::data::gen_id("cred"),
                "username": entry.get("username").and_then(|v| v.as_str()).unwrap_or(""),
                "password": entry.get("password").and_then(|v| v.as_str()).unwrap_or(""),
                "note": entry.get("note").and_then(|v| v.as_str()).unwrap_or(""),
                "updatedAt": kv::now_millis()
            });
            list.push(item.clone());
            save_doc(db, key_dir, KEY_CREDENTIALS, &doc)?;
            Ok(mask_credential(&item))
        }
        "cred:update" => {
            let host = arg(args, 0).as_str().unwrap_or("").to_string();
            let id = arg(args, 1).as_str().unwrap_or("").to_string();
            let patch = arg(args, 2);
            let mut doc = credentials(db, key_dir)?;
            let Some(list) = doc.get_mut(&host).and_then(|v| v.as_array_mut()) else {
                return Ok(Value::Null);
            };
            for item in list.iter_mut() {
                if item.get("id").and_then(|v| v.as_str()) == Some(id.as_str()) {
                    // 白名单更新：id / updatedAt 不可由前端覆盖
                    if let (Some(target), Some(source)) = (item.as_object_mut(), patch.as_object()) {
                        for key in ["username", "password", "note"] {
                            if let Some(value) = source.get(key).and_then(|v| v.as_str()) {
                                target.insert(key.into(), json!(value));
                            }
                        }
                        target.insert("updatedAt".into(), json!(kv::now_millis()));
                    }
                    let updated = mask_credential(item);
                    save_doc(db, key_dir, KEY_CREDENTIALS, &doc)?;
                    return Ok(updated);
                }
            }
            Ok(Value::Null)
        }
        "cred:delete" => {
            let host = arg(args, 0).as_str().unwrap_or("").to_string();
            let id = arg(args, 1).as_str().unwrap_or("").to_string();
            let mut doc = credentials(db, key_dir)?;
            let Some(list) = doc.get_mut(&host).and_then(|v| v.as_array_mut()) else {
                return Ok(json!(false));
            };
            list.retain(|item| item.get("id").and_then(|v| v.as_str()) != Some(id.as_str()));
            if list.is_empty() {
                doc.remove(&host);
            }
            save_doc(db, key_dir, KEY_CREDENTIALS, &doc)?;
            Ok(json!(true))
        }
        "cred:reveal" => {
            let host = arg(args, 0).as_str().unwrap_or("").to_string();
            let id = arg(args, 1).as_str().unwrap_or("").to_string();
            let doc = credentials(db, key_dir)?;
            let value = doc
                .get(&host)
                .and_then(|v| v.as_array())
                .and_then(|list| {
                    list.iter()
                        .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                })
                .and_then(|item| item.get("password").cloned())
                .unwrap_or(Value::Null);
            Ok(value)
        }
        _ => Err("unreachable".to_string()),
    }
}

pub fn dispatch(state: &AppState, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    if !channel.starts_with("cred:") {
        return None;
    }
    // KV 文档是整体读写：进程内串行化，避免并发 IPC 互相覆盖（TOCTOU 丢更新）
    use std::sync::Mutex;
    static DOC_LOCK: Mutex<()> = Mutex::new(());
    let _guard = DOC_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let db = match state.root_db() {
        Ok(db) => db,
        Err(err) => return Some(Err(err)),
    };
    Some(dispatch_credentials(&db, &state.root_dir(), channel, args))
}
