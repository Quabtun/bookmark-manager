//! 自动分类引擎：同域名学习 + 用户分类名称/预设标签 + 内置词典（词边界）。
//!
//! 三层匹配：
//! 1. 同域名历史学习：库内同一主域名已有 2+ 条归入某分类时优先沿用；
//! 2. 用户全量分类：分类名称与 `tags` 动态打分（支持用户自建分类）；
//! 3. 内置词典：域名/关键词 + 词边界匹配，短英文词（ui/ai/dev…）不再误伤子串。
//!
//! 安全约束：`protectManual` 只保护「manualSet=true 且 manualCategoryId 非空」的书签；
//! 未命中建议时保持原 `categoryId` 不变，绝不破坏已有分类。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Value};

use crate::db::{bookmarks, categories, snapshots, Db};
use crate::netcore::registrable_domain;
use crate::state::AppState;
use crate::util::js_truthy;

use super::{arg, as_error};

struct Rule {
    category_id: &'static str,
    keywords: &'static [&'static str],
    domains: &'static [&'static str],
}

const RULES: [Rule; 8] = [
    Rule {
        category_id: "cat-dev",
        keywords: &[
            "github", "gitee", "stackoverflow", "gitlab", "npm", "pypi", "v2ex", "juejin", "csdn",
            "掘金", "稀土", "开发者", "coding", "codepen", "jsdelivr", "unpkg", "registry", "dev",
            "api", "sdk", "框架", "编程", "算法", "leetcode", "牛客", "openai", "claude",
            "anthropic", "deepseek", "huggingface", "ollama", "cursor", "大模型", "人工智能",
            "机器学习", "ai", "llm", "prompt", "微调", "fine-tuning", "rag", "agent",
            "docker", "kubernetes", "k8s", "devops", "ci/cd", "nginx", "redis", "postgres",
        ],
        domains: &[
            "github.com", "gitlab.com", "gitee.com", "stackoverflow.com", "codepen.io",
            "jsfiddle.net", "npmjs.com", "pypi.org", "v2ex.com", "juejin.cn", "csdn.net",
            "leetcode.com", "leetcode.cn", "nowcoder.com", "developer.mozilla.org",
            "segmentfault.com", "cnblogs.com", "openai.com", "claude.ai", "anthropic.com",
            "deepseek.com", "huggingface.co", "ollama.com", "cursor.com", "cursor.sh",
            "docker.com", "kubernetes.io", "hub.docker.com",
        ],
    },
    Rule {
        category_id: "cat-design",
        keywords: &[
            "dribbble", "behance", "figma", "sketch", "设计", "ui", "ux", "配色", "字体", "图标",
            "icon", "logo", "素材", "psd", "pinterest", "花瓣", "壁纸", "design", "原型",
            "交互", "用户体验", "prototype",
        ],
        domains: &[
            "dribbble.com", "behance.net", "figma.com", "huaban.com", "pinterest.com",
            "iconfont.cn", "ui.cn", "zcool.com.cn", "canva.com", "unsplash.com",
        ],
    },
    Rule {
        category_id: "cat-study",
        keywords: &[
            "wiki", "教程", "文档", "course", "课程", "mooc", "公开课", "学习", "考研", "考试",
            "知乎", "bilibili", "学", "书", "book", "docs", "reference", "百科", "笔记",
            "tutorial", "guide", "手册",
        ],
        domains: &[
            "wikipedia.org", "baike.baidu.com", "zhihu.com", "mooc.cn", "icourse163.org",
            "ted.com", "duolingo.cn", "khanacademy.org", "coursera.org", "udemy.com",
            "docs.python.org", "developer.mozilla.org",
        ],
    },
    Rule {
        category_id: "cat-tools",
        keywords: &[
            "工具", "转换", "转换器", "converter", "在线", "计算", "json", "格式化", "生成",
            "generator", "tool", "utility", "翻译", "translate", "下载", "网盘", "云盘", "种子",
            "磁力", "cloudflare", "vercel", "netlify", "aws", "阿里云", "腾讯云", "云服务",
            "运维", "服务器", "cdn", "域名", "解析",
        ],
        domains: &[
            "translate.google.com", "fanyi.baidu.com", "deepl.com", "tool.lu", "pan.baidu.com",
            "aliyundrive.com", "123pan.com", "cloudflare.com", "vercel.com", "netlify.com",
            "aws.amazon.com", "cloud.tencent.com", "aliyun.com",
        ],
    },
    Rule {
        category_id: "cat-social",
        keywords: &[
            "微博", "weibo", "twitter", "facebook", "instagram", "discord", "telegram", "reddit",
            "贴吧", "论坛", "社区", "社交", "chat", "交友", "微信", "qq", "朋友圈",
            "mastodon", "threads", "bluesky",
        ],
        domains: &[
            "weibo.com", "twitter.com", "x.com", "facebook.com", "instagram.com", "discord.com",
            "t.me", "reddit.com", "tieba.baidu.com", "douban.com", "mastodon.social",
            "bsky.app", "threads.net",
        ],
    },
    Rule {
        category_id: "cat-news",
        keywords: &[
            "新闻", "news", "头条", "日报", "报道", "资讯", "时事", "热点", "新浪", "网易",
            "腾讯新闻", "央视", "cctv", "光明网", "环球", "paper", "press", "科技",
        ],
        domains: &[
            "news.sina.com.cn", "news.163.com", "news.qq.com", "thepaper.cn", "cctv.com",
            "reuters.com", "bbc.com", "bbc.co.uk", "36kr.com", "huxiu.com",
        ],
    },
    Rule {
        category_id: "cat-shop",
        keywords: &[
            "购物", "商城", "shop", "store", "淘宝", "taobao", "天猫", "tmall", "京东", "jd",
            "拼多多", "pdd", "亚马逊", "amazon", "苏宁", "唯品会", "优惠", "折扣", "coupon", "deal",
            "价格", "比价",
        ],
        domains: &[
            "taobao.com", "tmall.com", "jd.com", "pinduoduo.com", "amazon.cn", "amazon.com",
            "suning.com", "vip.com", "smzdm.com",
        ],
    },
    Rule {
        category_id: "cat-fun",
        keywords: &[
            "游戏", "game", "steam", "epic", "视频", "video", "电影", "movie", "动漫", "anime",
            "音乐", "music", "spotify", "网易云", "b站", "哔哩", "youku", "爱奇艺", "iqiyi",
            "腾讯视频", "娱乐", "直播", "live", "stream", "小说", "novel", "影视", "综艺",
        ],
        domains: &[
            "bilibili.com", "youku.com", "iqiyi.com", "v.qq.com", "music.163.com", "spotify.com",
            "steampowered.com", "epicgames.com", "douban.com", "taptap.com", "mgtv.com",
            "youtube.com", "netflix.com", "twitch.tv",
        ],
    },
];

#[derive(Clone)]
struct CategoryInfo {
    id: String,
    name: String,
    tags: Vec<String>,
}

/// 内置分类 id → 用户重命名后的语义别名。
fn semantic_aliases(category_id: &str) -> &'static [&'static str] {
    match category_id {
        "cat-dev" => &["开发", "编程", "技术", "代码", "dev", "code"],
        "cat-design" => &["设计", "美术", "创意", "design"],
        "cat-study" => &["学习", "教育", "教程", "study", "learn"],
        "cat-tools" => &["工具", "效率", "tool", "utility"],
        "cat-social" => &["社交", "社区", "social"],
        "cat-news" => &["新闻", "资讯", "news"],
        "cat-shop" => &["购物", "电商", "shop"],
        "cat-fun" => &["娱乐", "游戏", "影音", "fun"],
        other => {
            let _ = other;
            &[]
        }
    }
}

fn cat_index(db: &Db) -> Vec<CategoryInfo> {
    categories::list(db)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|cat| {
            let id = cat.get("id").and_then(|v| v.as_str())?.to_string();
            let name = cat
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let tags = cat
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|t| t.as_str().map(|s| s.to_lowercase()))
                        .collect()
                })
                .unwrap_or_default();
            Some(CategoryInfo { id, name, tags })
        })
        .collect()
}

fn rule_target(rule: &Rule, cats: &[CategoryInfo]) -> Option<String> {
    if cats.iter().any(|cat| cat.id == rule.category_id) {
        return Some(rule.category_id.to_string());
    }
    let aliases = semantic_aliases(rule.category_id);
    for cat in cats {
        let name = cat.name.to_lowercase();
        let tag_hit = cat
            .tags
            .iter()
            .any(|tag| aliases.iter().any(|alias| tag.contains(&alias.to_lowercase())));
        if aliases.iter().any(|alias| name.contains(&alias.to_lowercase())) || tag_hit {
            return Some(cat.id.clone());
        }
    }
    None
}

/// 英文短词必须命中词边界（避免 `ui` 命中 `guide` / `build`）。
fn keyword_hit(text: &str, keyword: &str) -> bool {
    let keyword = keyword.trim().to_lowercase();
    if keyword.is_empty() {
        return false;
    }
    let short_ascii = keyword.chars().count() <= 4
        && keyword.chars().all(|ch| ch.is_ascii_alphanumeric());
    if !short_ascii {
        return text.contains(&keyword);
    }
    for (index, _) in text.match_indices(&keyword) {
        let before = text[..index].chars().next_back();
        let after = text[index + keyword.len()..].chars().next();
        // 只把 ASCII 字母数字视为词内字符：`AI绘画` / `ui设计` 仍可命中，
        // 而 `guide` / `build` 不会误伤 `ui`
        let boundary = |ch: Option<char>| ch.map(|c| !c.is_ascii_alphanumeric()).unwrap_or(true);
        if boundary(before) && boundary(after) {
            return true;
        }
    }
    false
}

fn bookmark_text(bookmark: &Value) -> (String, String) {
    let url = bookmark
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let title = bookmark
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let desc = bookmark
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let tags: Vec<String> = bookmark
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|t| t.as_str().map(|s| s.to_lowercase()))
                .collect()
        })
        .unwrap_or_default();
    let text = format!("{url} {title} {desc} {}", tags.join(" "));
    (url, text)
}

/// 完整主机名（仅去 `www.` 并小写），用于匹配内置词典里的子域规则。
fn bookmark_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .host_str()
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
        })
        .map(|host| host.strip_prefix("www.").map(|s| s.to_string()).unwrap_or(host))
        .unwrap_or_default()
}

/// 可注册主域名：仅用于「同域名历史学习」，避免 `docs.a.com` 与 `b.com` 混淆。
fn bookmark_domain(url: &str) -> String {
    let host = bookmark_host(url);
    if host.is_empty() {
        String::new()
    } else {
        registrable_domain(&host)
    }
}

/// 同域名历史学习：主域名 → 分类 id → 已归入条数。
fn learned_categories(all: &[Value]) -> HashMap<String, HashMap<String, usize>> {
    let mut learned: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for item in all {
        // 回收站 / 归档不参与学习，避免已废弃分类持续影响推荐
        if js_truthy(item.get("recycled")) || js_truthy(item.get("archived")) {
            continue;
        }
        let Some(category_id) = item.get("categoryId").and_then(|v| v.as_str()) else {
            continue;
        };
        if category_id.trim().is_empty() {
            continue;
        }
        let Some(url) = item.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        let domain = bookmark_domain(url);
        if domain.is_empty() {
            continue;
        }
        *learned
            .entry(domain)
            .or_default()
            .entry(category_id.to_string())
            .or_insert(0) += 1;
    }
    learned
}

fn learned_suggestion(
    bookmark: &Value,
    learned: &HashMap<String, HashMap<String, usize>>,
    scope: &Option<HashSet<String>>,
) -> Option<(String, i64)> {
    let url = bookmark.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let domain = bookmark_domain(url);
    let counts = learned.get(&domain)?;
    if counts.values().sum::<usize>() < 2 {
        return None;
    }
    let (category_id, count) = counts
        .iter()
        // 同票时按分类 id 字典序取小，保证结果可复现
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(id, count)| (id.clone(), *count))?;
    if count < 2 {
        return None;
    }
    if let Some(scope) = scope {
        if !scope.contains(&category_id) {
            return None;
        }
    }
    Some((category_id, 80 + count as i64 * 4))
}

fn suggest_with(
    bookmark: &Value,
    cats: &[CategoryInfo],
    learned: &HashMap<String, HashMap<String, usize>>,
    scope: &Option<HashSet<String>>,
) -> Option<String> {
    let (url, text) = bookmark_text(bookmark);
    // 内置词典按完整主机名匹配（否则 music.163.com 会被提前收敛成 163.com）
    let host = bookmark_host(&url);
    // BTreeMap 保证同分时排序确定，避免 douban.com 这类多规则命中结果随机
    let mut scores: BTreeMap<String, i64> = BTreeMap::new();
    let allows = |id: &str| scope.as_ref().map(|set| set.contains(id)).unwrap_or(true);

    // 第二层：用户分类名称 + 预设标签
    for cat in cats {
        if !allows(&cat.id) {
            continue;
        }
        let mut score = 0i64;
        let name = cat.name.to_lowercase();
        if name.chars().count() >= 2 && text.contains(&name) {
            score += 24;
        }
        for tag in &cat.tags {
            if keyword_hit(&text, tag) {
                score += 12;
            }
        }
        if score > 0 {
            *scores.entry(cat.id.clone()).or_insert(0) += score;
        }
    }

    // 第三层：内置词典（映射到真实存在的 / 语义等价的用户分类）
    for rule in RULES.iter() {
        let Some(target) = rule_target(rule, cats) else {
            continue;
        };
        if !allows(&target) {
            continue;
        }
        let mut score = 0i64;
        if !host.is_empty()
            && rule
                .domains
                .iter()
                .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
        {
            score += 100;
        }
        for keyword in rule.keywords {
            if keyword_hit(&text, keyword) {
                score += if keyword.chars().count() >= 4 { 10 } else { 6 };
            }
        }
        // 分类 tags 已在「第二层」统一加分，这里不再重复计分
        if score > 0 {
            *scores.entry(target).or_insert(0) += score;
        }
    }

    // 第一层：同域名历史学习（强权重）
    if let Some((category_id, score)) = learned_suggestion(bookmark, learned, scope) {
        if cats.iter().any(|cat| cat.id == category_id) {
            *scores.entry(category_id).or_insert(0) += score;
        }
    }

    let mut best: Option<(String, i64)> = None;
    for (category_id, score) in scores {
        if score < 6 {
            continue;
        }
        let better = match &best {
            None => true,
            Some((_, current)) => score > *current,
        };
        if better {
            best = Some((category_id, score));
        }
    }
    best.map(|(category_id, _)| category_id)
}

#[derive(Default)]
struct Summary {
    total: usize,
    classified: usize,
    skipped: usize,
    unchanged: usize,
}

/// 应用自动分类（不修改入参，返回新列表 + 统计）。
fn apply(
    bookmarks_list: &[Value],
    cats: &[CategoryInfo],
    learned: &HashMap<String, HashMap<String, usize>>,
    opts: &Value,
) -> (Vec<Value>, Summary) {
    let protect_manual = opts
        .get("protectManual")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let override_manual = opts
        .get("overrideManual")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let only_unclassified = opts
        .get("onlyUnclassified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let valid: HashSet<&str> = cats.iter().map(|cat| cat.id.as_str()).collect();
    let scope: Option<HashSet<String>> = opts
        .get("categoryScopeIds")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.to_string()))
                .filter(|id| valid.contains(id.as_str()))
                .collect()
        })
        .filter(|set: &HashSet<String>| !set.is_empty());

    let mut summary = Summary {
        total: bookmarks_list.len(),
        ..Summary::default()
    };
    let mut out = Vec::with_capacity(bookmarks_list.len());

    for item in bookmarks_list {
        let mut item = item.clone();
        // 回收站 / 归档不参与自动分类
        if js_truthy(item.get("recycled")) || js_truthy(item.get("archived")) {
            summary.unchanged += 1;
            out.push(item);
            continue;
        }
        let manual = js_truthy(item.get("manualSet")) && js_truthy(item.get("manualCategoryId"));
        let current = item
            .get("categoryId")
            .and_then(|v| v.as_str())
            .filter(|id| !id.trim().is_empty())
            .map(|id| id.to_string());
        let suggested = suggest_with(&item, cats, learned, &scope)
            .filter(|id| valid.contains(id.as_str()));

        if protect_manual && !override_manual && manual {
            let keep = item
                .get("manualCategoryId")
                .cloned()
                .unwrap_or(Value::Null);
            let keep = match keep.as_str() {
                Some(id) if valid.contains(id) => keep,
                _ => Value::Null,
            };
            if let Some(map) = item.as_object_mut() {
                map.insert("categoryId".into(), keep);
                map.insert(
                    "autoCategorySuggested".into(),
                    suggested.map(|id| json!(id)).unwrap_or(Value::Null),
                );
            }
            summary.skipped += 1;
            out.push(item);
            continue;
        }

        if only_unclassified && current.is_some() {
            summary.unchanged += 1;
            out.push(item);
            continue;
        }

        match suggested {
            Some(category_id) => {
                if let Some(map) = item.as_object_mut() {
                    let changed = current.as_deref() != Some(category_id.as_str());
                    map.insert("categoryId".into(), json!(category_id));
                    map.insert("autoCategorySuggested".into(), json!(category_id));
                    if changed {
                        summary.classified += 1;
                    } else {
                        summary.unchanged += 1;
                    }
                }
            }
            None => {
                // 未命中：保留原分类，绝不清空
                if let Some(map) = item.as_object_mut() {
                    map.insert("autoCategorySuggested".into(), Value::Null);
                }
                summary.unchanged += 1;
            }
        }
        out.push(item);
    }

    (out, summary)
}

/// 分块落库：单次 update_batch 上限 5000，>5000 条必须切成多批。
fn persist_updates(db: &Db, updates: &[Value]) -> Result<(), String> {
    for chunk in updates.chunks(1000) {
        bookmarks::update_batch(db, chunk)?;
    }
    Ok(())
}

pub fn dispatch(state: &AppState, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let result = match channel {
        "classify:suggest" => {
            let db = state.db();
            match db {
                Ok(db) => {
                    let cats = cat_index(&db);
                    let all = bookmarks::list_all(&db)
                        .ok()
                        .and_then(|value| value.as_array().cloned())
                        .unwrap_or_default();
                    let learned = learned_categories(&all);
                    let suggested = suggest_with(&arg(args, 0), &cats, &learned, &None);
                    Ok(json!(suggested))
                }
                Err(err) => Err(err),
            }
        }
        "classify:suggestBatch" => {
            let db = state.db();
            match db {
                Ok(db) => {
                    let cats = cat_index(&db);
                    let all = bookmarks::list_all(&db)
                        .ok()
                        .and_then(|value| value.as_array().cloned())
                        .unwrap_or_default();
                    let learned = learned_categories(&all);
                    let list = arg(args, 0);
                    let items: Vec<Value> = list
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .map(|item| {
                                    json!({
                                        "id": item.get("id").cloned().unwrap_or(Value::Null),
                                        "suggested": suggest_with(item, &cats, &learned, &None)
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Ok(Value::Array(items))
                }
                Err(err) => Err(err),
            }
        }
        "classify:apply" => {
            let list = arg(args, 0);
            let opts = arg(args, 1);
            if !list.is_array() {
                return Some(Ok(as_error("书签数据格式错误")));
            }
            let db = state.db();
            match db {
                Ok(db) => {
                    // 以数据库全量为准，绝不信任前端可能传子集的列表
                    let all = match bookmarks::list_all(&db) {
                        Ok(Value::Array(items)) => items,
                        Ok(_) => Vec::new(),
                        Err(err) => return Some(Err(err)),
                    };
                    if all.is_empty() {
                        return Some(Ok(json!({
                            "ok": true,
                            "total": 0,
                            "classified": 0,
                            "skipped": 0,
                            "unchanged": 0
                        })));
                    }
                    // 先存档，再应用（存档失败不阻塞分类）
                    let _ = snapshots::create(&db, &all, "自动分类前", "auto");
                    let cats = cat_index(&db);
                    let learned = learned_categories(&all);
                    let (applied, summary) = apply(&all, &cats, &learned, &opts);
                    // 按 ID 定向更新，绝不用 save_all（避免误删其他书签）
                    let mut updates = Vec::new();
                    for (before, after) in all.iter().zip(applied.iter()) {
                        let Some(id) = before.get("id").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let category_changed =
                            before.get("categoryId") != after.get("categoryId");
                        let suggestion_changed =
                            before.get("autoCategorySuggested") != after.get("autoCategorySuggested");
                        if !category_changed && !suggestion_changed {
                            continue;
                        }
                        updates.push(json!({
                            "id": id,
                            "data": {
                                "categoryId": after.get("categoryId").cloned().unwrap_or(Value::Null),
                                "autoCategorySuggested": after.get("autoCategorySuggested").cloned().unwrap_or(Value::Null)
                            }
                        }));
                    }
                    // 大数据量分块写库，避免单条 SQL 参数超过 SQLite 上限导致崩溃
                    match persist_updates(&db, &updates) {
                        Ok(()) => Ok(json!({
                            "ok": true,
                            "total": summary.total,
                            "classified": summary.classified,
                            "skipped": summary.skipped,
                            "unchanged": summary.unchanged
                        })),
                        Err(err) => Ok(as_error(&err)),
                    }
                }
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
    use crate::db::{bookmarks, Db};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn cat(id: &str, name: &str, tags: &[&str]) -> CategoryInfo {
        CategoryInfo {
            id: id.to_string(),
            name: name.to_string(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
        }
    }

    fn bookmark(url: &str, title: &str, category: Option<&str>, manual: bool) -> Value {
        json!({
            "id": "bm-test",
            "url": url,
            "title": title,
            "description": "",
            "tags": [],
            "categoryId": category,
            "manualCategoryId": category,
            "manualSet": manual,
            "recycled": false,
            "archived": false
        })
    }

    #[test]
    fn manual_set_without_category_is_not_protected() {
        let cats = vec![cat("cat-dev", "开发", &[])];
        let item = bookmark("https://github.com/rust-lang/rust", "", None, true);
        let (applied, summary) = apply(&[item], &cats, &HashMap::new(), &json!({ "protectManual": true }));
        assert_eq!(summary.skipped, 0);
        assert_eq!(summary.classified, 1);
        assert_eq!(applied[0]["categoryId"], json!("cat-dev"));
    }

    #[test]
    fn custom_category_name_and_tags_match() {
        let cats = vec![cat("cat-prod", "产品设计", &["figma"])];
        let item = bookmark("https://figma.com/file/abc", "Figma 协作设计", None, false);
        let (applied, summary) = apply(&[item], &cats, &HashMap::new(), &json!({}));
        assert_eq!(summary.classified, 1);
        assert_eq!(applied[0]["categoryId"], json!("cat-prod"));
    }

    #[test]
    fn same_domain_learning_takes_priority() {
        let cats = vec![cat("cat-dev", "开发", &[]), cat("cat-prod", "产品设计", &[])];
        let mut learned = HashMap::new();
        let mut counts = HashMap::new();
        counts.insert("cat-prod".to_string(), 3usize);
        learned.insert("figma.com".to_string(), counts);
        let item = bookmark("https://figma.com/file/new", "Figma 新文件", None, false);
        let (applied, summary) = apply(&[item], &cats, &learned, &json!({}));
        assert_eq!(summary.classified, 1);
        assert_eq!(applied[0]["categoryId"], json!("cat-prod"));
    }

    #[test]
    fn short_keyword_requires_word_boundary() {
        let cats = vec![cat("cat-design", "设计", &["ui"])];
        assert!(!keyword_hit("guide to build", "ui"));
        assert!(keyword_hit("ui 设计规范", "ui"));
        assert!(keyword_hit("ai绘画", "ai"));
        let item = bookmark("https://example.com/guide", "Guide to build", None, false);
        let (applied, _) = apply(&[item], &cats, &HashMap::new(), &json!({}));
        assert!(applied[0]["categoryId"].is_null());
    }

    #[test]
    fn no_match_keeps_existing_category() {
        let cats = vec![cat("cat-keep", "保留分类", &[])];
        let item = bookmark("https://example.org/whatever", "完全无关", Some("cat-keep"), false);
        let (applied, summary) = apply(&[item], &cats, &HashMap::new(), &json!({}));
        assert_eq!(summary.unchanged, 1);
        assert_eq!(applied[0]["categoryId"], json!("cat-keep"));
    }

    #[test]
    fn only_unclassified_skips_categorized() {
        let cats = vec![cat("cat-dev", "开发", &[])];
        let item = bookmark("https://github.com/x", "GitHub", Some("cat-keep"), false);
        let (applied, summary) = apply(
            &[item],
            &cats,
            &HashMap::new(),
            &json!({ "onlyUnclassified": true }),
        );
        assert_eq!(summary.unchanged, 1);
        assert_eq!(applied[0]["categoryId"], json!("cat-keep"));
    }

    #[test]
    fn builtin_subdomain_rules_match_full_host() {
        let cats = vec![
            cat("cat-dev", "开发", &[]),
            cat("cat-study", "学习", &[]),
            cat("cat-fun", "娱乐", &[]),
        ];
        // 子域规则必须命中完整主机名（旧的 registrable_domain 会退化成 163.com / mozilla.org）
        let music = bookmark("https://music.163.com/#/playlist", "", None, false);
        assert_eq!(
            suggest_with(&music, &cats, &HashMap::new(), &None).as_deref(),
            Some("cat-fun")
        );
        let mdn = bookmark("https://developer.mozilla.org/zh-CN/", "", None, false);
        assert_eq!(
            suggest_with(&mdn, &cats, &HashMap::new(), &None).as_deref(),
            Some("cat-dev"),
            "cat-dev 与 cat-study 同分时必须确定性取字典序最小的分类"
        );
    }

    #[test]
    fn recycled_and_archived_bookmarks_do_not_teach() {
        let mut junk = bookmark("https://example.com/a", "", Some("cat-dev"), false);
        junk["recycled"] = json!(true);
        let mut archived = bookmark("https://example.com/b", "", Some("cat-dev"), false);
        archived["archived"] = json!(true);
        let learned = learned_categories(&[junk, archived]);
        assert!(learned.is_empty(), "回收/归档不应参与同域名学习");
    }

    #[test]
    fn persist_updates_chunks_more_than_five_thousand() {
        let seq = {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            SEQ.fetch_add(1, Ordering::Relaxed)
        };
        let dir = std::env::temp_dir().join(format!(
            "bm-classify-chunk-{}-{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        {
            let conn = db.write().unwrap();
            for id in ["cat-old", "cat-new"] {
                conn.execute(
                    "INSERT INTO categories(id, name, created_at, updated_at) VALUES (?1, ?1, 0, 0)",
                    [id],
                )
                .unwrap();
            }
        }

        let total = 5_001usize;
        let items: Vec<Value> = (0..total)
            .map(|i| {
                json!({
                    "id": format!("bm-{i}"),
                    "url": format!("https://example.com/{i}"),
                    "title": format!("示例 {i}"),
                    "categoryId": "cat-old",
                    "manualCategoryId": "cat-old",
                    "manualSet": false,
                    "tags": [],
                    "addedAt": 1_700_000_000_000i64 + i as i64
                })
            })
            .collect();
        bookmarks::save_all(&db, &items).expect("写入 5001 条书签失败");

        let updates: Vec<Value> = (0..total)
            .map(|i| {
                json!({
                    "id": format!("bm-{i}"),
                    "data": { "categoryId": "cat-new" }
                })
            })
            .collect();

        // 一次直传会被 5000 上限拒绝，分块后必须全部成功
        assert!(bookmarks::update_batch(&db, &updates).is_err());
        persist_updates(&db, &updates).expect("分块更新 5001 条失败");

        let moved = bookmarks::list_all(&db)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item.get("categoryId").and_then(|v| v.as_str()) == Some("cat-new"))
            .count();
        assert_eq!(moved, total);

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
