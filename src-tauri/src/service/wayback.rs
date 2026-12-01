//! Wayback Machine 回溯与 URL 净化。
//!
//! - `wayback:lookup`：查询 archive.org 最近一份可用快照；
//! - `url:resolve`：跟踪 301/302 得到最终落地页，并剥离营销追踪参数。

use serde_json::{json, Value};

use crate::state::AppState;

use super::{arg, as_error};

const TRACKING_PARAMS: [&str; 18] = [
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "spm",
    "scm",
    "ref",
    "ref_src",
    "fbclid",
    "gclid",
    "yclid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "share_source",
    "share_medium",
];

/// 去掉追踪参数并规范 scheme/host；无法解析时原样返回。
pub fn clean_url(raw: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| !TRACKING_PARAMS.contains(&key.as_ref()))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        parsed.query_pairs_mut().clear().extend_pairs(kept);
    }
    parsed.to_string()
}

async fn lookup_wayback(state: &AppState, url: &str) -> Result<Value, String> {
    let client = state.http()?.clone();
    let endpoint = url::Url::parse_with_params(
        "https://archive.org/wayback/available",
        &[("url", url)],
    )
    .map_err(|e| format!("构造回溯请求失败: {e}"))?;
    let resp = client
        .get(endpoint)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("连接互联网档案馆失败: {e}"))?;
    if !resp.status().is_success() {
        return Ok(json!({ "available": false, "error": format!("archive.org HTTP {}", resp.status().as_u16()) }));
    }
    let bytes = crate::netcore::read_body_limited(resp, 512 * 1024)
        .await
        .map_err(|e| format!("解析回溯结果失败: {e}"))?;
    let body: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析回溯结果失败: {e}"))?;
    let closest = body
        .get("archived_snapshots")
        .and_then(|v| v.get("closest"))
        .cloned()
        .unwrap_or(Value::Null);
    let available = closest
        .get("available")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !available {
        return Ok(json!({ "available": false, "url": url }));
    }
    let snapshot = closest
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace("http://", "https://");
    Ok(json!({
        "available": true,
        "snapshotUrl": snapshot,
        "timestamp": closest.get("timestamp").cloned().unwrap_or(Value::Null),
        "status": closest.get("status").cloned().unwrap_or(Value::Null),
        "original": url
    }))
}

async fn resolve_url(state: &AppState, raw: &str) -> Result<Value, String> {
    let client = state.http()?.clone();
    let cleaned = clean_url(raw);
    super::net::validate_outbound_url(&cleaned, false)?;
    let resp = client
        .get(&cleaned)
        .send()
        .await
        .map_err(|e| format!("跟踪重定向失败: {e}"))?;
    let final_url = clean_url(resp.url().as_str());
    Ok(json!({
        "original": raw,
        "cleaned": cleaned,
        "finalUrl": final_url,
        "changed": final_url != raw,
        "redirected": final_url != cleaned,
        "status": resp.status().as_u16()
    }))
}

pub async fn dispatch(
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "wayback:lookup" => {
            let url = arg(args, 0).as_str().unwrap_or("").to_string();
            if url.is_empty() {
                Ok(as_error("缺少 URL"))
            } else {
                lookup_wayback(state, &url).await
            }
        }
        "url:clean" => {
            let source = arg(args, 0);
            let url = source.as_str().unwrap_or("");
            Ok(json!({ "cleaned": clean_url(url), "original": url }))
        }
        "url:resolve" => {
            let url = arg(args, 0).as_str().unwrap_or("").to_string();
            if url.is_empty() {
                Ok(as_error("缺少 URL"))
            } else {
                resolve_url(state, &url).await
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
    fn strips_tracking_query() {
        let cleaned = clean_url("https://example.com/a?utm_source=x&id=7&spm=abc&ref=home#frag");
        assert_eq!(cleaned, "https://example.com/a?id=7#frag");
    }

    #[test]
    fn keeps_unknown_params() {
        let cleaned = clean_url("https://example.com/search?q=rust&page=2");
        assert!(cleaned.contains("q=rust"));
        assert!(cleaned.contains("page=2"));
    }
}
