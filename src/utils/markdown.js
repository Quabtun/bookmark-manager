/**
 * 极简 Markdown 渲染（Inspector 备忘录预览）。
 *
 * 安全约束：
 * - 先对整个文本做 HTML 转义（含引号），任何用户输入都不可能闭合属性或标签；
 * - 链接先抽出为占位符，后续行内替换不会破坏 `<a>` 属性；
 * - 链接 URL 用 `new URL()` 严格校验，仅允许 http/https；
 * - 只回填自己生成的占位符，用户文本里的 NUL 不会被当成 HTML。
 */

export function escapeHtml(text) {
  return String(text ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

function escapeAttr(value) {
  return escapeHtml(value)
}

/** 还原已转义文本，用于把 wikilink 原始标题写进 data 属性（写回时再转义）。 */
function decodeHtmlEntities(text) {
  return String(text)
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, '&')
}

/** 仅接受 http/https，拒绝引号、空白、控制字符与非 URL 输入。 */
export function safeHttpUrl(raw) {
  const text = String(raw || '').trim()
  if (!text || /["'<>\s]/.test(text) || /[\u0000-\u001f]/.test(text)) return ''
  try {
    const parsed = new URL(text)
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return ''
    return parsed.toString()
  } catch {
    return ''
  }
}

export function renderMarkdown(text) {
  const stash = []
  // 占位符使用随机前缀，且先剔除输入中的 NUL，用户文本不可能伪造占位符
  const prefix = `\u0000${Math.random().toString(36).slice(2)}:`
  const token = (html) => {
    stash.push(html)
    return `${prefix}${stash.length - 1}\u0000`
  }

  // 去掉用户输入里的 NUL，避免与内部占位符冲突
  let out = String(text ?? '').replace(/\u0000/g, '')

  // 先从原始文本抽出链接：href 先解码实体再校验，最后只转义一次。
  // label 允许嵌套 [[wiki]]（用非贪婪 + 双括号分支），避免把 `]]` 吃掉。
  out = out.replace(
    /\[((?:[^\[\]\n]|\[\[[^\]\n]*\]\])+)\]\(([^)\s]+)\)/g,
    (_, label, href) => {
      const decodedHref = decodeHtmlEntities(href)
      const url = safeHttpUrl(decodedHref)
      if (!url) return escapeHtml(label)
      return token(
        `<a href="${escapeAttr(url)}" target="_blank" rel="noopener noreferrer">${escapeHtml(label)}</a>`
      )
    }
  )
  out = out.replace(/\[\[([^\]\n]+)\]\]/g, (_, title) => {
    const label = String(title).trim()
    return token(
      `<a href="#" class="wb-wikilink" data-wiki="${escapeAttr(label)}">${escapeHtml(label)}</a>`
    )
  })

  // 剩余纯文本统一转义后再做块级/行内格式
  out = escapeHtml(out)
    .replace(/^### (.+)$/gm, '<h4>$1</h4>')
    .replace(/^## (.+)$/gm, '<h3>$1</h3>')
    .replace(/^# (.+)$/gm, '<h2>$1</h2>')
    .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>')
    .replace(/\*(.+?)\*/g, '<em>$1</em>')
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/^- (.+)$/gm, '<li>$1</li>')
    .replace(/\n/g, '<br>')

  const restore = new RegExp(`${prefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(\\d+)\\u0000`, 'g')
  return out.replace(restore, (_, index) => stash[Number(index)] || '')
}
