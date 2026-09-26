/**
 * 批量操作（P1-07）：全部基于**按窗选择模型** `bm.paneSet(side)`，不再消费全局 `bm.selected`。
 *
 * 左侧 OrganizerPane 选中项不会串到右侧批量条 —— 批量条、键盘快捷键
 * 都读取同一个 `activeSide`，跨窗互不干扰。
 */
import { computed } from 'vue'
import { useConfirm } from './useConfirm.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useUiStore } from '../stores/ui.js'

export function useBulkActions() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const ui = useUiStore()
  const confirmAction = useConfirm()

  /** 当前活动窗 */
  const side = computed(() => bm.activeSide)
  /** 当前活动窗选中的 id 列表 */
  const ids = computed(() => [...bm.paneSet(side.value)])
  /** 当前活动窗选中数量 */
  const count = computed(() => ids.value.length)

  /** 全选当前窗筛选后的可见项 */
  function selectAllVisible() {
    bm.paneSelectAll(side.value, bm.filteredFor(side.value).map((b) => b.id))
  }

  /** 取消当前窗选择 */
  function clear() {
    bm.paneClear(side.value)
  }

  /**
   * 批量移动到分类。
   * @param {string} categoryId
   */
  async function moveToCategory(categoryId) {
    if (!categoryId || ids.value.length === 0) return
    const list = ids.value
    await bm.moveBatchToCategory(list, categoryId)
    window.$toast(`已将 ${list.length} 个书签移至「${cats.byId[categoryId]?.name || categoryId}」`, 'success')
    clear()
  }

  /**
   * 批量添加标签。
   * @param {string} rawTag 允许带前导 #
   */
  async function addTags(rawTag) {
    const tag = String(rawTag || '').replace(/^#/, '').trim()
    if (!tag || ids.value.length === 0) return
    const list = ids.value
    await bm.addTagBatch(list, [tag])
    window.$toast(`已为 ${list.length} 个书签添加标签 #${tag}`, 'success')
    clear()
  }

  /** 批量归档 */
  async function archiveSelected() {
    for (const id of ids.value) await bm.archive(id)
    window.$toast(`已归档 ${ids.value.length} 个书签`, 'info')
    clear()
  }

  /** 批量取消归档 */
  async function unarchiveSelected() {
    for (const id of ids.value) await bm.unarchive(id)
    window.$toast(`已取消归档 ${ids.value.length} 个书签`, 'success')
    clear()
  }

  /** 批量从回收站还原 */
  async function restoreSelected() {
    for (const id of ids.value) await bm.restore(id)
    window.$toast(`已恢复 ${ids.value.length} 个书签`, 'success')
    clear()
  }

  /** 重新抓取选中项图标 */
  function refreshFavicons() {
    const list = ids.value
    for (const id of list) {
      const b = bm.getById(id)
      if (!b?.url) continue
      window.api.invoke('favicon:fetch', b.url)
        .then((fname) => { if (fname) bm.update(id, { favicon: fname }) })
        .catch(() => {})
    }
    ui.clearFavicon()
    window.$toast(`正在刷新 ${list.length} 个图标…`, 'info')
    clear()
  }

  /** 删除选中项：回收站模式下为永久删除 */
  function deleteSelected() {
    const list = ids.value
    if (list.length === 0) return
    if (bm.showRecycled) {
      confirmAction(`确定永久删除选中的 ${list.length} 个书签？\n\n此操作不可恢复！`, async () => {
        for (const id of list) await window.api.invoke('bm:delete', id)
        const gone = new Set(list)
        bm.bookmarks = bm.bookmarks.filter((b) => !gone.has(b.id))
        window.$toast(`已永久删除 ${list.length} 个书签`, 'info')
        clear()
      }, { title: '永久删除', confirmText: '永久删除' })
      return
    }
    confirmAction(`确定移入回收站 ${list.length} 个书签？\n可在回收站恢复。`, async () => {
      await bm.removeBatch(list)
      window.$toast(`已删除 ${list.length} 个书签`, 'info')
      clear()
    }, { title: '删除选中', confirmText: '删除' })
  }

  /** 清空回收站 */
  function emptyRecycleBin() {
    if (bm.recycledCount === 0) return
    confirmAction(`确定清空回收站中的 ${bm.recycledCount} 个书签？\n\n此操作不可恢复！`, async () => {
      await bm.emptyRecycleBin()
      clear()
      window.$toast('回收站已清空', 'info')
    }, { title: '清空回收站', confirmText: '清空' })
  }

  return {
    side, ids, count,
    selectAllVisible, clear,
    moveToCategory, addTags,
    archiveSelected, unarchiveSelected, restoreSelected,
    refreshFavicons, deleteSelected, emptyRecycleBin
  }
}
