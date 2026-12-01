/**
 * Prompt S-FIX 前端回归：
 * - `jobs.create` 必须自动 init、取消隐藏并聚焦新任务，失败时不得假报成功；
 * - `activeJobs` 必须包含 pending，否则刚提交的任务在状态栏看不到；
 * - `settings.save` 失败必须回滚内存（明文云 Key / 主题都不能残留）；
 * - 批量安全扫描空列表不做无意义提交。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useJobsStore } from '../src/stores/jobs.js'
import { useSettingsStore } from '../src/stores/settings.js'
import { securityScanOptionsForRisky } from '../src/utils/securityScan.js'

function installWindow({ invoke } = {}) {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  const classes = new Set()
  globalThis.document = {
    documentElement: {
      classList: {
        add: (...names) => names.forEach((n) => classes.add(n)),
        remove: (...names) => names.forEach((n) => classes.delete(n)),
        contains: (n) => classes.has(n)
      },
      dataset: {},
      style: { setProperty: () => {} }
    },
    body: { style: {} }
  }
  const listeners = []
  const invokeFn = vi.fn(invoke || (async () => ({ ok: true })))
  globalThis.window = {
    api: {
      invoke: invokeFn,
      on: (channel, handler) => {
        listeners.push({ channel, handler })
        return () => {}
      }
    },
    $toast: vi.fn(),
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    dispatchEvent: () => {},
    addEventListener: () => {},
    removeEventListener: () => {}
  }
  return { invoke: invokeFn, listeners, classes }
}

beforeEach(() => {
  setActivePinia(createPinia())
})

describe('jobs.create 可视化反馈', () => {
  it('创建前自动 init，成功后取消隐藏并聚焦新任务', async () => {
    const { invoke, listeners } = installWindow({
      invoke: async (channel) => {
        if (channel === 'job:list') return []
        if (channel === 'job:create') {
          return { id: 'job-1', kind: 'security', status: 'pending', total: 3, percent: 0 }
        }
        return {}
      }
    })
    const jobs = useJobsStore()
    jobs.hidden = true

    const created = await jobs.create('security', { all: true })

    expect(created?.id).toBe('job-1')
    // 事件订阅必须已就绪：否则早期进度 / 完成事件全部丢失
    expect(listeners.some((item) => item.channel === 'job:update')).toBe(true)
    expect(invoke.mock.calls.some(([c]) => c === 'job:list')).toBe(true)
    expect(jobs.hidden).toBe(false)
    expect(jobs.lastCreatedId).toBe('job-1')
    // pending 也必须算活跃任务，否则状态栏直接空白
    expect(jobs.activeJobs.map((item) => item.id)).toEqual(['job-1'])
  })

  it('后端拒绝时不返回任务，也不改隐藏状态', async () => {
    const toasts = []
    installWindow({
      invoke: async (channel) => {
        if (channel === 'job:list') return []
        if (channel === 'job:create') {
          return { error: '站点安全检测已在设置中关闭，请先开启' }
        }
        return {}
      }
    })
    globalThis.window.$toast = (message, type) => toasts.push({ message, type })
    const jobs = useJobsStore()
    jobs.hidden = true

    const created = await jobs.create('security', { all: true })

    expect(created).toBeNull()
    expect(jobs.lastCreatedId).toBe('')
    expect(jobs.hidden).toBe(true)
    expect(toasts.some((item) => item.type === 'error')).toBe(true)
  })
})

describe('securityScanRisky 空列表回退全库扫描', () => {
  it('风险列表为空时回退 all:true，绝不静默无反应', () => {
    expect(securityScanOptionsForRisky([])).toEqual({ all: true })
    expect(securityScanOptionsForRisky(null)).toEqual({ all: true })
    expect(securityScanOptionsForRisky(undefined)).toEqual({ all: true })
    // 全是空 id 也视为空列表
    expect(securityScanOptionsForRisky(['', null])).toEqual({ all: true })
  })

  it('有风险条目时只复扫这些 id，并去重', () => {
    expect(securityScanOptionsForRisky(['a', 'b'])).toEqual({ bookmarkIds: ['a', 'b'] })
    expect(securityScanOptionsForRisky(['a', 'a', 'b'])).toEqual({ bookmarkIds: ['a', 'b'] })
  })
})

describe('settings.save 失败回滚', () => {
  it('保存失败时明文云 Key 与主题都回滚到旧值', async () => {
    installWindow({
      invoke: async (channel) => {
        if (channel === 'settings:save') return { error: '磁盘只读' }
        return {}
      }
    })
    const settings = useSettingsStore()
    settings.loaded = true
    settings.settings = {
      ...settings.settings,
      theme: 'light',
      security: {
        ...(settings.settings.security || {}),
        enabled: true,
        safeBrowsingKey: ''
      }
    }

    const ok = await settings.save({
      theme: 'dark',
      security: { ...settings.settings.security, safeBrowsingKey: 'plain-secret' }
    })

    expect(ok).toBe(false)
    expect(settings.settings.theme).toBe('light')
    expect(settings.settings.security.safeBrowsingKey).toBe('')
    expect(JSON.stringify(settings.settings)).not.toContain('plain-secret')
  })

  it('保存成功时新值生效', async () => {
    installWindow({ invoke: async () => ({ ok: true }) })
    const settings = useSettingsStore()
    settings.loaded = true
    settings.settings = { ...settings.settings, theme: 'light' }
    const ok = await settings.save({ theme: 'dark' })
    expect(ok).toBe(true)
    expect(settings.settings.theme).toBe('dark')
  })
})
