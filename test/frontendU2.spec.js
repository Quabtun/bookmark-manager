/**
 * Prompt U2 前端回归：
 *  - GeoIP 中文归一化与短标签（不含 ISP）
 *  - 公网 IP 过滤（回环 / 私网 / Fake-IP）
 *  - 网格列数计算不溢出
 *  - useEnrichment 跨组件实例共享单例队列（并发上限 2）
 *  - 自动分类不得污染手动标记
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { geoLabelOf, normalizeCountry, publicIpOf, siteCardModel } from '../src/utils/siteCard.js'
import { gridColumnCount } from '../src/utils/gridLayout.js'
import { resetEnrichmentRuntime, useEnrichment } from '../src/composables/useEnrichment.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'

function installWindow(invoke) {
  globalThis.localStorage = {
    getItem: () => null,
    setItem: () => {},
    removeItem: () => {}
  }
  globalThis.window = {
    api: {
      invoke: invoke || (async () => ({})),
      invokeTyped: async () => ({}),
      on: () => () => {}
    },
    $toast: () => {},
    dispatchEvent: () => {}
  }
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

describe('siteCard · 国家中文化与短 Geo', () => {
  it('常见国家码 / 英文国家名归一化为中文', () => {
    expect(normalizeCountry('China', 'CN')).toBe('中国')
    expect(normalizeCountry('', 'CN')).toBe('中国')
    expect(normalizeCountry('United States', 'US')).toBe('美国')
    expect(normalizeCountry('Japan', 'JP')).toBe('日本')
    expect(normalizeCountry('Singapore', 'SG')).toBe('新加坡')
    expect(normalizeCountry('', 'HK')).toBe('中国香港')
    expect(normalizeCountry('', 'TW')).toBe('中国台湾')
    expect(normalizeCountry('中国', '')).toBe('中国')
    expect(normalizeCountry('北京', '')).toBe('北京')
  })

  it('短标签只保留国家 · 城市，绝不拼接 ISP', () => {
    const label = geoLabelOf({
      geo: {
        country: 'China',
        countryCode: 'CN',
        region: 'Beijing',
        city: '北京',
        isp: 'China Telecommunications',
        asn: 'AS4134'
      }
    })
    expect(label).toBe('中国 · 北京')
    expect(label).not.toContain('Telecommunications')
    expect(label).not.toContain('AS4134')
  })

  it('国家与城市同名时不重复，缺城市时回退地区', () => {
    expect(geoLabelOf({ geo: { country: 'Singapore', city: 'Singapore' } })).toBe('新加坡')
    expect(geoLabelOf({ geo: { country: 'United States', region: 'California' } })).toBe('美国 · California')
    expect(geoLabelOf({})).toBe('')
  })

  it('站点名片模型带上完整 tooltip 与公网 IP', () => {
    const model = siteCardModel({
      url: 'https://example.com',
      remoteIp: '8.8.8.8',
      geo: { country: 'United States', city: 'Mountain View', isp: 'Google LLC', asn: 'AS15169' }
    })
    expect(model.geoLabel).toBe('美国 · Mountain View')
    expect(model.geoTitle).toContain('Google LLC')
    expect(model.publicIp).toBe('8.8.8.8')
  })
})

describe('siteCard · 公网 IP 过滤', () => {
  it('回环 / 私网 / 链路本地 / Fake-IP 全部过滤', () => {
    const cases = [
      { remoteIp: '127.0.0.1', geo: { ip: '8.8.4.4' } },
      { remoteIp: '192.168.1.5', geo: { ip: '1.1.1.1' } },
      { remoteIp: '10.0.0.2', geo: { ip: '9.9.9.9' } },
      { remoteIp: '172.20.1.1', geo: { ip: '208.67.222.222' } },
      { remoteIp: '198.18.0.7', geo: { ip: '114.114.114.114' } },
      { remoteIp: '::1', geo: { ip: '223.5.5.5' } }
    ]
    for (const bookmark of cases) {
      expect(publicIpOf(bookmark)).not.toMatch(/^(127\.|192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.|198\.1[89]\.|::1)/)
    }
    expect(publicIpOf({ remoteIp: '127.0.0.1', geo: { ip: '8.8.4.4' } })).toBe('8.8.4.4')
  })

  it('全部为非公网时返回空字符串，绝不显示 127.0.0.1', () => {
    expect(publicIpOf({ remoteIp: '127.0.0.1', geo: { ip: 'localhost' } })).toBe('')
    expect(publicIpOf({ geo: { ip: '198.18.0.7' } })).toBe('')
    expect(publicIpOf({})).toBe('')
  })

  it('正常公网 IP 原样返回', () => {
    expect(publicIpOf({ remoteIp: '117.72.180.3' })).toBe('117.72.180.3')
    expect(publicIpOf({ geo: { ip: '8.8.8.8' } })).toBe('8.8.8.8')
  })
})

describe('gridLayout · 弹性网格列数', () => {
  it('1280px 开检视栏（718 clientWidth）排 3 列', () => {
    expect(gridColumnCount(718)).toBe(3)
    expect(gridColumnCount(720)).toBe(3)
  })

  it('宽屏与极窄屏边界', () => {
    expect(gridColumnCount(960)).toBe(4)
    expect(gridColumnCount(200)).toBe(1)
    expect(gridColumnCount(0)).toBe(1)
  })

  it('任意宽度下列宽总和不超过可用净宽，永不右溢', () => {
    for (const width of [320, 480, 694, 718, 960, 1280, 1920]) {
      const columns = gridColumnCount(width)
      const usable = Math.max(220, width - 24)
      const total = columns * 220 + (columns - 1) * 12
      expect(total).toBeLessThanOrEqual(usable)
    }
  })
})

describe('useEnrichment · 跨实例单例队列', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetEnrichmentRuntime()
  })

  it('多个组件实例共享队列，视口轻检并发不超过 2', async () => {
    let active = 0
    let maxActive = 0
    let calls = 0
    const resolvers = []
    installWindow((channel) => {
      if (channel !== 'site:inspect') return Promise.resolve({})
      calls += 1
      active += 1
      maxActive = Math.max(maxActive, active)
      return new Promise((resolve) => {
        resolvers.push(() => {
          active -= 1
          resolve({ status: 'ok', statusCode: 200, siteInfo: { siteName: 'Example' } })
        })
      })
    })

    const bm = useBookmarksStore()
    bm.bookmarks = [1, 2, 3, 4].map((i) => ({
      id: `b${i}`,
      url: `https://example.com/${i}`,
      title: `站点 ${i}`,
      recycled: false,
      archived: false
    }))

    const first = useEnrichment()
    const second = useEnrichment()
    first.queueViewportInspect(bm.bookmarks[0])
    second.queueViewportInspect(bm.bookmarks[1])
    first.queueViewportInspect(bm.bookmarks[2])
    second.queueViewportInspect(bm.bookmarks[3])

    expect(calls).toBe(2)
    expect(maxActive).toBe(2)

    for (let i = 0; i < 12 && (calls < 4 || resolvers.length); i += 1) {
      const next = resolvers.shift()
      if (next) next()
      await flush()
    }

    expect(calls).toBe(4)
    expect(maxActive).toBe(2)
    expect(active).toBe(0)
  })

  it('同一 id 在多实例间只请求一次（冷却表共享）', async () => {
    let calls = 0
    installWindow(async (channel) => {
      if (channel === 'site:inspect') {
        calls += 1
        return { status: 'ok', statusCode: 200, siteInfo: { siteName: 'OnlyOnce' } }
      }
      return {}
    })
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'same', url: 'https://example.com/same', title: '同一条', recycled: false, archived: false }]
    const first = useEnrichment()
    const second = useEnrichment()
    await first.inspectBookmark(bm.bookmarks[0], { force: false })
    await second.inspectBookmark(bm.bookmarks[0], { force: false })
    expect(calls).toBe(1)
  })
})

describe('bookmarks store · 自动分类不污染手动标记', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    installWindow()
  })

  it('manual:false 只更新分类归属', async () => {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      {
        id: 'a',
        url: 'https://example.com/a',
        title: 'A',
        categoryId: null,
        manualCategoryId: null,
        manualSet: false,
        tags: [],
        recycled: false,
        archived: false
      }
    ]

    expect(await bm.moveToCategory('a', 'cat-auto', { manual: false })).toBe(true)
    expect(bm.getById('a').categoryId).toBe('cat-auto')
    expect(bm.getById('a').manualSet).toBe(false)
    expect(bm.getById('a').manualCategoryId).toBe(null)

    await bm.moveBatchToCategory(['a'], 'cat-auto-2', { manual: false })
    expect(bm.getById('a').categoryId).toBe('cat-auto-2')
    expect(bm.getById('a').manualSet).toBe(false)
    expect(bm.getById('a').manualCategoryId).toBe(null)
  })

  it('manual:true（默认）写入手动标记', async () => {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      {
        id: 'b',
        url: 'https://example.com/b',
        title: 'B',
        categoryId: 'old',
        manualCategoryId: null,
        manualSet: false,
        tags: [],
        recycled: false,
        archived: false
      }
    ]
    await bm.moveToCategory('b', 'cat-manual')
    expect(bm.getById('b').categoryId).toBe('cat-manual')
    expect(bm.getById('b').manualCategoryId).toBe('cat-manual')
    expect(bm.getById('b').manualSet).toBe(true)
  })
})
