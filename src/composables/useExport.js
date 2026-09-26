/**
 * 导出（P0-11）：Chrome HTML / 带样式网页 / JSON 备份 / Markdown / 当前分类。
 *
 * 五种导出走同一个执行器：`wrap()` 负责 IPC 异常、取消、错误浮层，
 * 各入口只需声明标题、图标与成功文案（D4：导出分类不再是 toast）。
 */
import { useOverlay } from './useOverlay.js'
import { useBookmarksStore } from '../stores/bookmarks.js'

export function useExport() {
  const bm = useBookmarksStore()
  const overlay = useOverlay()

  /** 统一结果浮层 */
  const showResult = (title, icon, message, details = []) => overlay.open('result', { title, icon, message, details })

  /**
   * 导出执行器。
   * @param {string} channel IPC 通道名
   * @param {*} [arg] 传给 IPC 的额外参数
   * @param {{icon:string, message:string, file:string, label?:string|null}} ok 成功文案
   * @returns {Promise<void>}
   */
  async function wrap(channel, arg, ok) {
    let r = null
    try {
      r = await window.api.invoke(channel, ...(arg === undefined ? [] : [arg]))
    } catch (e) {
      showResult('错误', '❌', '导出失败: ' + (e.message || e))
      return
    }
    if (!r || r.canceled) return
    if (r.error) {
      showResult('导出失败', '❌', r.error)
      return
    }
    if (!r.exported) return
    const details = [`文件: ${r.path || ok.file}`]
    if (ok.label !== null) details.push(ok.label || `共 ${bm.stats.total} 个书签`)
    showResult('导出完成', ok.icon, ok.message, details)
  }

  /**
   * 导出当前分类（P0-11）：直接下载，不再提示用户去别处找导出按钮。
   * @param {string} categoryId
   * @param {string} [categoryName]
   * @returns {Promise<void>}
   */
  function exportCurrentFolder(categoryId, categoryName = '') {
    return wrap('io:exportCategory', categoryId, {
      icon: '📁',
      message: `已导出分类「${categoryName || categoryId}」的书签`,
      file: 'category.html'
    })
  }

  return {
    exportCurrentFolder,
    exportHtml: () => wrap('io:exportHtml', undefined, {
      icon: '📤', message: '已导出为 Chrome 可导入的书签 HTML 文件', file: 'bookmarks.html'
    }),
    exportStyledHtml: () => wrap('io:exportStyledHtml', undefined, {
      icon: '🌐', message: '已导出为带样式的网页文件', file: 'bookmarks-styled.html'
    }),
    exportJson: () => wrap('io:exportJson', undefined, {
      icon: '💾', message: '已导出 JSON 备份', file: 'backup.json'
    }),
    exportMarkdown: () => wrap('io:exportMarkdown', undefined, {
      icon: '📝', message: '已导出为 Markdown 文件', file: 'bookmarks.md'
    })
  }
}
