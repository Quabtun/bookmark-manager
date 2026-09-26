/**
 * 导入（P0-03）：HTML / CSV / Pocket / JSON / 浏览器五种入口。
 *
 * 五种入口共用同一个执行器 `run()`，差别只是 IPC 通道、来源名称与后置处置，
 * 避免五份几乎相同的分支（原来在 HomeView 里复制了 5 遍）。
 */
import { ref } from 'vue'
import { useOverlay } from './useOverlay.js'
import { runConcurrent } from '../utils/concurrent.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'

export function useImport() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const overlay = useOverlay()

  /** 是否正在导入（用于入口禁用态） */
  const busy = ref(false)

  /** 统一结果浮层 */
  const showResult = (title, icon, message, details = []) => overlay.open('result', { title, icon, message, details })
  /** 导入摘要浮层（来源 / 成功 / 跳过 / 解析数）；onClose 让对话框自己的关闭按钮也能关栈 */
  const summary = (payload) => overlay.open('importResult', { ...payload, onClose: () => {} })

  /**
   * 桌面通道可用性校验：浏览器直开时给出可执行的提示而不是裸报错。
   * @returns {any} window.api
   */
  function getDesktopApi() {
    if (!window.api || typeof window.api.invoke !== 'function') {
      throw new Error('桌面功能不可用：请从书签管理器桌面应用启动后再导入，勿直接在浏览器中打开开发地址或 HTML 文件')
    }
    return window.api
  }

  /**
   * 补齐缺失的 favicon 与 description（导入后后台跑，不阻塞 UI）。
   * @param {Array<any>} bookmarkList
   */
  function fetchMissingMetadata(bookmarkList) {
    const tasks = bookmarkList.map((b) => () => {
      const promises = []
      if (!b.favicon) {
        promises.push(
          window.api.invoke('favicon:fetch', b.url).then((fname) => {
            if (fname) bm.update(b.id, { favicon: fname }).catch(() => {})
          }).catch(() => {})
        )
      }
      if (!b.description) {
        promises.push(
          window.api.invoke('preview:generate', b.url).then((preview) => {
            if (preview && preview.title) {
              bm.update(b.id, { description: preview.description || '', title: b.title || preview.title }).catch(() => {})
            }
          }).catch(() => {})
        )
      }
      return Promise.all(promises)
    })
    runConcurrent(tasks, 4)
  }

  /**
   * 导入执行器（五种入口共用）。
   * @param {string} channel IPC 通道名
   * @param {string} label 来源展示名
   * @param {*} [arg] 传给 IPC 的额外参数
   * @param {{resetFilters?:boolean, withMetadata?:boolean, emptyHint?:string, emptyDetails?:string[]}} [opts]
   */
  async function run(channel, label, arg, opts = {}) {
    busy.value = true
    let r = null
    try {
      r = await getDesktopApi().invoke(channel, ...(arg === undefined ? [] : [arg]))
    } catch (e) {
      showResult('错误', '❌', '导入失败: ' + (e.message || e))
      return
    } finally {
      busy.value = false
    }
    if (!r || r.canceled) return
    if (r.error) {
      showResult('导入失败', '❌', r.error)
      return
    }
    if (!r.imported) {
      if (r.parsed === 0) showResult('导入结果', '📭', opts.emptyHint || '未找到有效书签', opts.emptyDetails || [])
      else showResult('导入结果', 'ℹ️', '所有书签已存在（无新增）', [`共解析 ${r.parsed} 条，全部重复`])
      return
    }
    summary({ source: label, imported: r.imported, skipped: r.skipped || 0, parsed: r.parsed ?? r.imported })
    if (opts.resetFilters) {
      bm.activeCategory = 'all'
      bm.statusFilter = 'all'
    }
    await Promise.all([bm.load(), cats.load()])
    cats.backfillOrphans(bm.bookmarks)
    if (opts.withMetadata) fetchMissingMetadata(bm.bookmarks)
  }

  /** 浏览器导入：入参是预检出来的浏览器对象 */
  const importFromBrowser = (b) => run('io:importFromBrowser', b?.name || '浏览器', b?.path, {
    resetFilters: true,
    withMetadata: true,
    emptyHint: `在 ${b?.name || '该浏览器'} 中未找到书签`
  })

  return {
    busy,
    fetchMissingMetadata,
    importHtml: () => run('io:importHtml', 'HTML 书签', undefined, {
      resetFilters: true,
      withMetadata: true,
      emptyHint: '该文件中未找到有效的书签链接',
      emptyDetails: ['请确认文件是浏览器导出的书签 HTML']
    }),
    importCsv: () => run('io:importCsv', 'CSV 文件', undefined, {
      resetFilters: true,
      withMetadata: true,
      emptyHint: '该 CSV 中未找到有效的书签链接',
      emptyDetails: ['请确认 CSV 包含 url / link / href 列']
    }),
    importPocketCsv: () => run('io:importPocketCsv', 'Pocket', undefined, {
      resetFilters: true, withMetadata: true, emptyHint: '该 CSV 中未找到有效书签'
    }),
    importJson: () => run('io:importJson', 'JSON 备份', undefined, { emptyHint: '该备份文件中没有书签数据' }),
    importFromBrowser
  }
}
