/**
 * 拖拽 / 右键通用纯函数，便于单测与跨组件复用。
 */

/** 判断是否处于可编辑控件（右键/快捷键应让位给原生行为） */
export function isEditableTarget(target) {
  if (!target || typeof target.closest !== 'function') return false
  return !!target.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""]')
}

/** dragleave 是否真的离开当前元素（子元素间移动不清空 drop 状态） */
export function shouldClearDropOnLeave(event) {
  const current = event?.currentTarget
  const related = event?.relatedTarget
  if (!current || typeof current.contains !== 'function') return true
  if (!related) return true
  return !current.contains(related)
}

/** 从 dataTransfer + Pinia 会话中解析书签 ID 列表（Pinia 优先，抗 MIME 丢失） */
export function dragBookmarkIds(event, payload) {
  if (payload?.type === 'bookmark' && Array.isArray(payload.ids) && payload.ids.length) {
    return [...payload.ids]
  }
  try {
    const raw = event?.dataTransfer?.getData('text/bookmark-id') || ''
    return raw ? raw.split(',').filter(Boolean) : []
  } catch {
    return []
  }
}

/** 特殊集合落点语义：返回需要写入的 patch 或回收动作 */
export function collectionDropPlan(collection) {
  switch (collection) {
    case 'starred':
      return { kind: 'patch', patch: { pinned: true } }
    case 'reading':
      return { kind: 'patch', patch: { readStatus: 'reading' } }
    case 'archived':
      return { kind: 'patch', patch: { archived: true } }
    case 'recycled':
      return { kind: 'recycle' }
    case 'unclassified':
      return {
        kind: 'patch',
        patch: { categoryId: null, manualCategoryId: null, manualSet: false }
      }
    default:
      return null
  }
}

/** 多选拖拽时生成跟随鼠标的批量提示（WebView2 下 setDragImage 需真实 DOM） */
export function setDragGhost(event, text) {
  if (!event?.dataTransfer || typeof document === 'undefined') return
  try {
    const ghost = document.createElement('div')
    ghost.className = 'wb-drag-ghost'
    ghost.textContent = text
    document.body.appendChild(ghost)
    event.dataTransfer.setDragImage(ghost, 12, 12)
    setTimeout(() => ghost.remove(), 0)
  } catch {
    /* 忽略：部分环境不支持自定义拖拽图 */
  }
}
