/**
 * 文件夹拖拽落点计算（纯函数，便于单测）。
 *
 * @param {Array<{id:string,parentId:string|null,order:number}>} categories
 * @param {object} input
 * @param {string} input.dragId 被拖动节点
 * @param {string} input.targetId 目标节点
 * @param {'before'|'after'|'inside'} input.position 落点
 * @param {(ancestorId:string, descendantId:string)=>boolean} [input.isAncestor] 环检测
 * @returns {{list: Array, error: string|null, expandTarget: boolean}}
 */
export function computeFolderDrop(categories, { dragId, targetId, position, isAncestor }) {
  if (!dragId || !targetId || dragId === targetId) {
    return { list: categories, error: null, expandTarget: false }
  }
  if (isAncestor?.(dragId, targetId)) {
    return { list: categories, error: '不能把文件夹移动到自己的子文件夹里', expandTarget: false }
  }

  const list = categories.map((c) => ({ ...c }))
  const drag = list.find((c) => c.id === dragId)
  const target = list.find((c) => c.id === targetId)
  if (!drag || !target) {
    return { list: categories, error: null, expandTarget: false }
  }

  if (position === 'inside') {
    drag.parentId = targetId
    const siblings = list.filter((c) => c.id !== dragId && c.parentId === targetId)
    drag.order = siblings.length
    return { list, error: null, expandTarget: true }
  }

  drag.parentId = target.parentId || null
  const rest = list.filter((c) => c.id !== dragId)
  const index = rest.findIndex((c) => c.id === targetId)
  rest.splice(position === 'before' ? index : index + 1, 0, drag)
  return { list: rest, error: null, expandTarget: false }
}
