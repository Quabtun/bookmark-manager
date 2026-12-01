/**
 * Prompt U4-F 前端回归：
 *  - Teleport 下拉面板向上翻转必须显式 top:auto
 *  - 视口轻检后点击升级 Geo/WHOIS 不被冷却阻塞；runtimeEpoch 隔离旧请求
 *  - 任务栏自动续跑只执行一次，手动暂停不被撤销；进度取当前任务
 *  - 浮层退场期间防重复关闭与 onCancel 单次通知
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { computeFixedPanelStyle } from '../src/utils/fixedPanel.js'
import { gridColumnCount } from '../src/utils/gridLayout.js'
import { jobPercentOf, runAutoResumeOnce } from '../src/utils/jobStatus.js'
import { canStartClose, clearClosing, markClosing, notifyCancelOnce } from '../src/utils/overlayClose.js'
import { resetEnrichmentRuntime, useEnrichment } from '../src/composables/useEnrichment.js'
import { useOverlay } from '../src/composables/useOverlay.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { applySiteInspection, publicIpOf } from '../src/utils/siteCard.js'

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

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

describe('fixedPanel · 向上翻转定位', () => {
  it('空间不足向上翻转时显式输出 top:auto 与 bottom', () => {
    const style = computeFixedPanelStyle(
      { left: 20, top: 600, bottom: 632, width: 200 },
      260,
      700
    )
    expect(style.top).toBe('auto')
    expect(style.bottom).toBe(`${700 - 600 + 4}px`)
    expect(style.left).toBe('20px')
    expect(style.width).toBe('200px')
  })

  it('向下展开时显式输出 bottom:auto，覆盖基础 top:calc(100%) 的残留', () => {
    const style = computeFixedPanelStyle(
      { left: 20, top: 100, bottom: 132, width: 200 },
      190,
      800
    )
    expect(style.bottom).toBe('auto')
    expect(style.top).toBe('136px')
  })

  it('上下空间都不足时优先向上翻转，避免面板落到视口外', () => {
    const style = computeFixedPanelStyle(
      { left: 0, top: 320, bottom: 352, width: 200 },
      400,
      500
    )
    expect(style.top).toBe('auto')
    expect(style.bottom).toBe(`${500 - 320 + 4}px`)
  })
})

describe('gridLayout · 显式 0 参数', () => {
  it('padding:0 必须生效而不是回退默认值', () => {
    expect(gridColumnCount(700)).toBe(2)
    expect(gridColumnCount(700, { padding: 0 })).toBe(3)
  })
})

describe('useEnrichment · 轻检后升级与代次隔离', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetEnrichmentRuntime()
  })

  it('视口轻检后点击卡片可绕过轻检冷却补拉 Geo/WHOIS', async () => {
    const calls = []
    installWindow(async (channel, url, id, options) => {
      if (channel !== 'site:inspect') return {}
      calls.push(options || {})
      return {
        status: 'ok',
        statusCode: 200,
        siteInfo: { siteName: 'Example' },
        geo: calls.length > 1 ? { country: '中国' } : undefined
      }
    })
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'b1', url: 'https://example.com', title: '示例', recycled: false, archived: false }
    ]
    const enrichment = useEnrichment()

    expect(enrichment.queueViewportInspect(bm.bookmarks[0])).toBe(true)
    await flush()
    expect(calls.length).toBe(1)
    expect(calls[0]).toMatchObject({ includeGeo: false, includeWhois: false })

    // 轻检冷却中，完整检仍必须放行（升级补 Geo/WHOIS）
    const upgraded = await enrichment.inspectBookmark(bm.getById('b1'), {
      includeGeo: true,
      includeWhois: true
    })
    expect(upgraded).not.toBeNull()
    expect(calls.length).toBe(2)
    expect(calls[1]).toMatchObject({ includeGeo: true, includeWhois: true })

    // 完整检自身冷却后，再点不应重复请求
    expect(
      await enrichment.inspectBookmark(bm.getById('b1'), { includeGeo: true, includeWhois: true })
    ).toBeNull()
    expect(calls.length).toBe(2)
  })

  it('resetEnrichmentRuntime 后旧请求不回写内存、不污染新环境冷却', async () => {
    let resolveFirst = null
    let calls = 0
    installWindow((channel) => {
      if (channel !== 'site:inspect') return Promise.resolve({})
      calls += 1
      if (calls > 1) {
        return Promise.resolve({ status: 'ok', statusCode: 200, siteInfo: { siteName: '新结果' } })
      }
      return new Promise((resolve) => {
        resolveFirst = resolve
      })
    })
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'stale', url: 'https://stale.example', title: '旧环境', recycled: false, archived: false }
    ]
    const enrichment = useEnrichment()
    expect(enrichment.queueViewportInspect(bm.bookmarks[0])).toBe(true)
    expect(calls).toBe(1)

    // 模拟切环境 / 切数据目录
    resetEnrichmentRuntime()
    resolveFirst({ status: 'ok', statusCode: 200, siteInfo: { siteName: '旧结果' } })
    await flush()
    expect(bm.getById('stale').siteInfo).toBeUndefined()

    // 新代次同一条可重新请求（旧 finally 不得写回 inflight / 冷却）
    await enrichment.inspectBookmark(bm.getById('stale'), { includeWhois: false, includeGeo: false })
    expect(calls).toBe(2)
  })
})

describe('jobStatus · 单次自动续跑与多任务进度', () => {
  it('首次加载自动续跑一次，用户手动暂停后不会被再次撤销', () => {
    const state = { tried: false, enabled: true }
    const jobs = [{ id: 'job-1', kind: 'inspect', status: 'paused' }]
    const resumed = []
    const resume = (id) => resumed.push(id)

    expect(runAutoResumeOnce(state, jobs, resume)?.id).toBe('job-1')
    expect(resumed).toEqual(['job-1'])

    // 用户主动暂停 -> status 回到 paused，组件不再有 watch，helper 也必须拒绝
    jobs[0].status = 'running'
    jobs[0].status = 'paused'
    expect(runAutoResumeOnce(state, jobs, resume)).toBeNull()
    expect(resumed).toEqual(['job-1'])
  })

  it('当前任务进度独立计算并夹紧到 0–100', () => {
    expect(jobPercentOf({ percent: 42 })).toBe(42)
    expect(jobPercentOf({ percent: 120 })).toBe(100)
    expect(jobPercentOf({ percent: -8 })).toBe(0)
    expect(jobPercentOf({ percent: 'x' })).toBe(0)
    expect(jobPercentOf(null)).toBe(0)
  })
})

describe('overlayClose · 退场保护与 onCancel 单次通知', () => {
  it('setClosable 可在导入进行中锁住浮层，结束后恢复', () => {
    const overlay = useOverlay()
    overlay.stack.value = []
    const id = overlay.open('importWizard', {})
    overlay.setClosable(id, false)
    expect(overlay.top.value?.closable).toBe(false)
    overlay.closeTop()
    expect(overlay.isOpen('importWizard')).toBe(true)
    overlay.setClosable(id, true)
    overlay.closeTop()
    expect(overlay.isOpen('importWizard')).toBe(false)
  })

  it('退场期间拒绝重复关闭，onCancel 只触发一次', () => {
    const cancel = vi.fn()
    const item = { id: 7, props: { onCancel: cancel } }
    let closing = new Set()
    expect(canStartClose(item, closing)).toBe(true)
    closing = markClosing(closing, item.id)
    expect(canStartClose(item, closing)).toBe(false)

    const notified = new Set()
    expect(notifyCancelOnce(item, notified)).toBe(true)
    expect(notifyCancelOnce(item, notified)).toBe(false)
    expect(cancel).toHaveBeenCalledTimes(1)

    closing = clearClosing(closing, item.id)
    expect(closing.has(item.id)).toBe(false)
  })
})

describe('siteCard · IPv6 过滤与 previewMeta 白名单', () => {
  it('只接受合法公网 IPv6，过滤链路本地 / 多播 / 非法字符', () => {
    expect(publicIpOf({ remoteIp: '2001:4860:4860::8888' })).toBe('2001:4860:4860::8888')
    expect(publicIpOf({ remoteIp: 'fe80::1' })).toBe('')
    expect(publicIpOf({ remoteIp: 'febf::1' })).toBe('')
    expect(publicIpOf({ remoteIp: 'ff02::1' })).toBe('')
    expect(publicIpOf({ remoteIp: 'fd00::1' })).toBe('')
    expect(publicIpOf({ remoteIp: 'not-an-ip' })).toBe('')
  })

  it('巡检补丁会同步 previewMeta 宽高与 fit', () => {
    const bookmark = { id: 'b1', url: 'https://example.com' }
    applySiteInspection(bookmark, { previewMeta: { width: 1200, height: 630, fit: 'cover' } })
    expect(bookmark.previewMeta).toEqual({ width: 1200, height: 630, fit: 'cover' })
  })
})
