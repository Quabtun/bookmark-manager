import { beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'
import {
  collectionDropPlan,
  dragBookmarkIds,
  shouldClearDropOnLeave
} from '../src/utils/dragDrop.js'

function seed() {
  const bm = useBookmarksStore()
  bm.bookmarks = [
    { id: 'bm-0', url: 'https://a.example', title: 'A', categoryId: null },
    { id: 'bm-1', url: 'https://b.example', title: 'B', categoryId: 'cat-dev' },
    { id: 'bm-2', url: 'https://c.example', title: 'C', categoryId: 'cat-dev' }
  ]
  bm.loaded = true
  return bm
}

function seedCategories() {
  const cats = useCategoriesStore()
  cats.categories = [
    { id: 'cat-dev', name: '开发', parentId: null, order: 0 },
    { id: 'cat-sub', name: '前端', parentId: 'cat-dev', order: 1 }
  ]
  return cats
}

beforeEach(() => {
  setActivePinia(createPinia())
})

describe('workbench drag session', () => {
  it('单选拖拽只携带当前项', () => {
    seed()
    seedCategories()
    const wb = useWorkbenchStore()
    wb.selectOne('bm-0')
    wb.startDragBookmark('bm-0')
    expect(wb.dragPayload).toEqual({ type: 'bookmark', ids: ['bm-0'] })
  })

  it('拖拽未选中项时不带其它选中项', () => {
    seed()
    const wb = useWorkbenchStore()
    wb.selectOne('bm-0')
    wb.startDragBookmark('bm-2')
    expect(wb.dragPayload.ids).toEqual(['bm-2'])
  })

  it('多选拖拽携带全部选中 ID', () => {
    seed()
    seedCategories()
    const wb = useWorkbenchStore()
    wb.selectedIds = new Set(['bm-0', 'bm-1', 'bm-2'])
    wb.startDragBookmark('bm-1')
    expect(wb.dragPayload.type).toBe('bookmark')
    expect([...wb.dragPayload.ids].sort()).toEqual(['bm-0', 'bm-1', 'bm-2'])
  })

  it('文件夹拖拽记录 sourceId，endDrag 清空会话', () => {
    const wb = useWorkbenchStore()
    wb.startDragCategory('cat-dev')
    expect(wb.dragPayload).toEqual({ type: 'category', ids: ['cat-dev'], sourceId: 'cat-dev' })
    wb.endDrag()
    expect(wb.dragPayload).toBe(null)
  })
})

describe('drag helpers', () => {
  it('dragleave 在子元素之间移动时不清空落点', () => {
    const child = { tag: 'span' }
    const row = { contains: (node) => node === child }
    expect(shouldClearDropOnLeave({ currentTarget: row, relatedTarget: child })).toBe(false)
    expect(shouldClearDropOnLeave({ currentTarget: row, relatedTarget: { tag: 'b' } })).toBe(true)
    expect(shouldClearDropOnLeave({ currentTarget: row, relatedTarget: null })).toBe(true)
  })

  it('虚拟滚动卸载源 DOM 后仍能从 Pinia 会话拿到书签 ID', () => {
    const wb = useWorkbenchStore()
    wb.selectedIds = new Set(['bm-1', 'bm-2'])
    wb.startDragBookmark('bm-1')
    // dataTransfer 在跨元素 / 卸载后可能为空
    expect(dragBookmarkIds({ dataTransfer: { getData: () => '' } }, wb.dragPayload)).toEqual(['bm-1', 'bm-2'])
  })

  it('无 Pinia 会话时回退 dataTransfer 的 text/bookmark-id', () => {
    const event = { dataTransfer: { getData: (type) => (type === 'text/bookmark-id' ? 'a,b' : '') } }
    expect(dragBookmarkIds(event, null)).toEqual(['a', 'b'])
    expect(dragBookmarkIds({ dataTransfer: null }, null)).toEqual([])
  })

  it('特殊集合落点语义正确（星标 / 稍后阅读 / 归档 / 回收站 / 未分类）', () => {
    expect(collectionDropPlan('starred')).toEqual({ kind: 'patch', patch: { pinned: true } })
    expect(collectionDropPlan('reading')).toEqual({ kind: 'patch', patch: { readStatus: 'reading' } })
    expect(collectionDropPlan('archived')).toEqual({ kind: 'patch', patch: { archived: true } })
    expect(collectionDropPlan('recycled')).toEqual({ kind: 'recycle' })
    expect(collectionDropPlan('unclassified')).toEqual({
      kind: 'patch',
      patch: { categoryId: null, manualCategoryId: null, manualSet: false }
    })
    expect(collectionDropPlan('all')).toBe(null)
  })
})
