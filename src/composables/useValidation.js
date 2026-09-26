/**
 * 链接校验（P1-03）：全量校验 + 单卡重新校验。
 */
import { computed, ref } from 'vue'
import { useOverlay } from './useOverlay.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useUiStore } from '../stores/ui.js'
import { useSettingsStore } from '../stores/settings.js'

export function useValidation() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const ui = useUiStore()
  const settings = useSettingsStore()
  const overlay = useOverlay()

  /** 统一结果浮层：替代原先 HomeView 里的 ResultDialog 双写 */
  const showResult = (title, icon, message, details = []) => overlay.open('result', { title, icon, message, details })
  /** 是否正在批量校验（用于禁用按钮） */
  const running = ref(false)

  async function validateAll() {
    if (ui.batchProgress.validate.active) return window.$toast('校验任务正在进行，请等待完成', 'warn')
    const list = bm.bookmarks.filter((b) => !b.recycled && !b.archived)
    if (list.length === 0) return window.$toast('没有书签可校验', 'warn')

    const urls = JSON.parse(JSON.stringify(list.map((b) => b.url)))
    const uniqueUrls = [...new Set(urls)]
    window.$toast(`开始校验 ${list.length} 个书签…`, 'info')
    ui.startBatchProgress('validate', uniqueUrls.length)
    try {
      const results = await window.api.invoke('validate:batch', urls)
      if (!results || results.error) {
        ui.stopBatchProgress('validate')
        window.$toast('校验失败: ' + (results?.error || '未知错误'), 'error')
        return
      }

      let ok = 0, dead = 0, warn = 0, redirect = 0, unknown = 0
      for (let i = 0; i < list.length; i++) {
        const r = results[i]
        const bookmarkId = list[i].id
        const index = bm.bookmarks.findIndex((b) => b.id === bookmarkId)
        if (index === -1) continue
        const b = bm.bookmarks[index]
        if (r && r.status) {
          bm.bookmarks[index] = { ...b, status: r.status, statusCheckedAt: Date.now() }
          if (r.status === 'ok') ok++
          else if (r.status === 'dead') dead++
          else if (r.status === 'warn') warn++
          else if (r.status === 'redirect') redirect++
          else unknown++
        } else {
          console.warn('[validateAll] 第', i, '个书签校验结果异常:', r, 'URL:', urls[i])
          bm.bookmarks[index] = { ...b, status: 'unknown', statusCheckedAt: Date.now() }
          unknown++
        }
      }
      await bm.persistAll()
      ui.finishBatchProgress('validate')
      window.$toast(`校验完成: ✅${ok} 💀${dead} ⚠️${warn} 🔁${redirect}` + (unknown > 0 ? ` ❓${unknown}` : ''), 'success')
    } catch (e) {
      ui.stopBatchProgress('validate')
      window.$toast('校验异常: ' + (e.message || e), 'error')
      console.error('[validateAll] 异常:', e)
    }
  }

  async function validateOne(b) {
    window.$toast(`正在校验 ${b.title || b.url}…`, 'info')
    // 深拷贝脱离 Vue Proxy，确保 URL 是普通字符串
    const url = JSON.parse(JSON.stringify(b.url))
    const r = await window.api.invoke('validate:one', url)
    if (r && r.status) {
      await bm.update(b.id, { status: r.status, statusCheckedAt: Date.now() })
      const labels = { ok: '✅ 正常', redirect: '🔁 跳转', warn: '⚠️ ' + r.message, dead: '💀 ' + r.message, unknown: '❓' }
      window.$toast(labels[r.status] || r.status, r.status === 'ok' ? 'success' : r.status === 'dead' ? 'error' : 'warn')
    } else {
      window.$toast('校验失败: ' + (r?.message || '未知错误'), 'error')
    }
  }

  return { validateAll, validateOne, running }
}
