//! Netscape Bookmark HTML 解析与导出。
//!
//! 支持 Chrome / Edge / Safari / Firefox 官方导出格式，以及常见的变体
//! （大小写混合、属性不带引号、缺少 `</DL>`、`<DD>` 描述、`TAGS` 属性）。
//!
//! 解析模型：文件夹用栈表示，`<H3>` 只是「待绑定文件夹名」，
//! 紧跟其后的 `<DL>` 才真正入栈。这样能正确还原任意深度目录，
//! 也能容忍 `<H3>` 后没有 `<DL>` 的畸形结构。

use serde_json::Value;

use crate::netcore::{decode_entities, escape_html};

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedBookmark {
    pub url: String,
    pub title: String,
    pub description: String,
    /// 目录路径，段之间用 " / " 连接；根目录为空串。
    pub folder: String,
    pub tags: Vec<String>,
    pub add_date: Option<i64>,
}

#[derive(Default, Debug)]
pub struct ParseResult {
    pub bookmarks: Vec<ParsedBookmark>,
    /// 所有出现过的目录路径（含空文件夹）。
    pub folders: Vec<String>,
    /// 有 `HREF` 但协议非法（`javascript:` / `chrome://` …）被丢弃的条数。
    ///
    /// 必须向上传递：导入预览要告诉用户「本文件里有 N 条被跳过」，
    /// 静默丢弃会让用户以为文件解析出错。
    pub skipped: usize,
}

/// 解析 Netscape 书签 HTML。
pub fn parse(html: &str) -> ParseResult {
    let lower = html.to_ascii_lowercase();
    let mut frames: Vec<Option<String>> = Vec::new();
    let mut pending_folder: Option<String> = None;
    let mut result = ParseResult::default();
    let mut last_bookmark: Option<usize> = None;
    let mut cursor = 0usize;

    while let Some(relative) = lower[cursor..].find('<') {
        let start = cursor + relative;
        if lower[start..].starts_with("<!--") {
            if let Some(end) = lower[start..].find("-->") {
                cursor = start + end + 3;
                continue;
            }
            break;
        }
        let Some(gt) = lower[start..].find('>') else {
            break;
        };
        let tag_end = start + gt;
        let tag = &html[start..=tag_end];
        let tag_lower = &lower[start..=tag_end];

        if tag_lower.starts_with("<dl") {
            if let Some(name) = pending_folder.take() {
                result.folders.push(path_with(&frames, &name));
                frames.push(Some(name));
            } else {
                frames.push(None);
            }
            cursor = tag_end + 1;
            continue;
        }

        if tag_lower.starts_with("</dl") {
            frames.pop();
            cursor = tag_end + 1;
            continue;
        }

        if tag_lower.starts_with("<h3") {
            if let Some(close) = lower[tag_end..].find("</h3>") {
                let inner = &html[tag_end + 1..tag_end + close];
                pending_folder = Some(decode_entities(&strip_tags(inner)).trim().to_string());
                cursor = tag_end + close + 5;
                continue;
            }
        }

        if tag_lower.starts_with("<a ") || tag_lower.starts_with("<a>") {
            let href = attr(tag, "href");
            let tags = attr(tag, "tags")
                .map(|raw| {
                    raw.split(',')
                        .map(|s| decode_entities(s).trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let add_date = attr(tag, "add_date").and_then(|v| v.parse::<i64>().ok());
            if let Some(close) = lower[tag_end..].find("</a>") {
                let inner = &html[tag_end + 1..tag_end + close];
                let title = decode_entities(&strip_tags(inner)).trim().to_string();
                if let Some(url) = href.map(|h| decode_entities(h.trim())) {
                    // 大小写不敏感：`HTTP://` / `Https://` 在部分导出工具里合法存在
                    let lower_url = url.to_ascii_lowercase();
                    if lower_url.starts_with("http://") || lower_url.starts_with("https://") {
                        result.bookmarks.push(ParsedBookmark {
                            title: if title.is_empty() { url.clone() } else { title },
                            url,
                            description: String::new(),
                            folder: current_path(&frames),
                            tags,
                            add_date,
                        });
                        last_bookmark = Some(result.bookmarks.len() - 1);
                    } else {
                        // 非法协议：计数上报，供导入预览展示「已跳过 N 条」
                        result.skipped += 1;
                    }
                }
                cursor = tag_end + close + 4;
                continue;
            }
        }

        if tag_lower.starts_with("<dd") {
            let text_start = tag_end + 1;
            let text_end = lower[text_start..]
                .find('<')
                .map(|p| text_start + p)
                .unwrap_or(html.len());
            if let Some(index) = last_bookmark {
                if result.bookmarks[index].description.is_empty() {
                    result.bookmarks[index].description =
                        decode_entities(&strip_tags(&html[text_start..text_end]))
                            .trim()
                            .to_string();
                }
            }
            cursor = text_end;
            continue;
        }

        cursor = tag_end + 1;
    }

    result
}

/// 导出 Chrome 可原生导入的 Netscape HTML，完整保留树结构。
pub fn export(categories: &[Value], bookmarks: &[Value]) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <!-- This is an automatically generated file. -->\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n\
         <H1>Bookmarks</H1>\n\
         <DL><p>\n",
    );

    let mut roots: Vec<&Value> = categories
        .iter()
        .filter(|c| c.get("parentId").and_then(|v| v.as_str()).is_none())
        .collect();
    roots.sort_by_key(|c| c.get("order").and_then(|v| v.as_i64()).unwrap_or(0));

    for item in bookmarks {
        if item.get("categoryId").and_then(|v| v.as_str()).is_none() {
            write_link(&mut out, item, 1);
        }
    }
    let mut visited = std::collections::HashSet::new();
    for root in roots {
        write_folder(&mut out, root, categories, bookmarks, 1, &mut visited);
    }
    out.push_str("</DL><p>\n");
    out
}

fn write_folder(
    out: &mut String,
    category: &Value,
    categories: &[Value],
    bookmarks: &[Value],
    depth: usize,
    visited: &mut std::collections::HashSet<String>,
) {
    let Some(id) = category.get("id").and_then(|v| v.as_str()) else {
        return;
    };
    if !visited.insert(id.to_string()) {
        return;
    }
    let indent = "    ".repeat(depth);
    let name = category.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let created = category.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0);
    let updated = category.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0);
    out.push_str(&format!("{indent}<DT><H3"));
    if created > 0 {
        out.push_str(&format!(" ADD_DATE=\"{}\"", created / 1000));
    }
    if updated > 0 {
        out.push_str(&format!(" LAST_MODIFIED=\"{}\"", updated / 1000));
    }
    out.push_str(&format!(">{}</H3>\n{indent}<DL><p>\n", escape_html(name)));

    for item in bookmarks {
        if item.get("categoryId").and_then(|v| v.as_str()) == Some(id) {
            write_link(out, item, depth + 1);
        }
    }
    let mut children: Vec<&Value> = categories
        .iter()
        .filter(|c| c.get("parentId").and_then(|v| v.as_str()) == Some(id))
        .collect();
    children.sort_by_key(|c| c.get("order").and_then(|v| v.as_i64()).unwrap_or(0));
    for child in children {
        write_folder(out, child, categories, bookmarks, depth + 1, visited);
    }
    out.push_str(&format!("{indent}</DL><p>\n"));
}

fn write_link(out: &mut String, item: &Value, depth: usize) {
    let indent = "    ".repeat(depth);
    let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
    if url.is_empty() {
        return;
    }
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or(url);
    let added = item
        .get("addedAt")
        .or_else(|| item.get("createdAt"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let tags: Vec<String> = item
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|t| t.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    out.push_str(&format!("{indent}<DT><A HREF=\"{}\"", escape_html(url)));
    if added > 0 {
        out.push_str(&format!(" ADD_DATE=\"{}\"", added / 1000));
    }
    if !tags.is_empty() {
        out.push_str(&format!(" TAGS=\"{}\"", escape_html(&tags.join(","))));
    }
    out.push_str(&format!(">{}</A>\n", escape_html(title)));
    if let Some(desc) = item.get("description").and_then(|v| v.as_str()) {
        if !desc.trim().is_empty() {
            out.push_str(&format!("{indent}<DD>{}\n", escape_html(desc.trim())));
        }
    }
}

fn path_with(frames: &[Option<String>], name: &str) -> String {
    let mut parts: Vec<String> = frames.iter().filter_map(|f| f.clone()).collect();
    if !name.is_empty() {
        parts.push(name.to_string());
    }
    parts.join(" / ")
}

fn current_path(frames: &[Option<String>]) -> String {
    frames
        .iter()
        .filter_map(|f| f.clone())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 书签导出文件常带无引号 URL（`HREF=https://a.example/x`），
/// `netcore::attr` 按规范在 `/` 处终止无引号值，这里单独做宽容读取。
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let bytes = tag.as_bytes();
    let mut search = 0usize;
    while let Some(pos) = lower[search..].find(&needle) {
        let start = search + pos;
        let boundary = start == 0
            || lower.as_bytes()[start - 1].is_ascii_whitespace()
            || lower.as_bytes()[start - 1] == b'<';
        if !boundary {
            search = start + needle.len();
            continue;
        }
        let mut i = start + needle.len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            let value_start = i + 1;
            let mut j = value_start;
            while j < bytes.len() && bytes[j] != quote {
                j += 1;
            }
            return Some(tag[value_start..j].to_string());
        }
        let value_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
            i += 1;
        }
        // 仅去掉自闭合标签末尾的 `/`，路径内部的 `/` 必须保留
        let value = tag[value_start..i].trim_end_matches('/');
        return Some(value.to_string());
    }
    None
}

fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHROME: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000">书签栏</H3>
    <DL><p>
        <DT><A HREF="https://example.com/" ADD_DATE="1700000001">Example &amp; Co</A>
        <DT><H3>开发</H3>
        <DL><p>
            <DT><A HREF="https://github.com/" ADD_DATE="1700000002" TAGS="代码,开源">GitHub</A>
            <DD>全球最大的代码托管平台
            <DT><H3>前端</H3>
            <DL><p>
                <DT><A HREF="https://vuejs.org/">Vue</A>
            </DL><p>
        </DL><p>
    </DL><p>
    <DT><A HREF="https://root.example/">根书签</A>
</DL><p>"#;

    #[test]
    fn parses_nested_folders_and_metadata() {
        let parsed = parse(CHROME);
        assert_eq!(parsed.bookmarks.len(), 4);
        let example = parsed.bookmarks.iter().find(|b| b.url.contains("example.com")).unwrap();
        assert_eq!(example.folder, "书签栏");
        assert_eq!(example.title, "Example & Co");
        let github = parsed.bookmarks.iter().find(|b| b.url.contains("github")).unwrap();
        assert_eq!(github.folder, "书签栏 / 开发");
        assert_eq!(github.description, "全球最大的代码托管平台");
        assert_eq!(github.tags, vec!["代码", "开源"]);
        assert_eq!(github.add_date, Some(1_700_000_002));
        let vue = parsed.bookmarks.iter().find(|b| b.url.contains("vuejs")).unwrap();
        assert_eq!(vue.folder, "书签栏 / 开发 / 前端");
        assert!(parsed.folders.contains(&"书签栏 / 开发 / 前端".to_string()));
    }

    #[test]
    fn export_roundtrip_keeps_tree() {
        let categories = vec![
            json!({ "id": "c1", "name": "开发", "parentId": null, "order": 0, "createdAt": 1_700_000_000_000i64 }),
            json!({ "id": "c2", "name": "前端", "parentId": "c1", "order": 0, "createdAt": 1_700_000_000_000i64 }),
        ];
        let bookmarks = vec![
            json!({ "id": "b1", "url": "https://github.com/", "title": "GitHub", "categoryId": "c1", "tags": ["代码"], "description": "代码托管", "addedAt": 1_700_000_001_000i64 }),
            json!({ "id": "b2", "url": "https://vuejs.org/", "title": "Vue", "categoryId": "c2", "tags": [], "description": "", "addedAt": 1_700_000_002_000i64 }),
            json!({ "id": "b3", "url": "https://root.example/", "title": "根书签", "categoryId": null, "tags": [], "description": "", "addedAt": 1_700_000_003_000i64 }),
        ];
        let html = export(&categories, &bookmarks);
        let parsed = parse(&html);
        assert_eq!(parsed.bookmarks.len(), 3);
        assert_eq!(
            parsed.bookmarks.iter().find(|b| b.url.contains("vuejs")).unwrap().folder,
            "开发 / 前端"
        );
        assert_eq!(
            parsed.bookmarks.iter().find(|b| b.url.contains("root")).unwrap().folder,
            ""
        );
        assert_eq!(
            parsed.bookmarks.iter().find(|b| b.url.contains("github")).unwrap().tags,
            vec!["代码"]
        );
        assert!(html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>"));
    }

    #[test]
    fn tolerates_missing_closing_tags_and_entities() {
        let html = r#"<DL><p><DT><H3>文件夹</H3><DL><p>
            <DT><A HREF=https://a.example/?x=1&amp;y=2>标题 &#39;A&#39;</A>
        "#;
        let parsed = parse(html);
        assert_eq!(parsed.bookmarks.len(), 1);
        assert_eq!(parsed.bookmarks[0].title, "标题 'A'");
        assert!(parsed.bookmarks[0].url.contains("x=1&y=2"));
    }
}
