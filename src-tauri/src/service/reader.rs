//! 离线正文归档 / Reader Mode。
//!
//! 抓取 HTML 后在 Rust 侧做轻量可读性提取（去脚本、导航、页脚，按块级标签
//! 保留段落），正文进 `article_contents` 并同步维护 `article_fts`。
//! 前端只消费纯文本，阅读器不再依赖任何在线服务。

use serde_json::{json, Value};

use crate::db::kv;
use crate::netcore::{decode_entities, UA};
use crate::state::AppState;

use super::{arg, as_error};

fn get_article(db: &crate::db::Db, bookmark_id: &str) -> Result<Option<Value>, String> {
    let conn = db.read()?;
    let mut stmt = conn
        .prepare(
            "SELECT bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra
               FROM article_contents WHERE bookmark_id = ?1",
        )
        .map_err(|e| format!("读取正文失败: {e}"))?;
    let mut rows = stmt
        .query_map([bookmark_id], |row| {
            let extra_text: String = row.get(7)?;
            Ok(json!({
                "bookmarkId": row.get::<_, String>(0)?,
                "url": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "excerpt": row.get::<_, String>(3)?,
                "content": row.get::<_, String>(4)?,
                "wordCount": row.get::<_, i64>(5)?,
                "fetchedAt": row.get::<_, i64>(6)?,
                "extra": serde_json::from_str::<Value>(&extra_text).unwrap_or_else(|_| json!({}))
            }))
        })
        .map_err(|e| format!("读取正文失败: {e}"))?;
    Ok(rows.next().and_then(|r| r.ok()))
}

fn save_article(db: &crate::db::Db, article: &Value) -> Result<(), String> {
    let bookmark_id = article.get("bookmarkId").and_then(|v| v.as_str()).unwrap_or("");
    let url = article.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let title = article.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let excerpt = article.get("excerpt").and_then(|v| v.as_str()).unwrap_or("");
    let content = article.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let word_count = article.get("wordCount").and_then(|v| v.as_i64()).unwrap_or(0);
    let fetched_at = article.get("fetchedAt").and_then(|v| v.as_i64()).unwrap_or(0);
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO article_contents
                (bookmark_id, url, title, excerpt, content, word_count, fetched_at, extra)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'{}')
             ON CONFLICT(bookmark_id) DO UPDATE SET
                url = excluded.url,
                title = excluded.title,
                excerpt = excluded.excerpt,
                content = excluded.content,
                word_count = excluded.word_count,
                fetched_at = excluded.fetched_at",
            rusqlite::params![bookmark_id, url, title, excerpt, content, word_count, fetched_at],
        )
        .map_err(|e| format!("写入正文失败: {e}"))?;
        tx.execute("DELETE FROM article_fts WHERE bookmark_id = ?1", [bookmark_id])
            .map_err(|e| format!("更新正文索引失败: {e}"))?;
        tx.execute(
            "INSERT INTO article_fts(bookmark_id, title, content) VALUES (?1,?2,?3)",
            rusqlite::params![bookmark_id, title, content],
        )
        .map_err(|e| format!("更新正文索引失败: {e}"))?;
        Ok(())
    })
}

/// 保存阅读器的批注/高亮（只改 extra，不动正文）。
fn save_extra(db: &crate::db::Db, bookmark_id: &str, extra: &Value) -> Result<(), String> {
    let conn = db.write()?;
    conn.execute(
        "UPDATE article_contents SET extra = ?2 WHERE bookmark_id = ?1",
        rusqlite::params![bookmark_id, extra.to_string()],
    )
    .map_err(|e| format!("保存批注失败: {e}"))?;
    Ok(())
}

fn replace_ci(haystack: &str, needle: &str, replacement: &str) -> String {
    let lower = haystack.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0usize;
    while let Some(pos) = lower[last..].find(&needle) {
        let start = last + pos;
        out.push_str(&haystack[last..start]);
        out.push_str(replacement);
        last = start + needle.len();
    }
    out.push_str(&haystack[last..]);
    out
}

fn remove_block(html: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    loop {
        let lower = html[cursor..].to_ascii_lowercase();
        let Some(rel_start) = lower.find(&open) else {
            out.push_str(&html[cursor..]);
            break;
        };
        let start = cursor + rel_start;
        let Some(rel_end) = lower[rel_start..].find(&close) else {
            out.push_str(&html[cursor..]);
            break;
        };
        let end = cursor + rel_start + rel_end + close.len();
        out.push_str(&html[cursor..start]);
        out.push(' ');
        cursor = end;
    }
    out
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn normalize_text(raw: &str) -> String {
    let decoded = decode_entities(raw);
    let mut paragraphs: Vec<String> = Vec::new();
    for line in decoded.split('\n') {
        let cleaned = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        paragraphs.push(cleaned.to_string());
    }
    paragraphs.join("\n\n")
}

fn extract_between<'a>(html: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find(open)?;
    // 跳过引号内的 `>`，避免 <body class="a>b"> 被提前截断
    let after_open = crate::netcore::find_tag_end(&lower, start)? + 1;
    let end = lower[after_open..].find(close)? + after_open;
    Some(&html[after_open..end])
}

fn extract_title(html: &str) -> String {
    extract_between(html, "<title", "</title>")
        .map(normalize_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
}

fn extract_meta(html: &str, key: &str) -> String {
    // 复用 netcore 的属性词法解析：支持单/双引号且不会误匹配属性值内部文本
    crate::netcore::extract_meta(html, &[key])
        .map(|value| normalize_text(&value))
        .unwrap_or_default()
}

/// 轻量可读性提取：去掉脚本/导航/页脚，优先 article/main，其次 body。
fn extract_content(html: &str) -> String {
    let mut cleaned = html.to_string();
    for tag in [
        "script", "style", "noscript", "svg", "iframe", "canvas", "form", "header", "footer", "nav", "aside",
    ] {
        cleaned = remove_block(&cleaned, tag);
    }
    let source = extract_between(&cleaned, "<article", "</article>")
        .or_else(|| extract_between(&cleaned, "<main", "</main>"))
        .or_else(|| extract_between(&cleaned, "<body", "</body>"))
        .unwrap_or(&cleaned)
        .to_string();

    let mut spaced = source;
    for tag in [
        "</p>", "</div>", "</li>", "</h1>", "</h2>", "</h3>", "</h4>", "</h5>", "</h6>",
        "</tr>", "</section>", "</blockquote>", "<br>", "<br/>", "<br />",
    ] {
        spaced = replace_ci(&spaced, tag, "\n");
    }
    let text = normalize_text(&strip_tags(&spaced));
    if text.chars().count() < 200 {
        let fallback = normalize_text(&strip_tags(&cleaned));
        if fallback.chars().count() > text.chars().count() {
            return fallback;
        }
    }
    text
}

fn count_words(text: &str) -> i64 {
    let mut words = 0i64;
    let mut in_latin = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '\'' {
            if !in_latin {
                words += 1;
                in_latin = true;
            }
        } else {
            in_latin = false;
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                words += 1;
            }
        }
    }
    words
}

fn build_article(bookmark_id: &str, url: &str, html: &str) -> Value {
    let title = extract_title(html);
    let description = extract_meta(html, "description");
    let content = extract_content(html);
    let excerpt: String = if description.is_empty() {
        content.chars().take(240).collect()
    } else {
        description
    };
    json!({
        "bookmarkId": bookmark_id,
        "url": url,
        "title": title,
        "excerpt": excerpt,
        "content": content,
        "wordCount": count_words(&content),
        "fetchedAt": kv::now_millis()
    })
}

/// 阅读器网页解码：统一复用 netcore（UTF-8/GBK/GB18030 + meta charset 嗅探）。
fn decode_reader_html(bytes: &[u8], content_type: &str) -> String {
    crate::netcore::decode_html(bytes, content_type)
}

async fn fetch_and_store(state: &AppState, bookmark_id: &str, url: &str) -> Result<Value, String> {
    crate::netcore::validate_outbound_url(url, false)?;
    let client = state.http()?.clone();
    // 抓取可能持续数秒：先锁定当前环境库，切环境后不得把正文写进新库
    let db = state.db()?;
    let resp = client
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .await
        .map_err(|e| format!("抓取正文失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("抓取正文失败: HTTP {}", resp.status().as_u16()));
    }
    // GBK / GB18030 页面必须按响应头或 meta charset 解码，直接 lossy 会乱码
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    // 流式限流：超过 4MB 立即断开，不把整页读进内存
    let bytes = crate::netcore::read_body_limited(resp, 4 * 1024 * 1024)
        .await
        .map_err(|e| format!("读取正文失败: {e}"))?;
    let html = decode_reader_html(&bytes, &content_type);
    let article = build_article(bookmark_id, url, &html);
    if article.get("content").and_then(|v| v.as_str()).map(|s| s.trim().is_empty()).unwrap_or(true) {
        return Err("未能从页面中提取到正文".to_string());
    }
    save_article(&db, &article)?;
    // 重新抓取后保留 article 上已有的 extra.highlights 等用户数据
    Ok(get_article(&db, bookmark_id)?.unwrap_or(article))
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "article:get" => {
            let bookmark_id = arg(args, 0).as_str().unwrap_or("").to_string();
            match state.db() {
                Ok(db) => get_article(&db, &bookmark_id).map(|value| value.unwrap_or(Value::Null)),
                Err(err) => Err(err),
            }
        }
        "article:fetch" => {
            let bookmark_id = arg(args, 0).as_str().unwrap_or("").to_string();
            let url = arg(args, 1).as_str().unwrap_or("").to_string();
            if bookmark_id.is_empty() || url.is_empty() {
                Ok(as_error("缺少 bookmarkId 或 url"))
            } else {
                fetch_and_store(state, &bookmark_id, &url).await
            }
        }
        "article:save" => {
            // 前端阅读器的高亮/批注只写 extra，不改正文
            let article = arg(args, 0);
            let bookmark_id = article.get("bookmarkId").and_then(|v| v.as_str()).unwrap_or("");
            match state.db() {
                Ok(db) if !bookmark_id.is_empty() => {
                    let extra = article.get("extra").cloned().unwrap_or(json!({}));
                    save_extra(&db, bookmark_id, &extra).map(|_| json!(true))
                }
                Ok(_) => Ok(as_error("缺少 bookmarkId")),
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
    fn strips_scripts_and_keeps_paragraphs() {
        let html = r#"
            <html><head><title>示例 &amp; 文章</title>
            <meta name="description" content="一段简介" /></head>
            <body><nav>导航</nav><article>
            <h1>标题</h1><p>第一段&nbsp;正文。</p>
            <script>alert('x')</script><p>第二段。</p>
            </article><footer>页脚</footer></body></html>
        "#;
        let article = build_article("bm-1", "https://example.com", html);
        assert_eq!(article["title"], json!("示例 & 文章"));
        let content = article["content"].as_str().unwrap();
        assert!(content.contains("第一段 正文。"));
        assert!(content.contains("第二段。"));
        assert!(!content.contains("alert"));
        assert!(!content.contains("导航"));
        assert!(!content.contains("页脚"));
    }

    #[test]
    fn decodes_numeric_entities() {
        assert_eq!(decode_entities("&#20320;&#x597D;"), "你好");
        assert_eq!(decode_entities("A &amp; B &mdash; C"), "A & B — C");
    }

    #[test]
    fn counts_cjk_and_latin_words() {
        assert_eq!(count_words("你好 world"), 3);
    }

    #[test]
    fn unclosed_meta_tag_does_not_loop_forever() {
        // 没有 `>` 的 <meta 必须立即退出，而不是 cursor 原地打转
        let html = "<html><head><meta name=\"description\" content=\"x\"<body>正文内容</body>";
        let article = build_article("bm-x", "https://example.com", html);
        assert!(article["content"].is_string());
        assert_eq!(article["title"], json!(""));
    }

    #[test]
    fn decodes_gbk_reader_html_without_mojibake() {
        let source = r#"<html><head><meta charset="gbk"><title>中文阅读</title>
            <meta name="description" content="简体正文简介"></head>
            <body><article><p>中文段落内容。</p></article></body></html>"#;
        let (bytes, _, _) = encoding_rs::GBK.encode(source);
        let html = decode_reader_html(&bytes, "text/html; charset=gbk");
        let article = build_article("bm-gbk", "https://example.com", &html);
        assert_eq!(article["title"], json!("中文阅读"));
        assert!(article["content"]
            .as_str()
            .unwrap()
            .contains("中文段落内容。"));
    }

    #[test]
    fn extracts_single_quoted_meta_description() {
        let article = build_article(
            "bm-q",
            "https://example.com",
            "<html><head><title>Q</title><meta name='description' content='单引号简介'></head>\
             <body><p>正文内容。</p></body></html>",
        );
        assert_eq!(article["excerpt"], json!("单引号简介"));
    }

    #[test]
    fn article_get_returns_extra_highlights() {        let dir = std::env::temp_dir().join(format!(
            "bm-reader-extra-{}-{}",
            std::process::id(),
            crate::db::kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir).unwrap();
        crate::db::bookmarks::upsert(
            &db,
            &json!({
                "id": "bm-1",
                "url": "https://example.com",
                "title": "标题",
                "addedAt": 1,
                "createdAt": 1
            }),
        )
        .unwrap();
        let article = build_article(
            "bm-1",
            "https://example.com",
            "<title>标题</title><body><p>正文段落。</p></body>",
        );
        save_article(&db, &article).unwrap();
        // 模拟 article:save → article:get 往返
        save_extra(&db, "bm-1", &json!({ "highlights": ["重要片段"] })).unwrap();
        let got = get_article(&db, "bm-1").unwrap().unwrap();
        assert_eq!(got["extra"]["highlights"], json!(["重要片段"]));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
