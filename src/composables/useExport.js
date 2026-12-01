/**
 * 导出：Chrome HTML / JSON 备份 / Markdown / CSV / 当前分类 / 选中项 / 统一导出弹窗。
 *
 * 导出结果统一走 Toast 提示，文案优先使用后端返回的真实条数与文件名；
 * 后端没给 `count` 时才回退到本地估算。
 */
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useOverlay } from './useOverlay.js'

/** 从完整路径里取文件名（兼容 Windows 反斜杠） */
export function fileNameOf(path) {
  const text = String(path || '')
  if (!text) return ''
  const parts = text.split(/[\\/]/)
  return parts[parts.length - 1] || ''
}

export function useExport() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const wb = useWorkbenchStore()
  const overlay = useOverlay()

  /**
   * 某分类及其全部子孙分类下、不在回收站的书签数。
   * 不受搜索 / 标签筛选影响——导出的是「这个文件夹的全部内容」，
   * 而不是「当前屏幕上剩下几条」。
   * @param {string} rootId
   * @returns {number}
   */
  function countCategorySubtree(rootId) {
    if (!rootId) return 0
    const scope = new Set([rootId])
    // 逐层扩散：分类树可能有任意深度，且允许存在悬空 parentId 的脏数据
    let grew = true
    while (grew) {
      grew = false
      for (const cat of cats.categories) {
        if (cat?.parentId && scope.has(cat.parentId) && !scope.has(cat.id)) {
          scope.add(cat.id)
          grew = true
        }
      }
    }
    return bm.bookmarks.filter((item) => !item.recycled && item.categoryId && scope.has(item.categoryId)).length
  }

  /**
   * 统一的导出成功提示：条数与文件名一律取后端返回值。
   * `ok.message` 支持传函数，用于把真实条数写进文案（如「已导出 42 条书签」）。
   * @param {{count?:number, bookmarks?:number, path?:string}} result
   * @param {{message:string|((count:number)=>string), label?:string|null}} ok
   */
  function reportSuccess(result, ok) {
    const raw = Number.isFinite(result?.count) ? result.count : result?.bookmarks
    const count = Number.isFinite(raw) ? raw : bm.bookmarks.length
    const file = fileNameOf(result?.path)
    const message = typeof ok.message === 'function' ? ok.message(count) : ok.message
    // label 显式传空串时不追加条数（文案里已自带）；null / 缺省都回退到真实条数
    const label = ok.label === '' ? '' : ok.label || (count > 0 ? `共 ${count} 条书签` : '')
    window.$toast?.(`${message}${label ? ` · ${label}` : ''}${file ? ` → ${file}` : ''}`, 'success')
  }

  /**
   * 导出执行器。
   * @param {string} channel IPC 通道名
   * @param {*} [arg] 传给 IPC 的额外参数
   * @param {{message:string|((count:number)=>string), label?:string}} ok 成功文案
   * @returns {Promise<void>}
   */
  async function wrap(channel, arg, ok) {
    let r = null
    try {
      r = await window.api.invoke(channel, ...(arg === undefined ? [] : [arg]))
    } catch (e) {
      window.$toast?.('导出失败: ' + (e.message || e), 'error')
      return
    }
    if (!r || r.canceled) return
    if (r.error) {
      window.$toast?.('导出失败: ' + r.error, 'error')
      return
    }
    if (!r.exported) return
    reportSuccess(r, ok)
  }

  /**
   * 导出当前分类（直接下载，不再提示用户去别处找导出按钮）。
   * @param {string} categoryId
   * @param {string} [categoryName]
   */
  function exportCurrentFolder(categoryId, categoryName = '') {
    return wrap('io:exportCategory', categoryId, {
      message: (count) => `已导出分类「${categoryName || categoryId}」的 ${count} 条书签`,
      label: ''
    })
  }

  /** 导出当前选中的书签。 */
  function exportSelection(ids) {
    const list = Array.isArray(ids) ? ids : [...ids]
    if (list.length === 0) return Promise.resolve()
    return wrap('io:exportSelection', list, {
      message: (count) => `已导出所选 ${count} 条书签`,
      label: ''
    })
  }

  /**
   * 打开统一导出弹窗。
   * @param {{scope?:string, selectedIds?:string[], categoryId?:string, categoryName?:string, viewIds?:string[], viewLabel?:string, defaultFormat?:string}} [options]
   */
  function openExportDialog(options = {}) {
    const selectedIds = Array.isArray(options.selectedIds)
      ? options.selectedIds
      : [...wb.selectedIds]
    const viewIds = Array.isArray(options.viewIds)
      ? options.viewIds
      : wb.visible.map((item) => item.id)
    const categoryId = options.categoryId ?? wb.categoryId ?? ''
    // 分类名与条数由这里补齐：调用方（工具栏 / 设置页）不必各自查 store
    const categoryName = options.categoryName ?? (categoryId ? cats.byId[categoryId]?.name || '' : '')
    return overlay.open('exportDialog', {
      selectedIds,
      categoryId,
      categoryName,
      categoryCount: countCategorySubtree(categoryId),
      viewIds,
      viewLabel: options.viewLabel || '当前视图',
      totalCount: bm.bookmarks.filter((item) => !item.recycled).length,
      recycledCount: bm.bookmarks.filter((item) => item.recycled).length,
      defaultScope: options.scope || '',
      // 浏览器同步的「通用格式导出」降级入口需要直接预选 HTML
      defaultFormat: options.defaultFormat || 'json',
      // 成功提示由 useExport 统一给出：`已导出 42 条书签 → bookmarks.csv`
      onDone: (result) =>
        reportSuccess(result, {
          message: (count) => `已导出 ${count} 条书签`,
          label: ''
        }),
      onCancel: () => {}
    })
  }

  return {
    exportSelection,
    exportCurrentFolder,
    openExportDialog,
    exportHtml: () =>
      wrap('io:exportHtml', undefined, {
        message: (count) => `已导出 ${count} 条书签（Chrome 可导入的 HTML）`,
        label: ''
      }),
    exportJson: () =>
      wrap('io:exportJson', undefined, { message: (count) => `已导出 JSON 备份（${count} 条）`, label: '' }),
    exportCsv: () =>
      wrap('io:exportCsv', undefined, { message: (count) => `已导出 ${count} 条书签`, label: '' }),
    exportMarkdown: () =>
      wrap('io:exportMarkdown', undefined, { message: (count) => `已导出 ${count} 条书签`, label: '' })
  }
}
