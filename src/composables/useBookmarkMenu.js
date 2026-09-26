/**
 * 书签右键/快捷菜单（快速归类 + 常用操作）。
 *
 * 菜单状态（开关、坐标、目标书签）原本挂在 HomeView 的三个 ref 上，
 * 这里连同菜单项的构造一起收进来：调用方只需 `menu.open(b, evt)` / `menu.select(item)`。
 */
import { computed, ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'

/** 菜单估算尺寸，用于视口边界收敛 */
const MENU_W = 224
const MENU_H = 400

export function useBookmarkMenu() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()

  /** ContextMenu 组件直接消费的状态 */
  const state = ref({ visible: false, x: 0, y: 0, bookmarkId: null })

  /** 快速归类候选（前 12 个分类） */
  const quickCategories = computed(() => cats.sorted.slice(0, 12))

  /**
   * 打开菜单（并即时构造菜单项）。
   * @param {{id:string}} b 目标书签
   * @param {MouseEvent} evt 原始事件（取其 clientX / clientY）
   * @param {Record<string, Function>} handlers 传给 build() 的动作实现
   */
  function open(b, evt, handlers) {
    let x = evt?.clientX ?? 0
    let y = evt?.clientY ?? 0
    if (x + MENU_W > window.innerWidth) x = window.innerWidth - MENU_W - 10
    if (y + MENU_H > window.innerHeight) y = window.innerHeight - MENU_H - 10
    state.value = { visible: true, x: Math.max(x, 10), y: Math.max(y, 10), bookmarkId: b?.id ?? null, items: build(handlers) }
  }

  function close() {
    state.value = { ...state.value, visible: false }
  }

  /**
   * 便捷入口：直接吃 `useBookmarkActions()` 的返回值，自动为当前书签构造动作。
   * @param {{id:string}} b 目标书签
   * @param {MouseEvent} evt 原始事件
   * @param {Record<string, Function>} api useBookmarkActions() 的返回值
   */
  function openFor(b, evt, api) {
    open(b, evt, {
      assign: (catId) => api.assignTo(b, catId),
      open: () => api.openExternal(b),
      copyUrl: () => api.copyUrl(b),
      copyTitle: () => api.copyTitle(b),
      copyMarkdown: () => api.copyMarkdown(b),
      newWindow: () => api.openInNewWindow(b),
      qr: () => api.showQrCode(b),
      geo: () => api.showGeo(b),
      tags: () => api.openTagManager(),
      archive: () => api.archive(b),
      unarchive: () => api.unarchive(b),
      remove: () => api.remove(b)
    })
  }

  /**
   * 触发菜单项。
   * @param {object} item
   */
  function select(item) {
    item?.action?.()
    close()
  }

  /**
   * 构造菜单项：数字键 1-9 对应前 9 个分类的快速归类。
   * @param {Record<string, Function>} handlers 键为 open/add/tags/copyUrl/copyTitle/copyMarkdown/newWindow/qr/geo/archive/unarchive/remove
   * @returns {Array<object>}
   */
  function build(handlers) {
    return [
      { type: 'heading', label: '书签操作' },
      ...quickCategories.value.map((category, index) => ({
        id: `category-${category.id}`,
        label: `移至 ${category.name}`,
        icon: category.icon || '□',
        shortcut: index < 9 ? String(index + 1) : '',
        action: handlers.assign ? () => handlers.assign(category.id) : undefined
      })),
      { type: 'separator' },
      { id: 'open', label: '打开', icon: '🔗', action: handlers.open },
      { id: 'copy-url', label: '复制 URL', icon: '⧉', shortcut: 'Ctrl+C', action: handlers.copyUrl },
      { id: 'copy-title', label: '复制标题', icon: 'T', action: handlers.copyTitle },
      { id: 'copy-markdown', label: '复制为 Markdown', icon: '⌁', action: handlers.copyMarkdown },
      { id: 'new-window', label: '在新窗口打开', icon: '↗', action: handlers.newWindow },
      { type: 'separator' },
      { id: 'qr', label: '生成二维码', icon: '⌘', action: handlers.qr },
      { id: 'geo', label: '服务器位置', icon: '📍', action: handlers.geo },
      { id: 'tags', label: '管理标签', icon: '#', action: handlers.tags },
      { type: 'separator' },
      bm.showArchived
        ? { id: 'unarchive', label: '取消归档', icon: '📤', action: handlers.unarchive }
        : { id: 'archive', label: '归档', icon: '📦', action: handlers.archive },
      { id: 'delete', label: '删除', icon: '🗑️', danger: true, action: handlers.remove }
    ]
  }

  return { state, quickCategories, open, openFor, close, select, build }
}
