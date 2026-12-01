import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { useBookmarksStore, clearBootCaches } from './bookmarks.js'
import { useCategoriesStore } from './categories.js'

/**
 * 私密保险箱状态。
 * 主密码仅保存在当前渲染进程内存（用于空闲自动上锁），绝不写入 localStorage。
 */
export const useVaultStore = defineStore('vault', () => {
  const status = ref({ enabled: false, locked: false, categoryIds: [], count: 0, updatedAt: 0 })
  const loaded = ref(false)
  const busy = ref(false)
  const passwordMemory = ref('')

  const active = computed(() => !!status.value.enabled)
  const locked = computed(() => !!status.value.locked)
  const count = computed(() => Number(status.value.count) || 0)

  let idleTimer = null
  let bound = false

  function syncFlag() {
    if (typeof window !== 'undefined') {
      window.__BM_VAULT_LOCKED__ = !!(status.value.enabled && status.value.locked)
    }
  }

  async function load() {
    try {
      const result = await window.api.invoke('vault:status')
      if (result && !result.error) status.value = { ...status.value, ...result }
    } catch {
      /* 演示模式静默 */
    }
    loaded.value = true
    syncFlag()
    if (status.value.enabled && status.value.locked) {
      // 后台已锁：清掉明文启动缓存，并同步刷新当前书签列表
      clearBootCaches()
      const bm = useBookmarksStore()
      if (bm.loaded) await bm.reload()
    }
    return status.value
  }

  async function refreshData() {
    await Promise.all([useBookmarksStore().reload(), useCategoriesStore().load()])
  }

  async function setup(password, categoryIds) {
    busy.value = true
    try {
      const result = await window.api.invoke('vault:setup', password, categoryIds)
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return null
      }
      status.value = { ...status.value, ...result }
      passwordMemory.value = password
      resetIdle()
      syncFlag()
      window.$toast?.('私密保险箱已启用', 'success')
      return result
    } catch (err) {
      window.$toast?.(`启用失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      busy.value = false
    }
  }

  async function lock(password = passwordMemory.value) {
    if (!status.value.enabled || status.value.locked) return status.value
    if (!password) {
      window.$toast?.('需要主密码才能上锁', 'warn')
      return null
    }
    busy.value = true
    try {
      const result = await window.api.invoke('vault:lock', password)
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return null
      }
      status.value = { ...status.value, ...result }
      passwordMemory.value = ''
      await refreshData()
      clearBootCaches()
      syncFlag()
      clearTimeout(idleTimer)
      window.$toast?.(`保险箱已上锁（${result.moved || 0} 条书签已加密）`, 'info')
      return result
    } catch (err) {
      window.$toast?.(`上锁失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      busy.value = false
    }
  }

  async function unlock(password) {
    busy.value = true
    try {
      const result = await window.api.invoke('vault:unlock', password)
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return null
      }
      status.value = { ...status.value, ...result }
      passwordMemory.value = password
      await refreshData()
      syncFlag()
      resetIdle()
      window.$toast?.(`保险箱已解锁（恢复 ${result.restored || 0} 条）`, 'success')
      return result
    } catch (err) {
      window.$toast?.(`解锁失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      busy.value = false
    }
  }

  async function disable(password = passwordMemory.value) {
    if (!password) {
      window.$toast?.('需要主密码才能关闭保险箱', 'warn')
      return null
    }
    busy.value = true
    try {
      const result = await window.api.invoke('vault:disable', password)
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return null
      }
      status.value = { ...status.value, ...result }
      passwordMemory.value = ''
      await refreshData()
      clearTimeout(idleTimer)
      clearBootCaches()
      syncFlag()
      window.$toast?.('私密保险箱已关闭', 'info')
      return result
    } catch (err) {
      window.$toast?.(`关闭失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      busy.value = false
    }
  }

  function resetIdle() {
    clearTimeout(idleTimer)
    if (!status.value.enabled || status.value.locked) return
    idleTimer = setTimeout(() => {
      if (passwordMemory.value) lock(passwordMemory.value)
    }, 5 * 60 * 1000)
  }

  let lastActivityAt = 0

  /** mousemove / wheel 高频触发：限制空闲重置最多每秒一次 */
  function onActivity() {
    const now = Date.now()
    if (now - lastActivityAt < 1000) return
    lastActivityAt = now
    resetIdle()
  }

  const events = ['mousemove', 'mousedown', 'keydown', 'touchstart', 'wheel']

  function startIdleWatch() {
    if (bound) return
    bound = true
    events.forEach((name) => window.addEventListener(name, onActivity, { passive: true }))
    load().then(() => resetIdle())
  }

  function stopIdleWatch() {
    if (!bound) return
    bound = false
    events.forEach((name) => window.removeEventListener(name, onActivity))
    clearTimeout(idleTimer)
  }

  return {
    status, loaded, busy, active, locked, count,
    load, setup, lock, unlock, disable, startIdleWatch, stopIdleWatch
  }
})
