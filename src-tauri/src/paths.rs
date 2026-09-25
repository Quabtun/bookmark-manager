//! 数据目录解析：逐行镜像 `sidecar/electron-shim.mjs::userData()` 与
//! `electron/main/store.js` 顶部的「从 settings.json 恢复自定义 dataDir」逻辑，
//! 保证 Rust 与 Node 侧车解析出**同一个目录**。
//!
//! 自定义 dataDir 是真实用户在用的功能（`settings.dataDir`），必须继续支持。

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::models::Kind;

/// 与 Electron `app.getPath('userData')` / 侧车 `userData()` 一致的应用目录名。
const APP_NAME: &str = "bookmark-manager";

/// 数据目录集合：默认目录 + 当前目录（可能是自定义 dataDir）。
#[derive(Clone, Debug)]
pub struct DataPaths {
    pub(crate) default_dir: PathBuf,
    pub(crate) current_dir: PathBuf,
}

impl DataPaths {
    /// 解析数据目录：默认目录 → 读其 `settings.json` 的 `dataDir` 覆盖。
    ///
    /// 与 store.js 的差异仅在「解析不出目录时」：这里回退到 `.`，
    /// 保证不会因为环境变量缺失而让应用启动失败。
    pub fn resolve() -> Result<Self, String> {
        let default_dir = default_dir();
        let mut current_dir = default_dir.clone();

        let settings_path = default_dir.join(Kind::Settings.file_name());
        if settings_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&settings_path) {
                if !raw.trim().is_empty() {
                    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                        if let Some(Value::String(custom)) = map.get("dataDir") {
                            let custom = custom.trim();
                            if !custom.is_empty() {
                                let candidate = PathBuf::from(custom);
                                // 与 store.js 一致：目录必须已存在，且与默认目录不同
                                if candidate.exists() && candidate != default_dir {
                                    current_dir = candidate;
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(Self { default_dir, current_dir })
    }

    /// 当前数据目录（自定义 dataDir 生效时即自定义目录）。
    pub fn current(&self) -> PathBuf {
        self.current_dir.clone()
    }

    /// 默认数据目录（`%APPDATA%\bookmark-manager`）。
    pub fn default(&self) -> PathBuf {
        self.default_dir.clone()
    }

    /// 某个域对应的文件绝对路径。
    pub fn file(&self, kind: Kind) -> PathBuf {
        self.current_dir.join(kind.file_name())
    }

    /// 切换当前数据目录（不存在则创建），成功返回新的当前目录。
    pub fn set_current<P: AsRef<Path>>(&mut self, dir: P) -> Result<PathBuf, String> {
        let target = dir.as_ref().to_path_buf();
        if !target.as_os_str().is_empty() {
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("创建数据目录失败 {}: {e}", target.display()))?;
        }
        self.current_dir = target;
        Ok(self.current_dir.clone())
    }

    /// 恢复为默认数据目录。
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.current_dir = self.default_dir.clone();
    }

    /// 创建数据目录及其子目录，与 `store.js::ensureDirs()` 完全一致。
    pub fn ensure_dirs(&self) -> Result<(), String> {
        let dirs = [
            self.current_dir.clone(),
            self.current_dir.join("previews"),
            self.current_dir.join("previews").join("images"),
            self.current_dir.join("favicons"),
        ];
        for dir in dirs {
            if !dir.exists() {
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("创建目录失败 {}: {e}", dir.display()))?;
            }
        }
        Ok(())
    }
}

/// 用户主目录（Windows 用 USERPROFILE，其它用 HOME）。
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

/// 平台对应的「应用数据根」：`%APPDATA%` / `~/Library/Application Support` / `$XDG_DATA_HOME`。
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

/// 默认数据目录。`BM_USER_DATA` 与侧车 shim 的 `userData()` 语义一致（直接生效，不再拼应用名）。
fn default_dir() -> PathBuf {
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

    #[test]
    fn file_names_are_absolute_under_current_dir() {
        let paths = DataPaths {
            default_dir: PathBuf::from("D:/data"),
            current_dir: PathBuf::from("D:/data"),
        };
        assert_eq!(paths.file(Kind::Bookmarks), PathBuf::from("D:/data/bookmarks.json"));
        assert_eq!(paths.file(Kind::Categories), PathBuf::from("D:/data/categories.json"));
        assert_eq!(paths.file(Kind::Settings), PathBuf::from("D:/data/settings.json"));
    }

    #[test]
    fn set_current_and_reset() {
        let mut paths = DataPaths {
            default_dir: PathBuf::from("D:/data"),
            current_dir: PathBuf::from("D:/data"),
        };
        paths.current_dir = PathBuf::from("D:/custom");
        assert_eq!(paths.current(), PathBuf::from("D:/custom"));
        paths.reset();
        assert_eq!(paths.current(), PathBuf::from("D:/data"));
    }
}
