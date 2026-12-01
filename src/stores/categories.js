import { defineStore } from 'pinia'
import { ref, computed } from 'vue'

/**
 * 给定一组分类与起始 id，返回「包含自身」的整棵子树 id 集合。
 * @param {Array<{id:string,parentId:string|null}>} categories
 * @param {string|null|undefined} id
 * @returns {Set<string>}
 */
export function collectDescendantIds(categories, id) {
  const set = new Set()
  if (!id) return set
  set.add(id)
  const stack = [id]
  while (stack.length > 0) {
    const pid = stack.pop()
    for (const c of categories) {
      if (c.parentId === pid && !set.has(c.id)) {
        set.add(c.id)
        stack.push(c.id)
      }
    }
  }
  return set
}

/**
 * 判断 ancestorId 是否是 descendantId 的祖先（不含自身）。
 * @param {Array<{id:string,parentId:string|null}>} categories
 * @param {string} ancestorId
 * @param {string} descendantId
 * @returns {boolean}
 */
export function isAncestorOf(categories, ancestorId, descendantId) {
  if (!ancestorId || !descendantId) return false
  const byId = new Map()
  for (const c of categories) byId.set(c.id, c)
  let cur = byId.get(descendantId)
  while (cur && cur.parentId) {
    if (cur.parentId === ancestorId) return true
    cur = byId.get(cur.parentId)
  }
  return false
}

const CAT_CACHE_KEY = 'bm.categories.bootstrap.v1'

function categoryCacheBlocked() {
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

function readCategoryCache() {
  if (typeof localStorage === 'undefined') return []
  if (categoryCacheBlocked()) {
    try {
      localStorage.removeItem(CAT_CACHE_KEY)
    } catch {
      /* 忽略 */
    }
    return []
  }
  try {
    const raw = localStorage.getItem(CAT_CACHE_KEY)
    const parsed = raw ? JSON.parse(raw) : null
    return Array.isArray(parsed) ? parsed : []
  } catch {
    return []
  }
}

function writeCategoryCache(list) {
  if (typeof localStorage === 'undefined' || !Array.isArray(list)) return
  if (categoryCacheBlocked()) {
    try {
      localStorage.removeItem(CAT_CACHE_KEY)
    } catch {
      /* 忽略 */
    }
    return
  }
  try {
    localStorage.setItem(CAT_CACHE_KEY, JSON.stringify(list))
  } catch {
    /* 配额不足时放弃缓存 */
  }
}

export const useCategoriesStore = defineStore('categories', () => {
  const categories = ref([])
  const loaded = ref(false)

  // 分类树同样做首屏预读：左栏不必等待 IPC 即可渲染
  if (typeof window !== 'undefined' && typeof window.api?.invoke === 'function') {
    const cached = readCategoryCache()
    if (cached.length > 0) {
      categories.value = cached
      loaded.value = true
    }
  }

  const sorted = computed(() => [...categories.value].sort((a, b) => (a.order ?? 0) - (b.order ?? 0)))
  const byId = computed(() => {
    const map = {}
    for (const c of categories.value) map[c.id] = c
    return map
  })
  // 树形结构（用于分类管理弹窗等保留全量数据的地方）
  const tree = computed(() => buildTree(sorted.value))

  function buildTree(list) {
    const map = {}
    for (const c of list) {
      map[c.id] = { ...c, children: [] }
    }
    const roots = []
    for (const c of list) {
      if (c.parentId && map[c.parentId]) {
        map[c.parentId].children.push(map[c.id])
      } else {
        roots.push(map[c.id])
      }
    }
    const sortChildren = (nodes) => {
      for (const n of nodes) {
        n.children.sort((a, b) => (a.order ?? 0) - (b.order ?? 0))
        sortChildren(n.children)
      }
    }
    sortChildren(roots)
    return roots
  }

  async function load() {
    const all = await window.api.invoke('cat:list')
    if (Array.isArray(all)) {
      categories.value = all
      writeCategoryCache(all)
    }
    loaded.value = true
  }

  async function save(list) {
    const previous = categories.value
    categories.value = list
    // synthetic 只是渲染占位，绝不能落盘成「导入-cat-xxx」幽灵分类
    const payload = list.filter((c) => !c.synthetic)
    try {
      const r = await window.api.invoke('cat:save', JSON.parse(JSON.stringify(payload)))  // 深拷贝确保序列化
      if (r && r.error) throw new Error(r.error)
      return r
    } catch (err) {
      // 写盘失败必须回滚内存，避免 UI 与磁盘分裂
      categories.value = previous
      throw err
    }
  }

  async function add(cat) {
    const maxOrder = categories.value.reduce((m, c) => Math.max(m, c.order ?? 0), -1)
    const newCat = {
      id: 'cat-' + Date.now() + '-' + Math.random().toString(36).slice(2, 5),
      name: cat.name || '新分类',
      icon: cat.icon || '📁',
      color: cat.color || '#64748b',
      order: maxOrder + 1,
      parentId: cat.parentId || null,
      tags: cat.tags || [],
      // 分类来源：'manual' = 用户手动创建；'imported' = 浏览器/HTML/CSV/JSON/Pocket 等导入流
      // 默认新建为手动分类，避免导入流意外写入手动树
      origin: cat.origin || (cat.manual === false ? 'imported' : 'manual'),
      // 兼容旧数据：origin 缺省时按 manual 字段认定
      manual: cat.manual === undefined ? (cat.origin === 'imported' ? false : true) : !!cat.manual
    }
    categories.value.push(newCat)
    try {
      await save(categories.value)
    } catch (e) {
      // 保存失败回滚 UI，避免出现"内存有数据但磁盘没有"的鬼影
      const i = categories.value.findIndex((c) => c.id === newCat.id)
      if (i !== -1) categories.value.splice(i, 1)
      throw e
    }
    return newCat
  }

  async function update(id, patch) {
    const i = categories.value.findIndex((c) => c.id === id)
    if (i !== -1) {
      categories.value[i] = { ...categories.value[i], ...patch }
      await save(categories.value)
    }
  }

  async function remove(id) {
    const previous = categories.value
    categories.value = categories.value.filter((c) => c.id !== id)
    try {
      await save(categories.value)
    } catch (err) {
      // 落盘失败必须恢复内存，绝不能让 UI 与真实库分裂
      categories.value = previous
      throw err
    }
  }

  async function reorder(newList) {
    newList.forEach((c, i) => { c.order = i })
    categories.value = newList
    await save(categories.value)
  }

  // 给定分类 id，返回「包含自身」的整棵子树 id 列表
  function descendantIds(id) {
    return collectDescendantIds(categories.value, id)
  }

  // 给定一组 id，返回其全部后代 id 的并集（含自身）
  function descendantIdsUnion(ids) {
    const set = new Set()
    for (const id of ids) {
      const sub = descendantIds(id)
      for (const v of sub) set.add(v)
    }
    return set
  }

  // 判断 ancestorId 是否是 descendantId 的祖先（用于拖拽防循环）
  function isAncestor(ancestorId, descendantId) {
    return isAncestorOf(categories.value, ancestorId, descendantId)
  }

  // 给定一条「从根到当前」的路径（不含根 id），按顺序 ensure 出分类节点
  // 例如 path = ['工具', '开发', 'IDE'] 会保证存在：
  //   工具 / 工具 › 开发 / 工具 › 开发 › IDE
  // 同一名字同名时复用第一个匹配节点（按 parentId + name 定位）
  // 选项 options: { origin: 'imported' | 'manual', icon, color }
  // 返回最终叶子节点的 id
  function ensureByPath(path, options = {}) {
    if (!Array.isArray(path) || path.length === 0) return null
    const origin = options.origin || 'imported'
    let parentId = null
    let created = null
    for (const seg of path) {
      const name = String(seg || '').trim()
      if (!name) continue
      const exist = categories.value.find(
        (c) => c.parentId === parentId && c.name === name && (c.origin || (c.manual === false ? 'imported' : 'manual')) === origin
      )
      if (exist) {
        parentId = exist.id
        created = exist
        continue
      }
      // 同步创建（不 await save，调用方统一收尾）
      const maxOrder = categories.value.reduce((m, c) => Math.max(m, c.order ?? 0), -1)
      const newCat = {
        id: 'cat-' + Date.now() + '-' + Math.random().toString(36).slice(2, 5),
        name,
        icon: options.icon || '📁',
        color: options.color || '#64748b',
        order: maxOrder + 1,
        parentId,
        tags: [],
        origin,
        manual: origin !== 'imported'
      }
      categories.value.push(newCat)
      parentId = newCat.id
      created = newCat
    }
    return created?.id || null
  }

  // 启动回填：把孤立分类 id（bookmark.categoryId 指向但 cats.byId 里没有的 id）
  // 仅在内存中创建临时占位节点，保证 imported 树可渲染。
  // 绝不写回 SQLite：环境切换的瞬时旧数据绝不能沉淀成「导入-cat-xxx」幽灵分类。
  function backfillOrphans(bookmarkList) {
    const known = new Set(categories.value.map((c) => c.id))
    const ids = new Set()
    for (const b of (bookmarkList || [])) {
      const cid = b?.categoryId
      if (cid && !known.has(cid) && !ids.has(cid)) ids.add(cid)
    }
    if (ids.size === 0) return []
    const created = []
    for (const id of ids) {
      const maxOrder = categories.value.reduce((m, c) => Math.max(m, c.order ?? 0), -1)
      const placeholder = {
        id,
        name: '导入-' + id,
        icon: '📁',
        color: '#64748b',
        order: maxOrder + 1,
        parentId: null,
        tags: [],
        origin: 'imported',
        manual: false,
        synthetic: true
      }
      categories.value.push(placeholder)
      known.add(id)
      created.push(placeholder)
    }
    return created
  }

  return { categories, sorted, tree, byId, loaded, load, save, add, update, remove, reorder, descendantIds, descendantIdsUnion, isAncestor, ensureByPath, backfillOrphans }
})
