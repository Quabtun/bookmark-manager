/**
 * 右键菜单（P1-02 / P0-03）：分类树节点的上下文菜单与 CRUD。
 *
 * 左窗是导入分类树 —— 只读，只给「查看 / 全部展开 / 全部折叠」；
 * 右窗是手动分类树 —— 完整 CRUD。重命名与删除分别走应用内 `prompt` / `confirm`
 * 浮层（P1-08，Electron 环境无原生输入框）。
 *
 * —— 本文件从 T04 计划提前到 T03 实现，目的是把 OrganizerPane 压到 300 行以内。
 *    T04 会在这里继续补「书签右键菜单」与「空白区右键菜单」。
 */
import { computed, ref, toValue } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useViewStateStore } from '../stores/viewState.js'
import { useOverlay } from './useOverlay.js'

/**
 * @param {string|import('vue').Ref<string>|(() => string)} sideInput 'left' | 'right'
 * @param {{selectKey?:Function, expandAll?:Function, manageCategories?:Function}} actions 由调用方注入的视图动作
 * @returns {{menu: import('vue').Ref<any>, items: import('vue').ComputedRef<Array<any>>, open:Function, close:Function, select:Function}}
 */
export function useContextMenu(sideInput = 'right', actions = {}) {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const viewState = useViewStateStore()
  const overlay = useOverlay()

  const side = () => toValue(sideInput)
  const menu = ref({ visible: false, x: 0, y: 0, node: null })

  function toast(message, kind) {
    if (window.$toast) window.$toast(message, kind)
  }
  function close() { menu.value = { ...menu.value, visible: false } }

  /**
   * 打开菜单（限定：忽略分隔行等非真实节点）。
   * @param {any} node
   * @param {MouseEvent} e
   */
  function open(node, e) {
    if (!node || node._divider) return
    menu.value = { visible: true, x: e.clientX, y: e.clientY, node }
  }

  /** 选中菜单项：统一先关闭再执行 */
  function select(item) {
    close()
    if (typeof item.action === 'function') item.action()
  }

  const items = computed(() => {
    const node = menu.value.node
    if (!node) return []
    const view = { id: 'select', label: '查看该文件夹', icon: '▸', action: () => actions.selectKey?.(node.id) }
    if (side() === 'left') {
      return [
        { type: 'heading', label: node.name },
        view,
        { type: 'separator' },
        { id: 'expand-all', label: '全部展开', icon: '▾', action: () => actions.expandAll?.() },
        { id: 'collapse-all', label: '全部折叠', icon: '▸', action: () => viewState.setExpandedIds(side(), []) }
      ]
    }
    return [
      { type: 'heading', label: node.name },
      view,
      { id: 'new-child', label: '新建子文件夹', icon: '＋', action: () => addChild(node) },
      { type: 'separator' },
      { id: 'rename', label: '重命名', icon: '✎', action: () => renameNode(node) },
      { id: 'duplicate', label: '复制文件夹', icon: '⧉', action: () => duplicateNode(node) },
      { type: 'separator' },
      { id: 'manage', label: '打开分类管理', icon: '⚙', action: () => actions.manageCategories?.() },
      { type: 'separator' },
      { id: 'delete', label: '删除文件夹', icon: '✕', danger: true, action: () => confirmDelete(node) }
    ]
  })

  /** 在节点下新建一个子文件夹并选中 */
  async function addChild(node) {
    const created = await cats.add({ name: '新文件夹', parentId: node.id, origin: 'manual' })
    actions.selectKey?.(created.id)
    actions.expandAll?.()
    toast('已新建子文件夹', 'success')
  }

  /** 重命名：走应用内 prompt 浮层 */
  function renameNode(node) {
    overlay.open('prompt', {
      title: '重命名文件夹', label: '文件夹名称', defaultValue: node.name,
      onSubmit: (value) => {
        const name = (value || '').trim()
        if (!name || name === node.name) return
        cats.update(node.id, { name })
        toast('已重命名', 'success')
      }
    })
  }

  /** 复制文件夹（保留图标/颜色/父级/标签） */
  async function duplicateNode(node) {
    await cats.add({
      name: node.name + ' (副本)', icon: node.icon, color: node.color,
      parentId: node.parentId, tags: [...(node.tags || [])], origin: 'manual'
    })
    actions.expandAll?.()
    toast('已复制', 'success')
  }

  /** 删除文件夹：确认后把其下书签回落为「未分类」 */
  function confirmDelete(node) {
    overlay.open('confirm', {
      title: '删除文件夹',
      message: `删除文件夹「${node.name}」？该文件夹下的书签将变为「未分类」。`,
      confirmText: '删除',
      danger: true,
      onConfirm: async () => {
        await cats.remove(node.id)
        for (const b of bm.bookmarks) {
          if (b.categoryId === node.id || b.manualCategoryId === node.id) {
            bm.update(b.id, { categoryId: null, manualCategoryId: null, manualSet: false }).catch(() => {})
          }
        }
        if (bm.selectedKeyFor(side()) === node.id) actions.selectKey?.('')
        toast('已删除', 'info')
      }
    })
  }

  return { menu, items, open, close, select }
}
