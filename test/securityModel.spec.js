/**
 * Prompt SEC-2 前端数据层：
 * - security 白名单合并；
 * - securityModel 纯文本归一化、信任降噪与情报来源派生；
 * - settings.security 默认结构与 job 类型名称。
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import {
  applySiteInspection,
  securityModel,
  siteCardModel,
  SITE_INSPECT_FIELDS
} from '../src/utils/siteCard.js'
import { useSettingsStore } from '../src/stores/settings.js'
import { useJobsStore } from '../src/stores/jobs.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'

function installWindow() {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  globalThis.window = {
    api: { invoke: async () => ({}), on: () => () => {} },
    $toast: () => {},
    matchMedia: () => ({
      matches: false,
      addEventListener: () => {},
      removeEventListener: () => {}
    }),
    dispatchEvent: () => {}
  }
}

const dangerBookmark = {
  id: 'bm-danger',
  url: 'https://login.evil.xyz/account',
  security: {
    level: 'danger',
    score: 95,
    categories: ['intel', 'phishing'],
    summary: '疑似钓鱼网站：命中 OpenPhish 钓鱼情报库',
    checkedAt: 1_800_000_000_000,
    trusted: false,
    signals: [
      {
        code: 'INTEL_OPENPHISH_URL',
        category: 'intel',
        severity: 'critical',
        weight: 90,
        message: '命中 OpenPhish 钓鱼情报库'
      },
      {
        code: 'CLOUD_VIRUSTOTAL',
        category: 'intel',
        severity: 'critical',
        weight: 95,
        message: 'VirusTotal 2 家引擎判定为恶意'
      },
      {
        code: 'BRAND_SUBDOMAIN_SPOOF',
        category: 'phishing',
        severity: 'high',
        weight: 45,
        message: '在非官方域名中冒用「PayPal」品牌'
      }
    ]
  }
}

describe('securityModel · 安全报告归一化', () => {
  it('danger 报告输出风险标记、纯文本 signals 与情报来源', () => {
    const model = securityModel(dangerBookmark)
    expect(model.level).toBe('danger')
    expect(model.effectiveLevel).toBe('danger')
    expect(model.score).toBe(95)
    expect(model.isDanger).toBe(true)
    expect(model.isRisky).toBe(true)
    expect(model.label).toBe('高危')
    expect(model.checkedAt).toBe(1_800_000_000_000)
    expect(model.feedsMatched).toContain('OpenPhish')
    expect(model.cloudMatched).toContain('VirusTotal')
    expect(model.signals[0]).toMatchObject({
      code: 'INTEL_OPENPHISH_URL',
      title: '命中 OpenPhish 钓鱼情报库',
      detail: '命中 OpenPhish 钓鱼情报库'
    })
    expect(typeof model.signals[0].title).toBe('string')
  })

  it('单条 trusted 保留原始等级与 signals，但 effectiveLevel 降噪为 trusted', () => {
    const model = securityModel({
      ...dangerBookmark,
      security: { ...dangerBookmark.security, trusted: true }
    })
    expect(model.level).toBe('danger')
    expect(model.effectiveLevel).toBe('trusted')
    expect(model.trusted).toBe(true)
    expect(model.isRisky).toBe(false)
    expect(model.isDanger).toBe(false)
    expect(model.label).toBe('已信任')
    expect(model.signals).toHaveLength(3)
  })

  it('全局 trustedDomains 按宿主后缀命中并降噪', () => {
    const model = securityModel(dangerBookmark, ['evil.xyz'])
    expect(model.trusted).toBe(true)
    expect(model.effectiveLevel).toBe('trusted')
    expect(model.isRisky).toBe(false)
    expect(model.level).toBe('danger')
    expect(securityModel(dangerBookmark, ['other.example']).isRisky).toBe(true)
  })

  it('safe / 无报告分别输出「安全」与「未检测」，且不误报警', () => {
    const safe = securityModel({
      url: 'https://example.com',
      security: { level: 'safe', score: 0, summary: '未发现明显钓鱼、病毒或恶意行为风险' }
    })
    expect(safe.effectiveLevel).toBe('safe')
    expect(safe.isRisky).toBe(false)
    expect(safe.label).toBe('安全')

    const empty = securityModel({ url: 'https://example.com' })
    expect(empty.level).toBe('unknown')
    expect(empty.effectiveLevel).toBe('unknown')
    expect(empty.isRisky).toBe(false)
    expect(empty.label).toBe('未检测')
  })
})

describe('security 字段接入站点名片与巡检白名单', () => {
  it('SITE_INSPECT_FIELDS 含 security，事件补丁会合并进内存书签', () => {
    expect(SITE_INSPECT_FIELDS).toContain('security')
    const bookmark = { id: 'b1', url: 'https://example.com' }
    applySiteInspection(bookmark, { security: dangerBookmark.security })
    expect(bookmark.security.level).toBe('danger')
  })

  it('siteCardModel 暴露 security 模型', () => {
    const card = siteCardModel(dangerBookmark)
    expect(card.security.effectiveLevel).toBe('danger')
    expect(card.security.feedsMatched).toContain('OpenPhish')
  })
})

describe('设置与任务默认值', () => {
  beforeEach(() => {
    installWindow()
    setActivePinia(createPinia())
  })

  it('defaultSettings 包含完整 security 配置', () => {
    const settings = useSettingsStore()
    expect(settings.settings.security).toMatchObject({
      enabled: true,
      blockOnOpen: true,
      warnOnCaution: false,
      enableLocalFeeds: true,
      enableSafeBrowsing: false,
      enableVirusTotal: false,
      trustedDomains: []
    })
  })

  it('security 任务有清晰展示名称', () => {
    const jobs = useJobsStore()
    expect(jobs.labelOf('security')).toBe('站点安全扫描')
  })

  it('旧库只写入 trustedDomains 时，load 仍补齐默认开关', async () => {
    const settings = useSettingsStore()
    window.api.invoke = async (channel) =>
      channel === 'settings:get' ? { security: { trustedDomains: ['evil.xyz'] } } : {}
    await settings.load()
    expect(settings.settings.security.enabled).toBe(true)
    expect(settings.settings.security.blockOnOpen).toBe(true)
    expect(settings.settings.security.trustedDomains).toEqual(['evil.xyz'])
  })
})

describe('安全风险智能视图', () => {
  beforeEach(() => {
    installWindow()
    setActivePinia(createPinia())
  })

  it('只聚合非信任的 danger / caution，信任域名与安全书签不出现', () => {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'd1', url: 'https://login.evil.xyz/a', title: 'D', security: { level: 'danger' } },
      { id: 'c1', url: 'https://caution.example.com/b', title: 'C', security: { level: 'caution' } },
      { id: 's1', url: 'https://safe.example.com/c', title: 'S', security: { level: 'safe' } },
      { id: 't1', url: 'https://trusted.example.com/d', title: 'T', security: { level: 'danger', trusted: true } },
      { id: 'x1', url: 'https://other.example.com/e', title: 'X' }
    ]
    const wb = useWorkbenchStore()
    expect(wb.counts.risky).toBe(2)

    wb.setCollection('risky')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['c1', 'd1'])

    // 全局信任域名同样降噪
    const settings = useSettingsStore()
    settings.settings.security.trustedDomains = ['evil.xyz']
    expect(wb.counts.risky).toBe(1)
    expect(wb.visible.map((b) => b.id)).toEqual(['c1'])
  })
})
