/**
 * 安全扫描参数构造（纯函数，便于单测）。
 *
 * 契约（Prompt S-FIX 3.3.1）：风险视图的「一键复扫」在列表为空时
 * **必须回退为全库扫描**，绝不静默 return —— 否则按钮点了毫无反应。
 *
 * @param {string[]} visibleIds 当前风险视图可见书签 id
 * @returns {{ all: true } | { bookmarkIds: string[] }}
 */
export function securityScanOptionsForRisky(visibleIds) {
  const ids = (Array.isArray(visibleIds) ? visibleIds : []).filter(Boolean)
  return ids.length ? { bookmarkIds: [...new Set(ids)] } : { all: true }
}
