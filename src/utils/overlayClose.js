/**
 * 浮层退场生命周期纯函数：供 OverlayHost 与单测共用。
 * 退场窗口（约 260ms）内必须拒绝重复关闭请求与重复回调，
 * 并保证 `onCancel` 对同一次关闭只触发一次。
 */

/**
 * 是否允许发起关闭（不存在、已在退场中则拒绝）。
 * @param {{id:number}|null|undefined} item
 * @param {Set<number>} closingIds
 */
export function canStartClose(item, closingIds) {
  return !!item && !closingIds.has(item.id)
}

/** 标记退场，返回新的 Set（保持 Vue 响应式替换语义）。 */
export function markClosing(closingIds, id) {
  const next = new Set(closingIds)
  next.add(id)
  return next
}

/** 清除退场标记，返回新的 Set。 */
export function clearClosing(closingIds, id) {
  const next = new Set(closingIds)
  next.delete(id)
  return next
}

/**
 * 关闭来源统一回调 `onCancel`，同一浮层只通知一次。
 * @param {{id:number, props?:Record<string,any>}} item
 * @param {Set<number>} notified
 * @returns {boolean} 本次是否真正触发
 */
export function notifyCancelOnce(item, notified) {
  if (!item || notified.has(item.id)) return false
  const handler = item.props?.onCancel
  notified.add(item.id)
  if (typeof handler !== 'function') return false
  try {
    handler()
  } catch {
    /* 用户回调异常不得阻断关闭 */
  }
  return true
}
