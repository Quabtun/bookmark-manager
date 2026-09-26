import { defineStore } from 'pinia'
import { ref, reactive, computed, watch } from 'vue'
import { useSettingsStore } from './settings.js'
import { useCategoriesStore } from './categories.js'
import { useViewStateStore } from './viewState.js'
import {
  DEFAULT_SORT_ORDER,
  SORT_FIELDS,
  STATUS_ORDER,
  computePane,
  defaultPaneState,
  pageInfo,
  pageSlice
} from '../utils/paneFilter.js'

export const useBookmarksStore = defineStore('bookmarks', () => {
  const bookmarks = ref([])
  const loaded = ref(false)
  const categoriesStore = useCategoriesStore()
  const searchQuery = ref('')
  const activeCategory = ref('all') // 'all' | 'unclassified' | categoryId
  const statusFilter = ref('all')   // 'all' | 'ok' | 'dead' | 'warn' | 'unknown'
  const tagFilter = ref('')        // '' = 不筛选, 'tag-name' = 按标签筛选
  // 多选书签 ID：按窗隔离，selected 是当前活动窗的视图
  const selectedByPane = reactive({ left: new Set(), right: new Set() })
  const activeSide = ref('left')
  // selected 是 ref 代理：getter 返回当前活动窗的 Set 引用，setter 整体替换
  const selected = ref(selectedByPane.left)
  // 双向同步：selected 改变 → 写回 selectedByPane[当前活动窗]
  watch(selected, (v) => {
    if (activeSide.value === 'left' || activeSide.value === 'right') {
      selectedByPane[activeSide.value] = v instanceof Set ? v : new Set(v || [])
    }
  })
  watch(activeSide, (side) => {
    if (side === 'left' || side === 'right') selected.value = selectedByPane[side]
  }, { immediate: true })
  function setActiveSide(side) {
    activeSide.value = (side === 'left' || side === 'right') ? side : 'left'
    selected.value = selectedByPane[activeSide.value]
  }
  function paneSet(side) { return (side === 'left' || side === 'right') ? selectedByPane[side] : new Set() }
  function paneSize(side) { return paneSet(side).size }
  function paneHas(side, id) { return paneSet(side).has(id) }
  function paneAdd(side, id) {
    if (side !== 'left' && side !== 'right') return
    const s = new Set(selectedByPane[side])
    s.add(id)
    selectedByPane[side] = s
    if (activeSide.value === side) selected.value = s
  }
  function paneDelete(side, id) {
    if (side !== 'left' && side !== 'right') return
    const s = new Set(selectedByPane[side])
    s.delete(id)
    selectedByPane[side] = s
    if (activeSide.value === side) selected.value = s
  }
  function paneClear(side) {
    if (side !== 'left' && side !== 'right') return
    const s = new Set()
    selectedByPane[side] = s
    if (activeSide.value === side) selected.value = s
  }
  function paneSelectAll(side, ids) {
    if (side !== 'left' && side !== 'right') return
    const s = new Set(ids || [])
    selectedByPane[side] = s
    if (activeSide.value === side) selected.value = s
  }
  const lastClickedId = ref('')     // 单击/Shift 范围选择的锚点
  const sortBy = ref('addedAt')     // 'title' | 'addedAt' | 'status' | 'url' | 'frequency' | 'custom'
  const sortOrder = ref('desc')      // 'asc' | 'desc'
  const dateFrom = ref('')           // 高级筛选：日期起
  const dateTo = ref('')             // 高级筛选：日期止
  const domainFilter = ref('')       // 高级筛选：域名关键词（逗号分隔）
  const groupByCategory = ref(false) // 按分类分组显示
  const readFilter = ref('')         // 阅读状态筛选：'' / 'unread' / 'reading' / 'done'
  const focusMode = ref(false)      // 专注模式

  // 左右窗独立筛选状态（会话级，不持久化，每次启动从默认值开始）
  const leftPane = reactive({ ...defaultPaneState() })
  const rightPane = reactive({ ...defaultPaneState() })

  const viewStateStore = useViewStateStore()

  /**
   * 取某一窗的 PaneState（reactive，可直接 v-model 写入）。
   * @param {'left'|'right'} side
   * @returns {ReturnType<typeof defaultPaneState>}
   */
  function getPane(side) {
    return side === 'left' ? leftPane : rightPane
  }

  /**
   * 设置某一窗排序。
   *
   * 白名单校验是必须的：旧版把 `<select>` 的复合值（`title-desc` / `manual`）
   * 直接写进 `pane.sortBy`，导致所有排序都落进 addedAt 兜底分支。
   *
   * @param {'left'|'right'} side
   * @param {string} field 必须属于 SORT_FIELDS，非法值回落 'addedAt'
   * @param {'asc'|'desc'} [order] 显式指定方向时不翻转（幂等）；省略时同字段翻转 / 换字段取默认方向
   */
  function setPaneSort(side, field, order) {
    const pane = getPane(side)
    const nextField = SORT_FIELDS.includes(field) ? field : 'addedAt'
    if (order === 'asc' || order === 'desc') {
      pane.sortBy = nextField
      pane.sortOrder = order
      return
    }
    if (pane.sortBy === nextField) {
      pane.sortOrder = pane.sortOrder === 'asc' ? 'desc' : 'asc'
      return
    }
    pane.sortBy = nextField
    pane.sortOrder = DEFAULT_SORT_ORDER[nextField] || 'desc'
  }

  /**
   * 设置某一窗页码。
   * @param {'left'|'right'} side
   * @param {number} page
   */
  function setPanePage(side, page) {
    const pane = getPane(side)
    const next = Number(page) || 1
    pane.page = next < 1 ? 1 : next
  }

  /**
   * 重置某一窗的全部筛选 / 排序 / 页码（P2-02 预留，尚未接线到 UI）。
   * @param {'left'|'right'} side
   */
  function resetPaneFilters(side) {
    const pane = getPane(side)
    Object.assign(pane, defaultPaneState())
  }

  // 回收站
  const showRecycled = ref(false)
  const recycledCount = ref(0)

  // 归档
  const showArchived = ref(false)
  const archivedCount = ref(0)

  // 分页
  const pageSize = ref(60)
  const currentPage = ref(1)

  // 撤销栈
  const undoStack = ref([])

  // 状态排序权重统一由 utils/paneFilter.js 的 STATUS_ORDER 提供（UI 与 store 共用一份）

  // 监听 bookmarks 变化更新回收站数量和归档数量
  watch(bookmarks, (list) => {
    recycledCount.value = list.filter(b => b.recycled === true).length
    archivedCount.value = list.filter(b => b.archived === true).length
  }, { deep: true })

  function setSort(field) {
    if (sortBy.value === field) {
      sortOrder.value = sortOrder.value === 'asc' ? 'desc' : 'asc'
    } else {
      sortBy.value = field
      sortOrder.value = field === 'title' ? 'asc' : 'desc'
    }
  }

  // 所有标签（去重，按使用次数降序）
  const allTags = computed(() => {
    const map = {}
    for (const b of bookmarks.value) {
      for (const t of (b.tags || [])) map[t] = (map[t] || 0) + 1
    }
    return Object.entries(map).sort((a, b) => b[1] - a[1]).map(([tag, count]) => ({ tag, count }))
  })

  // 回收站书签列表
  const recycled = computed(() => {
    return bookmarks.value.filter(b => b.recycled === true)
  })

  // 归档书签列表
  const archived = computed(() => {
    return bookmarks.value.filter(b => b.archived === true)
  })

  // 扁平化 filtered 列表（用于分页）
  const flatFiltered = computed(() => {
    const f = filtered.value
    if (f && f.grouped) return Object.values(f.groups).flat()
    return f || []
  })

  // 分页相关
  const totalPages = computed(() => Math.ceil(flatFiltered.value.length / pageSize.value) || 1)
  const paginatedFiltered = computed(() => {
    const list = flatFiltered.value
    const start = (currentPage.value - 1) * pageSize.value
    return list.slice(start, start + pageSize.value)
  })

  /* =====================================================================
   *  按窗过滤 / 排序 / 分组 / 分页
   *  —— 方案 C：两个独立 computed + 分发 getter。
   *     左窗输入不会让右窗重算（各自独立追踪依赖），
   *     对外仍统一暴露 filteredFor(side) 单一入口。
   * ===================================================================== */

  /** 某一窗当前选中的分类 key（含 `smart:` 前缀的智能文件夹 key） */
  function selectedKeyFor(side) {
    if (side === 'left') return viewStateStore.organizer.leftSelectedKey
    return viewStateStore.organizer.rightSelectedKey
  }

  const SMART_PREFIX = 'smart:'

  /**
   * 按分类范围过滤后的基础集合（不含窗内筛选/排序）。
   * @param {'left'|'right'} side
   * @returns {Array<any>}
   */
  function baseListFor(side) {
    const all = bookmarks.value.filter((b) => !b.recycled && !b.archived)
    const key = selectedKeyFor(side) || ''
    if (key.startsWith(SMART_PREFIX)) {
      return smartFolderResults(key.slice(SMART_PREFIX.length))
    }
    if (side === 'left') {
      if (!key || key === 'unclassified') return all.filter((b) => !b.categoryId)
      if (key === 'all') return all
      const ids = categoriesStore.descendantIds(key)
      return all.filter((b) => ids.has(b.categoryId))
    }
    if (!key) return []
    const ids = categoriesStore.descendantIds(key)
    return all.filter((b) => ids.has(b.categoryId))
  }

  const filteredLeft = computed(() => computePane({ baseList: baseListFor('left'), pane: leftPane }))
  const filteredRight = computed(() => computePane({ baseList: baseListFor('right'), pane: rightPane }))

  /**
   * 某一窗筛选 + 排序后的扁平数组（永远返回数组）。
   * @param {'left'|'right'} side
   * @returns {Array<any>}
   */
  function filteredFor(side) {
    return side === 'left' ? filteredLeft.value : filteredRight.value
  }

  /**
   * 某一窗当前页切片。
   * @param {'left'|'right'} side
   * @returns {Array<any>}
   */
  function pagedFor(side) {
    const pane = getPane(side)
    return pageSlice(filteredFor(side), pane.page, pageSize.value)
  }

  /**
   * 某一窗分页元信息（page 已钳到合法区间）。
   * @param {'left'|'right'} side
   * @returns {{page:number,totalPages:number,total:number,pageSize:number}}
   */
  function pageInfoFor(side) {
    const pane = getPane(side)
    return pageInfo(filteredFor(side), pane.page, pageSize.value)
  }

  /**
   * 分组视图：右窗恒为单组；左窗选中具体分类时按直接归属 / 子分类 / 子分类聚合分组。
   * @param {'left'|'right'} side
   * @returns {Array<{key:string,label:string,items:Array<any>}>}
   */
  function groupsFor(side) {
    const list = filteredFor(side)
    if (side === 'right') return [{ key: 'root', label: '', items: list }]
    const key = selectedKeyFor(side) || ''
    if (!key || key === 'all' || key === 'unclassified' || key.startsWith(SMART_PREFIX)) {
      return [{ key: 'root', label: '', items: list }]
    }
    const ids = categoriesStore.descendantIds(key)
    const subs = categoriesStore.categories.filter((c) => c.parentId === key && ids.has(c.id))
    const direct = list.filter((b) => b.categoryId === key)
    const accounted = new Set(direct.map((b) => b.id))
    const groups = []
    if (direct.length > 0) groups.push({ key, label: '📁 直接归属', items: direct })
    for (const sub of subs) {
      const items = list.filter((b) => b.categoryId === sub.id)
      if (items.length === 0) continue
      groups.push({ key: sub.id, label: `${sub.icon || '📁'} ${sub.name}`, items })
      for (const b of items) accounted.add(b.id)
    }
    const others = list.filter((b) => !accounted.has(b.id))
    if (others.length > 0) groups.push({ key: 'descendants', label: '🌿 子分类聚合', items: others })
    if (groups.length === 0) groups.push({ key: 'root', label: '', items: [] })
    return groups
  }

  // 筛选条件变化时回到第一页（与原全局行为一致）
  watch(filteredLeft, () => { leftPane.page = 1 })
  watch(filteredRight, () => { rightPane.page = 1 })

  // ---- 归档操作 ----
  async function archive(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return
    const snapshot = JSON.parse(JSON.stringify(bookmarks.value[i]))
    await window.api.invoke('bm:update', id, { archived: true })
    bookmarks.value[i] = { ...bookmarks.value[i], archived: true }
    pushUndo({ type: 'update', bookmarkId: id, data: { archived: false } })
  }

  async function unarchive(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return
    const snapshot = JSON.parse(JSON.stringify(bookmarks.value[i]))
    await window.api.invoke('bm:update', id, { archived: false })
    bookmarks.value[i] = { ...bookmarks.value[i], archived: false }
    pushUndo({ type: 'update', bookmarkId: id, data: { archived: true } })
  }

  function toggleSelect(id) {
    const s = new Set(selected.value)
    if (s.has(id)) s.delete(id)
    else s.add(id)
    selected.value = s
  }
  function selectAll() {
    const f = filtered.value
    const list = (f && f.grouped) ? Object.values(f.groups).flat() : f
    selected.value = new Set(list.map(b => b.id))
  }
  function clearSelection() {
    selected.value = new Set()
  }

  /**
   * 按窗切换某一条书签的选中状态（selected 的薄封装，避免 UI 直接读写全局 ref）。
   * @param {'left'|'right'} side
   * @param {string} id
   */
  function paneToggle(side, id) {
    if (side !== 'left' && side !== 'right') return
    setActiveSide(side)
    if (paneHas(side, id)) paneDelete(side, id)
    else paneAdd(side, id)
  }
  function isSelected(id) {
    return selected.value.has(id)
  }

  // 记录打开（用于"常用"排序）
  async function recordOpen(id) {
    const i = bookmarks.value.findIndex((b) => b.id === id)
    if (i === -1) return
    const b = bookmarks.value[i]
    const openCount = (b.openCount || 0) + 1
    await window.api.invoke('bm:update', id, { openCount, lastOpenedAt: Date.now() })
    bookmarks.value[i] = { ...b, openCount, lastOpenedAt: Date.now() }
  }

  // 计算属性
  const filtered = computed(() => {
    let list = bookmarks.value
    // 回收站过滤
    if (showRecycled.value) {
      list = list.filter(b => b.recycled === true)
    } else if (showArchived.value) {
      list = list.filter(b => b.archived === true)
    } else {
      list = list.filter(b => !b.recycled && !b.archived)
    }
    if (activeCategory.value === 'unclassified') {
      list = list.filter((b) => !b.categoryId)
    } else if (activeCategory.value !== 'all' && !activeCategory.value.startsWith('smart:')) {
      const categoryId = activeCategory.value
      const categoryIds = new Set([categoryId])
      const pending = [categoryId]
      while (pending.length > 0) {
        const parentId = pending.pop()
        for (const category of categoriesStore.categories) {
          if (category.parentId === parentId && !categoryIds.has(category.id)) {
            categoryIds.add(category.id)
            pending.push(category.id)
          }
        }
      }
      list = list.filter((b) => categoryIds.has(b.categoryId))
    }
    if (statusFilter.value !== 'all') {
      list = list.filter((b) => (b.status || 'unknown') === statusFilter.value)
    }
    if (tagFilter.value) {
      list = list.filter((b) => (b.tags || []).includes(tagFilter.value))
    }
    const q = searchQuery.value.trim().toLowerCase()
    if (q) {
      list = list.filter((b) =>
        (b.title || '').toLowerCase().includes(q) ||
        (b.url || '').toLowerCase().includes(q) ||
        (b.description || '').toLowerCase().includes(q) ||
        (b.notes || '').toLowerCase().includes(q) ||
        (b.tags || []).some((t) => t.toLowerCase().includes(q))
      )
    }
    // 高级筛选：日期范围
    if (dateFrom.value) {
      const fromTs = new Date(dateFrom.value).getTime()
      list = list.filter((b) => (b.addedAt || 0) >= fromTs)
    }
    if (dateTo.value) {
      const toTs = new Date(dateTo.value).getTime() + 86400000 - 1 // 包含当天
      list = list.filter((b) => (b.addedAt || 0) <= toTs)
    }
    // 高级筛选：域名过滤
    const domainStr = domainFilter.value.trim()
    if (domainStr) {
      const domains = domainStr.split(/[,，]/).map(d => d.trim().toLowerCase()).filter(Boolean)
      if (domains.length > 0) {
        list = list.filter((b) => {
          try {
            const hostname = new URL(b.url).hostname.toLowerCase()
            return domains.some(d => hostname.includes(d))
          } catch { return false }
        })
      }
    }
    // 阅读状态筛选
    if (readFilter.value && !showRecycled.value && !showArchived.value) {
      list = list.filter((b) => (b.readStatus || 'unread') === readFilter.value)
    }
    // 排序
    const dir = sortOrder.value === 'asc' ? 1 : -1
    list = [...list].sort((a, b) => {
      // 置顶书签始终排在最前面
      if (a.pinned && !b.pinned) return -1
      if (!a.pinned && b.pinned) return 1
      if (sortBy.value === 'custom') {
        return (a.order || 0) - (b.order || 0)
      }
      if (sortBy.value === 'title') {
        return dir * (a.title || '').localeCompare(b.title || '', 'zh-CN')
      }
      if (sortBy.value === 'status') {
        const wa = STATUS_ORDER[a.status || 'unknown'] ?? 2
        const wb = STATUS_ORDER[b.status || 'unknown'] ?? 2
        return dir * (wa - wb)
      }
      if (sortBy.value === 'url') {
        return dir * (a.url || '').localeCompare(b.url || '')
      }
      if (sortBy.value === 'frequency') {
        return dir * ((a.openCount || 0) - (b.openCount || 0)) || dir * ((a.lastOpenedAt || 0) - (b.lastOpenedAt || 0))
      }
      // addedAt（默认）
      return dir * ((a.addedAt || 0) - (b.addedAt || 0))
    })
    // 按分类分组
    if (groupByCategory.value) {
      const groups = {}
      for (const b of list) {
        const catId = b.categoryId || 'unclassified'
        if (!groups[catId]) groups[catId] = []
        groups[catId].push(b)
      }
      return { grouped: true, groups }
    }
    return list
  })

  const countByCategory = computed(() => {
    const map = {}
    for (const b of bookmarks.value) {
      const k = b.categoryId || 'unclassified'
      map[k] = (map[k] || 0) + 1
    }
    return map
  })

  const stats = computed(() => {
    const active = bookmarks.value.filter(b => !b.recycled && !b.archived)
    const s = { total: active.length, ok: 0, dead: 0, warn: 0, redirect: 0, unknown: 0 }
    for (const b of active) {
      const st = b.status || 'unknown'
      if (s[st] !== undefined) s[st]++
    }
    return s
  })

  // filtered 变化时重置页码（必须在 filtered 声明之后）
  watch(filtered, () => { currentPage.value = 1 })

  async function load() {
    bookmarks.value = await window.api.invoke('bm:list')
    loaded.value = true
    return bookmarks.value
  }

  async function persistAll() {
    // 必须检查返回值：bm:save 业务失败是 `return { error }` 而不是抛异常，
    // 吞掉返回值会让「整批没写盘」看起来像成功（批量校验的结果因此一直存不进去）。
    const r = await window.api.invoke('bm:save', JSON.parse(JSON.stringify(bookmarks.value)))
    if (r && r.error) {
      console.error('[persistAll] 保存失败:', r.error)
      throw new Error(r.error)
    }
    return true
  }

  // ---- 撤销操作 ----
  function pushUndo(action) {
    undoStack.value = [...undoStack.value.slice(-(30 - 1)), action]
  }

  async function undo() {
    if (undoStack.value.length === 0) return
    const action = undoStack.value[undoStack.value.length - 1]
    undoStack.value = undoStack.value.slice(0, -1)
    switch (action.type) {
      case 'delete':
        await restore(action.bookmarkId)
        break
      case 'update': {
        await window.api.invoke('bm:update', action.bookmarkId, action.data)
        const idx = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (idx !== -1) bookmarks.value[idx] = { ...bookmarks.value[idx], ...action.data }
        break
      }
      case 'add':
        await window.api.invoke('bm:delete', action.bookmarkId)
        bookmarks.value = bookmarks.value.filter(b => b.id !== action.bookmarkId)
        break
      case 'move': {
        await window.api.invoke('bm:update', action.bookmarkId, { categoryId: action.data.categoryId })
        const mi = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (mi !== -1) bookmarks.value[mi] = { ...bookmarks.value[mi], categoryId: action.data.categoryId }
        break
      }
      case 'addTag':
      case 'removeTag': {
        await window.api.invoke('bm:update', action.bookmarkId, { tags: action.data.tags })
        const ti = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (ti !== -1) bookmarks.value[ti] = { ...bookmarks.value[ti], tags: action.data.tags }
        break
      }
      case 'batchDelete': {
        const ids = action.bookmarkIds
        const snapshots = action.data
        for (let i = 0; i < ids.length; i++) {
          await window.api.invoke('bm:update', ids[i], { recycled: false, recycledAt: null })
        }
        for (const snapshot of snapshots) {
          const si = bookmarks.value.findIndex(b => b.id === snapshot.id)
          if (si !== -1) bookmarks.value[si] = { ...bookmarks.value[si], ...snapshot }
        }
        break
      }
    }
  }

  // ---- 回收站操作 ----
  async function softDelete(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return false
    const snapshot = JSON.parse(JSON.stringify(bookmarks.value[i]))
    const updated = await window.api.invoke('bm:update', id, { recycled: true, recycledAt: new Date().toISOString() })
    if (updated) {
      bookmarks.value[i] = { ...bookmarks.value[i], recycled: true, recycledAt: new Date().toISOString() }
      pushUndo({ type: 'delete', bookmarkId: id, data: snapshot })
      return true
    }
    window.$toast && window.$toast('移入回收站失败', 'error')
    return false
  }
  async function restore(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return
    const updated = await window.api.invoke('bm:update', id, { recycled: false, recycledAt: null })
    if (updated) {
      bookmarks.value[i] = { ...bookmarks.value[i], recycled: false, recycledAt: null }
    }
  }

  async function emptyRecycleBin() {
    const recycledItems = bookmarks.value.filter(b => b.recycled === true)
    const recycledIds = new Set(recycledItems.map(b => b.id))
    for (const b of recycledItems) {
      await window.api.invoke('bm:delete', b.id)
    }
    bookmarks.value = bookmarks.value.filter(b => !recycledIds.has(b.id))
    // 清除已永久删除项的撤销记录
    undoStack.value = undoStack.value.filter(a => !recycledIds.has(a.bookmarkId))
  }

  async function add(input) {
    const bm = await window.api.invoke('bm:add', input)
    if (bm && bm.error) { window.$toast && window.$toast('添加失败: ' + bm.error, 'error'); return null }
    if (bm) {
      bookmarks.value.push(bm)
      pushUndo({ type: 'add', bookmarkId: bm.id, data: null })
    }
    return bm
  }

  async function update(id, patch, opts = {}) {
    const i = bookmarks.value.findIndex((b) => b.id === id)
    if (i === -1) return null
    // 操作前保存快照
    const snapshot = JSON.parse(JSON.stringify(bookmarks.value[i]))
    const payload = { ...patch, _isManual: !!opts.isManual }
    const updated = await window.api.invoke('bm:update', id, payload)
    if (updated && updated.error) { window.$toast && window.$toast('更新失败: ' + updated.error, 'error'); return null }
    if (updated) {
      bookmarks.value[i] = { ...bookmarks.value[i], ...updated }
      pushUndo({ type: 'update', bookmarkId: id, data: snapshot })
    }
    return updated
  }

  async function remove(id) {
    await softDelete(id)
  }

  async function togglePin(id) {
    const b = bookmarks.value.find((b) => b.id === id)
    if (!b) return
    await update(id, { pinned: !b.pinned })
  }

  async function removeBatch(ids) {
    const snapshots = []
    const idSet = new Set(ids)
    for (const id of ids) {
      const i = bookmarks.value.findIndex(b => b.id === id)
      if (i !== -1) snapshots.push({ id, snapshot: JSON.parse(JSON.stringify(bookmarks.value[i])), idx: i })
    }
    if (snapshots.length === 0) return

    // 优先走批量软删（一次 IPC、一次落盘）；旧后端没有该通道时回退逐条更新
    const now = new Date().toISOString()
    let ok = false
    try {
      const r = await window.api.invoke('bm:recycleBatch', ids)
      ok = !!(r && !r.error)
    } catch { ok = false }

    if (!ok) {
      for (const id of ids) {
        const updated = await window.api.invoke('bm:update', id, { recycled: true, recycledAt: now })
        if (!updated) continue
        const i = bookmarks.value.findIndex(b => b.id === id)
        if (i !== -1) bookmarks.value[i] = { ...bookmarks.value[i], recycled: true, recycledAt: now }
      }
    } else {
      for (const b of bookmarks.value) {
        if (idSet.has(b.id)) { b.recycled = true; b.recycledAt = now }
      }
    }
    pushUndo({ type: 'batchDelete', bookmarkIds: snapshots.map(s => s.id), data: snapshots.map(s => s.snapshot) })
  }

  function getById(id) {
    return bookmarks.value.find((b) => b.id === id)
  }

  // 移动到分类（手动）
  async function moveToCategory(id, categoryId, opts = {}) {
    const bm = getById(id)
    if (!bm) return
    const snapshot = JSON.parse(JSON.stringify(bm))
    const r = await window.api.invoke('bm:update', id, { categoryId, _isManual: true })
    if (r && !r.error) {
      const idx = bookmarks.value.findIndex(b => b.id === id)
      if (idx !== -1) {
        bookmarks.value[idx] = { ...bookmarks.value[idx], manualCategoryId: categoryId, manualSet: opts.manual !== false, categoryId }
      }
      pushUndo({ type: 'move', bookmarkId: id, data: snapshot })
    }
  }

  // 批量移动书签到分类（一次 IPC，事务友好）
  async function moveBatchToCategory(ids, categoryId, opts = {}) {
    const list = ids.map(id => ({ id, b: getById(id) })).filter(x => x.b)
    if (list.length === 0) return 0
    const snapshots = list.map(x => ({ id: x.id, data: JSON.parse(JSON.stringify(x.b)) }))
    const updates = list.map(x => ({ id: x.id, data: { categoryId, _isManual: true } }))
    const r = await window.api.invoke('bm:updateBatch', updates)
    if (r && !r.error) {
      for (const x of list) {
        const idx = bookmarks.value.findIndex(b => b.id === x.id)
        if (idx !== -1) {
          bookmarks.value[idx] = {
            ...bookmarks.value[idx],
            manualCategoryId: categoryId,
            manualSet: opts.manual !== false,
            categoryId
          }
        }
      }
      pushUndo({ type: 'moveBatch', items: snapshots })
      return list.length
    }
    return 0
  }

  // 批量添加标签
  async function addTagBatch(ids, tags) {
    for (const id of ids) {
      const b = getById(id)
      if (!b) continue
      const existing = new Set(b.tags || [])
      const newTags = tags.filter((t) => !existing.has(t))
      if (newTags.length === 0) continue
      const merged = [...existing, ...newTags]
      await update(id, { tags: merged })
    }
  }

  // 批量应用自动分类
  async function applyAutoClassify(opts) {
    const payload = JSON.parse(JSON.stringify(bookmarks.value))
    const classified = await window.api.invoke('classify:apply', payload, opts || {})
    if (!classified || classified.error) {
      window.$toast && window.$toast('自动分类失败: ' + (classified?.error || '未知错误'), 'error')
      return bookmarks.value
    }
    if (!Array.isArray(classified)) {
      window.$toast && window.$toast('自动分类返回格式异常', 'error')
      return bookmarks.value
    }
    bookmarks.value = classified
    return classified
  }

  // 从快照恢复
  async function restoreSnapshot(snapshotId) {
    const result = await window.api.invoke('snap:restore', snapshotId)
    if (!result || result.error) {
      window.$toast && window.$toast('恢复快照失败: ' + (result?.error || '未知错误'), 'error')
      return 0
    }
    await load()
    return result.restored
  }

  // 批量更新排序
  async function reorder(orders) {
    const r = await window.api.invoke('bm:reorder', orders)
    if (r && r.changed) {
      for (const o of orders) {
        const idx = bookmarks.value.findIndex(b => b.id === o.id)
        if (idx !== -1) bookmarks.value[idx] = { ...bookmarks.value[idx], order: o.order }
      }
    }
    return r
  }

  // 设置阅读状态
  async function setReadStatus(id, status) {
    await update(id, { readStatus: status })
  }

  // 智能文件夹结果
  function smartFolderResults(folderId) {
    const settingsStore = useSettingsStore()
    const folder = (settingsStore.settings.smartFolders || []).find(f => f.id === folderId)
    if (!folder) return []
    let list = bookmarks.value
    if (folder.query) {
      const q = folder.query.trim().toLowerCase()
      if (q) {
        list = list.filter(b =>
          (b.title || '').toLowerCase().includes(q) ||
          (b.url || '').toLowerCase().includes(q) ||
          (b.tags || []).some(t => t.toLowerCase().includes(q))
        )
      }
    }
    if (folder.domainFilter) {
      const domains = folder.domainFilter.split(/[,，]/).map(d => d.trim().toLowerCase()).filter(Boolean)
      if (domains.length > 0) {
        list = list.filter(b => {
          try {
            const hostname = new URL(b.url).hostname.toLowerCase()
            return domains.some(d => hostname.includes(d))
          } catch { return false }
        })
      }
    }
    if (folder.statusFilter && folder.statusFilter !== 'all') {
      list = list.filter(b => (b.status || 'unknown') === folder.statusFilter)
    }
    if (folder.tagFilter) {
      list = list.filter(b => (b.tags || []).includes(folder.tagFilter))
    }
    if (folder.dateFrom) {
      const fromTs = new Date(folder.dateFrom).getTime()
      list = list.filter(b => (b.addedAt || 0) >= fromTs)
    }
    if (folder.dateTo) {
      const toTs = new Date(folder.dateTo).getTime() + 86400000 - 1
      list = list.filter(b => (b.addedAt || 0) <= toTs)
    }
    // 保存时的阅读状态与所在分类范围（UI 新建的智能文件夹才写这两个字段，老数据缺省跳过）
    if (folder.readFilter) {
      list = list.filter(b => (b.readStatus || 'unread') === folder.readFilter)
    }
    if (folder.categoryKey && folder.categoryKey !== 'all') {
      if (folder.categoryKey === 'unclassified') {
        list = list.filter(b => !b.categoryId)
      } else {
        const ids = categoriesStore.descendantIds(folder.categoryKey)
        list = list.filter(b => ids.has(b.categoryId))
      }
    }
    return list
  }

  return {
    bookmarks, loaded, searchQuery, activeCategory, statusFilter, tagFilter, selected,
    sortBy, sortOrder, dateFrom, dateTo, domainFilter, groupByCategory, readFilter,
    filtered, flatFiltered, paginatedFiltered, countByCategory, stats, allTags,
    pageSize, currentPage, totalPages,
    showRecycled, recycledCount, recycled,
    showArchived, archivedCount, archived,
    softDelete, restore, emptyRecycleBin,
    archive, unarchive,
    undoStack, undo,
    load, persistAll, add, update, remove, removeBatch, getById,
    moveToCategory, moveBatchToCategory, addTagBatch, applyAutoClassify, restoreSnapshot,
    toggleSelect, selectAll, clearSelection, isSelected,
    // 按窗隔离的多选状态
    activeSide, setActiveSide, selectedByPane, paneSize, paneHas, paneAdd, paneDelete, paneClear, paneSelectAll, paneSet, paneToggle,
    setSort, recordOpen, reorder, togglePin, setReadStatus, smartFolderResults,
    focusMode,
    // 左右窗独立筛选 / 排序 / 分页
    leftPane, rightPane, getPane, setPaneSort, setPanePage, resetPaneFilters,
    filteredFor, groupsFor, pagedFor, pageInfoFor, filteredLeft, filteredRight,
    selectedKeyFor, baseListFor,
    // 枚举（UI 与 store 共用同一份，避免两边各写一套）
    SORT_FIELDS, STATUS_ORDER, DEFAULT_SORT_ORDER
  }
})