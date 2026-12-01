import { defineStore } from 'pinia'
import { ref, computed } from 'vue'

const BOOT_CACHE_KEY = 'bm.bootstrap.v1'
const BOOT_CACHE_LIMIT = 60
const BOOT_CACHE_TTL = 7 * 24 * 60 * 60 * 1000

/** 清除所有明文启动缓存（锁屏/保险箱上锁时立即调用）。 */
export function clearBootCaches() {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.removeItem(BOOT_CACHE_KEY)
  } catch {
    /* 忽略 */
  }
  try {
    localStorage.removeItem('bm.categories.bootstrap.v1')
  } catch {
    /* 忽略 */
  }
}

/** 锁屏开启或保险箱上锁时，禁止任何明文书签进入 localStorage。 */
function bootstrapBlocked() {
  if (typeof window === 'undefined') return false
  if (window.__BM_LOCK_ACTIVE__ === true || window.__BM_VAULT_LOCKED__ === true) {
    return true
  }
  try {
    return localStorage.getItem('bm.bootstrap.block') === '1'
  } catch {
    return false
  }
}

/** 读取上次成功启动时缓存的首页 60 条（仅 Tauri 环境使用）。 */
function readBootstrap() {
  if (typeof localStorage === 'undefined') return []
  if (bootstrapBlocked()) {
    clearBootCaches()
    return []
  }
  try {
    const raw = localStorage.getItem(BOOT_CACHE_KEY)
    if (!raw) return []
    const parsed = JSON.parse(raw)
    if (!parsed || !Array.isArray(parsed.items)) return []
    if (Date.now() - Number(parsed.at || 0) > BOOT_CACHE_TTL) return []
    return parsed.items
  } catch {
    return []
  }
}

/** 缓存首页 60 条，供下次冷启动在 IPC 返回前直接渲染。 */
function writeBootstrap(items) {
  if (typeof localStorage === 'undefined' || !Array.isArray(items)) return
  if (bootstrapBlocked()) {
    clearBootCaches()
    return
  }
  try {
    if (items.length === 0) {
      // 数据库已空：必须清掉旧缓存，否则下次启动会闪出已删除的书签
      localStorage.removeItem(BOOT_CACHE_KEY)
      return
    }
    localStorage.setItem(
      BOOT_CACHE_KEY,
      JSON.stringify({ at: Date.now(), items: items.slice(0, BOOT_CACHE_LIMIT) })
    )
  } catch {
    /* 配额不足时静默放弃，不影响主流程 */
  }
}

export const useBookmarksStore = defineStore('bookmarks', () => {
  const bookmarks = ref([])
  const loaded = ref(false)

  // 首屏内存预读：上次启动的 60 条先进入状态，Vue 挂载后立即可渲染；
  // 随后 refreshFirstPage 用 SQLite 的真实分页结果校正（stale-while-revalidate）。
  const canBootstrap =
    typeof window !== 'undefined' && typeof window.api?.invokeTyped === 'function'
  const cached = canBootstrap ? readBootstrap() : []
  const bootstrapped = ref(cached.length > 0)
  if (cached.length > 0) {
    bookmarks.value = cached
    loaded.value = true
  }
  // 撤销栈（保留给批量删除/移动的撤销记录）
  const undoStack = ref([])

  // 所有标签（去重，按使用次数降序）
  const allTags = computed(() => {
    const map = {}
    for (const b of bookmarks.value) {
      for (const t of (b.tags || [])) map[t] = (map[t] || 0) + 1
    }
    return Object.entries(map).sort((a, b) => b[1] - a[1]).map(([tag, count]) => ({ tag, count }))
  })

  const recycledCount = computed(() => bookmarks.value.filter((b) => b.recycled === true).length)
  const archivedCount = computed(() => bookmarks.value.filter((b) => b.archived === true).length)

  // ---- 归档操作 ----
  async function archive(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return false
    const r = await window.api.invoke('bm:update', id, { archived: true })
    if (r && r.error) {
      window.$toast && window.$toast('归档失败: ' + r.error, 'error')
      return false
    }
    bookmarks.value[i] = { ...bookmarks.value[i], archived: true }
    pushUndo({ type: 'update', bookmarkId: id, data: { archived: false } })
    return true
  }

  async function unarchive(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return false
    const r = await window.api.invoke('bm:update', id, { archived: false })
    if (r && r.error) {
      window.$toast && window.$toast('取消归档失败: ' + r.error, 'error')
      return false
    }
    bookmarks.value[i] = { ...bookmarks.value[i], archived: false }
    pushUndo({ type: 'update', bookmarkId: id, data: { archived: true } })
    return true
  }

  // 记录打开（用于"常用"排序）
  async function recordOpen(id) {
    const i = bookmarks.value.findIndex((b) => b.id === id)
    if (i === -1) return
    const b = bookmarks.value[i]
    const openCount = (b.openCount || 0) + 1
    const r = await window.api.invoke('bm:update', id, { openCount, lastOpenedAt: Date.now() })
    if (r && r.error) return
    bookmarks.value[i] = { ...b, openCount, lastOpenedAt: Date.now() }
  }

  // 计算属性
  const stats = computed(() => {
    const active = bookmarks.value.filter(b => !b.recycled && !b.archived)
    const s = { total: active.length, ok: 0, dead: 0, warn: 0, redirect: 0, unknown: 0 }
    for (const b of active) {
      const st = b.status || 'unknown'
      if (s[st] !== undefined) s[st]++
    }
    return s
  })

  /**
   * 分层加载：
   *   1) 先用 SQLite 分页命令取首屏可见的一页 → 立刻可交互；
   *   2) 空闲时再补齐全量，保证筛选/统计/搜索的完整语义。
   * 小数据量下两者几乎同时完成；大数据量下首屏不再等待全量序列化。
   */
  async function load() {
    if (loaded.value) {
      // 首屏缓存命中：先用真实分页校正，再在空闲时补齐全量；
      // 一旦全量加载过（bootstrapped=false），后续 load 直接全量刷新，
      // 绝不能用 60 条首页覆盖已经完整的列表（导入/分类后截断的根因）。
      if (!bootstrapped.value) return reload()
      await refreshFirstPage()
      bootstrapped.value = false
      scheduleFullLoad()
      return bookmarks.value
    }

    await refreshFirstPage()

    if (!loaded.value) {
      bookmarks.value = await window.api.invoke('bm:list')
      loaded.value = true
    }
    bootstrapped.value = false

    scheduleFullLoad()
    return bookmarks.value
  }

  /**
   * 取 SQLite 首页分页并写入启动缓存。
   * 返回是否成功拿到分页结果。
   */
  async function refreshFirstPage() {
    if (typeof window === 'undefined' || typeof window.api?.invokeTyped !== 'function') {
      return false
    }
    try {
      const page = await window.api.invokeTyped('get_bookmarks_paged', {
        // 首屏只取 60 条：满足「骨架 → 首屏数据」的最短路径，
        // 剩余数据由 scheduleFullLoad 在首帧之后空闲补齐。
        params: { page: 1, pageSize: 60 }
      })
      if (page && Array.isArray(page.items)) {
        bookmarks.value = page.items
        loaded.value = true
        writeBootstrap(page.items)
        return true
      }
    } catch (err) {
      console.warn('[bookmarks] 分页首屏加载失败，回退全量', err)
    }
    return false
  }

  // 全量加载可重入：同一时刻只跑一个，完成后允许下次 load 再次校正
  let fullLoadPromise = null
  function scheduleFullLoad({ immediate = false } = {}) {
    if (fullLoadPromise) return fullLoadPromise
    const run = async () => {
      try {
        const all = await window.api.invoke('bm:list')
        // 不再按「长度相等」跳过：条数碰巧一致但内容已变时必须覆盖
        if (Array.isArray(all)) {
          bookmarks.value = all
          writeBootstrap(all)
        }
      } catch (err) {
        console.warn('[bookmarks] 后台全量加载失败', err)
      } finally {
        fullLoadPromise = null
      }
    }
    if (!immediate && typeof window !== 'undefined' && typeof window.requestIdleCallback === 'function') {
      fullLoadPromise = new Promise((resolve) => {
        window.requestIdleCallback(() => { run().finally(resolve) }, { timeout: 1200 })
      })
    } else {
      fullLoadPromise = run()
    }
    return fullLoadPromise
  }

  /** 强制从数据库重新拉取全量（导入、批改、快照恢复、切库之后使用）。 */
  async function reload() {
    fullLoadPromise = null
    const all = await window.api.invoke('bm:list')
    if (Array.isArray(all)) {
      bookmarks.value = all
      writeBootstrap(all)
    }
    loaded.value = true
    bootstrapped.value = false
    return bookmarks.value
  }

  // ---- 撤销操作 ----
  function pushUndo(action) {
    undoStack.value = [...undoStack.value.slice(-(30 - 1)), action]
  }

  /**
   * 撤销上一步。
   *
   * 返回 `Promise<boolean>`：只有真正执行了撤销才返回 `true`。
   * 空栈 / 后端报错 / 全部失败都返回 `false`，调用方据此决定是否提示成功——
   * 否则 Ctrl+Z 在空栈上也会弹「已撤销」，变成假反馈。
   */
  async function undo() {
    if (undoStack.value.length === 0) return false
    const action = undoStack.value[undoStack.value.length - 1]
    undoStack.value = undoStack.value.slice(0, -1)
    switch (action.type) {
      case 'delete': {
        const ok = await restore(action.bookmarkId)
        return ok === true
      }
      case 'update': {
        const r = await window.api.invoke('bm:update', action.bookmarkId, action.data)
        if (r && r.error) {
          window.$toast && window.$toast('撤销失败: ' + r.error, 'error')
          return false
        }
        const idx = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (idx !== -1) bookmarks.value[idx] = { ...bookmarks.value[idx], ...action.data }
        return true
      }
      case 'add': {
        const r = await window.api.invoke('bm:delete', action.bookmarkId)
        if (r && r.error) {
          window.$toast && window.$toast('撤销新增失败: ' + r.error, 'error')
          return false
        }
        bookmarks.value = bookmarks.value.filter(b => b.id !== action.bookmarkId)
        return true
      }
      case 'move': {
        const r = await window.api.invoke('bm:update', action.bookmarkId, { categoryId: action.data.categoryId })
        if (r && r.error) {
          window.$toast && window.$toast('撤销移动失败: ' + r.error, 'error')
          return false
        }
        const mi = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (mi !== -1) bookmarks.value[mi] = { ...bookmarks.value[mi], categoryId: action.data.categoryId }
        return true
      }
      case 'addTag':
      case 'removeTag': {
        const r = await window.api.invoke('bm:update', action.bookmarkId, { tags: action.data.tags })
        if (r && r.error) {
          window.$toast && window.$toast('撤销标签失败: ' + r.error, 'error')
          return false
        }
        const ti = bookmarks.value.findIndex(b => b.id === action.bookmarkId)
        if (ti !== -1) bookmarks.value[ti] = { ...bookmarks.value[ti], tags: action.data.tags }
        return true
      }
      case 'moveBatch': {
        const items = Array.isArray(action.items) ? action.items : []
        if (items.length === 0) return false
        const updates = items.map((it) => ({
          id: it.id,
          data: {
            categoryId: it.data.categoryId ?? null,
            manualCategoryId: it.data.manualCategoryId ?? null,
            manualSet: it.data.manualSet === true,
            _isManual: it.data.manualSet === true
          }
        }))
        const r = await window.api.invoke('bm:updateBatch', updates)
        if (r && r.error) {
          window.$toast && window.$toast('撤销批量移动失败: ' + r.error, 'error')
          return false
        }
        for (const it of items) {
          const idx = bookmarks.value.findIndex(b => b.id === it.id)
          if (idx !== -1) {
            bookmarks.value[idx] = {
              ...bookmarks.value[idx],
              categoryId: it.data.categoryId ?? null,
              manualCategoryId: it.data.manualCategoryId ?? null,
              manualSet: it.data.manualSet === true
            }
          }
        }
        return true
      }
      case 'batchDelete': {
        const ids = Array.isArray(action.bookmarkIds) ? action.bookmarkIds : []
        const snapshots = Array.isArray(action.data) ? action.data : []
        if (ids.length === 0) return false
        // 单次批量还原 IPC：逐条 update 在几百条时会打出几百次 SQLite 写入
        let restored = new Set()
        try {
          const r = await window.api.invoke('bm:restoreBatch', ids)
          // 返回空 / 报错 / 零恢复都不算撤销成功，避免 Ctrl+Z 假反馈
          if (!r || r.error || Number(r.count ?? 0) <= 0) return false
          restored = new Set(ids)
        } catch {
          // 旧后端没有批量通道（调用直接抛错）时回退逐条
          for (const id of ids) {
            const r = await window.api.invoke('bm:update', id, { recycled: false, recycledAt: null })
            if (r && !r.error) restored.add(id)
          }
        }
        for (const snapshot of snapshots) {
          if (!restored.has(snapshot.id)) continue
          const si = bookmarks.value.findIndex(b => b.id === snapshot.id)
          if (si !== -1) bookmarks.value[si] = { ...bookmarks.value[si], ...snapshot }
        }
        // 快照缺失（历史撤销项）时至少把 recycled 标记清掉
        if (snapshots.length === 0) {
          for (const b of bookmarks.value) {
            if (restored.has(b.id)) { b.recycled = false; b.recycledAt = null }
          }
        }
        if (restored.size === 0) return false
        if (restored.size !== ids.length) {
          window.$toast && window.$toast('部分书签恢复失败，请重试', 'error')
        }
        return true
      }
      default:
        return false
    }
  }

  /** 清空撤销栈：切换环境 / 数据目录后旧记录指向的书签已不属于当前库。 */
  function clearUndoStack() {
    undoStack.value = []
  }

  /**
   * 按书签 ID 剪除失效的撤销记录。
   *
   * 永久删除后这些 ID 已不存在，留着会让下次 Ctrl+Z 变成一次必然失败的空操作。
   * 需同时覆盖三种形态：单条 `bookmarkId`、批量 `bookmarkIds`、批量移动 `items`。
   * @param {string[]} ids
   */
  function pruneUndoForIds(ids) {
    const removed = new Set((Array.isArray(ids) ? ids : []).filter(Boolean))
    if (removed.size === 0) return
    undoStack.value = undoStack.value.filter((action) => {
      if (action.bookmarkId && removed.has(action.bookmarkId)) return false
      if (Array.isArray(action.bookmarkIds) && action.bookmarkIds.some((id) => removed.has(id))) return false
      // moveBatch 的记录主体在 items 里，逐个 id 比对
      if (Array.isArray(action.items) && action.items.some((it) => removed.has(it?.id))) return false
      return true
    })
  }

  // ---- 回收站操作 ----
  async function softDelete(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return false
    const snapshot = JSON.parse(JSON.stringify(bookmarks.value[i]))
    const updated = await window.api.invoke('bm:update', id, { recycled: true, recycledAt: new Date().toISOString() })
    if (updated && !updated.error) {
      bookmarks.value[i] = { ...bookmarks.value[i], recycled: true, recycledAt: new Date().toISOString() }
      pushUndo({ type: 'delete', bookmarkId: id, data: snapshot })
      return true
    }
    window.$toast && window.$toast('移入回收站失败: ' + (updated?.error || '未知错误'), 'error')
    return false
  }
  async function restore(id) {
    const i = bookmarks.value.findIndex(b => b.id === id)
    if (i === -1) return false
    const updated = await window.api.invoke('bm:update', id, { recycled: false, recycledAt: null })
    if (updated && !updated.error) {
      bookmarks.value[i] = { ...bookmarks.value[i], recycled: false, recycledAt: null }
      return true
    }
    window.$toast && window.$toast('恢复失败: ' + (updated?.error || '未知错误'), 'error')
    return false
  }

  async function emptyRecycleBin() {
    const recycledItems = bookmarks.value.filter(b => b.recycled === true)
    if (recycledItems.length === 0) return true
    // 单次 IPC 清空：逐条 bm:delete 在回收站上千条时会把 UI 卡住几十秒
    let result = null
    try {
      result = await window.api.invoke('bm:emptyTrash')
    } catch {
      result = null
    }
    if (!result || result.error) {
      window.$toast && window.$toast(
        `清空回收站失败: ${result?.error || '当前环境不支持该操作'}`,
        'error'
      )
      return false
    }
    const removedIds = new Set(recycledItems.map(b => b.id))
    bookmarks.value = bookmarks.value.filter(b => !removedIds.has(b.id))
    // 已永久删除的条目不再可撤销：清掉单条 / 批量 / moveBatch 三种记录
    pruneUndoForIds([...removedIds])
    return true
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
    const payload = { ...patch, _isManual: opts.isManual ?? patch._isManual ?? false }
    const updated = await window.api.invoke('bm:update', id, payload)
    if (updated && updated.error) { window.$toast && window.$toast('更新失败: ' + updated.error, 'error'); return null }
    if (updated) {
      bookmarks.value[i] = { ...bookmarks.value[i], ...updated }
      pushUndo({ type: 'update', bookmarkId: id, data: snapshot })
    }
    return updated
  }

  async function remove(id) {
    return softDelete(id)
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
        if (!updated || updated.error) continue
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
    if (!bm) return false
    const snapshot = JSON.parse(JSON.stringify(bm))
    const isManual = opts.manual !== false
    const r = await window.api.invoke('bm:update', id, { categoryId, _isManual: isManual })
    if (r && !r.error) {
      const idx = bookmarks.value.findIndex(b => b.id === id)
      if (idx !== -1) {
        const next = { ...bookmarks.value[idx], categoryId }
        // 自动分类不得污染手动标记，与后端 _isManual=false 的语义保持一致
        if (isManual) {
          next.manualCategoryId = categoryId
          next.manualSet = true
        }
        bookmarks.value[idx] = next
      }
      pushUndo({ type: 'move', bookmarkId: id, data: snapshot })
      return true
    } else if (r && r.error) {
      window.$toast && window.$toast('移动失败: ' + r.error, 'error')
    }
    return false
  }

  // 批量移动书签到分类（一次 IPC，事务友好）
  async function moveBatchToCategory(ids, categoryId, opts = {}) {
    const list = ids.map(id => ({ id, b: getById(id) })).filter(x => x.b)
    if (list.length === 0) return 0
    const snapshots = list.map(x => ({ id: x.id, data: JSON.parse(JSON.stringify(x.b)) }))
    const isManual = opts.manual !== false
    const updates = list.map(x => ({ id: x.id, data: { categoryId, _isManual: isManual } }))
    const r = await window.api.invoke('bm:updateBatch', updates)
    if (r && !r.error) {
      for (const x of list) {
        const idx = bookmarks.value.findIndex(b => b.id === x.id)
        if (idx !== -1) {
          const next = {
            ...bookmarks.value[idx],
            categoryId
          }
          // 自动分类只更新分类归属，保留原有手动标记
          if (isManual) {
            next.manualCategoryId = categoryId
            next.manualSet = true
          }
          bookmarks.value[idx] = next
        }
      }
      pushUndo({ type: 'moveBatch', items: snapshots })
      return list.length
    }
    if (r && r.error) {
      window.$toast && window.$toast('批量移动失败: ' + r.error, 'error')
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
    const result = await window.api.invoke('classify:apply', payload, opts || {})
    if (!result || result.error) {
      window.$toast && window.$toast('自动分类失败: ' + (result?.error || '未知错误'), 'error')
      return null
    }
    if (result.ok !== true) {
      window.$toast && window.$toast('自动分类返回格式异常', 'error')
      return null
    }
    return result
  }

  // 从快照恢复
  async function restoreSnapshot(snapshotId) {
    const result = await window.api.invoke('snap:restore', snapshotId)
    if (!result || result.error) {
      window.$toast && window.$toast('恢复快照失败: ' + (result?.error || '未知错误'), 'error')
      return 0
    }
    await reload()
    // 快照恢复会整体替换书签库：旧撤销记录指向的条目可能已被删除或改写
    clearUndoStack()
    return result.restored
  }

  // 批量更新排序
  async function reorder(orders) {
    const r = await window.api.invoke('bm:reorder', orders)
    if (r && r.error) {
      window.$toast && window.$toast('排序保存失败: ' + r.error, 'error')
      return r
    }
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

  return {
    bookmarks, loaded, bootstrapped, stats, allTags,
    recycledCount, archivedCount,
    softDelete, restore, emptyRecycleBin,
    archive, unarchive,
    undoStack, undo, clearUndoStack, pruneUndoForIds,
    load, reload, add, update, remove, removeBatch, getById,
    moveToCategory, moveBatchToCategory, addTagBatch, applyAutoClassify, restoreSnapshot,
    recordOpen, reorder, togglePin, setReadStatus
  }
})


