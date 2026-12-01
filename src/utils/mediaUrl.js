/**
 * 视频/PDF 链接识别：只做严格白名单，绝不回退原始 URL 作为 iframe 地址。
 */

const VIDEO_HOSTS = new Set([
  'youtube.com',
  'www.youtube.com',
  'm.youtube.com',
  'youtu.be',
  'bilibili.com',
  'www.bilibili.com',
  'm.bilibili.com'
])

function youtubeId(value) {
  return /^[A-Za-z0-9_-]{6,20}$/.test(value) ? value : ''
}

function parseHttpUrl(raw) {
  try {
    const parsed = new URL(raw)
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null
    return parsed
  } catch {
    return null
  }
}

/** 是否属于受支持的视频站（即使无法解析出合法视频 ID）。 */
export function isVideoHostUrl(raw) {
  const parsed = parseHttpUrl(raw)
  return !!parsed && VIDEO_HOSTS.has(parsed.hostname.toLowerCase())
}

/** 返回 `{ kind: 'youtube'|'bilibili', id }`，非白名单/无合法 ID 时返回 null。 */
export function videoInfoOf(raw) {
  const parsed = parseHttpUrl(raw)
  if (!parsed) return null
  const host = parsed.hostname.toLowerCase()
  if (!VIDEO_HOSTS.has(host)) return null

  if (host === 'youtu.be') {
    const id = youtubeId(parsed.pathname.split('/').filter(Boolean)[0] || '')
    return id ? { kind: 'youtube', id } : null
  }
  if (host.endsWith('youtube.com')) {
    if (parsed.pathname === '/watch') {
      const id = youtubeId(parsed.searchParams.get('v') || '')
      return id ? { kind: 'youtube', id } : null
    }
    const matched = parsed.pathname.match(/^\/(?:embed|shorts)\/([^/?#]+)/)
    const id = matched ? youtubeId(matched[1]) : ''
    return id ? { kind: 'youtube', id } : null
  }
  const matched = parsed.pathname.match(/^\/video\/(BV[0-9A-Za-z]+)/)
  return matched ? { kind: 'bilibili', id: matched[1] } : null
}

export function videoEmbedUrlOf(info) {
  if (!info) return ''
  return info.kind === 'youtube'
    ? `https://www.youtube.com/embed/${info.id}`
    : `https://player.bilibili.com/player.html?bvid=${info.id}&autoplay=0`
}

/** PDF 仅看 pathname 后缀，避免 `?x=.pdf` 这类伪装。 */
export function isPdfUrl(raw) {
  const parsed = parseHttpUrl(raw)
  return !!parsed && /\.pdf$/i.test(parsed.pathname)
}
