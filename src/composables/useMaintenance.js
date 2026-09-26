/**
 * 库级维护动作（P1-05）：全量刷新图标、清空全部书签。
 */
import { useConfirm } from './useConfirm.js'
import { runConcurrent } from '../utils/concurrent.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useUiStore } from '../stores/ui.js'

/** 图标刷新并发数 */
const FAVICON_CONCURRENCY = 6

export function useMaintenance() {
  const bm = useBookmarksStore()
  const ui = useUiStore()
  const confirmAction = useConfirm()

  /** 重新抓取全部书签的图标 */
  function refreshAllFavicons() {
    confirmAction('将重新抓取所有书签的图标（耗时较长）。\n继续？', async () => {
      const list = bm.bookmarks
      ui.clearFavicon()
      window.$toast(`正在刷新 ${list.length} 个图标…`, 'info')
      const tasks = list.map((b) => () => window.api.invoke('favicon:fetch', b.url)
        .then((fname) => { if (fname) bm.update(b.id, { favicon: fname }).catch(() => {}) })
        .catch(() => {}))
      await runConcurrent(tasks, FAVICON_CONCURRENCY)
      window.$toast(`已刷新 ${list.length} 个图标`, 'success')
    }, { title: '刷新图标', confirmText: '开始刷新' })
  }

  /** 清空全部书签：两次确认防误触 */
  function clearAll() {
    if (bm.bookmarks.length === 0) {
      window.$toast('没有书签可清除', 'info')
      return
    }
    confirmAction(`⚠️ 确定清除全部 ${bm.bookmarks.length} 个书签吗？\n\n此操作不可恢复！`, () => {
      confirmAction(`再次确认：清除全部 ${bm.bookmarks.length} 个书签？`, async () => {
        await window.api.invoke('bm:clearAll')
        await bm.load()
        window.$toast('所有书签已清除', 'success')
      }, { title: '再次确认', confirmText: '确认清除' })
    }, { title: '清空书签', confirmText: '继续' })
  }

  return { refreshAllFavicons, clearAll }
}
