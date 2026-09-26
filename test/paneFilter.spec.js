/**
 * `utils/paneFilter.js` 的单元测试（P2-05）。
 *
 * 该文件是**纯函数**（零 Pinia 依赖），因此可以直接在 node 环境跑，
 * 不需要 jsdom / @vue/test-utils。
 */
import { describe, expect, it } from 'vitest'
import {
  DEFAULT_PAGE_SIZE,
  DEFAULT_SORT_ORDER,
  SORT_FIELDS,
  STATUS_ORDER,
  computePane,
  defaultPaneState,
  matchesQuery,
  pageInfo,
  pageSlice,
  sortBookmarks
} from '../src/utils/paneFilter.js'

/**
 * 构造一条测试书签。
 * @param {string} id
 * @param {Partial<Record<string, any>>} patch
 * @returns {Record<string, any>}
 */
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
    ...patch
  }
}

/** 取 id 列表，便于断言顺序 */
const ids = (list) => list.map((b) => b.id)

describe('paneFilter · 搜索匹配', () => {
  it('空关键词恒为真（不过滤任何书签）', () => {
    expect(matchesQuery(mk('1', { title: 'GitHub' }), '')).toBe(true)
    expect(matchesQuery(mk('1', { title: 'GitHub' }), '   ')).toBe(true)
    expect(matchesQuery(mk('1', { title: 'GitHub' }), undefined)).toBe(true)
  })

  it('关键词命中标题 / URL / 描述 / 备注 / 标签，且大小写不敏感', () => {
    const b = mk('9', {
      title: 'Vue Docs',
      url: 'https://vuejs.org/guide',
      description: '渐进式框架',
      notes: '收藏备用',
      tags: ['FE', 'docs']
    })
    expect(matchesQuery(b, 'VUE')).toBe(true)
    expect(matchesQuery(b, 'vuejs.org')).toBe(true)
    expect(matchesQuery(b, '渐进式')).toBe(true)
    expect(matchesQuery(b, '备用')).toBe(true)
    expect(matchesQuery(b, 'docs')).toBe(true)
    expect(matchesQuery(b, 'Rust')).toBe(false)
  })
})

describe('paneFilter · computePane 筛选链路', () => {
  const source = [
    mk('1', { status: 'ok', readStatus: 'unread', tags: ['work'] }),
    mk('2', { status: 'dead', readStatus: 'done', tags: ['work'] }),
    mk('3', { status: 'ok', readStatus: 'reading', tags: ['life'] }),
    mk('4', { status: 'warn', readStatus: 'unread', tags: [] })
  ]

  it('statusFilter 生效，all 表示不过滤', () => {
    expect(ids(computePane({ baseList: source, pane: { statusFilter: 'dead' } }))).toEqual(['2'])
    expect(ids(computePane({ baseList: source, pane: { statusFilter: 'all' } }))).toHaveLength(4)
  })

  it('readFilter 生效，且可与 statusFilter 叠加', () => {
    expect(ids(computePane({ baseList: source, pane: { readFilter: 'reading' } }))).toEqual(['3'])
    expect(ids(computePane({ baseList: source, pane: { statusFilter: 'ok', readFilter: 'unread' } }))).toEqual(['1'])
  })

  it('tagFilter 精确匹配标签（默认按 addedAt 降序）', () => {
    expect(ids(computePane({ baseList: source, pane: { tagFilter: 'work' } }))).toEqual(['2', '1'])
    expect(ids(computePane({ baseList: source, pane: { tagFilter: 'life' } }))).toEqual(['3'])
    expect(ids(computePane({ baseList: source, pane: { tagFilter: 'nope' } }))).toEqual([])
  })

  it('searchQuery 命中标题/URL 且 默认 AddedAt 降序', () => {
    const list = [mk('1', { addedAt: 100 }), mk('2', { addedAt: 300 })]
    expect(ids(computePane({ baseList: list, pane: { searchQuery: '标题 1' } }))).toEqual(['1'])
    expect(ids(computePane({ baseList: list, pane: {} }))).toEqual(['2', '1'])
  })

  it('缺省入参不报错：空 baseList / 空 pane 都返回空数组', () => {
    expect(computePane({})).toEqual([])
    expect(computePane()).toEqual([])
    expect(computePane({ bookmarks: source, pane: defaultPaneState() })).toHaveLength(4)
  })
})

describe('paneFilter · sortBookmarks 六个排序字段', () => {
  it('title：zh-CN 升序 / 降序互为逆序', () => {
    const list = [mk('1', { title: '苹果' }), mk('2', { title: '香蕉' }), mk('3', { title: '啊' })]
    const asc = sortBookmarks(list, 'title', 'asc')
    const desc = sortBookmarks(list, 'title', 'desc')
    expect(ids(asc)).toEqual(ids(desc).reverse())
    expect(asc.map((b) => b.title)).toEqual(['啊', '苹果', '香蕉'])
    expect(asc[0].title.localeCompare(asc[1].title, 'zh-CN')).toBeLessThanOrEqual(0)
  })

  it('addedAt：数字倒序（默认方向）', () => {
    const list = [mk('1', { addedAt: 10 }), mk('2', { addedAt: 50 }), mk('3', { addedAt: 30 })]
    expect(ids(sortBookmarks(list, 'addedAt', 'desc'))).toEqual(['2', '3', '1'])
    expect(ids(sortBookmarks(list, 'addedAt', 'asc'))).toEqual(['1', '3', '2'])
  })

  it('status：按异常程度权重排序（dead 最靠前）', () => {
    const list = [mk('1', { status: 'ok' }), mk('2', { status: 'warn' }), mk('3', { status: 'dead' })]
    expect(ids(sortBookmarks(list, 'status', 'asc'))).toEqual(['3', '2', '1'])
    expect(ids(sortBookmarks(list, 'status', 'desc'))).toEqual(['1', '2', '3'])
    expect(STATUS_ORDER.dead).toBeLessThan(STATUS_ORDER.ok)
  })

  it('url：字典序升降', () => {
    const list = [mk('1', { url: 'https://b.com' }), mk('2', { url: 'https://a.com' })]
    expect(ids(sortBookmarks(list, 'url', 'asc'))).toEqual(['2', '1'])
    expect(ids(sortBookmarks(list, 'url', 'desc'))).toEqual(['1', '2'])
  })

  it('frequency：先比 openCount，相同再比 lastOpenedAt', () => {
    const list = [
      mk('1', { openCount: 5, lastOpenedAt: 100 }),
      mk('2', { openCount: 5, lastOpenedAt: 900 }),
      mk('3', { openCount: 1, lastOpenedAt: 999 })
    ]
    expect(ids(sortBookmarks(list, 'frequency', 'desc'))).toEqual(['2', '1', '3'])
    expect(ids(sortBookmarks(list, 'frequency', 'asc'))).toEqual(['3', '1', '2'])
  })

  it('custom：按手动 order 升序', () => {
    const list = [mk('1', { order: 3 }), mk('2', { order: 1 }), mk('3', { order: 2 })]
    expect(ids(sortBookmarks(list, 'custom', 'asc'))).toEqual(['2', '3', '1'])
  })

  it('非法 sortBy 落到 addedAt 兜底，非法 order 取字段默认方向', () => {
    const list = [mk('1', { addedAt: 10 }), mk('2', { addedAt: 50 })]
    expect(ids(sortBookmarks(list, 'title-desc', 'asc'))).toEqual(['1', '2'])   // 非法字段 → addedAt
    expect(ids(sortBookmarks(list, 'addedAt', 'weird'))).toEqual(['2', '1'])     // 非法方向 → desc
    expect(SORT_FIELDS).not.toContain('manual')
    expect(SORT_FIELDS).not.toContain('title-desc')
    expect(DEFAULT_SORT_ORDER.title).toBe('asc')
    expect(DEFAULT_SORT_ORDER.addedAt).toBe('desc')
  })

  it('置顶书签在升序 / 降序下都排在最前，且不修改入参', () => {
    const list = [mk('1', { addedAt: 10 }), mk('2', { addedAt: 50, pinned: true }), mk('3', { addedAt: 99 })]
    const snapshot = ids(list)
    expect(ids(sortBookmarks(list, 'addedAt', 'desc'))).toEqual(['2', '3', '1'])
    expect(ids(sortBookmarks(list, 'addedAt', 'asc'))).toEqual(['2', '1', '3'])
    expect(ids(list)).toEqual(snapshot)
  })
})

describe('paneFilter · 分页', () => {
  const list = Array.from({ length: 130 }, (_, i) => mk(String(i + 1)))

  it('pageSlice 按 1-based 页码切片', () => {
    expect(pageSlice(list, 1, 60)).toHaveLength(60)
    expect(pageSlice(list, 3, 60)).toHaveLength(10)
    expect(ids(pageSlice(list, 2, 60))[0]).toBe('61')
  })

  it('pageInfo 把越界页码钳回合法区间', () => {
    expect(pageInfo(list, 1, 60)).toEqual({ page: 1, totalPages: 3, total: 130, pageSize: 60 })
    expect(pageInfo(list, 99, 60).page).toBe(3)
    expect(pageInfo(list, 0, 60).page).toBe(1)
    expect(pageInfo([], 1, 60)).toEqual({ page: 1, totalPages: 1, total: 0, pageSize: 60 })
    expect(DEFAULT_PAGE_SIZE).toBe(60)
  })
})
