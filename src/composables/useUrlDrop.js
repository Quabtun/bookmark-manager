/**
 * 从桌面 / 浏览器把 URL 拖进主区 → 新增书签。
 *
 * 关键点：`text/bookmark-id` / `text/category-id` 是**内部拖拽**，
 * 必须原样透传给 OrganizerPane / CategoryTree 处理移动与归类，这里不能拦截。
 */
import { ref } from 'vue'
import { useBookmarksStore } from '../stores/bookmarks.js'

export function useUrlDrop() {
  const bm = useBookmarksStore()

  /** 是否显示「拖放 URL 到此处」遮罩 */
  const dropOverlay = ref(false)

  /**
   * 拖动的是书签 / 分类时应透传给子组件。
   * @param {DragEvent} e
   * @returns {boolean}
   */
  function isInternalDrag(e) {
    const types = e.dataTransfer?.types || []
    return types.includes('text/bookmark-id') || types.includes('text/category-id')
  }

  /**
   * 拖入经过：仅当载荷是 URL / 文本时才显示落区。
   * @param {DragEvent} e
   */
  function onDragOver(e) {
    const types = e.dataTransfer?.types || []
    if (isInternalDrag(e) || !(types.includes('text/uri-list') || types.includes('text/plain'))) return
    dropOverlay.value = true
    e.dataTransfer.dropEffect = 'copy'
  }

  /**
   * 拖离：相关目标已不在本区才收起遮罩（避免子元素间抖动）。
   * @param {DragEvent} e
   */
  function onDragLeave(e) {
    if (!e.relatedTarget || !e.currentTarget.contains(e.relatedTarget)) dropOverlay.value = false
  }

  /**
   * 放下：取出第一行 URL 并新增书签。
   * @param {DragEvent} e
   */
  async function onDrop(e) {
    dropOverlay.value = false
    if (isInternalDrag(e)) return
    const raw = e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain') || ''
    const url = raw.trim().split('\n')[0]
    if (!/^https?:\/\//i.test(url)) {
      window.$toast?.('无效的 URL', 'warn')
      return
    }
    const created = await bm.add({ url })
    if (created) window.$toast?.('已添加书签', 'success')
    return created
  }

  return { dropOverlay, onDragOver, onDragLeave, onDrop }
}
