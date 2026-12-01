import { describe, expect, it } from 'vitest'
import { renderMarkdown, safeHttpUrl } from '../src/utils/markdown.js'
import { isPdfUrl, isVideoHostUrl, videoEmbedUrlOf, videoInfoOf } from '../src/utils/mediaUrl.js'

describe('markdown 安全渲染', () => {
  it('转义原始 HTML 与事件处理器', () => {
    const html = renderMarkdown('<img src=x onerror=alert(1)> **加粗**')
    expect(html).not.toContain('<img')
    expect(html).toContain('&lt;img')
    expect(html).not.toMatch(/<img[^>]*onerror/i)
    expect(html).toContain('<strong>加粗</strong>')
  })

  it('拒绝借引号逃逸 href 的链接 payload', () => {
    const html = renderMarkdown('[x](https://e.com/" onmouseover="alert(1))')
    expect(html).not.toContain('<a')
    expect(html).not.toContain('href=')
  })

  it('拒绝 javascript: 链接并保留文本', () => {
    const html = renderMarkdown('[点我](javascript:alert(1))')
    expect(html).not.toContain('href')
    expect(html).toContain('点我')
    expect(safeHttpUrl('javascript:alert(1)')).toBe('')
  })

  it('正常 http 链接可用，wikilink 属性被转义', () => {
    const html = renderMarkdown('[示例](https://example.com/a?b=1) [[<b>标题</b>]]')
    expect(html).toContain('href="https://example.com/a?b=1"')
    expect(html).toContain('rel="noopener noreferrer"')
    expect(html).toContain('data-wiki="&lt;b&gt;标题&lt;/b&gt;"')
    expect(html).not.toContain('<b>')
  })

  it('$ 序列不会被当作替换模板', () => {
    const html = renderMarkdown('[[价格 $& $1]]')
    expect(html).toContain('价格 $&amp; $1')
  })

  it('URL 查询参数只做一次实体转义', () => {
    const html = renderMarkdown('[参数](https://example.com/?a=1&b=2)')
    expect(html).toContain('href="https://example.com/?a=1&amp;b=2"')
    expect(html).not.toContain('&amp;amp;')
  })

  it("Don't 等撇号不会被二次转义成断链锚点", () => {
    const html = renderMarkdown("[Don't](https://example.com/don%27t)")
    expect(html).toContain('href="https://example.com/don%27t"')
    expect(html).toContain('>Don&#39;t</a>')
    expect(html).not.toContain('&amp;#39;')
  })

  it('嵌套 [[wiki]] 的链接不残留占位符', () => {
    const html = renderMarkdown('[see [[Doc]]](https://example.com)')
    expect(html).toContain('href="https://example.com/"')
    expect(html).toContain('see [[Doc]]')
    expect(html).not.toContain('\u0000')
  })

  it('用户输入的控制占位符不会泄露到输出', () => {
    const html = renderMarkdown('a\u0000b\u0000c')
    expect(html).not.toContain('\u0000')
  })
})

describe('视频/PDF 嵌入白名单', () => {
  it('伪装成视频站的恶意域名不会进入 iframe', () => {
    expect(videoInfoOf('https://evil.com/?q=youtube.com/watch')).toBeNull()
    expect(videoInfoOf('javascript:alert(1)')).toBeNull()
    expect(videoInfoOf('file:///C:/secret.mp4')).toBeNull()
  })

  it('合法 YouTube / Bilibili 链接解析出嵌入地址', () => {
    expect(videoInfoOf('https://www.youtube.com/watch?v=abc123')).toEqual({
      kind: 'youtube',
      id: 'abc123'
    })
    expect(videoInfoOf('https://youtu.be/abc123')).toEqual({ kind: 'youtube', id: 'abc123' })
    const bili = videoInfoOf('https://www.bilibili.com/video/BV1xx411c7mD')
    expect(bili).toEqual({ kind: 'bilibili', id: 'BV1xx411c7mD' })
    expect(videoEmbedUrlOf(bili)).toContain('player.bilibili.com/player.html?bvid=BV1xx411c7mD')
  })

  it('视频站但无合法 ID 时返回 null，供 UI 提示无法内嵌', () => {
    expect(videoInfoOf('https://www.youtube.com/watch?v=')).toBeNull()
    expect(videoInfoOf('https://www.bilibili.com/')).toBeNull()
    expect(isVideoHostUrl('https://www.youtube.com/watch?v=')).toBe(true)
    expect(isVideoHostUrl('https://evil.com/?q=youtube.com')).toBe(false)
  })

  it('PDF 只认 pathname 后缀', () => {
    expect(isPdfUrl('https://example.com/doc.pdf')).toBe(true)
    expect(isPdfUrl('https://example.com/doc.pdf?download=1')).toBe(true)
    expect(isPdfUrl('https://example.com/page?file=.pdf')).toBe(false)
    expect(isPdfUrl('file:///C:/secret.pdf')).toBe(false)
  })
})
