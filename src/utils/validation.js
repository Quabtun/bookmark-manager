/**
 * 校验周期判定：从未检测，或距上次检测已超过 intervalDays 天，才需要再次校验。
 * 回收站 / 归档书签不参与启动巡检。
 */
export function isValidationDue(bookmark, intervalDays, now = Date.now()) {
  if (!bookmark) return false
  if (bookmark.recycled || bookmark.archived) return false
  const days = Number(intervalDays) > 0 ? Number(intervalDays) : 7
  const last = Number(bookmark.statusCheckedAt) || 0
  if (!last) return true
  return now - last >= days * 86_400_000
}

/** 从书签列表筛选出本轮需要校验的 ID（纯函数，便于单测）。 */
export function dueValidationIds(bookmarks, intervalDays, now = Date.now()) {
  return (bookmarks || [])
    .filter((bookmark) => isValidationDue(bookmark, intervalDays, now))
    .map((bookmark) => bookmark.id)
}

/**
 * 全维巡检是否到期：从未检测、缺少站点画像 / 富化时间，或超过 intervalDays。
 * 回收站 / 归档不参与自动巡检。
 *
 * @param {object} bookmark
 * @param {number} intervalDays
 * @param {number} [now]
 * @param {boolean} [securityEnabled] 安全检测开启时，缺 `security.checkedAt` 的存量书签也要补扫
 */
export function isInspectDue(bookmark, intervalDays, now = Date.now(), securityEnabled = true) {
  if (!bookmark) return false
  if (bookmark.recycled || bookmark.archived) return false
  if (!bookmark.status || bookmark.status === 'unknown') return true
  if (!bookmark.lastEnrichedAt) return true
  const info = bookmark.siteInfo
  if (!info || typeof info !== 'object' || !info.siteType) return true
  const days = Number(intervalDays) > 0 ? Number(intervalDays) : 7
  const last = Math.max(
    Number(bookmark.lastEnrichedAt) || 0,
    Number(bookmark.statusCheckedAt) || 0
  )
  if (!last) return true
  // 历史已检但从未做过安全检测：仍需补扫，否则存量书签永远没有安全报告
  if (securityEnabled && !bookmark.security?.checkedAt) return true
  return now - last >= days * 86_400_000
}

/** 从书签列表筛选出本轮需要全维巡检的 ID。 */
export function dueInspectIds(bookmarks, intervalDays, now = Date.now(), securityEnabled = true) {
  return (bookmarks || [])
    .filter((bookmark) => isInspectDue(bookmark, intervalDays, now, securityEnabled))
    .map((bookmark) => bookmark.id)
}
