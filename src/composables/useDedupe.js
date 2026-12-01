/**
 * 去重（P1-04）：扫描重复 URL → importResult 同级的应用内预览浮层确认 → 批量删除。
 */
import { ref } from 'vue'
import { useOverlay } from './useOverlay.js'
import { useBookmarksStore } from '../stores/bookmarks.js'

/** URL 归一化：去尾斜杠、去协议与 www、转小写 */
function normalize(url) {
  return String(url || '').trim().replace(/\/+$/, '').replace(/^https?:\/\/(www\.)?/i, '').toLowerCase()
}

export function useDedupe() {
  const bm = useBookmarksStore()
  const overlay = useOverlay()

  /** 当前扫描出的重复分组：[{ key, keep, remove }] */
  const duplicates = ref([])

  /**
   * 扫描并弹出预览浮层。
   * @returns {Promise<void>}
   */
  async function removeDuplicates() {
    const groups = new Map()
    for (const b of bm.bookmarks) {
      // 与 workbench.js 的活跃集合保持一致：回收站与归档不参与去重
      if (b.recycled || b.archived) continue
      const key = normalize(b.url)
      if (!groups.has(key)) groups.set(key, [])
      groups.get(key).push(b)
    }
    const found = []
    for (const [key, items] of groups.entries()) {
      if (items.length <= 1) continue
      // 保留最近更新的那条，其余删除
      items.sort((a, b) => (b.updatedAt || b.addedAt || 0) - (a.updatedAt || a.addedAt || 0))
      found.push({ key, keep: items[0], remove: items.slice(1) })
    }
    if (found.length === 0) {
      window.$toast('没有重复书签', 'info')
      return
    }
    duplicates.value = found
    overlay.open('dedupe', {
      duplicates: found,
      onConfirm: async () => confirmDedup()
    })
  }

  /** 删除预览浮层里勾选出的重复项 */
  async function confirmDedup() {
    const ids = duplicates.value.flatMap((g) => g.remove.map((b) => b.id))
    duplicates.value = []
    if (ids.length === 0) return
    window.$toast(`正在删除 ${ids.length} 个重复书签…`, 'info')
    await bm.removeBatch(ids)
    window.$toast(`已删除 ${ids.length} 个重复书签`, 'success')
  }

  return { duplicates, removeDuplicates, confirmDedup }
}
