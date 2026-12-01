/**
 * 站点名片派生：卡片 / 悬停预览 / 检视面板共用。
 * 所有字段均来自网页抓取，必须保持纯文本，渲染端只允许文本插值。
 */

/** 仅接受 #rgb / #rrggbb，杜绝 CSS 注入。 */
export const THEME_COLOR_RE = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/

export function safeThemeColor(value) {
  const text = String(value || '').trim()
  return THEME_COLOR_RE.test(text) ? text : ''
}

/** 稳定域名色相（同名站点每次渲染颜色一致）。 */
export function domainHue(domain) {
  let hue = 0
  for (const ch of String(domain || '')) hue = (hue * 31 + ch.charCodeAt(0)) % 360
  return hue
}

function hostOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
}

/** 常见国家码 / 英文国家名 → 中文规范名。 */
const COUNTRY_BY_CODE = {
  CN: '中国', HK: '中国香港', MO: '中国澳门', TW: '中国台湾',
  US: '美国', JP: '日本', SG: '新加坡', KR: '韩国', GB: '英国',
  DE: '德国', FR: '法国', CA: '加拿大', AU: '澳大利亚', NL: '荷兰',
  IN: '印度', RU: '俄罗斯', BR: '巴西', SE: '瑞典', CH: '瑞士',
  IE: '爱尔兰', FI: '芬兰', IT: '意大利', ES: '西班牙', NZ: '新西兰'
}

const COUNTRY_BY_NAME = {
  china: '中国', 'hong kong': '中国香港', macao: '中国澳门', macau: '中国澳门',
  taiwan: '中国台湾', 'united states': '美国', 'united states of america': '美国',
  japan: '日本', singapore: '新加坡', 'south korea': '韩国', korea: '韩国',
  'united kingdom': '英国', germany: '德国', france: '法国', canada: '加拿大',
  australia: '澳大利亚', netherlands: '荷兰', india: '印度', russia: '俄罗斯',
  brazil: '巴西', sweden: '瑞典', switzerland: '瑞士', ireland: '爱尔兰',
  finland: '芬兰', italy: '意大利', spain: '西班牙', 'new zealand': '新西兰'
}

export function normalizeCountry(country, countryCode) {
  const code = String(countryCode || '').trim().toUpperCase()
  if (code && COUNTRY_BY_CODE[code]) return COUNTRY_BY_CODE[code]
  const name = String(country || '').trim()
  if (!name) return ''
  const mapped = COUNTRY_BY_NAME[name.toLowerCase()]
  if (mapped) return mapped
  // 已是中文（或无法识别）时原样返回
  return name
}

function isPublicIpv4(ip) {
  const parts = ip.split('.').map((part) => Number(part))
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return false
  const [a, b] = parts
  if (a === 0 || a === 10 || a === 127) return false
  if (a === 169 && b === 254) return false
  if (a === 172 && b >= 16 && b <= 31) return false
  if (a === 192 && b === 168) return false
  if (a === 198 && (b === 18 || b === 19)) return false
  if (a === 100 && b >= 64 && b <= 127) return false
  if (a >= 224) return false
  return true
}

function isPublicIpv6(ip) {
  const lower = String(ip || '').trim().toLowerCase()
  // 合法 IPv6 字符校验：拒绝 localhost / 空壳 / 注入文本
  if (!lower.includes(':') || !/^[0-9a-f:]+$/.test(lower)) return false
  if (lower === '::1' || lower === '::') return false
  const first = lower.split(':')[0]
  if (first) {
    const segment = parseInt(first, 16)
    if (!Number.isFinite(segment)) return false
    if ((segment & 0xffc0) === 0xfe80) return false // fe80::/10 链路本地
    if (segment >= 0xff00) return false // ff00::/8 多播
    if ((segment & 0xfe00) === 0xfc00) return false // fc00::/7 唯一本地
  }
  if (lower.startsWith('::ffff:')) {
    const tail = lower.slice('::ffff:'.length)
    return tail.includes('.') ? isPublicIpv4(tail) : true
  }
  return true
}

export function isPublicIp(value) {
  const text = String(value || '').trim()
  if (!text || text.toLowerCase() === 'localhost') return false
  if (text.includes(':')) return isPublicIpv6(text)
  return isPublicIpv4(text)
}

/** 公网 IP：优先 remoteIp，回退 geo.ip；旧缓存里的 127.0.0.1 永不外显。 */
export function publicIpOf(bookmark) {
  return [bookmark?.remoteIp, bookmark?.geo?.ip].map((v) => String(v || '').trim()).find(isPublicIp) || ''
}

/** 卡片短地理标签：国家 · 城市/地区；绝不拼接超长 ISP。 */
export function geoLabelOf(bookmark) {
  const geo = bookmark?.geo
  if (!geo || typeof geo !== 'object') return ''
  const country = normalizeCountry(geo.country, geo.countryCode)
  // 城市 / 地区也做一次国家名归一化，避免「新加坡 · Singapore」这类重复
  const city = normalizeCountry(String(geo.city || '').trim(), '')
  const region = normalizeCountry(String(geo.region || '').trim(), '')
  const same = (a, b) => a && b && (a === b || a.includes(b) || b.includes(a))
  if (country && city && !same(country, city)) return `${country} · ${city}`
  if (country && region && !same(country, region)) return `${country} · ${region}`
  return country || city || region || ''
}

/** 完整地理 tooltip：国家 · 地区 · 城市 · ISP · ASN。 */
export function geoTitleOf(bookmark) {
  const geo = bookmark?.geo
  if (!geo || typeof geo !== 'object') return ''
  const country = normalizeCountry(geo.country, geo.countryCode)
  return [country, geo.region, geo.city, geo.isp || geo.org, geo.asn]
    .filter(Boolean)
    .filter((item, index, list) => list.indexOf(item) === index)
    .join(' · ')
}

/**
 * 站点名片兜底模型。
 * @param {object} bookmark
 * @returns {{siteName:string, siteType:string, summary:string, badge:string,
 *   themeColor:string, capabilities:string[], keywords:string[], techStack:string[],
 *   cdn:string, rssUrl:string, lang:string, author:string, geoLabel:string}}
 */
/** 巡检事件允许合并进内存书签的字段（白名单，防止未知载荷污染）。 */
export const SITE_INSPECT_FIELDS = [
  'status',
  'statusCode',
  'responseTime',
  'statusMessage',
  'statusCheckedAt',
  'finalUrl',
  'redirected',
  'domainChanged',
  'remoteTitle',
  'titleChanged',
  'serverHeader',
  'remoteIp',
  'geo',
  'whois',
  'siteInfo',
  'favicon',
  'previewHash',
  'previewMeta',
  'security',
  'description',
  'lastEnrichedAt',
  // 链接诊断结论 / 建议新址 / 多次检测计数（Rust 侧落在 extra JSON）
  'diagnosis',
  'suggestedUrl',
  'checkAttempts',
  'consecutiveFailures'
]

/** 会被判定为「确认关闭」的诊断类型：只有这些才在 UI 上标为「已关闭」。 */
const CLOSED_KINDS = ['closed', 'domain_expired', 'domain_parked']

/**
 * 状态展示模型：卡片 / 列表 / 表格 / 悬停卡 / 检视栏共用同一份口径。
 *
 * 关键口径：`local_offline`（本地未启动）与 `proxy_required`（需代理）**不属于失效**，
 * 各有独立的 tone 与文案，绝不能并进「失效异常」的红色语义里。
 *
 * @param {object} bookmark
 * @returns {{key:string, label:string, tone:string, kind:string, hint:string}}
 */
export function statusDisplayOf(bookmark) {
  const source = bookmark && typeof bookmark === 'object' ? bookmark : {}
  const status = String(source.status || 'unknown')
  const kind = String(source.diagnosis?.kind || '')
  const message = String(source.diagnosis?.message || source.statusMessage || '').trim()
  const build = (key, label, tone, hint) => ({ key, label, tone, kind, hint })
  switch (status) {
    case 'ok':
      return build('ok', '正常', 'ok', '')
    case 'local_ok':
      return build('local_ok', '本地运行', 'local', '本地/内网服务运行中')
    case 'local_offline':
      return build('local_offline', '本地未启动', 'muted', '本地服务未启动（不计入失效）')
    case 'proxy_required':
      return build(
        'proxy_required',
        '需代理',
        'proxy',
        kind === 'proxy_confirmed' ? '直连受阻 · 经代理可达' : '直连受阻 · 建议开启代理复测'
      )
    case 'redirect':
      return build('redirect', kind === 'migrated' ? '网址已转移' : '已跳转', 'warn', message)
    case 'warn':
      return build('warn', kind === 'page_gone' ? '页面移除' : '异常', 'warn', message)
    case 'dead':
      return build('dead', CLOSED_KINDS.includes(kind) ? '已关闭' : '失效', 'dead', message)
    default:
      return build('unknown', '未检测', 'unknown', '')
  }
}

/** 把 bm:site-inspected / site:inspect 的补丁合并进内存书签。 */
export function applySiteInspection(bookmark, patch) {
  if (!bookmark || !patch || typeof patch !== 'object') return bookmark
  for (const field of SITE_INSPECT_FIELDS) {
    if (Object.prototype.hasOwnProperty.call(patch, field)) bookmark[field] = patch[field]
  }
  return bookmark
}

export function siteCardModel(bookmark, trustedDomains = []) {
  const source = bookmark && typeof bookmark === 'object' ? bookmark : {}
  const info = source.siteInfo && typeof source.siteInfo === 'object' ? source.siteInfo : {}
  const domain = hostOf(source.url)
  const text = (value) => (typeof value === 'string' ? value.trim() : '')
  const list = (value) =>
    Array.isArray(value) ? value.filter((item) => typeof item === 'string' && item.trim()).map((item) => item.trim()) : []
  const techStack = list(info.techStack)
  return {
    siteName: text(info.siteName) || domain || '未知站点',
    siteType: text(info.siteType),
    summary: text(info.summary) || text(source.description),
    badge: text(info.cdn) || techStack[0] || '',
    themeColor: safeThemeColor(info.themeColor),
    capabilities: list(info.capabilities),
    keywords: list(info.keywords),
    techStack,
    cdn: text(info.cdn),
    rssUrl: text(info.rssUrl),
    lang: text(info.lang),
    author: text(info.author),
    generator: text(info.generator),
    geoLabel: geoLabelOf(source),
    geoTitle: geoTitleOf(source),
    publicIp: publicIpOf(source),
    security: securityModel(source, trustedDomains)
  }
}

const SECURITY_LEVELS = new Set(['safe', 'caution', 'danger', 'unknown'])

const SECURITY_LABELS = {
  safe: '安全',
  caution: '疑点',
  danger: '高危',
  trusted: '已信任',
  unknown: '未检测'
}

function securityText(value) {
  return typeof value === 'string' ? value.trim() : ''
}

function trustedHostMatches(host, entry) {
  let value = securityText(entry).toLowerCase()
  if (!value) return false
  value = value.replace(/^\*\./, '').replace(/\.$/, '')
  if (value.includes('://')) {
    try {
      value = new URL(value).hostname.toLowerCase()
    } catch {
      return false
    }
  } else {
    value = value.split('/')[0].split(':')[0]
  }
  // 与 hostOf 对齐：白名单中共存 example.com / www.example.com 都能命中
  value = value.replace(/^www\./, '')
  if (!value) return false
  return host === value || host.endsWith('.' + value)
}

/**
 * 安全报告前端模型：纯文本归一化 + 全局信任白名单降噪。
 * trusted 只影响 effectiveLevel / isRisky，原始 level 与 signals 始终保留供检视栏回看。
 * @param {object} bookmark
 * @param {string[]} [trustedDomains]
 */
/**
 * 检视栏「信任 / 取消信任」应发往的作用域。
 *
 * 取消信任时若书名自身未信任、但域名命中白名单，必须发 `domain`：
 * 否则只撤掉单书签标记，白名单还在，界面依旧显示「已信任」，用户得点第二次。
 *
 * @param {{trusted:boolean, trustedByDomain:boolean}} model securityModel 结果
 * @param {boolean} nextTrusted 目标状态（true = 要信任）
 * @returns {'bookmark'|'domain'}
 */
export function securityTrustScope(model, nextTrusted) {
  if (nextTrusted) return 'bookmark'
  return model?.trustedByDomain ? 'domain' : 'bookmark'
}

export function securityModel(bookmark, trustedDomains = []) {
  const source = bookmark && typeof bookmark === 'object' ? bookmark : {}
  const raw = source.security && typeof source.security === 'object' ? source.security : {}
  const host = hostOf(source.url)
  const trustedByDomain = (Array.isArray(trustedDomains) ? trustedDomains : []).some((entry) =>
    trustedHostMatches(host, entry)
  )
  const trusted = raw.trusted === true || trustedByDomain
  const rawLevel = securityText(raw.level).toLowerCase()
  const level = SECURITY_LEVELS.has(rawLevel) ? rawLevel : 'unknown'
  const effectiveLevel = trusted ? 'trusted' : level
  const score = Math.min(100, Math.max(0, Number(raw.score) || 0))
  const categories = Array.isArray(raw.categories)
    ? raw.categories.filter((item) => typeof item === 'string' && item.trim()).map((item) => item.trim())
    : []
  const signals = Array.isArray(raw.signals)
    ? raw.signals
        .filter((item) => item && typeof item === 'object')
        .map((signal) => ({
          code: securityText(signal.code),
          category: securityText(signal.category),
          severity: securityText(signal.severity),
          weight: Math.max(0, Number(signal.weight) || 0),
          title: securityText(signal.title) || securityText(signal.message) || securityText(signal.code),
          detail: securityText(signal.detail) || securityText(signal.message)
        }))
    : []
  const feeds = new Set(
    Array.isArray(raw.feedsMatched)
      ? raw.feedsMatched.filter((item) => typeof item === 'string' && item.trim()).map((item) => item.trim())
      : []
  )
  const cloud = new Set(
    Array.isArray(raw.cloudMatched)
      ? raw.cloudMatched.filter((item) => typeof item === 'string' && item.trim()).map((item) => item.trim())
      : []
  )
  for (const signal of signals) {
    if (signal.code.includes('URLHAUS')) feeds.add('URLhaus')
    else if (signal.code.includes('OPENPHISH')) feeds.add('OpenPhish')
    else if (signal.code.includes('PHISHING')) feeds.add('Phishing Army')
    else if (signal.code.includes('SAFE_BROWSING')) cloud.add('Google Safe Browsing')
    else if (signal.code.includes('VIRUSTOTAL')) cloud.add('VirusTotal')
  }
  const isDanger = effectiveLevel === 'danger'
  const isCaution = effectiveLevel === 'caution'
  return {
    level,
    effectiveLevel,
    score,
    categories,
    summary: securityText(raw.summary),
    signals,
    feedsMatched: [...feeds],
    cloudMatched: [...cloud],
    checkedAt: Number(raw.checkedAt) || 0,
    trusted,
    // 是否命中全局域名白名单（与单书签 raw.trusted 独立）：
    // 检视栏取消信任时要靠它判断还需不需要同时撤掉域名白名单，
    // 否则「书签已信任 + 域名已白名单」会需要点两次才能彻底取消。
    trustedByDomain,
    isRisky: isDanger || isCaution,
    isDanger,
    isCaution,
    label: SECURITY_LABELS[effectiveLevel] || '未检测'
  }
}
