/**
 * S2 前端回归：
 * - themeColor 注入防护；
 * - 站点名片兜底派生（无图时 siteName / siteType / summary / geoLabel）；
 * - bm:site-inspected 白名单合并；
 * - autoInspectDue 到期筛选并提交统一 inspect 作业。
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useEnrichment } from '../src/composables/useEnrichment.js'
import {
  applySiteInspection,
  safeThemeColor,
  siteCardModel
} from '../src/utils/siteCard.js'
import { dueInspectIds, isInspectDue } from '../src/utils/validation.js'

const DAY = 86_400_000
const NOW = 1_800_000_000_000

function installApi() {
  const calls = []
  globalThis.window = {
    api: {
      invoke: async (channel, ...args) => {
        calls.push([channel, ...args])
        if (channel === 'job:create') {
          return { id: 'job-1', kind: args[0]?.kind || 'inspect', status: 'running' }
        }
        return null
      },
      invokeTyped: async () => ({}),
      on: () => () => {}
    },
    $toast: () => {},
    dispatchEvent: () => {},
    addEventListener: () => {},
    removeEventListener: () => {}
  }
  globalThis.localStorage = {
    getItem: () => null,
    setItem: () => {},
    removeItem: () => {}
  }
  return calls
}

describe('站点名片 · 主题色与兜底派生', () => {
  it('themeColor 只接受合法 hex，拒绝 CSS 注入', () => {
    expect(safeThemeColor('#2563eb')).toBe('#2563eb')
    expect(safeThemeColor('#abc')).toBe('#abc')
    expect(safeThemeColor('  #0EA5E9  ')).toBe('#0EA5E9')
    expect(safeThemeColor('red')).toBe('')
    expect(safeThemeColor('#12345')).toBe('')
    expect(safeThemeColor('#2563eb; background:url(javascript:alert(1))')).toBe('')
    expect(safeThemeColor('expression(alert(1))')).toBe('')
  })

  it('无图时派生 siteName / siteType / summary / geoLabel / badge', () => {
    const card = siteCardModel({
      url: 'https://www.example.com/a',
      description: '书签描述',
      geo: { country: '美国', isp: 'Cloudflare' },
      siteInfo: {
        siteName: 'Example Docs',
        siteType: '技术文档',
        summary: '一份真实摘要',
        themeColor: '#0ea5e9',
        techStack: ['Next.js'],
        cdn: 'Cloudflare',
        capabilities: ['HTTPS 加密', '支持 RSS 订阅'],
        keywords: ['docs', 'api']
      }
    })
    expect(card.siteName).toBe('Example Docs')
    expect(card.siteType).toBe('技术文档')
    expect(card.summary).toBe('一份真实摘要')
    expect(card.badge).toBe('Cloudflare')
    expect(card.themeColor).toBe('#0ea5e9')
    // U2：卡片短标签只保留地理信息，ISP / ASN 放入 geoTitle tooltip
    expect(card.geoLabel).toBe('美国')
    expect(card.geoTitle).toContain('Cloudflare')
    expect(card.capabilities).toContain('支持 RSS 订阅')
  })

  it('无 siteInfo 时回落到域名与书签描述', () => {
    const card = siteCardModel({
      url: 'https://www.example.org/page',
      description: '普通描述',
      geo: { country: '中国', city: '北京' }
    })
    expect(card.siteName).toBe('example.org')
    expect(card.siteType).toBe('')
    expect(card.summary).toBe('普通描述')
    expect(card.geoLabel).toBe('中国 · 北京')
  })

  it('巡检补丁只合并白名单字段', () => {
    const item = { id: 'x', title: '旧标题', status: 'unknown' }
    applySiteInspection(item, {
      status: 'ok',
      siteInfo: { siteType: '网站' },
      previewHash: 'h1',
      malicious: '<script>',
      title: '不应覆盖'
    })
    expect(item.status).toBe('ok')
    expect(item.siteInfo.siteType).toBe('网站')
    expect(item.previewHash).toBe('h1')
    expect(item.malicious).toBeUndefined()
    expect(item.title).toBe('旧标题')
  })
})

describe('全维巡检到期筛选', () => {
  it('未知 / 缺画像 / 超期命中，回收与归档跳过', () => {
    expect(isInspectDue({ status: 'unknown' }, 7, NOW)).toBe(true)
    expect(isInspectDue({ status: 'ok', lastEnrichedAt: NOW, siteInfo: {} }, 7, NOW)).toBe(true)
    expect(
      isInspectDue(
        { status: 'ok', lastEnrichedAt: NOW - 8 * DAY, siteInfo: { siteType: '网站' } },
        7,
        NOW
      )
    ).toBe(true)
    // 安全检测关闭时只看巡检周期
    expect(
      isInspectDue(
        { status: 'ok', lastEnrichedAt: NOW - 2 * DAY, siteInfo: { siteType: '网站' } },
        7,
        NOW,
        false
      )
    ).toBe(false)
    expect(isInspectDue({ status: 'unknown', recycled: true }, 7, NOW)).toBe(false)
    expect(isInspectDue({ status: 'unknown', archived: true }, 7, NOW)).toBe(false)
    const ids = dueInspectIds(
      [
        { id: 'a', status: 'unknown' },
        { id: 'b', status: 'ok', lastEnrichedAt: NOW, siteInfo: { siteType: '网站' } }
      ],
      7,
      NOW,
      false
    )
    expect(ids).toEqual(['a'])
  })

  it('安全检测开启时，历史已检但从未安全扫描的书签也要补扫', () => {
    const checked = {
      status: 'ok',
      lastEnrichedAt: NOW - 2 * DAY,
      siteInfo: { siteType: '网站' }
    }
    // 缺少 security.checkedAt：安全开启 → 到期；安全关闭 → 不到期
    expect(isInspectDue(checked, 7, NOW, true)).toBe(true)
    expect(isInspectDue(checked, 7, NOW, false)).toBe(false)
    // 已有安全报告：按巡检周期判定
    expect(isInspectDue({ ...checked, security: { checkedAt: NOW } }, 7, NOW, true)).toBe(false)
  })

  it('autoInspectDue 只提交到期书签并复用 inspect 作业', async () => {
    const calls = installApi()
    setActivePinia(createPinia())
    const now = Date.now()
    const bm = useBookmarksStore()
    bm.loaded = true
    bm.bootstrapped = false
    bm.bookmarks = [
      { id: 'a', url: 'https://a.com', status: 'unknown' },
      {
        id: 'b',
        url: 'https://b.com',
        status: 'ok',
        lastEnrichedAt: now - 30 * DAY,
        siteInfo: { siteType: '网站' }
      },
      {
        id: 'c',
        url: 'https://c.com',
        status: 'ok',
        lastEnrichedAt: now,
        siteInfo: { siteType: '网站' },
        security: { checkedAt: now }
      },
      { id: 'd', url: 'https://d.com', status: 'ok', lastEnrichedAt: now }
    ]
    const enrichment = useEnrichment()
    const count = await enrichment.autoInspectDue()
    const created = calls.find((call) => call[0] === 'job:create')
    expect(created).toBeTruthy()
    expect(created[1].kind).toBe('inspect')
    expect([...created[1].bookmarkIds].sort()).toEqual(['a', 'b', 'd'])
    expect(count).toBe(3)
    // 已有同类作业在跑时不重复提交
    calls.length = 0
    await enrichment.autoInspectDue()
    expect(calls.some((call) => call[0] === 'job:create')).toBe(false)
  })
})

describe('测试隔离', () => {
  beforeEach(() => {
    delete globalThis.window
    delete globalThis.localStorage
  })
  it('环境已清理', () => {
    expect(globalThis.window).toBeUndefined()
  })
})
