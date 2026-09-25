//! JSON 原子读写：逐行镜像 `electron/main/store.js` 的
//! `writeFileAtomic` / `readJSON` / `writeJSON`。
//!
//! 契约（与 Node 侧必须保持一致，否则两侧产物不等价）：
//! - 写：`to_string_pretty`（2 空格缩进）→ 临时文件 → fsync → rename；
//!   rename 失败（Windows 文件占用）回退 `copy + unlink`。
//! - 读：文件不存在 / 空内容 / 解析失败 → 备份为 `<file>.corrupt-<ts>` 后返回 fallback。
//!   绝不因单个文件损坏导致启动失败。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::models::Json;

/// 临时文件后缀自增序号（与 pid / 时间戳一起保证唯一，无需引入随机数依赖）。
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 当前 Unix 毫秒时间戳（取不到时退化为 0，仅用于文件名，无正确性影响）。
fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 读 JSON：失败时备份原文件并返回 fallback。
pub fn read_json(path: &Path, fallback: Json) -> Json {
    if !path.exists() {
        return fallback;
    }
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("[tauri] read_json 读取失败 {}: {err}", path.display());
            backup_corrupt(path);
            return fallback;
        }
    };
    if raw.trim().is_empty() {
        return fallback;
    }
    match serde_json::from_str::<Json>(&raw) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("[tauri] read_json 解析失败 {}: {err}", path.display());
            backup_corrupt(path);
            fallback
        }
    }
}

/// 写 JSON（原子）：临时文件 + fsync + rename，失败回退 copy + unlink。
pub fn write_json(path: &Path, data: &Json) -> Result<(), String> {
    let text = serde_json::to_string_pretty(data)
        .map_err(|e| format!("序列化 JSON 失败 {}: {e}", path.display()))?;
    write_file_atomic(path, &text)
}

/// 原子写文本：镜像 `store.js::writeFileAtomic`。
fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录失败 {}: {e}", parent.display()))?;
        }
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = PathBuf::from(format!(
        "{}.tmp-{}-{}-{}",
        path.display(),
        std::process::id(),
        now_millis(),
        seq
    ));

    {
        let mut file = fs::File::create(&tmp)
            .map_err(|e| format!("创建临时文件失败 {}: {e}", tmp.display()))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("写入临时文件失败 {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("fsync 失败 {}: {e}", tmp.display()))?;
    }

    // Windows 上目标文件可能被其它进程占用，rename 会失败 → 回退 copy + unlink
    if let Err(err) = fs::rename(&tmp, path) {
        eprintln!(
            "[tauri] rename 失败（回退 copy）{} → {}: {err}",
            tmp.display(),
            path.display()
        );
        fs::copy(&tmp, path)
            .map_err(|e| format!("写入文件失败 {}: {e}", path.display()))?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

/// 损坏文件备份：`<file>.corrupt-<ts>`。备份失败不影响主流程。
fn backup_corrupt(path: &Path) {
    let backup = PathBuf::from(format!("{}.corrupt-{}", path.display(), now_millis()));
    if let Err(err) = fs::copy(path, &backup) {
        eprintln!("[tauri] 损坏文件备份失败 {}: {err}", path.display());
        return;
    }
    eprintln!("[tauri] 已备份损坏文件 → {}", backup.display());
}
