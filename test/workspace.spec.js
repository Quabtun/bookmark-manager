import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useWorkspaceStore } from '../src/stores/workspace.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { expandedFoldersKey } from '../src/utils/folderState.js'

function makeStorage() {
  const map = new Map()
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
    removeItem: (key) => map.delete(key),
    clear: () => map.clear()
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  const storage = makeStorage()
  globalThis.localStorage = storage
  globalThis.CustomEvent = class CustomEvent {
    constructor(type, options = {}) {
      this.type = type
      this.detail = options.detail
    }
  }
  globalThis.window = {
    localStorage: storage,
    dispatchEvent: vi.fn(),
    $toast: vi.fn(),
    api: {
      invoke: vi.fn((channel) => {
        const data = {
          'env:switch': { ok: true, env: { id: 'env-b', name: '学习环境' } },
          'env:list': {
            currentEnvId: 'env-b',
            environments: [
              { id: 'default', name: '默认环境', bookmarkCount: 10, categoryCount: 9 },
              { id: 'env-b', name: '学习环境', bookmarkCount: 2, categoryCount: 3 }
            ]
          },
          'bm:list': [{ id: 'bm-new', url: 'https://new.example', title: '新环境书签' }],
          'cat:list': [{ id: 'cat-new', name: '新环境分类', parentId: null }],
          'vault:status': { enabled: false, locked: false },
          'job:list': []
        }
        return Promise.resolve(data[channel] ?? {})
      }),
      invokeTyped: vi.fn(() => Promise.resolve({ items: [] }))
    }
  }
})

describe('workspace switch reset', () => {
  it('切换环境后清空旧视图、启动缓存与选中态，并加载目标环境数据', async () => {
    const workspace = useWorkspaceStore()
    const wb = useWorkbenchStore()
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()

    workspace.currentEnvId = 'default'
    workspace.environments = [
      { id: 'default', name: '默认环境' },
      { id: 'env-b', name: '学习环境' }
    ]
    bm.bookmarks = [{ id: 'old-bm', url: 'https://old.example', title: '旧书签' }]
    bm.loaded = true
    cats.categories = [{ id: 'old-cat', name: '旧分类', parentId: null }]
    cats.loaded = true
    wb.collection = 'dead'
    wb.categoryId = 'old-cat'
    wb.searchInput = '旧搜索'
    wb.searchQuery = '旧搜索'
    wb.includeTags = ['旧标签']
    wb.excludeTags = ['排除']
    wb.selectedIds = new Set(['old-bm'])
    wb.activeId = 'old-bm'
    wb.dragPayload = { type: 'bookmark', ids: ['old-bm'] }

    localStorage.setItem('bm.bootstrap.v1', JSON.stringify({ items: [{ id: 'old-bm' }] }))
    localStorage.setItem('bm.categories.bootstrap.v1', JSON.stringify([{ id: 'old-cat' }]))
    localStorage.setItem('wb.expandedFolders', JSON.stringify(['old-cat']))
    localStorage.setItem(expandedFoldersKey('env-b'), JSON.stringify(['cat-new']))

    const ok = await workspace.switchTo('env-b')
    expect(ok).toBe(true)
    expect(workspace.currentEnvId).toBe('env-b')
    expect(workspace.currentName).toBe('学习环境')

    // 视图作用域被完全重置
    expect(wb.collection).toBe('all')
    expect(wb.categoryId).toBeNull()
    expect(wb.searchInput).toBe('')
    expect(wb.searchQuery).toBe('')
    expect(wb.includeTags).toEqual([])
    expect(wb.excludeTags).toEqual([])
    expect(wb.selectedIds.size).toBe(0)
    expect(wb.activeId).toBeNull()
    expect(wb.dragPayload).toBeNull()

    // 启动缓存不得残留旧环境数据（加载完成后只允许新环境缓存）
    const boot = JSON.parse(localStorage.getItem('bm.bootstrap.v1') || '{"items":[]}')
    expect(boot.items.some((item) => item.id === 'old-bm')).toBe(false)
    const catBoot = JSON.parse(localStorage.getItem('bm.categories.bootstrap.v1') || '[]')
    expect(catBoot.some((item) => item.id === 'old-cat')).toBe(false)
    expect(localStorage.getItem('wb.expandedFolders')).toBeNull()

    // 目标环境数据已加载
    expect(bm.bookmarks.map((b) => b.id)).toEqual(['bm-new'])
    expect(cats.categories.map((c) => c.id)).toEqual(['cat-new'])
    expect(window.dispatchEvent).toHaveBeenCalled()
  })

  it('展开态按环境使用独立 key，互不覆盖', () => {
    expect(expandedFoldersKey('default')).toBe('wb.expandedFolders.default')
    expect(expandedFoldersKey('env-work')).toBe('wb.expandedFolders.env-work')
    expect(expandedFoldersKey('default')).not.toBe(expandedFoldersKey('env-work'))
  })
})
