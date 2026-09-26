/**
 * 拖拽（P1-01 / P0-03）：书签拖到分类树节点、拖到列表空白区、分类树内部拖动改父节点。
 *
 * `side` 支持 String / Ref / getter，方便在 `<script setup>` 里直接传 `props.side`。
 * —— 本文件从 T04 计划提前到 T03 实现，目的是把 OrganizerPane 压到 300 行以内。
 */
import { computed, ref, toValue } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useViewStateStore } from '../stores/viewState.js'

/** 不能作为拖入目标的虚拟 key */
const VIRTUAL_KEYS = ['all', 'unclassified']

/**
 * 创建某一窗的拖拽处理器。
 * @param {string|import('vue').Ref<string>|(() => string)} sideInput 'left' | 'right'
 * @returns {object} 拖拽状态 + 回调（供模板直接绑定）
 */
export function useDragDrop(sideInput = 'right') {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const viewState = useViewStateStore()

  const side = () => toValue(sideInput)
  const selectedKey = computed(() => bm.selectedKeyFor(side()) || '')

  const listDragOver = ref(false)
  const dropDisallowed = ref(false)

  /** toast 便捷封装 */
  function toast(message, kind) {
    if (window.$toast) window.$toast(message, kind)
  }

  /** 当前窗是否可以作为拖入目标（需要有真实分类被选中） */
  function isValidTarget(key) {
    return !!key && !VIRTUAL_KEYS.includes(key) && !key.startsWith('smart:')
  }

  function reset() {
    listDragOver.value = false
    dropDisallowed.value = false
  }

  /**
   * 列表空白区 dragover：判断是否允许 drop 并给出视觉反馈。
   * @param {DragEvent} e
   */
  function onListDragOver(e) {
    const types = e.dataTransfer?.types || []
    const hasBookmark = types.includes('text/bookmark-id')
    const hasCategory = types.includes('text/category-id')
    if (!hasBookmark && !hasCategory) return
    e.dataTransfer.dropEffect = 'move'
    listDragOver.value = true
    dropDisallowed.value = hasBookmark && !isValidTarget(selectedKey.value)
  }

  /**
   * 列表空白区 drop：批量把拖入的书签移入当前分类（缺少目标时自动挑第一个手动分类）。
   * @param {DragEvent} e
   */
  function onListDrop(e) {
    reset()
    const ids = new Set(bm.paneSet(side()))
    const single = e.dataTransfer.getData('text/bookmark-id') || window.__dragBookmarkId
    window.__dragBookmarkId = null
    if (single) ids.add(single)
    const categoryId = e.dataTransfer.getData('text/category-id')

    if (ids.size === 0) {
      if (categoryId && side() === 'right' && isValidTarget(selectedKey.value)) {
        handleDropCategory(categoryId, selectedKey.value)
      }
      return
    }

    let targetKey = selectedKey.value
    if (side() === 'right' && !isValidTarget(targetKey)) {
      const first = cats.manualTree?.value?.[0] || cats.manualTree?.[0]
      if (first) {
        targetKey = first.id
        viewState.selectRight(targetKey)
      }
    }
    if (!isValidTarget(targetKey)) {
      toast('请先在右侧选中目标文件夹再拖入', 'warn')
      return
    }
    bm.moveBatchToCategory([...ids], targetKey, { manual: true }).then((n) => {
      const name = cats.byId[targetKey]?.name || '当前文件夹'
      toast(n > 1 ? `已批量移入「${name}」（${n} 项）` : `已移至「${name}」`, 'success')
    })
  }

  /**
   * 书签拖到分类树节点：左窗落到虚拟节点时视为「移回未分类」。
   * @param {string} bookmarkId
   * @param {string} categoryId
   */
  function handleDropBookmark(bookmarkId, categoryId) {
    if (side() === 'left' && (!categoryId || VIRTUAL_KEYS.includes(categoryId))) {
      bm.moveToCategory(bookmarkId, null, { manual: true })
      toast('已移回未分类', 'success')
      return
    }
    if (!categoryId) return
    bm.moveToCategory(bookmarkId, categoryId, { manual: true })
    const c = cats.byId[categoryId]
    if (c) toast(`已移至「${c.name}」`, 'success')
  }

  /**
   * 分类树内部拖动改父节点；左窗是导入树，只读。
   * @param {string} categoryId
   * @param {string} parentId
   */
  function handleDropCategory(categoryId, parentId) {
    if (!categoryId || !parentId || categoryId === parentId) return
    if (side() === 'left') {
      toast('已导入分类为只读，请在右窗手动整理', 'warn')
      return
    }
    if (cats.isAncestor(categoryId, parentId)) {
      toast('不能将文件夹移入其子文件夹', 'warn')
      return
    }
    cats.update(categoryId, { parentId })
  }

  return {
    listDragOver, dropDisallowed,
    onListDragOver, onListDragLeave: reset, onListDrop,
    handleDropBookmark, handleDropCategory
  }
}
