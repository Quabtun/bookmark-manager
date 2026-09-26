/**
 * 单条书签动作（P0-08 / P1-01）：复制链接 / 标题 / Markdown、外部浏览器打开、
 * 新窗口、二维码、服务器位置、归类、归档 / 取消归档 / 还原 / 删除。
 *
 * 所有动作都**接收显式 bookmark 对象**，不再读取某个全局 `quickMenu.bookmarkId`，
 * 这样详情面板（P0-08）与卡片右键菜单可以共用同一份实现。
 * 库级维护动作（刷新全部图标 / 清空）见 `useMaintenance.js`。
 */
import { useOverlay } from './useOverlay.js'
import { useConfirm } from './useConfirm.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'

export function useBookmarkActions() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const overlay = useOverlay()
  const confirmAction = useConfirm()

  /**
   * 写剪贴板。
   * @param {string} text
   */
  function copy(text) {
    navigator.clipboard.writeText(text)
  }

  /** @param {{url:string}} b */
  function copyUrl(b) { copy(b.url); window.$toast('URL 已复制', 'success') }
  /** @param {{title?:string, url:string}} b */
  function copyTitle(b) { copy(b.title || b.url); window.$toast('标题已复制', 'success') }
  /** @param {{title?:string, url:string}} b */
  function copyMarkdown(b) { copy(`[${b.title || b.url}](${b.url})`); window.$toast('已复制 Markdown 链接', 'success') }

  /**
   * 用外部浏览器打开。
   * @param {{id:string, url:string}} b
   */
  function openExternal(b) {
    bm.recordOpen(b.id)
    window.api.invoke('browser:open', b.url)
  }

  /**
   * 独立窗口打开。
   * @param {{id:string, url:string, title?:string}} b
   */
  async function openInNewWindow(b) {
    bm.recordOpen(b.id)
    await window.api.invoke('previewWindow:create', b.url, b.title || b.url)
    window.$toast('已在新窗口打开', 'info')
  }

  /**
   * 二维码浮层。
   * @param {{url:string, title?:string}} b
   */
  function showQrCode(b) { overlay.open('qr', { url: b.url, title: b.title || b.url }) }

  /**
   * 服务器地理位置浮层；缺失时先查一次再入库。
   * @param {{id:string, url:string, geo?:object}} b
   */
  async function showGeo(b) {
    overlay.open('geo', { bookmark: b })
    if (!b.geo) {
      const r = await window.api.invoke('geo:lookup', b.url)
      await bm.update(b.id, { geo: r })
    }
  }

  /**
   * 归类到某个分类。
   * @param {{id:string}} b
   * @param {string} categoryId
   */
  async function assignTo(b, categoryId) {
    await bm.moveToCategory(b.id, categoryId, { manual: true })
    window.$toast(`已分类至「${cats.byId[categoryId]?.name || categoryId}」`, 'success')
  }

  /** 标签管理浮层 */
  function openTagManager() { overlay.open('tagManager', {}) }

  /** @param {{id:string, title?:string, url:string}} b */
  async function archive(b) { await bm.archive(b.id); window.$toast(`已归档「${b.title || b.url}」`, 'info') }
  /** @param {{id:string, title?:string, url:string}} b */
  async function unarchive(b) { await bm.unarchive(b.id); window.$toast(`已取消归档「${b.title || b.url}」`, 'success') }
  /** @param {{id:string, title?:string, url:string}} b */
  async function restore(b) { await bm.restore(b.id); window.$toast(`已还原「${b.title || b.url}」`, 'success') }

  /**
   * 移入回收站 / 回收站内永久删除（按当前视图自动判断）。
   * @param {{id:string, title?:string, url:string}} b
   */
  function remove(b) {
    if (bm.showRecycled) {
      confirmAction(`永久删除书签「${b.title || b.url}」？\n\n此操作不可恢复！`, async () => {
        await window.api.invoke('bm:delete', b.id)
        bm.bookmarks = bm.bookmarks.filter((x) => x.id !== b.id)
        window.$toast('已永久删除', 'info')
      }, { title: '永久删除', confirmText: '永久删除' })
      return
    }
    confirmAction(`删除书签「${b.title || b.url}」？\n将移入回收站，可恢复。`, async () => {
      await bm.remove(b.id)
      window.$toast('已移入回收站', 'info')
    }, { title: '删除书签', confirmText: '删除' })
  }

  return {
    copyUrl, copyTitle, copyMarkdown,
    openExternal, openInNewWindow, showQrCode, showGeo, assignTo,
    archive, unarchive, restore, remove, openTagManager
  }
}
