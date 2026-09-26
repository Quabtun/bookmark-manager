/**
 * 分栏筛选 / 排序 / 分组的纯函数集。
 *
 * 设计约束：**零 Pinia 依赖**，因此可直接单元测试（见 test/paneFilter.spec.js）。
 * store 与 UI 共用这里的 SORT_FIELDS / DEFAULT_SORT_ORDER / STATUS_ORDER，
 * 避免「UI 一套枚举、store 一套枚举」——那正是旧版排序失效的根因。
 */

/** 允许用于排序的字段白名单（UI 下拉的 option value 必须取自这里） */
export const SORT_FIELDS = ['title', 'addedAt', 'status', 'url', 'frequency', 'custom']

/** 每个字段首次选中时使用的默认方向 */
export const DEFAULT_SORT_ORDER = {
  title: 'asc',
  url: 'asc',
  custom: 'asc',
  addedAt: 'desc',
  status: 'desc',
  frequency: 'desc'
}

/** 状态排序权重：越异常越靠前（升序时） */
export const STATUS_ORDER = { dead: 0, warn: 1, redirect: 2, unknown: 3, ok: 4 }

/** 默认单页条数 */
export const DEFAULT_PAGE_SIZE = 60

/**
 * 默认分栏状态。
 * @returns {{searchQuery:string,statusFilter:string,readFilter:string,tagFilter:string,sortBy:string,sortOrder:string,page:number}}
 */
export function defaultPaneState() {
  return {
    searchQuery: '',
    statusFilter: 'all',
    readFilter: '',
    tagFilter: '',
    sortBy: 'addedAt',
    sortOrder: 'desc',
    page: 1
  }
}

/**
 * 书签是否命中搜索关键词（标题 / URL / 描述 / 备注 / 标签）。
 * @param {{title?:string,url?:string,description?:string,notes?:string,tags?:string[]}} b
 * @param {string} rawQuery
 * @returns {boolean}
 */
export function matchesQuery(b, rawQuery) {
  const q = String(rawQuery || '').trim().toLowerCase()
  if (!q) return true
  if ((b.title || '').toLowerCase().includes(q)) return true
  if ((b.url || '').toLowerCase().includes(q)) return true
  if ((b.description || '').toLowerCase().includes(q)) return true
  if ((b.notes || '').toLowerCase().includes(q)) return true
  if ((b.tags || []).some((t) => String(t).toLowerCase().includes(q))) return true
  return false
}

/**
 * 排序：置顶书签永远前置，其余按字段比较。
 * @param {Array<any>} list
 * @param {string} sortBy
 * @param {'asc'|'desc'} sortOrder
 * @returns {Array<any>} 新的已排序数组（不修改入参）
 */
export function sortBookmarks(list, sortBy, sortOrder) {
  const field = SORT_FIELDS.includes(sortBy) ? sortBy : 'addedAt'
  const order = sortOrder === 'asc' || sortOrder === 'desc' ? sortOrder : (DEFAULT_SORT_ORDER[field] || 'desc')
  const dir = order === 'asc' ? 1 : -1
  return [...list].sort((a, b) => {
    // 置顶书签始终排在最前面
    if (a.pinned && !b.pinned) return -1
    if (!a.pinned && b.pinned) return 1
    if (field === 'custom') return dir * ((a.order || 0) - (b.order || 0))
    if (field === 'title') return dir * (a.title || '').localeCompare(b.title || '', 'zh-CN')
    if (field === 'status') {
      const wa = STATUS_ORDER[a.status || 'unknown'] ?? 2
      const wb = STATUS_ORDER[b.status || 'unknown'] ?? 2
      return dir * (wa - wb)
    }
    if (field === 'url') return dir * (a.url || '').localeCompare(b.url || '')
    if (field === 'frequency') {
      return (
        dir * ((a.openCount || 0) - (b.openCount || 0)) ||
        dir * ((a.lastOpenedAt || 0) - (b.lastOpenedAt || 0))
      )
    }
    // addedAt（默认）
    return dir * ((a.addedAt || 0) - (b.addedAt || 0))
  })
}

/**
 * 按窗筛选 + 排序的完整计算。
 *
 * 处理顺序：status → read → tag → searchQuery → sort(pinned 前置)
 *
 * @param {{bookmarks?: Array<any>, baseList?: Array<any>, pane: Partial<ReturnType<typeof defaultPaneState>>}} ctx
 *   `baseList` 是「分类范围」已过滤后的基础集合；缺省时用 `bookmarks`。
 * @returns {Array<any>} 扁平数组（永远返回数组，不再返回 {grouped} 形态）
 */
export function computePane(ctx = {}) {
  const source = Array.isArray(ctx.baseList) ? ctx.baseList : Array.isArray(ctx.bookmarks) ? ctx.bookmarks : []
  const pane = ctx.pane || {}
  let list = source

  const statusFilter = pane.statusFilter || 'all'
  if (statusFilter && statusFilter !== 'all') {
    list = list.filter((b) => (b.status || 'unknown') === statusFilter)
  }
  if (pane.readFilter) {
    list = list.filter((b) => (b.readStatus || 'unread') === pane.readFilter)
  }
  if (pane.tagFilter) {
    list = list.filter((b) => (b.tags || []).includes(pane.tagFilter))
  }
  list = list.filter((b) => matchesQuery(b, pane.searchQuery))

  return sortBookmarks(list, pane.sortBy, pane.sortOrder)
}

/**
 * 当前页切片。
 * @param {Array<any>} list
 * @param {number} page 1-based
 * @param {number} pageSize
 * @returns {Array<any>}
 */
export function pageSlice(list, page, pageSize) {
  const size = pageSize > 0 ? pageSize : DEFAULT_PAGE_SIZE
  const totalPages = Math.max(1, Math.ceil(list.length / size))
  const safePage = Math.min(Math.max(1, page || 1), totalPages)
  const start = (safePage - 1) * size
  return list.slice(start, start + size)
}

/**
 * 分页元信息，会把 page 钳到合法区间。
 * @param {Array<any>} list
 * @param {number} page
 * @param {number} pageSize
 * @returns {{page:number,totalPages:number,total:number,pageSize:number}}
 */
export function pageInfo(list, page, pageSize) {
  const size = pageSize > 0 ? pageSize : DEFAULT_PAGE_SIZE
  const totalPages = Math.max(1, Math.ceil(list.length / size))
  return {
    page: Math.min(Math.max(1, page || 1), totalPages),
    totalPages,
    total: list.length,
    pageSize: size
  }
}
