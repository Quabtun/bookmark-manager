import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { clearBootCaches, useBookmarksStore } from './bookmarks.js'
import { useCategoriesStore } from './categories.js'
import { useWorkbenchStore } from './workbench.js'
import { useVaultStore } from './vault.js'
import { useJobsStore } from './jobs.js'
import { resetEnrichmentRuntime } from '../composables/useEnrichment.js'

/**
 * 书签环境（物理独立书签库）状态。
 * 后端 `env:*` 是唯一事实源；切换环境后必须清空所有旧环境残留。
 */
export const useWorkspaceStore = defineStore('workspace', () => {
  const environments = ref([])
  const currentEnvId = ref('')
  const loaded = ref(false)
  const switching = ref(false)
  // 防止切换环境期间较早发出的 env:list 响应覆盖新环境指针
  let loadSeq = 0

  const current = computed(() => environments.value.find((env) => env.id === currentEnvId.value) || null)
  const currentName = computed(() => current.value?.name || '默认环境')
  const currentColor = computed(() => current.value?.color || '#2563eb')
  const currentIcon = computed(() => current.value?.icon || 'layers')
  const currentMeta = computed(() => current.value || null)

  async function load() {
    const seq = ++loadSeq
    try {
      const result = await window.api.invoke('env:list')
      if (seq !== loadSeq) return environments.value
      environments.value = result?.environments || []
      currentEnvId.value = result?.currentEnvId || environments.value[0]?.id || ''
    } catch {
      if (seq !== loadSeq) return environments.value
      environments.value = []
      currentEnvId.value = ''
    }
    loaded.value = true
    return environments.value
  }

  /** 彻底重置工作台视图状态（切环境前必须执行）。 */
  function resetWorkbenchView() {
    const wb = useWorkbenchStore()
    wb.setCollection('all')
    wb.categoryId = null
    wb.searchInput = ''
    wb.searchQuery = ''
    wb.clearTagFilter()
    wb.clearSelection()
    wb.endDrag()
  }

  /** 并行加载新环境的全部实体，避免任何旧环境数据残留。 */
  async function refreshData() {
    const bm = useBookmarksStore()
    const cats = useCategoriesStore()
    const vault = useVaultStore()
    const jobs = useJobsStore()
    await Promise.all([
      load(),
      bm.reload(),
      cats.load(),
      vault.load(),
      jobs.load()
    ])
  }

  function notifyEnvSwitched(envId) {
    if (typeof window === 'undefined' || typeof window.dispatchEvent !== 'function') return
    window.dispatchEvent(new CustomEvent('bm:env-switched', { detail: { envId } }))
  }

  async function applyEnvSwitch(envId) {
    clearBootCaches()
    // 旧环境的巡检队列 / 冷却 / 在途去重必须全部作废
    resetEnrichmentRuntime()
    // 旧版全局展开态必须清除，避免新环境沿用旧环境的文件夹展开结构
    try {
      if (typeof localStorage !== 'undefined') localStorage.removeItem('wb.expandedFolders')
    } catch {
      /* 忽略 */
    }
    currentEnvId.value = envId
    resetWorkbenchView()
    // 先清空旧环境内存实体，加载期间显示骨架，绝不让旧环境书签闪现
    const bm = useBookmarksStore()
    bm.bookmarks = []
    bm.loaded = false
    bm.bootstrapped = false
    // 撤销栈指向的是旧环境的书签 ID：留着会让 Ctrl+Z 在新库里找不到目标
    bm.clearUndoStack()
    const cats = useCategoriesStore()
    cats.categories = []
    cats.loaded = false
    // 先加载完新环境数据再广播：避免大数据量环境下订阅方读到空列表
    await refreshData()
    notifyEnvSwitched(envId)
  }

  async function switchTo(id) {
    if (!id || id === currentEnvId.value || switching.value) return false
    switching.value = true
    try {
      const result = await window.api.invoke('env:switch', id)
      if (result?.error || result?.ok === false) {
        window.$toast?.(`切换失败: ${result?.error || '未知错误'}`, 'error')
        return false
      }
      await applyEnvSwitch(id)
      window.$toast?.(`已切换到「${currentName.value}」`, 'success')
      return true
    } catch (err) {
      window.$toast?.(`切换失败: ${err?.message || err}`, 'error')
      return false
    } finally {
      switching.value = false
    }
  }

  /**
   * 新建环境。
   * @param {string|object} payload 名称或 { name, color, icon, description, mode, withDefaultCategories, switchAfterCreate }
   * @param {boolean} [copyCurrent] 兼容旧签名
   */
  async function create(payload, copyCurrent = false) {
    const request = typeof payload === 'string'
      ? {
          name: payload,
          mode: copyCurrent ? 'structure' : 'empty',
          withDefaultCategories: false
        }
      : { ...(payload || {}) }
    if (!request.name || !String(request.name).trim()) {
      window.$toast?.('请输入环境名称', 'error')
      return null
    }
    switching.value = true
    try {
      const result = await window.api.invoke('env:create', request)
      if (result?.error || result?.ok === false) {
        window.$toast?.('创建失败: ' + (result?.error || '未知错误'), 'error')
        return null
      }
      const env = result?.env || null
      if (env?.id) {
        window.$toast?.(`环境「${env.name}」已创建`, 'success')
        if (result?.switched) {
          await applyEnvSwitch(env.id)
          window.$toast?.(`已切换到「${env.name}」`, 'success')
        } else {
          await load()
        }
      }
      return env
    } catch (err) {
      window.$toast?.('创建失败: ' + (err?.message || err), 'error')
      return null
    } finally {
      switching.value = false
    }
  }

  async function update(id, patch) {
    if (!id) return null
    try {
      const result = await window.api.invoke('env:update', id, patch)
      if (result?.error) {
        window.$toast?.('保存失败: ' + result.error, 'error')
        return null
      }
      await load()
      return result?.env || null
    } catch (err) {
      window.$toast?.('保存失败: ' + (err?.message || err), 'error')
      return null
    }
  }

  async function remove(id) {
    if (!id) return false
    try {
      const result = await window.api.invoke('env:delete', id)
      if (result?.error) {
        window.$toast?.('删除失败: ' + result.error, 'error')
        return false
      }
      await load()
      return true
    } catch (err) {
      window.$toast?.('删除失败: ' + (err?.message || err), 'error')
      return false
    }
  }

  async function exportEnv(id) {
    if (!id) return null
    try {
      const result = await window.api.invoke('env:export', id)
      if (!result || result.canceled) return null
      if (result.error) {
        window.$toast?.('导出失败: ' + result.error, 'error')
        return null
      }
      if (result.exported) {
        window.$toast?.(`已导出环境备份（${result.count ?? 0} 条书签）`, 'success')
      }
      return result
    } catch (err) {
      window.$toast?.('导出失败: ' + (err?.message || err), 'error')
      return null
    }
  }

  /**
   * 跨环境复制 / 移动书签。
   * @param {{targetEnvId:string, bookmarkIds:string[], mode?:'copy'|'move', targetCategoryId?:string|null}} payload
   */
  async function transferBookmarks(payload) {
    const targetEnvId = payload?.targetEnvId
    const bookmarkIds = payload?.bookmarkIds || []
    const mode = payload?.mode === 'move' ? 'move' : 'copy'
    if (!targetEnvId || bookmarkIds.length === 0) return null
    try {
      const request = { targetEnvId, bookmarkIds, mode }
      // 未显式指定目标分类时不要发送 null，否则后端会按“强制未分类”处理
      if (payload && Object.prototype.hasOwnProperty.call(payload, 'targetCategoryId')) {
        request.targetCategoryId = payload.targetCategoryId
      }
      const result = await window.api.invoke('env:transferBookmarks', request)
      if (result?.error) {
        window.$toast?.('发送失败: ' + result.error, 'error')
        return null
      }
      if (mode === 'move') {
        const bm = useBookmarksStore()
        const set = new Set(bookmarkIds)
        bm.bookmarks = bm.bookmarks.filter((b) => !set.has(b.id))
        // 书签已移出当前环境：继续保留撤销记录只会让 Ctrl+Z 必然失败
        bm.pruneUndoForIds(bookmarkIds)
        const wb = useWorkbenchStore()
        wb.clearSelection()
      }
      await load()
      window.$toast?.(
        `已${mode === 'move' ? '移动' : '复制'} ${result?.transferred ?? bookmarkIds.length} 条书签到「${result?.targetEnvName || targetEnvId}」`,
        'success'
      )
      return result
    } catch (err) {
      window.$toast?.('发送失败: ' + (err?.message || err), 'error')
      return null
    }
  }

  return {
    environments, currentEnvId, current, currentName, currentColor, currentIcon, currentMeta,
    loaded, switching,
    load, refreshData, switchTo, create, update, remove, exportEnv, transferBookmarks,
    // 导入链路（io:applyImport 建好新环境后）需要复用同一套工作区切换逻辑
    applyEnvSwitch,
    resetWorkbenchView
  }
})
