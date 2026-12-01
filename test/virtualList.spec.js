import { describe, expect, it } from 'vitest'
import { computeVirtualRange } from '../src/composables/useVirtualList.js'

describe('virtual range', () => {
  it('十万条数据只渲染固定数量的行', () => {
    const base = { viewportHeight: 800, rowHeight: 60, count: 100_000, overscan: 8 }
    const maxRows = 8 * 2 + Math.ceil(800 / 60)

    const top = computeVirtualRange({ ...base, scrollTop: 0 })
    expect(top.start).toBe(0)
    expect(top.end - top.start).toBeLessThanOrEqual(maxRows)

    const middle = computeVirtualRange({ ...base, scrollTop: 3_000_000 })
    expect(middle.start).toBe(Math.floor(3_000_000 / 60) - 8)
    expect(middle.end - middle.start).toBeLessThanOrEqual(maxRows)
    expect(middle.offsetY).toBe(middle.start * 60)
    expect(middle.paddingBottom).toBe(
      100_000 * 60 - middle.offsetY - (middle.end - middle.start) * 60
    )
  })

  it('滚动到底部时正确收敛', () => {
    const bottom = computeVirtualRange({
      scrollTop: 99_999_999,
      viewportHeight: 800,
      rowHeight: 60,
      count: 100_000,
      overscan: 8
    })
    expect(bottom.end).toBe(100_000)
    expect(bottom.paddingBottom).toBe(0)
    expect(bottom.totalHeight).toBe(6_000_000)
  })

  it('空列表不产生占位高度', () => {
    const empty = computeVirtualRange({
      scrollTop: 0,
      viewportHeight: 800,
      rowHeight: 60,
      count: 0,
      overscan: 8
    })
    expect(empty).toEqual({ start: 0, end: 0, offsetY: 0, totalHeight: 0, paddingBottom: 0 })
  })
})
