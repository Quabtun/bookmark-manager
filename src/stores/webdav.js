import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { useBookmarksStore } from './bookmarks.js'
import { useCategoriesStore } from './categories.js'

/**
 * WebDAV 同步状态。
 * 配置由 Rust 侧持久化，密码使用 DPAPI / AES 加密；前端只持有掩码配置。
 */
export const useWebDavStore = defineStore('webdav', () => {
  const config = ref({
    url: '',
    username: '',
    password: '',
    hasPassword: false,
    remotePath: 'bookmarkpro-sync.json',
    enabled: false,
    intervalMinutes: 30,
    allowPrivateNetwork: false,
    allowInsecureHttp: false,
    lastSyncAt: 0,
    lastResult: ''
  })
  const loaded = ref(false)
  const syncing = ref(false)
  const testing = ref(false)
  let timer = null

  const configured = computed(() => !!config.value.url)
  const statusText = computed(() => {
    if (!configured.value) return '未配置'
    if (syncing.value) return '同步中…'
    if (config.value.lastResult) return config.value.lastResult
    return config.value.enabled ? '自动同步已开启' : '手动同步'
  })

  async function load() {
    const result = await window.api.invoke('webdav:get')
    if (result && result.error) {
      throw new Error(result.error)
    }
    if (result) config.value = { ...config.value, ...result, password: '' }
    loaded.value = true
    return config.value
  }

  async function save(patch) {
    const result = await window.api.invoke('webdav:save', { ...config.value, ...patch, password: patch?.password ?? '' })
    if (result?.error) {
      window.$toast?.(result.error, 'error')
      return null
    }
    config.value = { ...config.value, ...result, password: '' }
    window.$toast?.('WebDAV 配置已保存', 'success')
    return config.value
  }

  async function test() {
    if (testing.value) return null
    testing.value = true
    try {
      const result = await window.api.invoke('webdav:test')
      if (result?.ok) window.$toast?.(`连接成功（HTTP ${result.status}）`, 'success')
      else window.$toast?.(`连接失败（HTTP ${result?.status || 0}）`, 'error')
      return result
    } catch (err) {
      window.$toast?.(`连接失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      testing.value = false
    }
  }

  async function sync() {
    if (syncing.value) return null
    syncing.value = true
    try {
      const result = await window.api.invoke('webdav:sync', 'force')
      if (result?.error) {
        window.$toast?.(result.error, 'error')
        return null
      }
      if (result?.ok) {
        window.$toast?.(result.message || '同步完成', 'success')
        await Promise.all([useBookmarksStore().reload(), useCategoriesStore().load()])
        await load().catch(() => {})
      }
      return result
    } catch (err) {
      window.$toast?.(`同步失败: ${err?.message || err}`, 'error')
      return null
    } finally {
      syncing.value = false
    }
  }

  async function maybeAutoSync() {
    if (!loaded.value) {
      try {
        await load()
      } catch {
        return
      }
    }
    if (!config.value.enabled || !config.value.url) return
    const interval = Math.max(5, Number(config.value.intervalMinutes) || 30) * 60_000
    if (Date.now() - Number(config.value.lastSyncAt || 0) < interval) return
    await sync()
  }

  async function startAutoSync() {
    // 不在冷启动关键路径上联网：先加载配置，首次检查交给 60s 后的定时器
    if (!loaded.value) {
      try {
        await load()
      } catch {
        return
      }
    }
    if (timer) return
    timer = setInterval(() => {
      maybeAutoSync()
    }, 60_000)
  }

  function stopAutoSync() {
    if (timer) clearInterval(timer)
    timer = null
  }

  return {
    config, loaded, syncing, testing, configured, statusText,
    load, save, test, sync, maybeAutoSync, startAutoSync, stopAutoSync
  }
})
