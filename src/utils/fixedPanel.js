/**
 * Teleport 固定定位下拉面板的几何计算。
 *
 * 关键约束：向上翻转时必须显式输出 `top: 'auto'`，向下展开时必须显式输出
 * `bottom: 'auto'`，否则基础样式里的 `top: calc(100% + 4px)` 会把面板压到
 * 视口下方（批量栏 / 页面底部的分类与标签下拉即因此不可见）。
 */

/**
 * @param {{left:number, top:number, bottom:number, width:number}} rect 触发器视口矩形
 * @param {number} height 面板预估高度
 * @param {number} viewportHeight 视口高度
 * @param {number} [offset] 与触发器的间距
 * @param {number} [margin] 距视口边缘的安全边距
 * @returns {{left:string, width:string, top?:string, bottom?:string}}
 */
export function computeFixedPanelStyle(rect, height, viewportHeight, offset = 4, margin = 12) {
  if (!rect || !viewportHeight) return {}
  const style = { left: `${rect.left}px`, width: `${rect.width}px` }
  const spaceBelow = viewportHeight - rect.bottom
  const spaceAbove = rect.top
  const flip = spaceBelow < height + margin && spaceAbove > spaceBelow
  if (flip) {
    style.top = 'auto'
    style.bottom = `${viewportHeight - rect.top + offset}px`
  } else {
    style.bottom = 'auto'
    style.top = `${rect.bottom + offset}px`
  }
  return style
}

/**
 * 展开态绑定滚动 / 缩放重算。滚动使用 capture，InspectorPanel / EditModal
 * 等内部滚动容器也会触发，避免面板与触发器脱节。
 * @param {Function} update
 * @returns {Function} 解绑函数
 */
export function bindPanelReposition(update) {
  if (typeof window === 'undefined') return () => {}
  const handler = () => update()
  window.addEventListener('scroll', handler, true)
  window.addEventListener('resize', handler)
  return () => {
    window.removeEventListener('scroll', handler, true)
    window.removeEventListener('resize', handler)
  }
}
