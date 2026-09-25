// 分类环境管理
// 每个环境包含独立的分类列表和书签分类映射
// 切换环境时，保存当前环境的分类和映射，加载目标环境的分类和映射

import path from 'node:path'
import { DATA_DIR, readJSON, writeJSON, loadBookmarks, saveBookmarks, loadCategories, saveCategories, withDomainTx } from './store.js'

const ENV_FILE = path.join(DATA_DIR, 'category-environments.json')

// 环境数据结构：
// {
//   environments: [
//     { id, name, categories: [...], bookmarkMappings: { bookmarkId: { categoryId, manualSet } }, createdAt }
//   ],
//   currentEnvId: 'xxx'
// }

export function loadEnvironments() {
  return readJSON(ENV_FILE, { environments: [], currentEnvId: null })
}

export function saveEnvironments(data) {
  writeJSON(ENV_FILE, data)
}

export function getCurrentEnvironment() {
  const data = loadEnvironments()
  return data.environments.find(e => e.id === data.currentEnvId) || null
}

// 初始化默认环境（首次使用时自动创建）
// 注：本函数只写 category-environments.json（本批不接管的域），仍声明为 async，
// 是为了与 switchEnvironment / createEnvironment / mirrorEnvironment 的调用方保持一致，
// 后续若涉及已接管域的写，无需再改签名。
export async function ensureDefaultEnvironment() {
  const data = loadEnvironments()
  if (data.environments.length === 0) {
    const cats = loadCategories()
    const bookmarks = loadBookmarks()
    const mappings = {}
    for (const bm of bookmarks) {
      if (bm.categoryId) {
        mappings[bm.id] = {
          categoryId: bm.categoryId,
          manualSet: !!bm.manualSet
        }
      }
    }
    const defaultEnv = {
      id: 'env-default-' + Date.now(),
      name: '默认环境',
      categories: cats,
      bookmarkMappings: mappings,
      createdAt: Date.now()
    }
    data.environments.push(defaultEnv)
    data.currentEnvId = defaultEnv.id
    saveEnvironments(data)
  }
  // 如果 currentEnvId 无效，修正为第一个环境
  if (!data.environments.find(e => e.id === data.currentEnvId)) {
    data.currentEnvId = data.environments[0]?.id || null
    if (data.currentEnvId) saveEnvironments(data)
  }
  return data
}

// 创建新环境
// copyCurrent 为 true 时复制当前环境的分类（类似镜像但不复制书签映射）
export async function createEnvironment(name, copyCurrent = false) {
  await ensureDefaultEnvironment()
  const data = loadEnvironments()

  let categories = []
  if (copyCurrent) {
    // 从当前环境复制分类
    categories = JSON.parse(JSON.stringify(loadCategories()))
  }

  const newEnv = {
    id: 'env-' + Date.now() + '-' + Math.random().toString(36).slice(2, 5),
    name: name || '新环境',
    categories,
    bookmarkMappings: {},
    createdAt: Date.now()
  }
  data.environments.push(newEnv)
  saveEnvironments(data)
  return { ok: true, env: newEnv }
}

// 切换环境：保存当前 -> 加载目标
//
// 整个过程（读 categories/bookmarks → 改 → 写 categories → 写 bookmarks）必须在
// 域事务锁内：saveXxx 是 async，中间有 yield 点，并发调用会互相覆盖。
export async function switchEnvironment(envId) {
  return await withDomainTx(['categories', 'bookmarks'], async () => {
    const data = loadEnvironments()
    const targetEnv = data.environments.find(e => e.id === envId)
    if (!targetEnv) return { ok: false, error: '环境不存在' }
    if (envId === data.currentEnvId) return { ok: false, error: '已是当前环境' }

    // 1. 保存当前环境的分类和书签映射
    const currentEnv = data.environments.find(e => e.id === data.currentEnvId)
    if (currentEnv) {
      currentEnv.categories = loadCategories()
      const currentBookmarks = loadBookmarks()
      const mappings = {}
      for (const bm of currentBookmarks) {
        if (bm.categoryId) {
          mappings[bm.id] = {
            categoryId: bm.categoryId,
            manualSet: !!bm.manualSet
          }
        }
      }
      currentEnv.bookmarkMappings = mappings
    }

    // 2. 设置当前环境
    data.currentEnvId = envId
    saveEnvironments(data)

    // 3. 加载目标环境的分类
    await saveCategories(targetEnv.categories || [])

    // 4. 应用目标环境的书签映射
    const bookmarks = loadBookmarks()
    const mappings = targetEnv.bookmarkMappings || {}
    for (const bm of bookmarks) {
      const mapping = mappings[bm.id]
      if (mapping && typeof mapping === 'object') {
        // 新格式：{ categoryId, manualSet }
        bm.categoryId = mapping.categoryId || null
        bm.manualCategoryId = mapping.categoryId || null
        bm.manualSet = !!mapping.manualSet
      } else if (mapping) {
        // 旧格式兼容：mapping 直接是 categoryId 字符串
        bm.categoryId = mapping
        bm.manualCategoryId = mapping
        bm.manualSet = false
      } else {
        // 无映射：清除分类
        bm.categoryId = null
        bm.manualCategoryId = null
        bm.manualSet = false
      }
    }
    await saveBookmarks(bookmarks)

    return { ok: true, env: { id: targetEnv.id, name: targetEnv.name } }
  })
}

// 镜像环境：复制当前环境（含分类和书签映射）创建新环境
export async function mirrorEnvironment(newName) {
  await ensureDefaultEnvironment()
  const data = loadEnvironments()
  const currentEnv = data.environments.find(e => e.id === data.currentEnvId)
  if (!currentEnv) return { ok: false, error: '无当前环境' }

  // 同步当前环境的最新状态
  const currentCategories = loadCategories()
  const bookmarks = loadBookmarks()
  const currentMappings = {}
  for (const bm of bookmarks) {
    if (bm.categoryId) {
      currentMappings[bm.id] = {
        categoryId: bm.categoryId,
        manualSet: !!bm.manualSet
      }
    }
  }

  const newEnv = {
    id: 'env-' + Date.now() + '-' + Math.random().toString(36).slice(2, 5),
    name: newName || (currentEnv.name + ' (镜像)'),
    categories: JSON.parse(JSON.stringify(currentCategories)),
    bookmarkMappings: JSON.parse(JSON.stringify(currentMappings)),
    createdAt: Date.now()
  }
  data.environments.push(newEnv)
  saveEnvironments(data)
  return { ok: true, env: newEnv }
}

// 删除环境
export function deleteEnvironment(envId) {
  const data = loadEnvironments()
  if (data.environments.length <= 1) return { ok: false, error: '至少保留一个环境' }
  if (envId === data.currentEnvId) return { ok: false, error: '不能删除当前环境' }
  data.environments = data.environments.filter(e => e.id !== envId)
  saveEnvironments(data)
  return { ok: true }
}

// 重命名环境
export function renameEnvironment(envId, newName) {
  const data = loadEnvironments()
  const env = data.environments.find(e => e.id === envId)
  if (!env) return { ok: false, error: '环境不存在' }
  env.name = newName
  saveEnvironments(data)
  return { ok: true }
}

// 获取环境列表（不包含 categories/mappings 详情，减少 IPC 传输量）
export async function listEnvironments() {
  const data = await ensureDefaultEnvironment()
  return {
    environments: data.environments.map(e => ({
      id: e.id,
      name: e.name,
      categoryCount: (e.categories || []).length,
      bookmarkCount: Object.keys(e.bookmarkMappings || {}).length,
      createdAt: e.createdAt
    })),
    currentEnvId: data.currentEnvId
  }
}
