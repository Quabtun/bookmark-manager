/**
 * 预览缓存与批量预览加载。
 *
 * `loadAllPreviews()` 分 500 条一批调用主进程，避免单次 IPC 载荷过大；
 * 进度通过 `ui.batchProgress.preview` 驱动右下角进度卡。
 */
import { ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useUiStore } from '../stores/ui.js'

/** 每批预览的 URL 数量 */
const BATCH_SIZE = 500

export function usePreview() {
  const bm = useBookmarksStore()
  const ui = useUiStore()

  /** 预览缓存占用（MB），null 表示尚未取到 */
  const cacheMb = ref(null)

  /** 刷新预览缓存占用显示 */
  async function refreshCacheSize() {
    try {
      const r = await window.api.invoke('preview:cacheSize')
      cacheMb.value = r?.mb ?? null
    } catch {
      cacheMb.value = null
    }
  }

  /** 批量加载所有未归档 / 未回收书签的网页预览 */
  async function loadAllPreviews() {
    if (ui.batchProgress.preview.active) return window.$toast('预览任务正在进行，请等待完成', 'warn')
    const urls = bm.bookmarks
      .filter((b) => !b.recycled && !b.archived)
      .map((b) => b.url)
      .filter((u) => typeof u === 'string' && /^https?:\/\//i.test(u))
    if (urls.length === 0) return window.$toast('没有可预览的 http/https 书签', 'warn')

    const batches = []
    for (let i = 0; i < urls.length; i += BATCH_SIZE) batches.push(urls.slice(i, i + BATCH_SIZE))

    const onProgress = (_e, p) => {
      if (p && p.total) ui.updateBatchProgress('preview', { done: p.done, total: p.total })
    }
    if (window.api.on) window.api.on('preview:progress', onProgress)

    window.$toast(`开始加载 ${urls.length} 个预览（${batches.length} 批）…`, 'info')
    ui.startBatchProgress('preview', urls.length)
    let ok = 0
    let failed = 0
    let skipped = 0
    try {
      for (let i = 0; i < batches.length; i += 1) {
        const result = await window.api.invoke('preview:batch', batches[i])
        if (result?.error) throw new Error(result.error)
        // 兼容两种返回：纯数组 / { results, skipped }
        if (Array.isArray(result)) {
          ok += result.filter((r) => r.ok).length
          failed += result.filter((r) => !r.ok).length
        } else if (result && Array.isArray(result.results)) {
          ok += result.results.filter((r) => r.ok).length
          failed += result.results.filter((r) => !r.ok).length
          skipped += result.skipped || 0
        }
        ui.updateBatchProgress('preview', { done: Math.min(urls.length, (i + 1) * BATCH_SIZE), total: urls.length })
      }
      ui.clearPreview()
      await refreshCacheSize()
      ui.finishBatchProgress('preview')
      const msg = `预览加载完成：成功 ${ok}` +
        (failed > 0 ? `，${failed} 个抓取失败` : '') +
        (skipped > 0 ? `，已跳过 ${skipped} 个无效 URL` : '')
      window.$toast(msg, failed > 0 ? 'warn' : 'success')
    } catch (e) {
      ui.stopBatchProgress('preview')
      window.$toast('预览异常: ' + (e.message || e), 'error')
      console.error('[loadAllPreviews] 异常:', e)
    } finally {
      if (window.api.off) window.api.off('preview:progress', onProgress)
    }
  }

  return { cacheMb, refreshCacheSize, loadAllPreviews }
}
