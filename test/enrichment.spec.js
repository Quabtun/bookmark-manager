import { describe, expect, it } from 'vitest'
import { dueValidationIds, isValidationDue } from '../src/utils/validation.js'

const DAY = 86_400_000
const NOW = 1_800_000_000_000

describe('autoValidate.intervalDays 过期筛选', () => {
  it('从未检测过的书签需要校验', () => {
    expect(isValidationDue({ id: 'a', statusCheckedAt: null }, 7, NOW)).toBe(true)
    expect(isValidationDue({ id: 'b', statusCheckedAt: 0 }, 7, NOW)).toBe(true)
  })

  it('未超过周期的不校验，超过周期的校验', () => {
    expect(isValidationDue({ id: 'a', statusCheckedAt: NOW - 3 * DAY }, 7, NOW)).toBe(false)
    expect(isValidationDue({ id: 'b', statusCheckedAt: NOW - 7 * DAY }, 7, NOW)).toBe(true)
    expect(isValidationDue({ id: 'c', statusCheckedAt: NOW - 30 * DAY }, 30, NOW)).toBe(true)
    expect(isValidationDue({ id: 'd', statusCheckedAt: NOW - 29 * DAY }, 30, NOW)).toBe(false)
  })

  it('intervalDays 非法时回退 7 天', () => {
    expect(isValidationDue({ id: 'a', statusCheckedAt: NOW - 6 * DAY }, 0, NOW)).toBe(false)
    expect(isValidationDue({ id: 'b', statusCheckedAt: NOW - 8 * DAY }, 0, NOW)).toBe(true)
  })

  it('回收站 / 归档书签不参与启动巡检', () => {
    expect(isValidationDue({ id: 'a', recycled: true }, 7, NOW)).toBe(false)
    expect(isValidationDue({ id: 'b', archived: true }, 7, NOW)).toBe(false)
  })

  it('批量筛选只返回过期书签 ID', () => {
    const ids = dueValidationIds(
      [
        { id: 'fresh', statusCheckedAt: NOW - DAY },
        { id: 'stale', statusCheckedAt: NOW - 10 * DAY },
        { id: 'never', statusCheckedAt: null },
        { id: 'recycled', recycled: true, statusCheckedAt: null }
      ],
      7,
      NOW
    )
    expect(ids).toEqual(['stale', 'never'])
  })
})
