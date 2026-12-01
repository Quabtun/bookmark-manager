/**
 * 工作台网格列数纯函数：卡片 / 列表容器与单测共用。
 * 语义：width 为滚动容器 clientWidth（含左右内边距），扣除 padding 后
 * 按「最小列宽 + 列间距」计算可容纳的列数，保证永不向右溢出。
 */
export const GRID_MIN_COLUMN = 220
export const GRID_GAP = 12
export const GRID_PADDING = 24

/**
 * @param {number} width 容器可用宽度（含内边距）
 * @param {{padding?:number, minColumn?:number, gap?:number}} [options]
 * @returns {number} 列数，至少 1
 */
export function gridColumnCount(width, options = {}) {
  const pick = (value, fallback) => {
    const number = Number(value ?? fallback)
    return Number.isFinite(number) ? number : fallback
  }
  // 显式传入 0 必须生效（?? 而非 ||），例如无内边距的容器
  const padding = pick(options.padding, GRID_PADDING)
  const minColumn = pick(options.minColumn, GRID_MIN_COLUMN)
  const gap = pick(options.gap, GRID_GAP)
  const usable = Math.max(minColumn, (Number(width) || 0) - padding)
  return Math.max(1, Math.floor((usable + gap) / (minColumn + gap)))
}
