/**
 * `stores/bookmarks.js` 按窗过滤 / 排序 / 分页的单元测试（P2-05）。
 *
 * 覆盖：
 *  - 左右窗互不干扰（引用稳定 + 内容隔离）
 *  - setPaneSort 的方向翻转、显式 order 幂等、白名单拦截
 *  - 分页按窗隔离（P2-01）
 *  - `smart:` 前缀走 smartFolderResults
 *  - 按窗多选 API 互不串选（P1-07）
 */
import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { useSettingsStore } from '../src/stores/settings.js'
import { useViewStateStore } from '../src/stores/viewState.js'

/** 构造测试书签 */
function mk(id, patch = {}) {
  return {
    id,
    url: `https://example.com/${id}`,
    title: `标题 ${id}`,
    status: 'ok',
    readStatus: 'unread',
    tags: [],
    addedAt: Number(String(id).replace(/\D/g, '')) || 0,
    openCount: 0,
    lastOpenedAt: 0,
    order: 0,
    categoryId: null,
    ...patch
  }
}

const ids = (list) => list.map((b) => b.id)

/**
 * 播种：一条 seeded 分类 + 一个 grade3 分类下的书签。
 * @param {ReturnType<typeof useBookmarksStore>} bm
 */
function seed(bm, cats, viewState) {
  cats.categories = [
    { id: 'c1', name: '工作', parentId: null, tags: [], origin: 'manual' },
    { id: 'c2', name: '生活', parentId: null, tags: [], origin: 'manual' }
  ]
  bm.bookmarks = [
    mk('1', { categoryId: 'c1', status: 'ok', readStatus: 'unread', tags: ['work'] }),
    mk('2', { categoryId: 'c1', status: 'dead', readStatus: 'done', tags: ['work'] }),
    mk('3', { categoryId: 'c2', status: 'ok', readStatus: 'reading', tags: ['life'] }),
    mk('4', { status: 'warn', readStatus: 'unread', tags: [] })
  ]
  viewState.organizer.leftSelectedKey = 'unclassified'  // 左窗：未分类（只有 #4）
  viewState.organizer.rightSelectedKey = 'c1'           // 右窗：工作（#1 #2）
  return true
}

describe('bookmarks store · 按窗隔离（单一数据源）', () => {
  let bm
  let cats
  let viewState

  beforeEach(() => {
    setActivePinia(createPinia())
    bm = useBookmarksStore()
    cats = useCategoriesStore()
    viewState = useViewStateStore()
    useSettingsStore()
    seed(bm, cats, viewState)
  })

  it('左窗默认只含未分类书签，右窗只含选中分类书签', () => {
    expect(ids(bm.filteredFor('left'))).toEqual(['4'])
    expect(ids(bm.filteredFor('right')).sort()).toEqual(['1', '2'])
  })

  it('左窗输入搜索词不会让右窗结果数组引用变化（互不干扰）', async () => {
    const rightBefore = bm.filteredFor('right')
    bm.getPane('left').searchQuery = '标题 4'
    await nextTick()
    const rightAfter = bm.filteredFor('right')
    expect(rightAfter).toBe(rightBefore)          // 引用不变 → 右窗零重算
    expect(ids(bm.filteredFor('left'))).toEqual(['4'])
    expect(ids(rightAfter).sort()).toEqual(['1', '2'])
  })

  it('左右窗可设不同 statusFilter 且互不覆盖', () => {
    bm.getPane('left').statusFilter = 'dead'
    bm.getPane('right').statusFilter = 'ok'
    expect(bm.filteredFor('left')).toEqual([])          // 未分类里没有 dead
    expect(ids(bm.filteredFor('right'))).toEqual(['1']) // 工作里的 ok
  })

  it('回收站 / 归档书签不进入任何窗', () => {
    bm.bookmarks = [...bm.bookmarks, mk('9', { categoryId: 'c1', recycled: true }), mk('10', { categoryId: 'c1', archived: true })]
    expect(ids(bm.filteredFor('right')).sort()).toEqual(['1', '2'])
  })
})

describe('bookmarks store · setPaneSort', () => {
  let bm

  beforeEach(() => {
    setActivePinia(createPinia())
    bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const viewState = useViewStateStore()
    useSettingsStore()
    seed(bm, cats, viewState)
  })

  it('同字段重复调用 → 方向翻转', () => {
    bm.setPaneSort('right', 'addedAt')
    const first = bm.getPane('right').sortOrder
    bm.setPaneSort('right', 'addedAt')
    const second = bm.getPane('right').sortOrder
    expect(first).not.toBe(second)
    expect(['asc', 'desc']).toContain(second)
  })

  it('显式指定 order → 幂等，不翻转', () => {
    bm.setPaneSort('right', 'title', 'desc')
    expect(bm.getPane('right').sortBy).toBe('title')
    expect(bm.getPane('right').sortOrder).toBe('desc')
    bm.setPaneSort('right', 'title', 'desc')
    expect(bm.getPane('right').sortOrder).toBe('desc')
  })

  it('换字段 → 使用该字段的默认方向', () => {
    bm.setPaneSort('right', 'title')
    expect(bm.getPane('right').sortBy).toBe('title')
    expect(bm.getPane('right').sortOrder).toBe('asc')
  })

  it('白名单拦截复合值与 manual：回落 addedAt，sortBy 保持合法', () => {
    bm.setPaneSort('right', 'addedAt', 'desc')
    bm.setPaneSort('right', 'title-desc')
    expect(bm.getPane('right').sortBy).toBe('addedAt')

    bm.setPaneSort('right', 'manual')
    expect(bm.getPane('right').sortBy).toBe('addedAt')

    expect(bm.SORT_FIELDS).toContain(bm.getPane('right').sortBy)
  })

  it('排序真的改变了渲染顺序', () => {
    bm.getPane('right').categoryId = null
    bm.bookmarks = [mk('1', { categoryId: 'c1', title: 'A' }), mk('2', { categoryId: 'c1', title: 'B' })]
    bm.setPaneSort('right', 'title', 'asc')
    expect(ids(bm.filteredFor('right'))).toEqual(['1', '2'])
    bm.setPaneSort('right', 'title', 'desc')
    expect(ids(bm.filteredFor('right'))).toEqual(['2', '1'])
  })

  it('左右窗排序互不影响', () => {
    bm.setPaneSort('left', 'title', 'asc')
    bm.setPaneSort('right', 'addedAt', 'desc')
    expect(bm.leftPane.sortBy).toBe('title')
    expect(bm.rightPane.sortBy).toBe('addedAt')
  })
})

describe('bookmarks store · 分页按窗隔离（P2-01）', () => {
  it('左窗翻页后右窗页码仍为 1', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const viewState = useViewStateStore()
    useSettingsStore()

    cats.categories = [{ id: 'c1', name: '工作', parentId: null, tags: [] }]
    const many = Array.from({ length: 130 }, (_, i) => mk(String(i + 1), { categoryId: i < 100 ? 'c1' : null }))
    bm.bookmarks = many
    viewState.organizer.leftSelectedKey = 'all'   // 左窗：全部 130 条 → 3 页
    viewState.organizer.rightSelectedKey = 'c1'   // 右窗：100 条 → 2 页

    bm.setPanePage('left', 3)
    expect(bm.pageInfoFor('left').page).toBe(3)
    expect(bm.pagedFor('left')).toHaveLength(10)
    expect(bm.pageInfoFor('right').page).toBe(1)
    expect(bm.pagedFor('right')).toHaveLength(60)
    expect(bm.pageInfoFor('right').total).toBe(100)
  })

  it('resetPaneFilters 清空一窗筛选且不影响另一窗', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const viewState = useViewStateStore()
    useSettingsStore()
    seed(bm, cats, viewState)

    bm.getPane('left').searchQuery = 'abc'
    bm.getPane('right').statusFilter = 'dead'
    bm.resetPaneFilters('left')

    expect(bm.getPane('left').searchQuery).toBe('')
    expect(bm.getPane('right').statusFilter).toBe('dead')
  })
})

describe('bookmarks store · 智能文件夹 smart: 前缀', () => {
  it('selectedKey 为 smart: 时基础集合来自 smartFolderResults', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const viewState = useViewStateStore()
    const settings = useSettingsStore()
    seed(bm, cats, viewState)

    settings.settings.smartFolders = [
      { id: 'sf-1', name: '死链', query: '', statusFilter: 'dead', tagFilter: '', domainFilter: '', dateFrom: '', dateTo: '', readFilter: '', categoryKey: 'all' }
    ]
    viewState.organizer.rightSelectedKey = 'smart:sf-1'

    expect(ids(bm.filteredFor('right'))).toEqual(['2'])
    expect(ids(bm.smartFolderResults('sf-1'))).toEqual(['2'])
    expect(bm.smartFolderResults('sf-404')).toEqual([])
  })

  it('智能文件夹结果仍会叠加当前窗筛选', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const viewState = useViewStateStore()
    const settings = useSettingsStore()
    seed(bm, cats, viewState)

    settings.settings.smartFolders = [
      { id: 'sf-2', name: '工作区', query: '', statusFilter: 'all', tagFilter: 'work', domainFilter: '', dateFrom: '', dateTo: '', readFilter: '', categoryKey: 'all' }
    ]
    viewState.organizer.rightSelectedKey = 'smart:sf-2'
    bm.getPane('right').statusFilter = 'dead'

    expect(ids(bm.filteredFor('right'))).toEqual(['2'])
  })
})

describe('bookmarks store · 按窗多选（P1-07）', () => {
  it('左右窗选中集合互不串；paneToggle 可反选', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()

    bm.paneAdd('left', 'a')
    bm.paneAdd('left', 'b')
    bm.paneAdd('right', 'c')

    expect(bm.paneSize('left')).toBe(2)
    expect(bm.paneSize('right')).toBe(1)
    expect(bm.paneHas('left', 'c')).toBe(false)
    expect(bm.paneHas('right', 'a')).toBe(false)

    bm.paneToggle('left', 'a')
    expect(bm.paneHas('left', 'a')).toBe(false)
    bm.paneToggle('left', 'a')
    expect(bm.paneHas('left', 'a')).toBe(true)

    bm.paneClear('left')
    expect(bm.paneSize('left')).toBe(0)
    expect(bm.paneSize('right')).toBe(1)
  })

  it('activeSide 切换时 selected 视图跟随当前窗', () => {
    setActivePinia(createPinia())
    const bm = useBookmarksStore()

    bm.paneAdd('right', 'x')
    bm.setActiveSide('right')
    expect(bm.paneHas('right', 'x')).toBe(true)
    bm.setActiveSide('left')
    expect(bm.paneHas('left', 'x')).toBe(false)
  })
})
