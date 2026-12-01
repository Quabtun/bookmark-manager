import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'
import { useBookmarksStore } from './bookmarks.js'
import { useCategoriesStore } from './categories.js'
import { useSettingsStore } from './settings.js'

/**
 * 三栏工作台状态。
 *
 * 设计目标：
 * - 单一「视图作用域」（collection + category + search），不再有左右两套筛选；
 * - 单点选中（activeId）驱动 Inspector，多选（selectedIds）驱动批量操作；
 * - 虚拟列表只消费 `visible`，10 万条与 100 条走同一条渲染路径。
 */

const STATUS_WEIGHT = {
  ok: 0,
  local_ok: 1,
  local_offline: 2,
  proxy_required: 3,
  redirect: 4,
  warn: 5,
  unknown: 6,
  dead: 7
}
const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })

/** 本地 / 内网服务（含未启动）：独立分类，绝不进入「失效异常」。 */
const LOCAL_STATUSES = ['local_ok', 'local_offline']
/** 「失效异常」只收这三类：本地未启动与需代理永远不在其中。 */
const DEAD_STATUSES = ['dead', 'warn', 'redirect']

function domainOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, '').toLowerCase()
  } catch {
    return ''
  }
}

/** 去重用的 URL 归一化：去协议 / www / 尾斜杠，统一小写 */
function normalizeUrl(url) {
  return String(url || '')
    .trim()
    .replace(/\/+$/, '')
    .replace(/^https?:\/\/(www\.)?/i, '')
    .toLowerCase()
}

function readLocal(key, fallback) {
  try {
    const value = localStorage.getItem(key)
    return value === null ? fallback : JSON.parse(value)
  } catch {
    return fallback
  }
}

function writeLocal(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    /* 隐私模式下忽略 */
  }
}

export const QUICK_COLLECTIONS = [
  { id: 'all', label: '全部书签', icon: 'home' },
  { id: 'unclassified', label: '未分类', icon: 'inbox' },
  { id: 'starred', label: '星标置顶', icon: 'star' },
  { id: 'reading', label: '稍后阅读', icon: 'bookmark' },
  { id: 'duplicates', label: '潜在重复', icon: 'copy' },
  // 本地 / 内网服务（含未启动）：独立入口，不算失效
  { id: 'local', label: '本地服务', icon: 'home' },
  // 直连受阻、需要代理才能访问：独立入口，不算失效
  { id: 'proxy', label: '需代理访问', icon: 'globe' },
  { id: 'dead', label: '失效异常', icon: 'warning' },
  { id: 'risky', label: '安全风险', icon: 'shield' }
]

/** 失效异常的细分类别（仅 `collection === 'dead'` 时生效）。 */
export const DEAD_SUB_FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'migrated', label: '网址已转移' },
  { id: 'warn', label: '访问受限' },
  { id: 'closed', label: '确认已关闭' }
]

/**
 * 判定某条书签在「失效异常」细分下的归属。
 * - migrated：跳转且诊断为已迁移
 * - warn：访问受限 / 主站存活但页面移除
 * - closed：确认关闭 / 域名过期 / 停放出售
 * @returns {'migrated'|'warn'|'closed'|''}
 */
export function deadSubKindOf(bookmark) {
  const status = String(bookmark?.status || 'unknown')
  const kind = String(bookmark?.diagnosis?.kind || '')
  if (status === 'redirect' || kind === 'migrated') return 'migrated'
  if (status === 'warn') return 'warn'
  if (status === 'dead') return 'closed'
  return ''
}

/** 轻量信任判断：避免为列表每行构造完整安全模型。 */
function securityTrusted(bookmark, trustedDomains) {
  const security = bookmark?.security
  if (!security || typeof security !== 'object') return false
  if (security.trusted === true) return true
  if (!Array.isArray(trustedDomains) || trustedDomains.length === 0) return false
  const host = domainOf(bookmark.url)
  if (!host) return false
  return trustedDomains.some((entry) => {
    let value = String(entry || '').trim().toLowerCase().replace(/^\*\./, '').replace(/\.$/, '')
    if (!value) return false
    if (value.includes('://')) {
      try {
        value = new URL(value).hostname.toLowerCase()
      } catch {
        return false
      }
    } else {
      value = value.split('/')[0].split(':')[0]
    }
    value = value.replace(/^www\./, '')
    return value && (host === value || host.endsWith('.' + value))
  })
}

/** 非信任的 danger / caution 才算「安全风险」视图。 */
function bookmarkIsRisky(bookmark, trustedDomains) {
  const level = bookmark?.security?.level
  if (level !== 'danger' && level !== 'caution') return false
  return !securityTrusted(bookmark, trustedDomains)
}

export const useWorkbenchStore = defineStore('workbench', () => {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const settings = useSettingsStore()

  const trustedDomains = computed(() =>
    Array.isArray(settings.settings.security?.trustedDomains)
      ? settings.settings.security.trustedDomains
      : []
  )

  // ---- 视图作用域 ----
  const collection = ref('all')
  const categoryId = ref(null)
  const searchInput = ref('')
  const searchQuery = ref('')
  /** 「失效异常」细分筛选：仅 collection === 'dead' 时生效 */
  const deadSubFilter = ref('all')

  // 兜底：任何路径（含直接赋值 collection）离开「失效异常」时都清掉细分，
  // 否则残留的「确认已关闭」会让下次进入该视图时列表莫名变空。
  // `flush: 'sync'`：细分与 collection 必须立即一致，否则同一 tick 内读 `visible`
  // 仍会按旧细分过滤，渲染出错误的空列表。
  watch(
    collection,
    (id) => {
      if (id !== 'dead' && deadSubFilter.value !== 'all') deadSubFilter.value = 'all'
    },
    { flush: 'sync' }
  )

  // ---- SQLite FTS 快速通道（查询 >= 3 字符时优先走 Rust FTS5）----
  const ftsIds = ref(null)
  const ftsForQuery = ref('')
  let ftsTimer = null
  let ftsSeq = 0
  watch(searchQuery, (value) => {
    clearTimeout(ftsTimer)
    const seq = ++ftsSeq
    const query = value.trim()
    if (query.length < 3 || typeof window === 'undefined' || typeof window.api?.invokeTyped !== 'function') {
      ftsIds.value = null
      ftsForQuery.value = ''
      return
    }
    ftsTimer = setTimeout(async () => {
      try {
        const result = await window.api.invokeTyped('query_fts', { query, limit: 500, offset: 0 })
        // 乱序响应：只接受最后一次查询的结果
        if (seq !== ftsSeq) return
        if (Array.isArray(result?.items)) {
          ftsIds.value = new Set(result.items.map((item) => item.id))
          ftsForQuery.value = query
          return
        }
      } catch {
        /* FTS 不可用时回退到前端过滤 */
      }
      if (seq !== ftsSeq) return
      ftsIds.value = null
      ftsForQuery.value = ''
    }, 60)
  })

  // ---- 标签布尔筛选矩阵 ----
  /** 必须同时包含（AND）或任选其一（OR） */
  const includeTags = ref([])
  /** 命中任意一个即排除（NOT） */
  const excludeTags = ref([])
  const tagMode = ref('and') // and | or

  // ---- 布局与排序 ----
  const layout = ref(readLocal('wb.layout', 'grid')) // list | grid | table
  const sortBy = ref(readLocal('wb.sortBy', 'addedAt'))
  const sortOrder = ref(readLocal('wb.sortOrder', 'desc'))
  watch(layout, (v) => writeLocal('wb.layout', v))
  watch([sortBy, sortOrder], ([a, b]) => {
    writeLocal('wb.sortBy', a)
    writeLocal('wb.sortOrder', b)
  })

  // ---- 选中与 Inspector ----
  const selectedIds = ref(new Set())
  const activeId = ref(null)
  // ---- 拖拽会话（Pinia 内存兜底：虚拟滚动卸载源 DOM / WebView2 丢失 MIME 时仍可投递）----
  const dragPayload = ref(null)
  const inspectorOpen = ref(readLocal('wb.inspector', true))
  const sidebarCollapsed = ref(readLocal('wb.sidebar', false))
  watch(inspectorOpen, (v) => writeLocal('wb.inspector', v))

  /** 开始拖拽书签：若源在已选集合内则携带全部选中 ID */
  function startDragBookmark(id) {
    if (!id) return
    const ids = selectedIds.value.has(id) ? [...selectedIds.value] : [id]
    dragPayload.value = { type: 'bookmark', ids }
  }

  /** 开始拖拽文件夹 */
  function startDragCategory(id) {
    if (!id) return
    dragPayload.value = { type: 'category', ids: [id], sourceId: id }
  }

  function endDrag() {
    dragPayload.value = null
  }
  watch(sidebarCollapsed, (v) => writeLocal('wb.sidebar', v))

  // 搜索防抖：输入过程不参与排序，避免大列表每键重排
  let searchTimer = null
  watch(searchInput, (value) => {
    clearTimeout(searchTimer)
    searchTimer = setTimeout(() => {
      searchQuery.value = value.trim()
    }, 120)
  })

  // ---- 作用域过滤 ----
  /** 归一化 URL → 出现次数；用于「潜在重复」智能视图 */
  const duplicateKeyCounts = computed(() => {
    const map = new Map()
    for (const b of bm.bookmarks) {
      if (b.recycled || b.archived) continue
      const key = normalizeUrl(b.url)
      if (!key) continue
      map.set(key, (map.get(key) || 0) + 1)
    }
    return map
  })

  const duplicateKeys = computed(() => {
    const keys = new Set()
    for (const [key, count] of duplicateKeyCounts.value.entries()) {
      if (count > 1) keys.add(key)
    }
    return keys
  })

  const scoped = computed(() => {
    const all = bm.bookmarks
    let list
    if (collection.value === 'recycled') {
      list = all.filter((b) => b.recycled === true)
    } else if (collection.value === 'archived') {
      list = all.filter((b) => b.archived === true && !b.recycled)
    } else {
      list = all.filter((b) => !b.recycled && !b.archived)
    }

    if (categoryId.value) {
      if (categoryId.value === 'unclassified') {
        list = list.filter((b) => !b.categoryId)
      } else {
        const ids = cats.descendantIds(categoryId.value)
        list = list.filter((b) => ids.has(b.categoryId))
      }
    }

    if (collection.value === 'unclassified') {
      list = list.filter((b) => !b.categoryId)
    } else if (collection.value === 'starred') {
      list = list.filter((b) => b.pinned === true)
    } else if (collection.value === 'local') {
      // 本地 / 内网服务（运行中 + 未启动）：绝不混进失效
      list = list.filter((b) => LOCAL_STATUSES.includes(b.status || 'unknown'))
    } else if (collection.value === 'proxy') {
      // 直连受阻需代理：同样不属于失效
      list = list.filter((b) => (b.status || 'unknown') === 'proxy_required')
    } else if (collection.value === 'dead') {
      // 「失效异常」只收失效 / 警告 / 官方跳转；严格剔除 local_* 与 proxy_required
      list = list.filter((b) => DEAD_STATUSES.includes(b.status || 'unknown'))
      if (deadSubFilter.value !== 'all') {
        list = list.filter((b) => deadSubKindOf(b) === deadSubFilter.value)
      }
    } else if (collection.value === 'reading') {
      list = list.filter((b) => b.readStatus === 'reading')
    } else if (collection.value === 'duplicates') {
      list = list.filter((b) => duplicateKeys.value.has(normalizeUrl(b.url)))
    } else if (collection.value === 'risky') {
      list = list.filter((b) => bookmarkIsRisky(b, trustedDomains.value))
    }
    return list
  })

  // ---- 搜索 + 排序 ----
  const visible = computed(() => {
    const q = searchQuery.value.toLowerCase()
    let list = scoped.value

    // 标签布尔矩阵：先做 AND/OR 包含，再做 NOT 排除
    if (includeTags.value.length > 0) {
      list = list.filter((b) => {
        const tags = b.tags || []
        return tagMode.value === 'or'
          ? includeTags.value.some((tag) => tags.includes(tag))
          : includeTags.value.every((tag) => tags.includes(tag))
      })
    }
    if (excludeTags.value.length > 0) {
      list = list.filter((b) => {
        const tags = b.tags || []
        return !excludeTags.value.some((tag) => tags.includes(tag))
      })
    }

    if (q) {
      if (ftsIds.value && ftsForQuery.value === searchQuery.value) {
        // 服务端 FTS 已给出命中集合：只做 id 过滤，避免十万级全表扫字符串
        list = list.filter((b) => ftsIds.value.has(b.id))
      } else {
        list = list.filter((b) => {
          return (
            (b.title || '').toLowerCase().includes(q) ||
            (b.url || '').toLowerCase().includes(q) ||
            (b.description || '').toLowerCase().includes(q) ||
            (b.notes || '').toLowerCase().includes(q) ||
            (b.tags || []).some((t) => t.toLowerCase().includes(q))
          )
        })
      }
    }

    const dir = sortOrder.value === 'asc' ? 1 : -1
    const field = sortBy.value
    const riskyView = collection.value === 'risky'
    const riskWeight = (bookmark) => (bookmark?.security?.level === 'danger' ? 0 : 1)
    return [...list].sort((a, b) => {
      if (!!b.pinned !== !!a.pinned) return a.pinned ? -1 : 1
      // 安全风险视图：danger 优先于 caution，同级按风险分降序
      if (riskyView) {
        const wa = riskWeight(a)
        const wb = riskWeight(b)
        if (wa !== wb) return wa - wb
        const sa = Number(a?.security?.score) || 0
        const sb = Number(b?.security?.score) || 0
        if (sa !== sb) return sb - sa
      }
      if (field === 'title') return dir * collator.compare(a.title || '', b.title || '')
      if (field === 'domain') return dir * collator.compare(domainOf(a.url), domainOf(b.url))
      if (field === 'status') {
        const wa = STATUS_WEIGHT[a.status || 'unknown'] ?? STATUS_WEIGHT.unknown
        const wb = STATUS_WEIGHT[b.status || 'unknown'] ?? STATUS_WEIGHT.unknown
        return dir * (wa - wb)
      }
      if (field === 'frequency') {
        return dir * ((a.openCount || 0) - (b.openCount || 0))
      }
      return dir * ((a.addedAt || 0) - (b.addedAt || 0))
    })
  })

  const counts = computed(() => {
    const active = bm.bookmarks.filter((b) => !b.recycled && !b.archived)
    const deadList = active.filter((b) => DEAD_STATUSES.includes(b.status || 'unknown'))
    return {
      all: active.length,
      unclassified: active.filter((b) => !b.categoryId).length,
      reading: active.filter((b) => b.readStatus === 'reading').length,
      starred: active.filter((b) => b.pinned).length,
      local: active.filter((b) => LOCAL_STATUSES.includes(b.status || 'unknown')).length,
      proxy: active.filter((b) => (b.status || 'unknown') === 'proxy_required').length,
      dead: deadList.length,
      // 「失效异常」细分计数：与 deadSubFilter 完全同源
      deadMigrated: deadList.filter((b) => deadSubKindOf(b) === 'migrated').length,
      deadWarn: deadList.filter((b) => deadSubKindOf(b) === 'warn').length,
      deadClosed: deadList.filter((b) => deadSubKindOf(b) === 'closed').length,
      duplicates: duplicateKeys.value.size,
      risky: active.filter((b) => bookmarkIsRisky(b, trustedDomains.value)).length,
      archived: bm.bookmarks.filter((b) => b.archived && !b.recycled).length
    }
  })

  /**
   * 分类书签数：直属数 + 所有祖先递归汇总。
   * 与 `cats.descendantIds(id)` 的作用域口径完全一致，并有防环保护。
   */
  const categoryCounts = computed(() => {
    const map = {}
    for (const b of bm.bookmarks) {
      if (b.recycled || b.archived || !b.categoryId) continue
      let current = b.categoryId
      const visited = new Set()
      while (current && !visited.has(current)) {
        visited.add(current)
        map[current] = (map[current] || 0) + 1
        const parentId = cats.byId[current]?.parentId
        if (!parentId) break
        current = parentId
      }
    }
    return map
  })

  const activeBookmark = computed(() => {
    if (!activeId.value) return null
    return visible.value.find((b) => b.id === activeId.value) || bm.getById(activeId.value) || null
  })

  const selectedBookmarks = computed(() => {
    const set = selectedIds.value
    return visible.value.filter((b) => set.has(b.id))
  })

  // ---- 视图动作 ----
  function setCollection(id) {
    collection.value = id
    categoryId.value = null
    // 离开「失效异常」时重置细分，避免下次进入看到被过滤过的空列表
    if (id !== 'dead') deadSubFilter.value = 'all'
    clearSelection()
  }

  function setDeadSubFilter(id) {
    deadSubFilter.value = ['all', 'migrated', 'warn', 'closed'].includes(id) ? id : 'all'
    clearSelection()
  }

  function setCategory(id) {
    categoryId.value = id
    collection.value = 'all'
    // 从「失效异常」切到文件夹时同样要清细分：
    // 否则之前选的「确认已关闭」会静默残留，将来回到失效视图时列表莫名变空。
    deadSubFilter.value = 'all'
    clearSelection()
  }

  function setLayout(next) {
    if (['list', 'grid', 'table'].includes(next)) layout.value = next
  }

  function setSort(field, order) {
    sortBy.value = field
    if (order) sortOrder.value = order
    else sortOrder.value = sortOrder.value === 'asc' ? 'desc' : 'asc'
  }

  // ---- 选中 ----
  function selectOne(id) {
    activeId.value = id
    selectedIds.value = id ? new Set([id]) : new Set()
    if (id) inspectorOpen.value = true
  }

  function toggleSelect(id) {
    const next = new Set(selectedIds.value)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    selectedIds.value = next
    activeId.value = id
  }

  function selectRange(id) {
    const list = visible.value
    const anchor = activeId.value || id
    const from = list.findIndex((b) => b.id === anchor)
    const to = list.findIndex((b) => b.id === id)
    if (from === -1 || to === -1) return selectOne(id)
    const [start, end] = from < to ? [from, to] : [to, from]
    selectedIds.value = new Set(list.slice(start, end + 1).map((b) => b.id))
    activeId.value = id
  }

  function selectAll() {
    selectedIds.value = new Set(visible.value.map((b) => b.id))
  }

  function clearSelection() {
    selectedIds.value = new Set()
    activeId.value = null
  }

  function move(delta) {
    const list = visible.value
    if (list.length === 0) return
    const index = list.findIndex((b) => b.id === activeId.value)
    const next = Math.min(list.length - 1, Math.max(0, (index === -1 ? 0 : index + delta)))
    selectOne(list[next].id)
    return next
  }

  // ---- 批量写 ----
  async function patchMany(ids, patch) {
    if (ids.length === 0) return false
    const updates = ids.map((id) => ({ id, data: patch }))
    const result = await window.api.invoke('bm:updateBatch', updates)
    if (result && result.error) {
      window.$toast?.(`操作失败: ${result.error}`, 'error')
      return false
    }
    const set = new Set(ids)
    bm.bookmarks = bm.bookmarks.map((b) => (set.has(b.id) ? { ...b, ...patch } : b))
    return true
  }

  async function archiveSelected() {
    const ids = [...selectedIds.value]
    if (ids.length === 0) return
    if (!(await patchMany(ids, { archived: true }))) return
    window.$toast?.(`已归档 ${ids.length} 条`, 'success')
    clearSelection()
  }

  /** 批量取消归档：归档视图里的主动作，与 archiveSelected 对称 */
  async function unarchiveSelected() {
    const ids = [...selectedIds.value]
    if (ids.length === 0) return
    if (!(await patchMany(ids, { archived: false }))) return
    window.$toast?.(`已取消归档 ${ids.length} 条`, 'success')
    clearSelection()
  }

  async function deleteSelected() {
    const ids = [...selectedIds.value]
    if (ids.length === 0) return
    const permanent = collection.value === 'recycled'
    if (!permanent) {
      await bm.removeBatch(ids)
      // 明确告知可撤销：批量软删会写入 undoStack，Ctrl+Z 可一次恢复
      window.$toast?.(`已移入回收站 ${ids.length} 条（按 Ctrl+Z 撤销）`, 'info')
      clearSelection()
      return
    }
    const result = await window.api.invoke('bm:deleteBatch', ids)
    if (result && result.error) {
      window.$toast?.(`永久删除失败: ${result.error}`, 'error')
      return
    }
    const set = new Set(ids)
    bm.bookmarks = bm.bookmarks.filter((b) => !set.has(b.id))
    // 永久删除后这些 ID 的撤销记录必然失败，提前剪掉
    bm.pruneUndoForIds(ids)
    window.$toast?.(`已永久删除 ${ids.length} 条`, 'info')
    clearSelection()
  }

  async function moveSelected(categoryIdValue) {
    const ids = [...selectedIds.value]
    if (ids.length === 0) return
    const moved = await bm.moveBatchToCategory(ids, categoryIdValue, { manual: true })
    if (!moved) return
    window.$toast?.(`已移动 ${moved} 条`, 'success')
    clearSelection()
  }

  async function addTagToSelected(tag) {
    if (!tag) return
    const ids = [...selectedIds.value]
    await bm.addTagBatch(ids, [tag])
    window.$toast?.(`已为 ${ids.length} 条添加标签「${tag}」`, 'success')
  }

  async function toggleStar(idOrBookmark) {
    // 兼容三种视图：列表/表格传 id，个别旧入口可能仍传整个对象
    const id = typeof idOrBookmark === 'string' ? idOrBookmark : idOrBookmark?.id
    if (!id) return
    const b = bm.getById(id)
    if (!b) return
    await bm.update(id, { pinned: !b.pinned })
  }

  // ---- 标签布尔筛选动作 ----
  function toggleIncludeTag(tag) {
    if (!tag) return
    excludeTags.value = excludeTags.value.filter((t) => t !== tag)
    includeTags.value = includeTags.value.includes(tag)
      ? includeTags.value.filter((t) => t !== tag)
      : [...includeTags.value, tag]
  }

  function toggleExcludeTag(tag) {
    if (!tag) return
    includeTags.value = includeTags.value.filter((t) => t !== tag)
    excludeTags.value = excludeTags.value.includes(tag)
      ? excludeTags.value.filter((t) => t !== tag)
      : [...excludeTags.value, tag]
  }

  function clearTagFilter() {
    includeTags.value = []
    excludeTags.value = []
  }

  return {
    // 视图
    collection, categoryId, searchInput, searchQuery,
    deadSubFilter, setDeadSubFilter,
    layout, sortBy, sortOrder,
    inspectorOpen, sidebarCollapsed,
    selectedIds, activeId,
    dragPayload, startDragBookmark, startDragCategory, endDrag,
    includeTags, excludeTags, tagMode,
    // 派生
    scoped, visible, counts, categoryCounts, activeBookmark, selectedBookmarks,
    duplicateKeys,
    // 动作
    setCollection, setCategory, setLayout, setSort,
    selectOne, toggleSelect, selectRange, selectAll, clearSelection, move,
    archiveSelected, unarchiveSelected, deleteSelected, moveSelected, addTagToSelected, toggleStar,
    toggleIncludeTag, toggleExcludeTag, clearTagFilter
  }
})
