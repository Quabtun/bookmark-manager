/**
 * 应用内确认框（替代原生确认框，Electron 下无原生样式）。
 *
 * 用法与 `confirm()` 的差别：由于 UI 是异步浮层，确认逻辑必须放在 `onConfirm` 回调里，
 * 调用点的 `if (!confirm(x)) return` 需要改写为事件回调形式。
 */
import { useOverlay } from './useOverlay.js'

export function useConfirm() {
  const overlay = useOverlay()

  /**
   * 打开确认浮层。
   * @param {string} message 正文（支持 \n 换行）
   * @param {Function} onConfirm 点击「确定」后执行；异步函数会被 await
   * @param {{title?:string, confirmText?:string, cancelText?:string, danger?:boolean}} [opts]
   * @returns {number} 浮层 id
   */
  const confirmAction = (message, onConfirm, opts = {}) => overlay.open('confirm', {
    title: opts.title || '请确认',
    message,
    confirmText: opts.confirmText || '确定',
    cancelText: opts.cancelText || '取消',
    danger: opts.danger !== false,
    onConfirm
  })

  return confirmAction
}
