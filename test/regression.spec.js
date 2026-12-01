import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { shouldStartIdleLock } from '../src/utils/lockGuard.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'

describe('锁屏空闲计时守卫', () => {
  it('启用 + 已设密码 + 解锁态才启动计时', () => {
    const config = { lockEnabled: true, lockPassword: 'salt:hash' }
    expect(shouldStartIdleLock(config, true)).toBe(true)
  })

  it('锁定态 / 未启用 / 未设密码都不启动计时', () => {
    expect(shouldStartIdleLock({ lockEnabled: true, lockPassword: 'salt:hash' }, false)).toBe(false)
    expect(shouldStartIdleLock({ lockEnabled: false, lockPassword: '' }, true)).toBe(false)
    expect(shouldStartIdleLock({ lockEnabled: true, lockPassword: '' }, true)).toBe(false)
    expect(shouldStartIdleLock(null, true)).toBe(false)
  })
})

describe('列表星标传递', () => {
  let calls = []

  beforeEach(() => {
    setActivePinia(createPinia())
    calls = []
    globalThis.window = {
      api: {
        invoke: async (channel, id, patch) => {
          calls.push({ channel, id, patch })
          return { id, ...(patch || {}) }
        },
        invokeTyped: async () => ({ items: [] })
      }
    }
  })

  afterEach(() => {
    delete globalThis.window
  })

  it('toggleStar 同时接受 id 与对象，且始终按 id 更新', async () => {
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'bm-1', url: 'https://a.example', title: 'A', pinned: false },
      { id: 'bm-2', url: 'https://b.example', title: 'B', pinned: false }
    ]
    bm.loaded = true
    const wb = useWorkbenchStore()

    await wb.toggleStar('bm-1')
    await wb.toggleStar({ id: 'bm-2' })

    expect(calls.map((call) => call.id)).toEqual(['bm-1', 'bm-2'])
    expect(calls.every((call) => call.channel === 'bm:update')).toBe(true)
    expect(calls[0].patch).toMatchObject({ pinned: true })
    expect(bm.bookmarks[0].pinned).toBe(true)
    expect(bm.bookmarks[1].pinned).toBe(true)
  })
})
