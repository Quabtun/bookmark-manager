//! 默认设置与默认分类。
//!
//! 与旧 `store.js` 的 `DEFAULT_SETTINGS` / `DEFAULT_CATEGORIES` 逐字段一致：
//! 前端依赖这些默认键存在（主题、代理、备份、更新检查等）。

use serde_json::{json, Map, Value};

/// 默认设置。
pub fn settings() -> Value {
    json!({
        "theme": "system",
        "defaultBrowser": { "preset": "system", "path": "" },
        "previewCacheLimitMB": 200,
        // 自动化富化：新增 / 导入后静默补齐图标、校验、预览、服务器信息与分类
        "autoEnrichOnAdd": true,
        "autoEnrichOnImport": true,
        "autoClassifyOnAdd": true,
        "autoPreview": true,
        "hoverPreview": true,
        // 三层自动巡检：启动 / 选中 / 视口轻检
        "autoInspectOnStartup": true,
        "autoInspectOnSelect": true,
        "geoip": {
            "cityMmdbPath": "",
            "asnMmdbPath": "",
            "allowOnlineFallback": true
        },
        "autoValidate": {
            "onStartup": true,
            "intervalDays": 7
        },
        "updater": {
            "autoCheck": true
        },
        "proxy": {
            "enabled": false,
            "host": "",
            "port": "",
            "type": "http",
            "username": "",
            "password": ""
        },
        "whois": {
            "onlineFallback": true
        },
        "backup": {
            "enabled": false,
            "intervalMinutes": 60,
            "dir": ""
        },
        // 站点安全检测：云 Key 落库前会加密，回传前端时只保留 has* 掩码
        "security": {
            "enabled": true,
            "blockOnOpen": true,
            "warnOnCaution": false,
            "enableLocalFeeds": true,
            "enableSafeBrowsing": false,
            "safeBrowsingKey": "",
            "hasSafeBrowsingKey": false,
            "enableVirusTotal": false,
            "virusTotalKey": "",
            "hasVirusTotalKey": false,
            "trustedDomains": []
        },
        "autoCheckUpdate": true,
        "silentDownload": false,
        "dataDir": ""
    })
}

/// 默认分类（首次启动 / 分类文件缺失时使用）。
pub fn categories() -> Value {
    json!([
        { "id": "cat-dev",    "name": "开发", "icon": "💻", "color": "#3563ff", "order": 0, "parentId": null, "tags": ["GitHub", "开源", "编程", "前端", "后端", "API", "框架", "代码"] },
        { "id": "cat-design", "name": "设计", "icon": "🎨", "color": "#ec4899", "order": 1, "parentId": null, "tags": ["UI", "UX", "图标", "配色", "素材", "Figma", "Sketch", "灵感"] },
        { "id": "cat-study",  "name": "学习", "icon": "📚", "color": "#10b981", "order": 2, "parentId": null, "tags": ["教程", "课程", "文档", "百科", "考试", "笔记"] },
        { "id": "cat-tools",  "name": "工具", "icon": "🛠️", "color": "#f59e0b", "order": 3, "parentId": null, "tags": ["在线工具", "转换", "生成器", "下载", "效率", "网盘"] },
        { "id": "cat-social", "name": "社交", "icon": "💬", "color": "#06b6d4", "order": 4, "parentId": null, "tags": ["社区", "论坛", "微博", "Twitter", "Discord", "Telegram"] },
        { "id": "cat-news",   "name": "新闻", "icon": "📰", "color": "#ef4444", "order": 5, "parentId": null, "tags": ["资讯", "头条", "日报", "科技", "财经"] },
        { "id": "cat-shop",   "name": "购物", "icon": "🛒", "color": "#8b5cf6", "order": 6, "parentId": null, "tags": ["淘宝", "京东", "拼多多", "亚马逊", "优惠", "折扣"] },
        { "id": "cat-fun",    "name": "娱乐", "icon": "🎮", "color": "#f43f5e", "order": 7, "parentId": null, "tags": ["游戏", "视频", "电影", "音乐", "动漫", "直播", "小说"] },
        { "id": "cat-other",  "name": "其他", "icon": "📦", "color": "#64748b", "order": 8, "parentId": null, "tags": [] }
    ])
}

/// 复刻 JS 对象展开 `{ ...base, ...over }`（浅合并一层）。
pub fn spread_merge(base: Value, over: Value) -> Value {
    let mut map = match base {
        Value::Object(map) => map,
        _ => return over,
    };
    match over {
        Value::Null => {}
        Value::Object(over_map) => {
            for (key, value) in over_map {
                map.insert(key, value);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.into_iter().enumerate() {
                map.insert(index.to_string(), value);
            }
        }
        Value::String(text) => {
            for (index, ch) in text.chars().enumerate() {
                map.insert(index.to_string(), Value::String(ch.to_string()));
            }
        }
        Value::Bool(_) | Value::Number(_) => {}
    }
    Value::Object(map)
}

/// `loadSettings()` 的合并语义（与旧 Node 实现逐字一致）：
/// 整体浅合并，仅这些键再深一层合并，其余键（backup / 未知键）保持浅覆盖。
/// `security` 必须深合并：`security:trust` 只写 `trustedDomains`，
/// 浅覆盖会让所有开关被回落到「未定义」而失效。
const DEEP_MERGED_KEYS: [&str; 7] = [
    "defaultBrowser",
    "geoip",
    "autoValidate",
    "proxy",
    "whois",
    "updater",
    "security",
];

/// 把磁盘上的设置与默认值合并（补默认键，绝不删未知键）。
pub fn merge_settings(raw: Value) -> Value {
    let defaults = settings();
    let file = match raw {
        Value::Object(_) => raw,
        _ => Value::Object(Map::new()),
    };
    let mut merged = spread_merge(defaults.clone(), file.clone());
    for key in DEEP_MERGED_KEYS {
        let base = defaults.get(key).cloned().unwrap_or(Value::Null);
        let over = match file.get(key).cloned() {
            Some(Value::Null) | None => Value::Object(Map::new()),
            Some(other) => other,
        };
        if let Value::Object(map) = &mut merged {
            map.insert(key.to_string(), spread_merge(base, over));
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_keys_are_deep_merged_with_defaults() {
        let defaults = settings();
        let security = &defaults["security"];
        assert_eq!(security["enabled"], json!(true));
        assert_eq!(security["blockOnOpen"], json!(true));
        assert_eq!(security["warnOnCaution"], json!(false));
        assert_eq!(security["enableLocalFeeds"], json!(true));
        assert_eq!(security["trustedDomains"], json!([]));
        assert!(DEEP_MERGED_KEYS.contains(&"security"), "security 必须深合并");
    }

    #[test]
    fn trusted_domains_only_patch_keeps_all_switches() {
        // `security:trust` 只写 trustedDomains；浅覆盖会让开关全部丢失
        let merged = merge_settings(json!({
            "security": { "trustedDomains": ["evil.xyz"] }
        }));
        assert_eq!(merged["security"]["trustedDomains"], json!(["evil.xyz"]));
        assert_eq!(merged["security"]["enabled"], json!(true));
        assert_eq!(merged["security"]["blockOnOpen"], json!(true));
        assert_eq!(merged["security"]["enableLocalFeeds"], json!(true));
    }

    #[test]
    fn user_overrides_win_and_unknown_keys_survive() {
        let merged = merge_settings(json!({
            "security": { "enabled": false, "enableVirusTotal": true },
            "futureKey": 42
        }));
        assert_eq!(merged["security"]["enabled"], json!(false));
        assert_eq!(merged["security"]["enableVirusTotal"], json!(true));
        // 未显式给出的字段回落默认值
        assert_eq!(merged["security"]["enableSafeBrowsing"], json!(false));
        assert_eq!(merged["futureKey"], json!(42));
    }
}
