/**
 * `stores/bookmarks.js` 数据完整性回归（阶段 2）。
 *
 * 覆盖：
 *  - 已加载状态下 load() 不得被 60 条首页覆盖
 *  - 启动缓存命中后仍能补齐全量
 *  - undo('moveBatch') 恢复旧分类映射
 *  - 写操作返回业务错误时不得改本地状态
 *  - 回收站/归档计数为 computed，随数组实时变化
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useBookmarksStore } from '../src/stores/bookmarks.js'

const mk = (id, patch = {}) => ({
  id,
  url: `https://example.com/${id}`,
  title: `标题 ${id}`,
  status: 'ok',
  tags: [],
  addedAt: Number(String(id).replace(/\D/g, '')) || 1,
  categoryId: null,
  recycled: false,
  archived: false,
  ...patch
})

function installApi({ all = [], page = null, invoke } = {}) {
  const calls = { list: 0, paged: 0, updateBatch: 0 }
  globalThis.window = {
    api: {
      invoke: async (channel, ...args) => {
        if (channel === 'bm:list') {
          calls.list += 1
          return all
        }
        if (channel === 'bm:updateBatch') {
          calls.updateBatch += 1
          if (invoke) return invoke(channel, ...args)
          return { changed: 1 }
        }
        if (invoke) return invoke(channel, ...args)
        if (channel === 'bm:update') return {}
        return {}
      },
      invokeTyped: async (command) => {
        if (command === 'get_bookmarks_paged') {
          calls.paged += 1
          return { items: page || [] }
        }
        return {}
      },
      on: () => () => {}
    },
    $toast: () => {}
  }
  globalThis.localStorage = {
    getItem: () => null,
    setItem: () => {},
    removeItem: () => {}
  }
  return calls
}

function boot() {
  setActivePinia(createPinia())
  return useBookmarksStore()
}

describe('bookmarks store · 数据完整性', () => {
  beforeEach(() => {
    delete globalThis.window
    delete globalThis.localStorage
  })

  it('已完整加载后再次 load() 不会被 60 条截断', async () => {
    const all = Array.from({ length: 120 }, (_, i) => mk(`b${i + 1}`))
    const calls = installApi({ all, page: all.slice(0, 60) })
    const bm = boot()
    bm.loaded = true
    bm.bootstrapped = false

    const result = await bm.load()
    expect(result).toHaveLength(120)
    expect(bm.bookmarks).toHaveLength(120)
    expect(calls.list).toBe(1)
    expect(calls.paged).toBe(0)
  })

  it('启动缓存命中时先渲染 60 条，空闲补齐全量', async () => {
    const all = Array.from({ length: 120 }, (_, i) => mk(`c${i + 1}`))
    installApi({ all, page: all.slice(0, 60) })
    const bm = boot()
    bm.loaded = true
    bm.bootstrapped = true

    await bm.load()
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(bm.bookmarks).toHaveLength(120)
  })

  it('undo() 支持 moveBatch 恢复旧分类映射', async () => {
    const calls = installApi({ all: [] })
    const bm = boot()
    bm.loaded = true
    bm.bookmarks = [mk('m1', { categoryId: null, manualCategoryId: null, manualSet: false })]

    const moved = await bm.moveBatchToCategory(['m1'], 'cat-target')
    expect(moved).toBe(1)
    expect(bm.getById('m1').categoryId).toBe('cat-target')
    expect(bm.undoStack.at(-1)?.type).toBe('moveBatch')

    await bm.undo()
    expect(calls.updateBatch).toBe(2)
    expect(bm.getById('m1').categoryId).toBeNull()
    expect(bm.getById('m1').manualSet).toBe(false)
  })

  it('归档失败时不得修改本地状态', async () => {
    installApi({ all: [], invoke: () => ({ error: 'db locked' }) })
    const bm = boot()
    bm.loaded = true
    bm.bookmarks = [mk('e1')]

    const ok = await bm.archive('e1')
    expect(ok).toBe(false)
    expect(bm.getById('e1').archived).toBe(false)
  })

  it('moveToCategory(..., { manual: false }) 不得锁定 manualSet', async () => {
    let payload = null
    installApi({
      all: [],
      invoke: (channel, id, data) => {
        if (channel === 'bm:update') {
          payload = data
          return { ...mk(id), ...data }
        }
        return {}
      }
    })
    const bm = boot()
    bm.loaded = true
    bm.bookmarks = [mk('auto1', { categoryId: null, manualCategoryId: null, manualSet: false })]
    const ok = await bm.moveToCategory('auto1', 'cat-auto', { manual: false })
    expect(ok).toBe(true)
    expect(payload?._isManual).toBe(false)
    expect(bm.getById('auto1').manualSet).toBe(false)
  })

  it('update(..., { isManual: true }) 透传 _isManual 供检视面板手动改分类', async () => {
    let payload = null
    installApi({
      all: [],
      invoke: (channel, id, data) => {
        if (channel === 'bm:update') {
          payload = data
          return { ...mk(id), ...data }
        }
        return {}
      }
    })
    const bm = boot()
    bm.loaded = true
    bm.bookmarks = [mk('ins1', { categoryId: null })]
    await bm.update('ins1', { categoryId: 'cat-manual' }, { isManual: true })
    expect(payload?._isManual).toBe(true)
  })

  it('回收/归档计数为 computed 并实时更新', () => {
    installApi({ all: [] })
    const bm = boot()
    bm.bookmarks = [mk('r1', { recycled: true }), mk('a1', { archived: true }), mk('n1')]
    expect(bm.recycledCount).toBe(1)
    expect(bm.archivedCount).toBe(1)
    bm.bookmarks.push(mk('r2', { recycled: true }))
    expect(bm.recycledCount).toBe(2)
  })
})
