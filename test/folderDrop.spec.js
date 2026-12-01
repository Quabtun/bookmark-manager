import { describe, expect, it } from 'vitest'
import { computeFolderDrop } from '../src/utils/folderDrop.js'

const CATS = [
  { id: 'a', name: 'A', parentId: null, order: 0 },
  { id: 'b', name: 'B', parentId: null, order: 1 },
  { id: 'a1', name: 'A1', parentId: 'a', order: 0 },
  { id: 'c', name: 'C', parentId: null, order: 2 }
]

function ancestor(list, ancestorId, descendantId) {
  let current = list.find((c) => c.id === descendantId)
  while (current && current.parentId) {
    if (current.parentId === ancestorId) return true
    current = list.find((c) => c.id === current.parentId)
  }
  return false
}

describe('folder drop', () => {
  it('拖入文件夹内部：成为子节点', () => {
    const { list, expandTarget } = computeFolderDrop(CATS, {
      dragId: 'b',
      targetId: 'a',
      position: 'inside',
      isAncestor: (x, y) => ancestor(CATS, x, y)
    })
    const moved = list.find((c) => c.id === 'b')
    expect(moved.parentId).toBe('a')
    expect(expandTarget).toBe(true)
  })

  it('拖到目标前/后：同级并调整顺序', () => {
    const before = computeFolderDrop(CATS, { dragId: 'c', targetId: 'a', position: 'before' })
    expect(before.list.map((c) => c.id).slice(0, 2)).toEqual(['c', 'a'])

    const after = computeFolderDrop(CATS, { dragId: 'a', targetId: 'b', position: 'after' })
    expect(after.list.map((c) => c.id).slice(0, 2)).toEqual(['b', 'a'])
    expect(after.list.find((c) => c.id === 'a').parentId).toBe(null)
  })

  it('禁止把父节点拖进自己的子树', () => {
    const result = computeFolderDrop(CATS, {
      dragId: 'a',
      targetId: 'a1',
      position: 'inside',
      isAncestor: (x, y) => ancestor(CATS, x, y)
    })
    expect(result.error).toBeTruthy()
    expect(result.list).toBe(CATS)
  })

  it('拖到自身或空目标是 no-op', () => {
    expect(computeFolderDrop(CATS, { dragId: 'a', targetId: 'a', position: 'inside' }).list).toBe(CATS)
    expect(computeFolderDrop(CATS, { dragId: '', targetId: 'a', position: 'inside' }).list).toBe(CATS)
  })
})
