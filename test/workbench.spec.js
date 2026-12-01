import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'

function seed(count) {
  const bm = useBookmarksStore()
  bm.bookmarks = Array.from({ length: count }, (_, i) => ({
    id: `bm-${i}`,
    url: `https://site${i % 120}.example.com/p/${i}`,
    title: `示例书签 ${i}`,
    description: '',
    categoryId: i % 3 === 0 ? 'cat-dev' : i % 3 === 1 ? 'cat-sub' : null,
    pinned: i % 2000 === 0,
    status: i % 50 === 0 ? 'dead' : 'ok',
    addedAt: i,
    openCount: i % 7,
    tags: i % 10 === 0 ? ['常用'] : [],
    recycled: false,
    archived: false
  }))
  bm.loaded = true
  return bm
}

function seedCategories() {
  const cats = useCategoriesStore()
  cats.categories = [
    { id: 'cat-dev', name: '开发', parentId: null, order: 0, color: '#3563ff' },
    { id: 'cat-sub', name: '前端', parentId: 'cat-dev', order: 1, color: '#10b981' },
    { id: 'cat-other', name: '其它', parentId: null, order: 2, color: '#64748b' }
  ]
  return cats
}

beforeEach(() => {
  setActivePinia(createPinia())
})

describe('workbench store', () => {
  it('万级/十万级数据的作用域过滤与排序保持在预算内', () => {
    seed(100_000)
    seedCategories()
    const wb = useWorkbenchStore()

    const start = performance.now()
    const visible = wb.visible
    const elapsed = performance.now() - start

    expect(visible.length).toBe(100_000)
    expect(visible[0].pinned).toBe(true)
    expect(elapsed).toBeLessThan(2000)
  })

  it('分类作用域包含整棵子树', () => {
    seed(9_000)
    seedCategories()
    const wb = useWorkbenchStore()

    wb.setCategory('cat-dev')
    // cat-dev + cat-sub 后代：i % 3 === 0 或 1 → 三分之二
    expect(wb.visible.length).toBe(6_000)

    wb.setCollection('dead')
    expect(wb.visible.every((b) => b.status === 'dead')).toBe(true)
  })

  it('快捷集合只统计活跃书签', () => {
    const bm = seed(10)
    seedCategories()
    bm.bookmarks.push({ id: 'bm-x', url: 'https://x.example', title: 'X', recycled: true, addedAt: 1 })
    bm.bookmarks.push({ id: 'bm-y', url: 'https://y.example', title: 'Y', archived: true, addedAt: 2 })
    const wb = useWorkbenchStore()
    expect(wb.counts.all).toBe(10)
    expect(wb.collection).toBe('all')
  })

  it('稍后阅读只包含显式标记的书签', () => {
    const bm = seed(10)
    seedCategories()
    bm.bookmarks[0].readStatus = 'reading'
    bm.bookmarks[1].readStatus = 'reading'
    bm.bookmarks[2].readStatus = 'done'
    const wb = useWorkbenchStore()

    expect(wb.counts.reading).toBe(2)
    wb.setCollection('reading')
    expect(wb.visible.map((b) => b.id).sort()).toEqual(['bm-0', 'bm-1'])
  })

  it('父文件夹计数递归汇总整棵子树且与 descendantIds 一致', () => {
    const bm = seed(0)
    const cats = useCategoriesStore()
    cats.categories = [
      { id: 'root', name: '根', parentId: null, order: 0 },
      { id: 'mid', name: '中层', parentId: 'root', order: 0 },
      { id: 'leaf', name: '叶子', parentId: 'mid', order: 0 },
      { id: 'empty-parent', name: '空父目录', parentId: null, order: 1 }
    ]
    bm.bookmarks = [
      { id: 'b-leaf-1', url: 'https://a.example', categoryId: 'leaf', addedAt: 1 },
      { id: 'b-leaf-2', url: 'https://b.example', categoryId: 'leaf', addedAt: 2 },
      { id: 'b-mid', url: 'https://c.example', categoryId: 'mid', addedAt: 3 },
      { id: 'b-root', url: 'https://d.example', categoryId: 'root', addedAt: 4 },
      { id: 'b-none', url: 'https://e.example', categoryId: null, addedAt: 5 },
      { id: 'b-recycled', url: 'https://f.example', categoryId: 'leaf', addedAt: 6, recycled: true }
    ]
    const wb = useWorkbenchStore()

    expect(wb.categoryCounts.root).toBe(4)
    expect(wb.categoryCounts.mid).toBe(3)
    expect(wb.categoryCounts.leaf).toBe(2)
    expect(wb.categoryCounts['empty-parent']).toBeUndefined()

    // 与点进去看到的 descendantIds 作用域数量完全一致
    for (const id of ['root', 'mid', 'leaf']) {
      const ids = cats.descendantIds(id)
      const expected = bm.bookmarks.filter(
        (b) => !b.recycled && !b.archived && ids.has(b.categoryId)
      ).length
      expect(wb.categoryCounts[id]).toBe(expected)
    }
  })

  it('键盘移动与范围选择稳定', () => {    seed(100)
    seedCategories()
    const wb = useWorkbenchStore()

    wb.selectOne('bm-10')
    expect(wb.activeId).toBe('bm-10')
    wb.move(1)
    expect(wb.activeId).not.toBe('bm-10')

    wb.selectOne('bm-10')
    wb.selectRange('bm-20')
    expect(wb.selectedIds.has('bm-10')).toBe(true)
    expect(wb.selectedIds.has('bm-20')).toBe(true)
    expect(wb.selectedIds.size).toBeGreaterThanOrEqual(2)

    wb.selectAll()
    expect(wb.selectedIds.size).toBe(wb.visible.length)
    wb.clearSelection()
    expect(wb.selectedIds.size).toBe(0)
  })
})
