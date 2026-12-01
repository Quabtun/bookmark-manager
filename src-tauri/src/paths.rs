//! 数据目录解析与持久化。
//!
//! 与旧实现的差异：自定义 dataDir 的「指针」不再依赖 settings.json
//! （它已经被迁移进 SQLite，读取它需要先知道数据库在哪，形成循环依赖），
//! 改为 `<默认目录>/datadir.txt`。迁移期仍兼容从旧 settings.json 读取。

use std::path::{Path, PathBuf};

use serde_json::Value;

/// 与 Electron `app.getPath('userData')` 一致的应用目录名。
const APP_NAME: &str = "bookmark-manager";
const POINTER: &str = "datadir.txt";

#[derive(Clone, Debug)]
pub struct DataPaths {
    pub default: PathBuf,
    pub current: PathBuf,
}

impl DataPaths {
    pub fn resolve() -> Self {
        resolve()
    }
}

/// 解析默认目录与当前目录。
pub fn resolve() -> DataPaths {
    let default = default_dir();
    let mut current = default.clone();

    // 1) 新指针文件
    let pointer = default.join(POINTER);
    if let Ok(raw) = std::fs::read_to_string(&pointer) {
        let candidate = raw.trim();
        if !candidate.is_empty() {
            let path = PathBuf::from(candidate);
            if path.exists() && path != default {
                current = path;
            }
        }
    }

    // 2) 迁移兼容：旧 settings.json 里的 dataDir
    if current == default {
        let legacy = default.join("settings.json");
        if let Ok(raw) = std::fs::read_to_string(&legacy) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                if let Some(Value::String(custom)) = map.get("dataDir") {
                    let custom = custom.trim();
                    if !custom.is_empty() {
                        let path = PathBuf::from(custom);
                        if path.exists() && path != default {
                            current = path;
                        }
                    }
                }
            }
        }
    }

    DataPaths { default, current }
}

/// 设置自定义数据目录：创建目录 + 写入指针文件。
pub fn set_data_dir(dir: &str, default: &Path) -> Result<PathBuf, String> {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return Err("数据目录路径为空".to_string());
    }
    let target = PathBuf::from(trimmed);
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("创建数据目录失败 {}: {e}", target.display()))?;
    let pointer = default.join(POINTER);
    if let Some(parent) = pointer.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&pointer, target.to_string_lossy().as_bytes())
        .map_err(|e| format!("写入数据目录指针失败: {e}"))?;
    Ok(target)
}

/// 恢复默认数据目录：删除指针文件，并清理旧版 settings.json 中的 dataDir 残留。
pub fn reset_data_dir(default: &Path) -> Result<(), String> {
    let pointer = default.join(POINTER);
    if pointer.exists() {
        std::fs::remove_file(&pointer).map_err(|e| format!("重置数据目录失败: {e}"))?;
    }
    // 迁移兼容：若旧 settings.json 仍带 dataDir，下次启动会重新指向旧目录，
    // 必须一并清除，否则「恢复默认」在重启后失效。
    let legacy = default.join("settings.json");
    if let Ok(raw) = std::fs::read_to_string(&legacy) {
        if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&raw) {
            if map.remove("dataDir").is_some() {
                let text = serde_json::to_string_pretty(&Value::Object(map))
                    .map_err(|e| format!("清理旧数据目录配置失败: {e}"))?;
                std::fs::write(&legacy, text)
                    .map_err(|e| format!("清理旧数据目录配置失败: {e}"))?;
            }
        }
    }
    Ok(())
}

fn home_dir() -> Option<PathBuf> {
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

fn app_data_root() -> PathBuf {
    if cfg!(windows) {
        if let Ok(value) = std::env::var("APPDATA") {
            if !value.trim().is_empty() {
                return PathBuf::from(value);
            }
        }
        if let Some(home) = home_dir() {
            return home.join("AppData").join("Roaming");
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = home_dir() {
            return home.join("Library").join("Application Support");
        }
    } else {
        if let Ok(value) = std::env::var("XDG_DATA_HOME") {
            if !value.trim().is_empty() {
                return PathBuf::from(value);
            }
        }
        if let Some(home) = home_dir() {
            return home.join(".local").join("share");
        }
    }
    PathBuf::from(".")
}

/// 默认数据目录（`BM_USER_DATA` 优先，便于测试与便携模式）。
pub fn default_dir() -> PathBuf {
    if let Ok(value) = std::env::var("BM_USER_DATA") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    app_data_root().join(APP_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 恢复默认目录必须同时清掉指针文件与旧 settings.json 的 dataDir，
    /// 否则重启后会重新指向自定义目录。
    #[test]
    fn reset_clears_pointer_and_legacy_settings() {
        let dir = std::env::temp_dir().join(format!(
            "bm-paths-reset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(POINTER), dir.join("custom").to_string_lossy().as_bytes()).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"theme":"dark","dataDir":"/tmp/custom-data"}"#,
        )
        .unwrap();

        reset_data_dir(&dir).expect("重置失败");
        assert!(!dir.join(POINTER).exists(), "指针文件必须删除");
        let raw = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert!(parsed.get("dataDir").is_none(), "旧 dataDir 残留必须清除");
        assert_eq!(parsed["theme"], serde_json::json!("dark"), "其他设置不得丢失");

        let _ = std::fs::remove_dir_all(dir);
    }
}
