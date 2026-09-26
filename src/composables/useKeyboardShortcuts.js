/**
 * 全局快捷键：注册表 + 单一 onKeydown 分发。
 *
 * 契约：调用方传入 handlers 对象，键为动作名；未提供的动作被静默忽略。
 * ESC 关闭浮层由 OverlayHost 统一处理（capture 阶段），此处不再逐个判断 dialog ref。
 */
import { onMounted, onUnmounted } from 'vue'

/**
 * 快捷键速查表（供 ShortcutHelpDialog 展示）。
 * @type {Array<{keys: string, label: string}>}
 */
export const SHORTCUT_REGISTRY = [
  { keys: 'Ctrl + N', label: '新建书签' },
  { keys: 'Ctrl + Shift + K', label: '打开 / 关闭快捷搜索' },
  { keys: 'F11 / Ctrl + Shift + F', label: '切换专注模式' },
  { keys: 'Ctrl + B', label: '切换右侧网页预览栏' },
  { keys: 'Ctrl + Z', label: '撤销上一步操作' },
  { keys: 'Ctrl + A / Shift + A', label: '全选当前窗可见书签' },
  { keys: 'Ctrl + D', label: '取消当前窗选择' },
  { keys: 'Ctrl + K', label: '聚焦当前窗搜索框' },
  { keys: '↑ ↓ ← →', label: '在卡片间移动焦点（到边界自动翻页）' },
  { keys: 'Space', label: '切换焦点卡片的选中状态' },
  { keys: 'Enter', label: '打开焦点卡片预览（Shift+Enter 用外部浏览器）' },
  { keys: 'Delete', label: '删除当前窗选中的书签' },
  { keys: '1 ~ 9', label: '把选中书签快速归类到前 9 个分类' },
  { keys: 'Esc', label: '关闭浮层 / 退出专注模式' },
  { keys: 'F1', label: '打开本速查表' }
]

/**
 * 判断焦点是否在可输入元素中（此时不应劫持按键）。
 * @param {Element|null} el
 * @returns {boolean}
 */
export function isTypingTarget(el) {
  if (!el || !el.tagName) return false
  const tag = el.tagName.toUpperCase()
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || !!el.isContentEditable
}

/**
 * 注册全局键盘分发。
 * @param {Record<string, Function>} handlers
 *   可用键：add spotlight focusMode previewPanel undo clearSelection selectAll
 *          shortcutHelp deleteSelected move enter toggleFocus quickCategory escape
 *   move(delta) / enter({shiftKey}) / quickCategory(n)
 */
export function useKeyboardShortcuts(handlers = {}) {
  function onKeydown(e) {
    window._shiftHeld = e.shiftKey
    const key = (e.key || '').toLowerCase()
    const mod = e.ctrlKey || e.metaKey

    if (e.key === 'F1') {
      e.preventDefault()
      handlers.shortcutHelp?.()
      return
    }
    if (mod && e.shiftKey && key === 'k') {
      e.preventDefault()
      handlers.spotlight?.()
      return
    }
    if (e.key === 'F11' || (mod && e.shiftKey && key === 'f')) {
      e.preventDefault()
      handlers.focusMode?.()
      return
    }
    if (mod && !e.shiftKey && key === 'b') {
      if (isTypingTarget(document.activeElement)) return
      e.preventDefault()
      handlers.previewPanel?.()
      return
    }
    if (mod && !e.shiftKey && key === 'z') {
      e.preventDefault()
      handlers.undo?.()
      return
    }
    if (mod && key === 'n') {
      e.preventDefault()
      handlers.add?.()
      return
    }
    if (mod && key === 'd') {
      e.preventDefault()
      handlers.clearSelection?.()
      return
    }
    if ((mod && key === 'a') || (e.shiftKey && key === 'a' && !mod)) {
      e.preventDefault()
      handlers.selectAll?.()
      return
    }
    if (e.key === 'Escape') {
      handlers.escape?.()
      // 不 return：让 OverlayHost 的 capture 监听继续处理浮层
    }
    if (isTypingTarget(document.activeElement)) return

    if (e.key === 'Delete' || e.key === 'Backspace') {
      e.preventDefault()
      handlers.deleteSelected?.()
      return
    }
    if (!mod && !e.altKey) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowRight') {
        e.preventDefault()
        handlers.move?.(1)
        return
      }
      if (e.key === 'ArrowUp' || e.key === 'ArrowLeft') {
        e.preventDefault()
        handlers.move?.(-1)
        return
      }
      if (e.key === 'Enter') {
        e.preventDefault()
        handlers.enter?.(e)
        return
      }
      if (e.key === ' ') {
        e.preventDefault()
        handlers.toggleFocus?.()
        return
      }
      const n = parseInt(e.key, 10)
      if (!Number.isNaN(n) && n >= 1 && n <= 9) {
        handlers.quickCategory?.(n)
      }
    }
  }

  onMounted(() => window.addEventListener('keydown', onKeydown))
  onUnmounted(() => window.removeEventListener('keydown', onKeydown))

  return { onKeydown }
}
