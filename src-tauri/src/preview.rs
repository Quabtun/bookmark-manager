//! OpenGraph / 元数据预览抓取与本地缓存。
//!
//! 缓存布局（与旧 Electron 版本兼容）：
//!   previews/<hash>.json           元数据（含站点画像 / 图片尺寸 / imageFit）
//!   previews/images/<hash>.<ext>   预览图
//!
//! 前端只通过 `preview:get` / `preview:image`（Base64 data URL）读取，
//! 不在渲染线程里发网络请求。HTML 可由调用方（站点巡检）传入以复用单次下载。

use std::path::Path;

use base64::Engine;
use serde_json::{json, Value};

use crate::hash::short_hash;
use crate::netcore::{self, extract_meta, extract_title, UA};

const MAX_HTML: usize = 500 * 1024;
const MAX_IMAGE: usize = 3 * 1024 * 1024;

/// 抓取页面元数据并缓存预览图（独立作业使用，HTML 由本函数下载一次）。
pub async fn fetch_preview(
    client: &reqwest::Client,
    data_dir: &Path,
    url: &str,
) -> Result<Value, String> {
    crate::netcore::validate_outbound_url(url, false)?;
    let response = client
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("请求页面失败: {}", netcore::describe_request_error(&e)))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    // 响应头 / 最终地址必须在读取 body 之前采集
    let final_url = response.url().to_string();
    let headers = netcore::header_fingerprint(response.headers());
    // OG / <title> 通常位于 <head>：大页面读取前缀即可，不能因超过限额丢弃整页
    let bytes = netcore::read_body_prefix(response, MAX_HTML)
        .await
        .map_err(|e| format!("读取页面失败: {e}"))?;
    let html = netcore::decode_html(&bytes, &content_type);
    finalize_preview(
        client,
        data_dir,
        url,
        &html,
        &final_url,
        &content_type,
        &headers,
    )
    .await
}

/// 用已下载的 HTML / 响应头完成预览：解析元数据 → 下载封面 → 写缓存。
/// 供 `site:inspect` 复用单次 HTML 请求，避免同一 URL 重复 GET。
#[allow(clippy::too_many_arguments)]
pub async fn finalize_preview(
    client: &reqwest::Client,
    data_dir: &Path,
    url: &str,
    html: &str,
    final_url: &str,
    content_type: &str,
    headers: &Value,
) -> Result<Value, String> {
    let hash = short_hash(url);
    let (title, description, site_name, image_url) = parse_metadata(html, final_url);
    let mut profile = netcore::site_profile_with_headers(html, final_url, headers, &title);
    let _ = content_type;

    let mut image_file: Option<String> = None;
    let mut image_width = 0u32;
    let mut image_height = 0u32;
    let mut image_fit = "";
    if let Some(image_url) = image_url.as_deref() {
        if let Some(downloaded) = download_image(client, data_dir, &hash, image_url).await {
            image_file = Some(downloaded.name);
            image_width = downloaded.width;
            image_height = downloaded.height;
            let from_icon = image_looks_like_icon(image_url);
            image_fit = image_fit_for(downloaded.width, downloaded.height, from_icon);
        }
    }
    if let Some(map) = profile.as_object_mut() {
        map.insert("imageWidth".into(), json!(image_width));
        map.insert("imageHeight".into(), json!(image_height));
        map.insert("imageFit".into(), json!(image_fit));
        let name_empty = map
            .get("siteName")
            .and_then(|value| value.as_str())
            .map(|value| value.trim().is_empty())
            .unwrap_or(true);
        if name_empty && !site_name.trim().is_empty() {
            map.insert("siteName".into(), json!(site_name.trim()));
        }
        let summary_empty = map
            .get("summary")
            .and_then(|value| value.as_str())
            .map(|value| value.trim().is_empty())
            .unwrap_or(true);
        if summary_empty && !description.trim().is_empty() {
            map.insert(
                "summary".into(),
                json!(description.chars().take(180).collect::<String>()),
            );
        }
    }

    let meta = json!({
        "hash": hash,
        "url": url,
        "title": title,
        "description": description,
        "siteName": site_name,
        "imageUrl": image_url,
        "image": image_file,
        "imageWidth": image_width,
        "imageHeight": image_height,
        "imageFit": image_fit,
        "profile": profile,
        "fetchedAt": crate::db::kv::now_millis()
    });

    let dir = data_dir.join("previews");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建预览目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{hash}.json")), text)
        .map_err(|e| format!("写入预览元数据失败: {e}"))?;
    Ok(meta)
}

/// 读取已缓存的预览元数据（不存在返回 None）。
pub fn read_preview(data_dir: &Path, url: &str) -> Option<Value> {
    let path = data_dir
        .join("previews")
        .join(format!("{}.json", short_hash(url)));
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 把缓存图片读成 data URL；前端 `<img :src>` 直接使用。
pub fn image_data_url(data_dir: &Path, url: &str) -> Option<String> {
    let meta = read_preview(data_dir, url)?;
    let name = meta.get("image")?.as_str()?;
    let path = netcore::safe_media_path(data_dir, "previews/images", name)?;
    let bytes = std::fs::read(&path).ok()?;
    if name.to_ascii_lowercase().ends_with(".svg") && !netcore::svg_bytes_are_safe(&bytes) {
        return None;
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{}", mime_of(name), encoded))
}

struct DownloadedImage {
    name: String,
    width: u32,
    height: u32,
}

async fn download_image(
    client: &reqwest::Client,
    data_dir: &Path,
    hash: &str,
    image_url: &str,
) -> Option<DownloadedImage> {
    crate::netcore::validate_outbound_url(image_url, false).ok()?;
    let response = client
        .get(image_url)
        .header("User-Agent", UA)
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    // 防盗链页面常返回 200 text/html：直接拒绝，绝不写进图片缓存
    if content_type.contains("text/html") {
        return None;
    }
    let bytes = netcore::read_body_limited(response, MAX_IMAGE).await.ok()?;
    if bytes.len() < 100 {
        return None;
    }
    let kind = validate_downloaded_image(&bytes, &content_type)?;
    let ext = match kind {
        "png" => ".png",
        "webp" => ".webp",
        "gif" => ".gif",
        "svg" => ".svg",
        "ico" => ".ico",
        _ => ".jpg",
    };
    let (width, height) = image_size(&bytes).unwrap_or((0, 0));
    let dir = data_dir.join("previews").join("images");
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("{hash}{ext}");
    std::fs::write(dir.join(&name), &bytes).ok()?;
    Some(DownloadedImage {
        name,
        width,
        height,
    })
}

/// 下载体是否可安全入图片缓存：必须有真实图片魔数，且响应头不能是 HTML。
pub fn validate_downloaded_image(bytes: &[u8], content_type: &str) -> Option<&'static str> {
    if content_type.contains("text/html") {
        return None;
    }
    let kind = image_magic(bytes)?;
    if kind == "svg" && !netcore::svg_bytes_are_safe(bytes) {
        return None;
    }
    Some(kind)
}

/// 通过文件头判断真实图片类型（拒绝把 HTML 伪装成图片）。
pub fn image_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Some("ico");
    }
    if netcore::looks_like_svg(bytes) {
        return Some("svg");
    }
    None
}

/// 轻量读取图片真实像素宽高（PNG / GIF / JPEG / WEBP / ICO）。
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    match image_magic(bytes)? {
        "png" => {
            if bytes.len() >= 24 && &bytes[12..16] == b"IHDR" {
                let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
                let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
                return Some((width, height));
            }
            None
        }
        "gif" => {
            if bytes.len() >= 10 {
                let width = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
                let height = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
                return Some((width, height));
            }
            None
        }
        "webp" => {
            if bytes.len() < 30 {
                return None;
            }
            if &bytes[12..16] == b"VP8X" {
                let width = 1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
                let height = 1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
                return Some((width, height));
            }
            if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 {
                let width = u16::from_le_bytes(bytes[26..28].try_into().ok()?) as u32 & 0x3FFF;
                let height = u16::from_le_bytes(bytes[28..30].try_into().ok()?) as u32 & 0x3FFF;
                return Some((width, height));
            }
            if &bytes[12..16] == b"VP8L" && bytes.len() >= 25 {
                let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
                let width = (bits & 0x3FFF) + 1;
                let height = ((bits >> 14) & 0x3FFF) + 1;
                return Some((width, height));
            }
            None
        }
        "ico" => {
            if bytes.len() >= 8 {
                let width = if bytes[6] == 0 { 256 } else { bytes[6] as u32 };
                let height = if bytes[7] == 0 { 256 } else { bytes[7] as u32 };
                return Some((width, height));
            }
            None
        }
        "jpg" => {
            let mut index = 2usize;
            while index + 1 < bytes.len() {
                if bytes[index] != 0xFF {
                    index += 1;
                    continue;
                }
                // 跳过任意连续 0xFF 填充字节
                let mut marker_index = index;
                while marker_index < bytes.len() && bytes[marker_index] == 0xFF {
                    marker_index += 1;
                }
                if marker_index >= bytes.len() {
                    break;
                }
                let marker = bytes[marker_index];
                // 遇到 SOS / EOI 立即结束，绝不把压缩数据误当段长
                if marker == 0xDA || marker == 0xD9 {
                    break;
                }
                if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                    index = marker_index + 1;
                    continue;
                }
                if marker_index + 2 >= bytes.len() {
                    break;
                }
                let length =
                    u16::from_be_bytes([bytes[marker_index + 1], bytes[marker_index + 2]]) as usize;
                if matches!(
                    marker,
                    0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD
                        | 0xCE | 0xCF
                ) {
                    if marker_index + 7 < bytes.len() {
                        let height = u16::from_be_bytes([
                            bytes[marker_index + 4],
                            bytes[marker_index + 5],
                        ]) as u32;
                        let width = u16::from_be_bytes([
                            bytes[marker_index + 6],
                            bytes[marker_index + 7],
                        ]) as u32;
                        return Some((width, height));
                    }
                    return None;
                }
                if length < 2 {
                    break;
                }
                index = marker_index + 1 + length;
            }
            None
        }
        _ => None,
    }
}

/// 封面裁切策略：实测宽幅横图（>=600px 且比例 >=1.5）始终 cover；
/// 方图 / 小图 / logo 回退用 contain，其余按比例判断。
/// 封面 URL 是否像站点头像 / Logo：只看路径文件名段，域名含 `icon` 不参与判断
/// （如 `siliconflow.cn` 的 1200×630 宽屏 Banner 不能被误判成图标）。
fn image_looks_like_icon(image_url: &str) -> bool {
    let path = url::Url::parse(image_url)
        .ok()
        .map(|parsed| parsed.path().to_ascii_lowercase())
        .unwrap_or_else(|| image_url.to_ascii_lowercase());
    let file_segment = path.rsplit('/').next().unwrap_or("");
    ["logo", "icon", "avatar"]
        .iter()
        .any(|keyword| file_segment.contains(keyword))
}

pub fn image_fit_for(width: u32, height: u32, from_icon: bool) -> &'static str {
    if width == 0 || height == 0 {
        return "contain";
    }
    let ratio = width as f32 / height as f32;
    if width >= 600 && ratio >= 1.5 {
        return "cover";
    }
    if from_icon || width <= 256 || height <= 256 {
        return "contain";
    }
    if ratio < 1.25 {
        "contain"
    } else {
        "cover"
    }
}

fn mime_of(name: &str) -> &'static str {
    crate::netcore::mime_of_name(name)
}

/// 从（已正确解码的）HTML 中抽取标题 / 描述 / 站点名 / 封面地址。
/// 所有文本都执行 HTML 实体解码。
pub(crate) fn parse_metadata(
    html: &str,
    url: &str,
) -> (String, String, String, Option<String>) {
    let title = extract_meta(html, &["og:title"])
        .or_else(|| extract_meta(html, &["twitter:title"]))
        .or_else(|| extract_title(html))
        .map(|value| netcore::decode_entities(value.trim()))
        .unwrap_or_default();
    let description = extract_meta(html, &["og:description"])
        .or_else(|| extract_meta(html, &["twitter:description"]))
        .or_else(|| extract_meta(html, &["description"]))
        .map(|value| netcore::decode_entities(value.trim()))
        .unwrap_or_default();
    let site_name = extract_meta(html, &["og:site_name"])
        .map(|value| netcore::decode_entities(value.trim()))
        .unwrap_or_default();
    let image = extract_meta(html, &["og:image", "og:image:url", "twitter:image"])
        .and_then(|raw| absolute_url(url, &raw));
    (title, description, site_name, image)
}

fn absolute_url(base: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_string());
    }
    url::Url::parse(base).ok()?.join(raw).ok().map(|u| u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
        <html><head>
        <title>回退标题</title>
        <meta property="og:title" content="OpenGraph 标题" />
        <meta name="description" content="普通描述">
        <meta property="og:description" content="OG 描述" />
        <meta property="og:image" content="/cover.png" />
        </head></html>
    "#;

    #[test]
    fn extracts_og_fields_with_fallbacks() {
        assert_eq!(extract_meta(SAMPLE, &["og:title"]).as_deref(), Some("OpenGraph 标题"));
        assert_eq!(extract_title(SAMPLE).as_deref(), Some("回退标题"));
        assert_eq!(extract_meta(SAMPLE, &["description"]).as_deref(), Some("普通描述"));
        assert_eq!(
            extract_meta(SAMPLE, &["og:description"]).as_deref(),
            Some("OG 描述")
        );
    }

    #[test]
    fn resolves_relative_image_urls() {
        assert_eq!(
            absolute_url("https://example.com/a/b", "/cover.png").as_deref(),
            Some("https://example.com/cover.png")
        );
        assert_eq!(
            absolute_url("https://example.com/a/", "cover.png").as_deref(),
            Some("https://example.com/a/cover.png")
        );
    }

    #[test]
    fn decodes_gbk_pages_and_html_entities() {
        let source = r#"<html><head><meta charset="gbk">
            <title>中文 &amp; 标题</title>
            <meta name="description" content="一段描述 &lt;测试&gt;">
            <meta property="og:site_name" content="站点 &quot;名称&quot;">
            </head></html>"#;
        let (bytes, _, _) = encoding_rs::GBK.encode(source);
        let html = crate::netcore::decode_html(&bytes, "text/html; charset=gbk");
        let (title, description, site_name, image) =
            parse_metadata(&html, "https://example.com/");
        assert_eq!(title, "中文 & 标题");
        assert_eq!(description, "一段描述 <测试>");
        assert_eq!(site_name, "站点 \"名称\"");
        assert!(image.is_none());
    }

    #[test]
    fn html_masquerading_as_image_is_rejected() {
        let html = b"<!DOCTYPE html><html><body>hotlink denied</body></html>";
        assert!(image_magic(html).is_none());
        assert!(validate_downloaded_image(html, "image/png").is_none());
        assert!(validate_downloaded_image(html, "text/html").is_none());
        let png = b"\x89PNG\r\n\x1a\nxxxx";
        assert!(validate_downloaded_image(png, "image/png").is_some());
        assert!(
            validate_downloaded_image(png, "application/octet-stream").is_some(),
            "魔数校验通过时应允许错误 Content-Type"
        );
        assert!(image_magic(b"\xFF\xD8\xFF\xE0xxxx").is_some());
        assert!(image_magic(b"GIF89axxxx").is_some());
    }

    #[test]
    fn reads_png_and_gif_dimensions_and_fit() {
        let mut png = vec![0u8; 33];
        png[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&1200u32.to_be_bytes());
        png[20..24].copy_from_slice(&630u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((1200, 630)));
        assert_eq!(image_fit_for(1200, 630, false), "cover");

        let mut gif = Vec::from(&b"GIF89a"[..]);
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&240u16.to_le_bytes());
        assert_eq!(image_size(&gif), Some((320, 240)));
        assert_eq!(image_fit_for(320, 240, false), "contain");
        assert_eq!(image_fit_for(0, 0, true), "contain");
    }

    #[test]
    fn reads_jpeg_dimensions_across_fill_bytes() {
        // SOI + 连续 0xFF 填充 + SOF0（height=300, width=1920）
        let jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xFF, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x07, 0x80, 0x03,
            0x01, 0x11, 0x00,
        ];
        assert_eq!(image_size(&jpeg), Some((1920, 300)));

        // 遇到 SOS 必须立即结束，不能把压缩数据当成段长继续扫描
        let sos_first = vec![
            0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xFF, 0xC0,
            0x00, 0x11, 0x08, 0x01, 0x2C, 0x07, 0x80, 0x03, 0x00, 0x00, 0x00,
        ];
        assert_eq!(image_size(&sos_first), None);
    }

    #[test]
    fn wide_banner_from_icon_domain_keeps_cover() {
        // 域名含 icon 不能误伤真实宽图
        assert!(!image_looks_like_icon(
            "https://siliconflow.cn/og/cover-1200x630.png"
        ));
        assert!(image_looks_like_icon("https://siliconflow.cn/assets/logo.svg"));
        assert!(image_looks_like_icon("https://example.com/favicon.ico"));
        assert_eq!(image_fit_for(1200, 630, true), "cover");
    }
}
