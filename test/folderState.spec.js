import { describe, expect, it } from 'vitest'
import {
  filterFolderTree,
  filterSubmenuItems,
  folderDialogConfirmText,
  initialsOf,
  matchesFolderQuery,
  pinyinOf,
  removeExpandedSubtree
} from '../src/utils/folderState.js'

const TREE = [
  {
    id: 'root-dev',
    name: '开发',
    parentId: null,
    children: [
      {
        id: 'mid-web',
        name: '前端',
        parentId: 'root-dev',
        children: [{ id: 'leaf-vue', name: 'Vue', parentId: 'mid-web', children: [] }]
      }
    ]
  },
  {
    id: 'root-life',
    name: '生活',
    parentId: null,
    children: [{ id: 'leaf-food', name: '美食', parentId: 'root-life', children: [] }]
  }
]

describe('folder state helpers', () => {
  it('支持中文关键字与拼音/首字母搜索', () => {
    expect(matchesFolderQuery({ name: '开发' }, '开')).toBe(true)
    expect(matchesFolderQuery({ name: '开发' }, 'kaifa')).toBe(true)
    expect(matchesFolderQuery({ name: '开发' }, 'kf')).toBe(true)
    expect(pinyinOf('开发')).toBe('kaifa')
    expect(initialsOf('开发')).toBe('kf')
    expect(matchesFolderQuery({ name: 'Vue' }, 'vu')).toBe(true)
    expect(matchesFolderQuery({ name: '开发' }, '不匹配')).toBe(false)
  })

  it('过滤文件夹树时保留命中项的祖先并返回自动展开集合', () => {
    const result = filterFolderTree(TREE, 'vue')
    expect(result.nodes.map((n) => n.id)).toEqual(['root-dev'])
    expect(result.nodes[0].children.map((n) => n.id)).toEqual(['mid-web'])
    expect(result.nodes[0].children[0].children.map((n) => n.id)).toEqual(['leaf-vue'])
    expect(result.ancestorIds.has('root-dev')).toBe(true)
    expect(result.ancestorIds.has('mid-web')).toBe(true)
  })

  it('超长子菜单即时过滤（拼音 + 关键字）', () => {
    const children = [
      { id: 'move:none', label: '未分类' },
      { type: 'separator' },
      ...Array.from({ length: 14 }, (_, i) => ({
        id: `move:cat-${i}`,
        label: `${'　'.repeat(i % 3)}分类${i}`,
        children: undefined
      })),
      { id: 'move:dev', label: '　开发' }
    ]
    expect(filterSubmenuItems(children, 'kaifa').map((i) => i.id)).toEqual(['move:dev'])
    expect(filterSubmenuItems(children, '分类1').map((i) => i.id)).toEqual([
      'move:cat-1',
      'move:cat-10',
      'move:cat-11',
      'move:cat-12',
      'move:cat-13'
    ])
    expect(filterSubmenuItems(children, '')).toHaveLength(children.length)
  })

  it('删除文件夹时清理整棵子树的展开态', () => {
    const expanded = new Set(['root-dev', 'mid-web', 'leaf-vue', 'root-life'])
    const next = removeExpandedSubtree(expanded, new Set(['root-dev', 'mid-web', 'leaf-vue']))
    expect([...next]).toEqual(['root-life'])
    expect(expanded.size).toBe(4)
  })

  it('新建 / 重命名弹窗按钮文案正确', () => {
    expect(folderDialogConfirmText('create')).toBe('创建')
    expect(folderDialogConfirmText('rename')).toBe('保存')
    expect(folderDialogConfirmText()).toBe('创建')
  })
})
