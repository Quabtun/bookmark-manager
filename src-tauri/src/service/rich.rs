//! 富媒体元数据：GitHub 仓库 / 视频时长 / PDF 类型。
//!
//! 仅在用户选中书签（Inspector）时按需抓取，避免首屏对列表里每张卡片发请求。

use serde_json::{json, Value};

use crate::state::AppState;

use super::arg;

fn valid_github_segment(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text.len() <= 100
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn github_repo(url: &url::Url) -> Option<(String, String)> {
    let host = url.host_str()?.to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        return None;
    }
    let mut segments = url.path_segments()?.filter(|s| !s.is_empty());
    let owner = segments.next()?.to_string();
    let repo = segments.next()?.trim_end_matches(".git").to_string();
    if !valid_github_segment(&owner) || !valid_github_segment(&repo) {
        return None;
    }
    Some((owner, repo))
}

fn is_video_host(host: &str) -> bool {
    matches!(
        host,
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "youtu.be"
            | "bilibili.com"
            | "www.bilibili.com"
            | "m.bilibili.com"
    )
}

fn find_number(html: &str, needle: &str) -> Option<i64> {
    let start = html.find(needle)? + needle.len();
    let digits: String = html[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse::<i64>().ok()
}

fn format_duration(seconds: i64) -> String {
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

async fn github_meta(client: &reqwest::Client, owner: &str, repo: &str) -> Result<Value, String> {
    let api = format!("https://api.github.com/repos/{owner}/{repo}");
    let response = client
        .get(&api)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub API 请求失败: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("GitHub API: HTTP {}", response.status().as_u16()));
    }
    let body: Value = {
        let bytes = crate::netcore::read_body_limited(response, 1024 * 1024)
            .await
            .map_err(|e| format!("GitHub API 读取失败: {e}"))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("GitHub 返回解析失败: {e}"))?
    };
    let release = client
        .get(format!("{api}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .ok()
        .filter(|r| r.status().is_success());
    let release_tag = match release {
        Some(resp) => crate::netcore::read_body_limited(resp, 512 * 1024)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| v.get("tag_name").and_then(|t| t.as_str()).map(|s| s.to_string())),
        None => None,
    };
    Ok(json!({
        "kind": "github",
        "repoMeta": {
            "stars": body.get("stargazers_count").cloned().unwrap_or(json!(0)),
            "forks": body.get("forks_count").cloned().unwrap_or(json!(0)),
            "language": body.get("language").cloned().unwrap_or(Value::Null),
            "release": release_tag,
            "description": body.get("description").cloned().unwrap_or(json!(""))
        }
    }))
}

async fn video_meta(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .await
        .map_err(|e| format!("视频页面抓取失败: {e}"))?;
    let bytes = crate::netcore::read_body_limited(response, 4 * 1024 * 1024)
        .await
        .map_err(|e| format!("视频页面读取失败: {e}"))?;
    let html = String::from_utf8_lossy(&bytes);
    let seconds = find_number(&html, "\"lengthSeconds\":\"")
        .or_else(|| find_number(&html, "\"duration\":"))
        .unwrap_or(0);
    Ok(json!({
        "kind": "video",
        "videoDuration": if seconds > 0 { json!(format_duration(seconds)) } else { Value::Null }
    }))
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "rich:meta" => {
            let raw = arg(args, 0).as_str().unwrap_or("").to_string();
            match url::Url::parse(&raw) {
                Ok(parsed) => {
                    if parsed.path().to_ascii_lowercase().ends_with(".pdf") {
                        Some(Ok(json!({ "kind": "pdf" })))
                    } else if let Some((owner, repo)) = github_repo(&parsed) {
                        match state.http() {
                            Ok(client) => Some(github_meta(&client, &owner, &repo).await),
                            Err(err) => Some(Err(err)),
                        }
                    } else if parsed
                        .host_str()
                        .map(|h| is_video_host(&h.to_ascii_lowercase()))
                        .unwrap_or(false)
                    {
                        match super::net::validate_outbound_url(&raw, false) {
                            Ok(_) => {}
                            Err(err) => return Some(Ok(json!({ "kind": "link", "error": err }))),
                        }
                        match state.http() {
                            Ok(client) => Some(video_meta(&client, &raw).await),
                            Err(err) => Some(Err(err)),
                        }
                    } else {
                        Some(Ok(json!({ "kind": "link" })))
                    }
                }
                Err(_) => Some(Ok(json!({ "kind": "link" }))),
            }
        }
        _ => None,
    }?;
    Some(result)
}
