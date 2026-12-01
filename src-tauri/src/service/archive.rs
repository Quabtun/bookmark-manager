//! 加密 JSON 全量归档包。
//!
//! 格式（外层是明文 JSON 容器，只有 `ciphertext` 是密文）：
//! ```json
//! {
//!   "format": "bookmark-manager-archive",
//!   "version": 2,
//!   "kdf": { "name": "PBKDF2-HMAC-SHA256", "iterations": 210000, "salt": "base64" },
//!   "cipher": { "name": "AES-256-GCM", "iv": "base64" },
//!   "ciphertext": "base64",
//!   "meta": { "createdAt": 0, "bookmarks": 0, "categories": 0 }
//! }
//! ```

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use pbkdf2::pbkdf2_hmac;
use serde_json::{json, Value};
use sha2::Sha256;

const FORMAT: &str = "bookmark-manager-archive";
const VERSION: i64 = 2;
const ITERATIONS: u32 = 210_000;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| format!("归档编码无效: {e}"))
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::getrandom(&mut buf).map_err(|e| format!("生成随机数失败: {e}"))?;
    Ok(buf)
}

/// 加密归档。
pub fn encrypt(plain: &Value, password: &str) -> Result<Value, String> {
    if password.chars().count() < 6 {
        return Err("归档密码至少 6 位".to_string());
    }
    let salt = random_bytes(16)?;
    let iv = random_bytes(12)?;
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, ITERATIONS, &mut key);

    let plaintext = serde_json::to_string(plain).map_err(|e| format!("序列化归档失败: {e}"))?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&iv), plaintext.as_bytes())
        .map_err(|_| "加密失败".to_string())?;

    Ok(json!({
        "format": FORMAT,
        "version": VERSION,
        "kdf": {
            "name": "PBKDF2-HMAC-SHA256",
            "iterations": ITERATIONS,
            "salt": b64(&salt)
        },
        "cipher": {
            "name": "AES-256-GCM",
            "iv": b64(&iv)
        },
        "ciphertext": b64(&ciphertext),
        "meta": {
            "createdAt": crate::db::kv::now_millis(),
            "bookmarks": plain.get("bookmarks").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            "categories": plain.get("categories").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0)
        }
    }))
}

/// 解密归档；密码错误与内容篡改都会在 GCM 认证阶段失败。
pub fn decrypt(wrapper: &Value, password: &str) -> Result<Value, String> {
    if wrapper.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err("不是书签管理器的加密归档文件".to_string());
    }
    let version = wrapper.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    if version > VERSION {
        return Err(format!("归档版本 {version} 高于当前支持的 {VERSION}，请升级应用"));
    }
    let salt = unb64(
        wrapper
            .pointer("/kdf/salt")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "归档缺少 salt".to_string())?,
    )?;
    let iterations = wrapper
        .pointer("/kdf/iterations")
        .and_then(|v| v.as_u64())
        .unwrap_or(ITERATIONS as u64)
        .clamp(10_000, 2_000_000) as u32;
    let iv = unb64(
        wrapper
            .pointer("/cipher/iv")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "归档缺少 iv".to_string())?,
    )?;
    if iv.len() != 12 {
        return Err("归档 iv 长度无效".to_string());
    }
    let ciphertext = unb64(
        wrapper
            .get("ciphertext")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "归档缺少密文".to_string())?,
    )?;

    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut key);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&iv), ciphertext.as_ref())
        .map_err(|_| "密码错误或归档已损坏".to_string())?;
    let text = String::from_utf8(plaintext).map_err(|e| format!("归档内容不是 UTF-8: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("归档 JSON 解析失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let plain = json!({
            "bookmarks": [{ "url": "https://example.com", "title": "示例" }],
            "categories": [{ "id": "c1", "name": "开发" }],
            "settings": { "theme": "dark" }
        });
        let wrapper = encrypt(&plain, "correct-horse").unwrap();
        assert_eq!(wrapper["format"], json!(FORMAT));
        assert!(wrapper["ciphertext"].as_str().unwrap().len() > 20);
        let back = decrypt(&wrapper, "correct-horse").unwrap();
        assert_eq!(back, plain);
    }

    #[test]
    fn wrong_password_is_rejected() {
        let plain = json!({ "bookmarks": [] });
        let wrapper = encrypt(&plain, "password-1").unwrap();
        let err = decrypt(&wrapper, "password-2").unwrap_err();
        assert!(err.contains("密码错误"));
    }

    #[test]
    fn short_password_is_rejected() {
        assert!(encrypt(&json!({}), "123").is_err());
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut wrapper = encrypt(&json!({ "bookmarks": [] }), "password-1").unwrap();
        wrapper["ciphertext"] = json!("AAAA");
        assert!(decrypt(&wrapper, "password-1").is_err());
    }
}
