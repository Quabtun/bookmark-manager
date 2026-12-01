//! 私密保险箱：按分类把书签加密移出主表，主密码解锁后事务恢复。
//!
//! 加密：PBKDF2-HMAC-SHA256（新数据 310k 次，旧数据沿用 meta.iterations）与
//! AES-256-GCM。SQLite 只保存域分离的校验哈希，绝不保存加密密钥；
//! 解锁态的密钥由系统凭据封装在 `<dataDir>/.vault.key`，重新打开数据库时
//! 立即自动上锁并删除该文件。锁定时书签整行（含标签）加密进 vault_items。

use std::collections::HashSet;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use pbkdf2::pbkdf2_hmac;
use serde_json::{json, Value};
use sha2::Sha256;

use crate::db::{bookmarks, categories, kv, Db};
use crate::state::AppState;

use super::arg;

const KEY_META: &str = "vault:meta";
const ITERATIONS: u32 = 310_000;
const LEGACY_ITERATIONS: u32 = 100_000;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KEY_FILE: &str = ".vault.key";
const VERIFY_DOMAIN: &[u8] = b"bm-vault-verify-v2:";

fn default_meta() -> Value {
    json!({
        "enabled": false,
        "locked": false,
        "categoryIds": [],
        "salt": "",
        "hash": "",
        "iterations": ITERATIONS,
        "version": 2,
        "updatedAt": 0
    })
}

fn load_meta(db: &Db) -> Value {
    kv::get(db, KEY_META)
        .ok()
        .flatten()
        .filter(|v| v.is_object())
        .unwrap_or_else(default_meta)
}

fn save_meta(db: &Db, meta: &Value) -> Result<(), String> {
    kv::set(db, KEY_META, meta)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn from_b64(text: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| format!("密文解码失败: {e}"))
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::getrandom(&mut buf).map_err(|e| format!("随机数生成失败: {e}"))?;
    Ok(buf)
}

fn derive(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut key);
    key
}

/// 域分离的校验哈希：即使拿到 SQLite 也无法反推出 AES 密钥。
fn verify_hash_of(key: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(VERIFY_DOMAIN);
    hasher.update(key);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn meta_iterations(meta: &Value) -> u32 {
    let version = meta.get("version").and_then(|v| v.as_u64()).unwrap_or(1);
    meta.get("iterations")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(if version >= 2 { ITERATIONS } else { LEGACY_ITERATIONS })
        // 下限保证：旧 meta 即使被篡改为极低迭代也不能降低离线爆破成本
        .max(LEGACY_ITERATIONS)
}

/// 校验主密码并返回派生密钥。
/// v1 兼容：旧 meta 的 hash 就是密钥 Base64；校验通过后由调用方升级为 v2。
fn verify_and_derive(meta: &Value, password: &str) -> Result<[u8; 32], String> {
    let salt = from_b64(meta.get("salt").and_then(|v| v.as_str()).unwrap_or(""))?;
    let key = derive(password, &salt, meta_iterations(meta));
    let version = meta.get("version").and_then(|v| v.as_u64()).unwrap_or(1);
    let expected = meta.get("hash").and_then(|v| v.as_str()).unwrap_or("");
    let actual = if version >= 2 {
        b64(&verify_hash_of(&key))
    } else {
        b64(&key)
    };
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
        return Err("主密码不正确".to_string());
    }
    Ok(key)
}

#[cfg(test)]
fn verify_password(meta: &Value, password: &str) -> Result<(), String> {
    verify_and_derive(meta, password).map(|_| ())
}

fn encrypt_value(key: &[u8; 32], value: &Value) -> Result<String, String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let nonce = random_bytes(NONCE_LEN)?;
    let plain = serde_json::to_vec(value).map_err(|e| format!("序列化失败: {e}"))?;
    let encrypted = cipher
        .encrypt(Nonce::from_slice(&nonce), plain.as_ref())
        .map_err(|_| "加密失败".to_string())?;
    Ok(json!({
        "v": 1,
        "nonce": b64(&nonce),
        "data": b64(&encrypted)
    })
    .to_string())
}

fn decrypt_value(key: &[u8; 32], blob: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(blob).map_err(|e| format!("密文格式无效: {e}"))?;
    let nonce = from_b64(parsed.get("nonce").and_then(|v| v.as_str()).unwrap_or(""))?;
    if nonce.len() != NONCE_LEN {
        return Err("保险箱 nonce 长度无效".to_string());
    }
    let data = from_b64(parsed.get("data").and_then(|v| v.as_str()).unwrap_or(""))?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce), data.as_ref())
        .map_err(|_| "解密失败（主密码可能已变更）".to_string())?;
    serde_json::from_slice(&plain).map_err(|e| format!("正文反序列化失败: {e}"))
}

fn category_scope(db: &Db, ids: &[String]) -> Result<HashSet<String>, String> {
    let all = categories::list(db)?;
    let mut scope: HashSet<String> = ids.iter().cloned().collect();
    let mut changed = true;
    while changed {
        changed = false;
        for category in &all {
            let id = category.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let parent = category.get("parentId").and_then(|v| v.as_str()).unwrap_or("");
            if scope.contains(parent) && scope.insert(id.to_string()) {
                changed = true;
            }
        }
    }
    Ok(scope)
}

fn category_ids(meta: &Value) -> Vec<String> {
    meta.get("categoryIds")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn count_locked(db: &Db) -> i64 {
    db.read()
        .ok()
        .and_then(|conn| {
            conn.query_row("SELECT COUNT(*) FROM vault_items", [], |row| row.get(0))
                .ok()
        })
        .unwrap_or(0)
}

fn count_unlocked(db: &Db, meta: &Value) -> i64 {
    let ids = category_ids(meta);
    if ids.is_empty() {
        return 0;
    }
    let Ok(scope) = category_scope(db, &ids) else {
        return 0;
    };
    let all = bookmarks::list_all(db).unwrap_or(Value::Array(vec![]));
    all.as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("categoryId")
                        .and_then(|v| v.as_str())
                        .map(|id| scope.contains(id))
                        .unwrap_or(false)
                })
                .count() as i64
        })
        .unwrap_or(0)
}

fn status(db: &Db) -> Value {
    let meta = load_meta(db);
    let enabled = meta.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let locked = meta.get("locked").and_then(|v| v.as_bool()).unwrap_or(false);
    json!({
        "enabled": enabled,
        "locked": locked,
        "categoryIds": meta.get("categoryIds").cloned().unwrap_or_else(|| json!([])),
        "count": if !enabled { 0 } else if locked { count_locked(db) } else { count_unlocked(db, &meta) },
        "updatedAt": meta.get("updatedAt").cloned().unwrap_or(json!(0))
    })
}

fn key_file_path(db: &Db) -> std::path::PathBuf {
    db.dir().join(KEY_FILE)
}

/// 供启动时自动上锁用的系统凭据封装密钥，独立于 SQLite 存放。
/// 先写临时文件并收紧权限，再原子 rename，避免崩溃留下半写文件或宽权限文件。
fn store_sealed_key(
    db: &Db,
    key_dir: &std::path::Path,
    key: &[u8; 32],
) -> Result<(), String> {
    #[cfg(unix)]
    use std::io::Write;
    let blob = super::security::seal(key_dir, &b64(key))?;
    let target = key_file_path(db);
    let tmp = target.with_extension("key.tmp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("写入保险箱密钥文件失败: {e}"))?;
        file.write_all(blob.as_bytes())
            .map_err(|e| format!("写入保险箱密钥文件失败: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("同步保险箱密钥文件失败: {e}"))?;
        std::fs::rename(&tmp, &target).map_err(|e| format!("替换保险箱密钥文件失败: {e}"))?;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, blob).map_err(|e| format!("写入保险箱密钥文件失败: {e}"))?;
        std::fs::rename(&tmp, &target).map_err(|e| format!("替换保险箱密钥文件失败: {e}"))?;
    }
    Ok(())
}

fn load_sealed_key(db: &Db, key_dir: &std::path::Path) -> Option<[u8; 32]> {
    let blob = std::fs::read_to_string(key_file_path(db)).ok()?;
    let plain = super::security::unseal(key_dir, &blob).ok()?;
    let bytes = from_b64(&plain).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Some(key)
}

fn remove_sealed_key(db: &Db) {
    let _ = std::fs::remove_file(key_file_path(db));
}

fn setup(
    db: &Db,
    key_dir: &std::path::Path,
    password: &str,
    ids: &[String],
) -> Result<Value, String> {
    let existing = load_meta(db);
    if existing.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("保险箱已启用，请先解锁并关闭后再重新配置".to_string());
    }
    if password.chars().count() < 8 {
        return Err("主密码至少 8 个字符".to_string());
    }
    if ids.is_empty() {
        return Err("请至少选择一个要保护的分类".to_string());
    }
    let salt = random_bytes(SALT_LEN)?;
    let key = derive(password, &salt, ITERATIONS);
    let meta = json!({
        "enabled": true,
        "locked": false,
        "categoryIds": ids,
        "salt": b64(&salt),
        "hash": b64(&verify_hash_of(&key)),
        "iterations": ITERATIONS,
        "version": 2,
        "updatedAt": kv::now_millis()
    });
    save_meta(db, &meta)?;
    // 解锁态下把密钥交给系统凭据保护（DPAPI / 本机密钥），进程重启后自动重新上锁。
    store_sealed_key(db, key_dir, &key)?;
    Ok(status(db))
}

/// 读取书签对应的离线正文（若有），用于随书签一起加密进保险箱。
fn article_of_tx(tx: &rusqlite::Connection, id: &str) -> Result<Option<Value>, String> {
    use rusqlite::OptionalExtension;
    tx.query_row(
        "SELECT url,title,excerpt,content,word_count,fetched_at,extra
           FROM article_contents WHERE bookmark_id = ?1",
        [id],
        |row| {
            Ok(json!({
                "url": row.get::<_, String>(0)?,
                "title": row.get::<_, String>(1)?,
                "excerpt": row.get::<_, String>(2)?,
                "content": row.get::<_, String>(3)?,
                "word_count": row.get::<_, i64>(4)?,
                "fetched_at": row.get::<_, i64>(5)?,
                "extra": row.get::<_, String>(6)?,
            }))
        },
    )
    .optional()
    .map_err(|e| format!("读取离线正文失败: {e}"))
}

/// 解锁时恢复离线正文与 FTS 索引（与书签恢复同一事务）。
fn restore_article_tx(
    tx: &rusqlite::Connection,
    id: &str,
    article: &Value,
) -> Result<(), String> {
    let text = |key: &str| article.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let number = |key: &str| article.get(key).and_then(|v| v.as_i64()).unwrap_or(0);
    tx.execute(
        "INSERT OR REPLACE INTO article_contents
           (bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![
            id,
            text("url"),
            text("title"),
            text("excerpt"),
            text("content"),
            number("word_count"),
            number("fetched_at"),
            text("extra")
        ],
    )
    .map_err(|e| format!("恢复离线正文失败: {e}"))?;
    tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", [id])
        .map_err(|e| format!("重建正文索引失败: {e}"))?;
    let title = text("title");
    let content = text("content");
    if !title.is_empty() || !content.is_empty() {
        tx.execute(
            "INSERT INTO article_fts(bookmark_id, title, content) VALUES (?1,?2,?3)",
            rusqlite::params![id, title, content],
        )
        .map_err(|e| format!("重建正文索引失败: {e}"))?;
    }
    Ok(())
}

/// 用已派生的密钥把受保护分类的书签加密移出主表。
/// 加密、移表、清理索引与 meta 落库全部在同一事务内完成（崩溃不会产生半锁状态）。
fn lock_with_key(db: &Db, meta: &mut Value, key: &[u8; 32]) -> Result<usize, String> {
    let ids = category_ids(meta);
    let scope = category_scope(db, &ids)?;

    let moved = db.with_tx(|tx| {
        let all = bookmarks::list_all_conn(tx)?;
        let targets: Vec<Value> = all
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|item| {
                item.get("categoryId")
                    .and_then(|v| v.as_str())
                    .map(|id| scope.contains(id))
                    .unwrap_or(false)
            })
            .collect();

        let mut sealed = Vec::with_capacity(targets.len());
        for item in &targets {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let category = item
                .get("categoryId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            // 离线正文必须随书签一起加密保存，否则 DELETE 级联会永久删光正文
            let mut payload = item.clone();
            if let Some(article) = article_of_tx(tx, &id)? {
                if let Some(map) = payload.as_object_mut() {
                    map.insert("_article".into(), article);
                }
            }
            sealed.push((id, category, encrypt_value(key, &payload)?));
        }

        for (id, category, payload) in &sealed {
            tx.execute(
                "INSERT OR REPLACE INTO vault_items(bookmark_id, category_id, payload, created_at)
                 VALUES (?1,?2,?3,?4)",
                rusqlite::params![id, category, payload, kv::now_millis()],
            )
            .map_err(|e| format!("写入保险箱失败: {e}"))?;
            tx.execute("DELETE FROM bookmark_fts WHERE bookmark_id = ?1", [id])
                .map_err(|e| format!("清理索引失败: {e}"))?;
            // 离线正文索引同样会泄露已锁文章的关键词命中，一并清理
            tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", [id])
                .map_err(|e| format!("清理正文索引失败: {e}"))?;
            tx.execute("DELETE FROM bookmarks WHERE id = ?1", [id])
                .map_err(|e| format!("移入保险箱失败: {e}"))?;
        }

        if let Some(map) = meta.as_object_mut() {
            map.insert("locked".into(), json!(true));
            map.insert("updatedAt".into(), json!(kv::now_millis()));
            map.remove("keySealed");
        }
        kv::set_tx(tx, KEY_META, meta)?;
        Ok(sealed.len())
    })?;

    remove_sealed_key(db);
    Ok(moved)
}

fn lock(db: &Db, password: &str) -> Result<Value, String> {
    let mut meta = load_meta(db);
    if !meta.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("保险箱尚未启用".to_string());
    }
    if meta.get("locked").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(status(db));
    }
    let key = verify_and_derive(&meta, password)?;
    let moved = lock_with_key(db, &mut meta, &key)?;
    let mut result = status(db);
    result["moved"] = json!(moved);
    Ok(result)
}

fn unlock(db: &Db, key_dir: &std::path::Path, password: &str) -> Result<Value, String> {
    let mut meta = load_meta(db);
    if !meta.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("保险箱尚未启用".to_string());
    }
    if !meta.get("locked").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(status(db));
    }
    let old_key = verify_and_derive(&meta, password)?;
    // v1 → v2：用新盐 + 310k 次迭代重新派生，后续锁定使用新凭据
    let version = meta.get("version").and_then(|v| v.as_u64()).unwrap_or(1);
    let upgrade_salt = if version >= 2 {
        None
    } else {
        Some(random_bytes(SALT_LEN)?)
    };
    let final_key = match &upgrade_salt {
        Some(salt) => derive(password, salt, ITERATIONS),
        None => old_key,
    };
    let salt_b64 = match &upgrade_salt {
        Some(salt) => b64(salt),
        None => meta
            .get("salt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    };
    // 解密、恢复书签、恢复离线正文、清空保险箱、升级 meta 全部在同一事务内完成
    let restored = db.with_tx(|tx| {
        let rows: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT payload FROM vault_items")
                .map_err(|e| format!("读取保险箱失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("读取保险箱失败: {e}"))?;
            rows.flatten().collect()
        };

        let mut items = Vec::with_capacity(rows.len());
        for payload in &rows {
            items.push(decrypt_value(&old_key, payload)?);
        }
        for item in &items {
            let mut bookmark = item.clone();
            let article = bookmark
                .as_object_mut()
                .and_then(|map| map.remove("_article"));
            bookmarks::upsert_tx(tx, &bookmark)?;
            if let Some(article) = article {
                if let Some(id) = bookmark.get("id").and_then(|v| v.as_str()) {
                    restore_article_tx(tx, id, &article)?;
                }
            }
        }
        tx.execute("DELETE FROM vault_items", [])
            .map_err(|e| format!("清空保险箱失败: {e}"))?;

        if let Some(map) = meta.as_object_mut() {
            map.insert("locked".into(), json!(false));
            map.insert("salt".into(), json!(salt_b64));
            map.insert("hash".into(), json!(b64(&verify_hash_of(&final_key))));
            map.insert("version".into(), json!(2));
            map.insert("iterations".into(), json!(ITERATIONS));
            map.insert("updatedAt".into(), json!(kv::now_millis()));
            map.remove("keySealed");
        }
        kv::set_tx(tx, KEY_META, &meta)?;
        Ok(items.len())
    })?;

    store_sealed_key(db, key_dir, &final_key)?;

    let mut result = status(db);
    result["restored"] = json!(restored);
    Ok(result)
}

/// 打开任意数据库后立即执行：若保险箱处于解锁态，用系统凭据中的密钥重新上锁。
/// 密钥不在 SQLite 中，单独存放在 `<dataDir>/.vault.key`。
pub(crate) fn ensure_locked_on_open(db: &Db, key_dir: &std::path::Path) {
    let mut meta = load_meta(db);
    let enabled = meta.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let locked = meta.get("locked").and_then(|v| v.as_bool()).unwrap_or(false);
    if !enabled || locked {
        if meta.get("keySealed").is_some() {
            if let Some(map) = meta.as_object_mut() {
                map.remove("keySealed");
            }
            let _ = save_meta(db, &meta);
        }
        return;
    }

    let key = load_sealed_key(db, key_dir).or_else(|| {
        // 兼容上一版：keySealed 曾写在 vault:meta 中，迁移到独立密钥文件
        let sealed = meta
            .get("keySealed")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if sealed.is_empty() {
            return None;
        }
        let plain = super::security::unseal(key_dir, &sealed).ok()?;
        let bytes = from_b64(&plain).ok()?;
        if bytes.len() != 32 {
            return None;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        let _ = store_sealed_key(db, key_dir, &key);
        Some(key)
    });

    let Some(key) = key else {
        eprintln!("[vault] 保险箱处于解锁态但缺少密钥文件，无法自动上锁");
        return;
    };
    let _ = lock_with_key(db, &mut meta, &key);
}

fn disable(db: &Db, password: &str) -> Result<Value, String> {
    let mut meta = load_meta(db);
    if meta.get("locked").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("请先解锁保险箱再关闭".to_string());
    }
    verify_and_derive(&meta, password)?;
    db.with_tx(|tx| {
        tx.execute("DELETE FROM vault_items", [])
            .map_err(|e| format!("清空保险箱失败: {e}"))?;
        Ok(())
    })?;
    meta = default_meta();
    save_meta(db, &meta)?;
    remove_sealed_key(db);
    Ok(status(db))
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "vault:status" => match state.db() {
            Ok(db) => Ok(status(&db)),
            Err(err) => Err(err),
        },
        "vault:setup" => {
            let password = arg(args, 0).as_str().unwrap_or("").to_string();
            let ids: Vec<String> = arg(args, 1)
                .as_array()
                .map(|items| items.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            match state.db() {
                // PBKDF2 310k 次是重 CPU 操作，移入阻塞线程池，避免卡住 async 运行器
                Ok(db) => {
                    let key_dir = state.root_dir();
                    crate::netcore::run_blocking(move || setup(&db, &key_dir, &password, &ids))
                        .await
                        .and_then(|result| result)
                }
                Err(err) => Err(err),
            }
        }
        "vault:lock" => {
            let password = arg(args, 0).as_str().unwrap_or("").to_string();
            match state.db() {
                Ok(db) => crate::netcore::run_blocking(move || lock(&db, &password))
                    .await
                    .and_then(|result| result),
                Err(err) => Err(err),
            }
        }
        "vault:unlock" => {
            let password = arg(args, 0).as_str().unwrap_or("").to_string();
            match state.db() {
                Ok(db) => {
                    let key_dir = state.root_dir();
                    crate::netcore::run_blocking(move || unlock(&db, &key_dir, &password))
                        .await
                        .and_then(|result| result)
                }
                Err(err) => Err(err),
            }
        }
        "vault:disable" => {
            let password = arg(args, 0).as_str().unwrap_or("").to_string();
            match state.db() {
                Ok(db) => crate::netcore::run_blocking(move || disable(&db, &password))
                    .await
                    .and_then(|result| result),
                Err(err) => Err(err),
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
    fn aes_roundtrip_and_wrong_password_fails() {
        let salt = random_bytes(SALT_LEN).unwrap();
        let key = derive("correct horse", &salt, LEGACY_ITERATIONS);
        let value = json!({ "id": "bm-1", "title": "私密", "tags": ["a"] });
        let blob = encrypt_value(&key, &value).unwrap();
        let decoded = decrypt_value(&key, &blob).unwrap();
        assert_eq!(decoded["title"], "私密");

        let wrong = derive("wrong password", &salt, LEGACY_ITERATIONS);
        assert!(decrypt_value(&wrong, &blob).is_err());
        assert_ne!(
            verify_hash_of(&key),
            key,
            "校验哈希必须是域分离后的值，不能等于加密密钥"
        );
    }

    #[test]
    fn hash_verification_matches() {
        let salt = random_bytes(SALT_LEN).unwrap();
        // 旧版 meta（无 version）：hash == 密钥本身
        let meta = json!({
            "salt": b64(&salt),
            "hash": b64(&derive("pass1234", &salt, LEGACY_ITERATIONS))
        });
        assert!(verify_password(&meta, "pass1234").is_ok());
        assert!(verify_password(&meta, "pass12345").is_err());
    }

    #[test]
    fn lock_encrypts_and_unlock_restores_bookmark() {
        let dir = std::env::temp_dir().join(format!(
            "bm-vault-test-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO categories(id, name, created_at, updated_at) VALUES ('cat-vault', '私密', 0, 0)",
                [],
            )
            .unwrap();
        }
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-secret",
                "url": "https://example.com/secret",
                "title": "机密书签",
                "categoryId": "cat-vault",
                "manualCategoryId": "cat-vault",
                "manualSet": true,
                "tags": ["私密", "重要"],
                "addedAt": 1_700_000_000_000i64,
                "createdAt": 1_700_000_000_000i64
            }),
        )
        .unwrap();

        // 离线正文与索引：上锁后必须一并清理，正文本体必须随书签加密保存
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO article_contents(bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra)
                 VALUES('bm-secret','https://example.com/secret','机密书签','摘要','正文里的敏感关键词',11,1700000000000,'{}')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO article_fts(bookmark_id, title, content) VALUES('bm-secret','机密书签','正文里的敏感关键词')",
                [],
            )
            .unwrap();
        }

        let meta = setup(&db, db.dir(), "pass1234", &["cat-vault".to_string()]).unwrap();
        assert_eq!(meta["enabled"], json!(true));
        // 落库的只有域分离校验哈希，绝不能是加密密钥
        let stored = load_meta(&db);
        let salt = from_b64(stored["salt"].as_str().unwrap()).unwrap();
        let key = derive("pass1234", &salt, ITERATIONS);
        assert_ne!(stored["hash"], json!(b64(&key)));
        assert_eq!(stored["version"], json!(2));
        assert!(stored.get("keySealed").is_none(), "SQLite 中不得保存密钥字段");
        assert!(key_file_path(&db).exists(), "解锁态密钥应保存在独立文件中");

        let locked = lock(&db, "pass1234").unwrap();
        assert_eq!(locked["locked"], json!(true));
        assert_eq!(locked["moved"], json!(1));
        assert!(!key_file_path(&db).exists(), "上锁后必须删除密钥文件");
        let visible = bookmarks::list_all(&db).unwrap();
        assert_eq!(visible.as_array().map(|a| a.len()), Some(0), "锁定后主表不可见");
        let article_rows: i64 = {
            let conn = db.read().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM article_fts WHERE bookmark_id = 'bm-secret'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(article_rows, 0, "上锁后正文索引不得残留");
        let article_bodies: i64 = {
            let conn = db.read().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM article_contents WHERE bookmark_id = 'bm-secret'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(article_bodies, 0, "上锁后正文表不得残留（已加密进保险箱）");

        let unlocked = unlock(&db, db.dir(), "pass1234").unwrap();
        assert_eq!(unlocked["restored"], json!(1));
        let restored = bookmarks::list_all(&db).unwrap();
        let items = restored.as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "bm-secret");
        assert_eq!(items[0]["tags"], json!(["私密", "重要"]), "标签随正文一起恢复");

        // 离线正文必须完整恢复，而不是被级联删除
        {
            let conn = db.read().unwrap();
            let (content, word_count): (String, i64) = conn
                .query_row(
                    "SELECT content, word_count FROM article_contents WHERE bookmark_id = 'bm-secret'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("解锁后必须恢复离线正文");
            assert_eq!(content, "正文里的敏感关键词");
            assert_eq!(word_count, 11);
            let restored_fts: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM article_fts WHERE bookmark_id = 'bm-secret'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(restored_fts, 1, "解锁后必须重建正文 FTS 索引");
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restart_relocks_unlocked_vault() {
        let dir = std::env::temp_dir().join(format!(
            "bm-vault-relock-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO categories(id, name, created_at, updated_at) VALUES ('cat-secret', '私密', 0, 0)",
                [],
            )
            .unwrap();
        }
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-restart",
                "url": "https://example.com/restart",
                "title": "重启后应重新上锁",
                "categoryId": "cat-secret",
                "manualCategoryId": "cat-secret",
                "manualSet": true,
                "tags": ["私密"],
                "addedAt": 1_700_000_000_000i64,
                "createdAt": 1_700_000_000_000i64
            }),
        )
        .unwrap();

        // setup 后处于解锁态，密钥由系统凭据封装
        setup(&db, db.dir(), "pass1234", &["cat-secret".to_string()]).unwrap();
        assert_eq!(status(&db)["locked"], json!(false));

        // 模拟进程重启：自动重新上锁，明文不得留在主表
        ensure_locked_on_open(&db, db.dir());
        let st = status(&db);
        assert_eq!(st["locked"], json!(true));
        assert_eq!(st["count"], json!(1));
        assert_eq!(
            bookmarks::list_all(&db).unwrap().as_array().map(|a| a.len()),
            Some(0)
        );
        let meta = load_meta(&db);
        assert!(meta.get("keySealed").is_none(), "SQLite 中不得保留密钥字段");
        assert!(!key_file_path(&db).exists(), "上锁后必须删除独立密钥文件");

        // 输入主密码仍可恢复
        let unlocked = unlock(&db, db.dir(), "pass1234").unwrap();
        assert_eq!(unlocked["restored"], json!(1));
        assert_eq!(
            bookmarks::list_all(&db).unwrap().as_array().map(|a| a.len()),
            Some(1)
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_v1_meta_unlocks_and_upgrades_to_v2_hash() {
        let dir = std::env::temp_dir().join(format!(
            "bm-vault-v1-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        {
            let conn = db.write().unwrap();
            conn.execute(
                "INSERT INTO categories(id, name, created_at, updated_at) VALUES ('cat-v1', '旧私密', 0, 0)",
                [],
            )
            .unwrap();
        }
        bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-v1",
                "url": "https://example.com/legacy",
                "title": "旧版保险箱数据",
                "categoryId": "cat-v1",
                "manualCategoryId": "cat-v1",
                "manualSet": true,
                "addedAt": 1_700_000_000_000i64,
                "createdAt": 1_700_000_000_000i64
            }),
        )
        .unwrap();
        let item = bookmarks::list_all(&db)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == json!("bm-v1"))
            .cloned()
            .unwrap();

        // 构造旧版 v1 数据：hash 就是密钥本身，迭代次数 100k
        let salt = random_bytes(SALT_LEN).unwrap();
        let key = derive("legacy-pass", &salt, LEGACY_ITERATIONS);
        let payload = encrypt_value(&key, &item).unwrap();
        db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO vault_items(bookmark_id, category_id, payload, created_at) VALUES('bm-v1','cat-v1',?1,0)",
                rusqlite::params![payload],
            )
            .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM bookmarks WHERE id = 'bm-v1'", [])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .unwrap();
        save_meta(
            &db,
            &json!({
                "enabled": true,
                "locked": true,
                "categoryIds": ["cat-v1"],
                "salt": b64(&salt),
                "hash": b64(&key)
            }),
        )
        .unwrap();

        let unlocked = unlock(&db, db.dir(), "legacy-pass").unwrap();
        assert_eq!(unlocked["restored"], json!(1));
        let upgraded = load_meta(&db);
        assert_eq!(upgraded["version"], json!(2), "解锁后应升级为 v2");
        assert_ne!(upgraded["hash"], json!(b64(&key)), "v2 不得保存密钥本身");
        assert_eq!(
            upgraded["iterations"],
            json!(ITERATIONS),
            "v1→v2 升级必须提升到 310k 迭代"
        );
        assert_ne!(
            upgraded["salt"],
            json!(b64(&salt)),
            "v1→v2 升级必须使用新盐重新派生"
        );
        assert_eq!(
            bookmarks::list_all(&db).unwrap().as_array().map(|a| a.len()),
            Some(1)
        );

        let _ = std::fs::remove_dir_all(dir);
    }
}
