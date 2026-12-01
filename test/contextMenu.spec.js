import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useOverlay } from '../src/composables/useOverlay.js'
import { useCategoriesStore } from '../src/stores/categories.js'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import {
  buildBatchBookmarkMenu,
  buildBookmarkMenu,
  buildCanvasMenu,
  buildCollectionMenu,
  buildEnvTransferSubmenu,
  buildFolderMenu,
  buildMoveSubmenu,
  closeMenu,
  contextMenuState,
  flattenCategories,
  openMenu,
  useAppContextMenu
} from '../src/composables/useAppContextMenu.js'

const CATEGORIES = [
  { id: 'cat-dev', name: '开发', parentId: null, order: 0 },
  { id: 'cat-sub', name: '前端', parentId: 'cat-dev', order: 0 },
  { id: 'cat-life', name: '生活', parentId: null, order: 1 }
]

const BOOKMARK = { id: 'bm-1', url: 'https://example.com', title: '示例', categoryId: 'cat-sub' }

const idsOf = (items) => items.filter((item) => !item.type).map((item) => item.id)

function findItem(items, id) {
  for (const item of items) {
    if (item.id === id) return item
    if (Array.isArray(item.children)) {
      const found = findItem(item.children, id)
      if (found) return found
    }
  }
  return null
}

beforeEach(() => {
  closeMenu()
})

describe('context menu state', () => {
  it('普通目标可打开菜单并写入坐标 / 菜单项', () => {
    const event = {
      clientX: 120,
      clientY: 80,
      target: { closest: () => null },
      preventDefault: vi.fn(),
      stopPropagation: vi.fn()
    }
    const ok = openMenu(event, [{ id: 'x', label: 'X' }])
    expect(ok).toBe(true)
    expect(contextMenuState.open).toBe(true)
    expect(contextMenuState.x).toBe(120)
    expect(contextMenuState.y).toBe(80)
    closeMenu()
    expect(contextMenuState.open).toBe(false)
    expect(event.preventDefault).toHaveBeenCalled()
  })

  it('输入框 / contenteditable 上不拦截原生菜单', () => {
    const event = {
      clientX: 1,
      clientY: 2,
      target: { closest: () => ({}) },
      preventDefault: vi.fn(),
      stopPropagation: vi.fn()
    }
    expect(openMenu(event, [{ id: 'x', label: 'X' }])).toBe(false)
    expect(contextMenuState.open).toBe(false)
    expect(event.preventDefault).not.toHaveBeenCalled()
  })
})

describe('menu builders', () => {
  it('单条书签菜单包含全部单项动作', () => {
    const onOpen = vi.fn()
    const items = buildBookmarkMenu(BOOKMARK, {
      collection: 'all',
      categories: CATEGORIES,
      actions: { open: onOpen }
    })
    const ids = idsOf(items)
    expect(ids).toEqual(
      expect.arrayContaining([
        'open', 'reader', 'inspect', 'edit', 'star', 'reading', 'move', 'validate', 'refresh',
        'server', 'copy-url', 'copy-title', 'copy-markdown', 'qr', 'tags', 'archive', 'recycle'
      ])
    )
    expect(ids).not.toContain('restore')
    expect(findItem(items, 'recycle').danger).toBe(true)
    expect(findItem(items, 'server').children.map((child) => child.id)).toEqual([
      'server:geo',
      'server:whois'
    ])
    findItem(items, 'open').action()
    expect(onOpen).toHaveBeenCalledWith(BOOKMARK)
  })

  it('回收站书签菜单显示还原与彻底删除', () => {
    const items = buildBookmarkMenu(BOOKMARK, { collection: 'recycled', categories: CATEGORIES })
    const ids = idsOf(items)
    expect(ids).toContain('restore')
    expect(ids).toContain('delete')
    expect(ids).not.toContain('recycle')
    expect(ids).not.toContain('archive')
    expect(findItem(items, 'delete').danger).toBe(true)
  })

  it('风险或已信任书签才有信任切换项', () => {
    // 无安全画像：不出现信任项
    expect(idsOf(buildBookmarkMenu(BOOKMARK, { categories: CATEGORIES }))).not.toContain('security-trust')

    // 命中风险：显示「标记为信任站点」
    const risky = {
      ...BOOKMARK,
      security: { level: 'danger', score: 90, trusted: false }
    }
    const riskyMenu = buildBookmarkMenu(risky, { categories: CATEGORIES })
    const trust = findItem(riskyMenu, 'security-trust')
    expect(trust).toBeTruthy()
    expect(trust.label).toBe('标记为信任站点')

    // 已信任：显示「取消信任」
    const trusted = {
      ...BOOKMARK,
      security: { level: 'danger', score: 90, trusted: true }
    }
    expect(findItem(buildBookmarkMenu(trusted, { categories: CATEGORIES }), 'security-trust').label)
      .toBe('取消信任')
  })

  it('域名级白名单同样被识别为已信任（右键不再显示「标记为信任站点」）', () => {
    // 回归 S-FIX 3.4：单书签 trusted=false，但域名命中 trustedDomains
    const domainTrusted = {
      id: 'bm-2',
      url: 'https://www.example.com/path',
      title: '示例',
      security: { level: 'danger', score: 90, trusted: false }
    }
    const menu = buildBookmarkMenu(domainTrusted, {
      categories: CATEGORIES,
      trustedDomains: ['example.com']
    })
    const item = findItem(menu, 'security-trust')
    expect(item).toBeTruthy()
    expect(item.label).toBe('取消信任')

    // 无白名单时仍然是「标记为信任站点」
    const plain = buildBookmarkMenu(domainTrusted, { categories: CATEGORIES, trustedDomains: [] })
    expect(findItem(plain, 'security-trust').label).toBe('标记为信任站点')
  })

  it('画布菜单包含全库安全扫描入口', () => {
    const securityScanAll = vi.fn()
    const items = buildCanvasMenu('grid', { actions: { securityScanAll } })
    const item = findItem(items, 'canvas-security')
    expect(item).toBeTruthy()
    expect(item.label).toContain('全库安全扫描')
    item.action()
    expect(securityScanAll).toHaveBeenCalled()
  })

  it('「移至文件夹」子菜单包含未分类与全量分类树（含缩进层级）', () => {
    const onMove = vi.fn()
    const items = buildMoveSubmenu(CATEGORIES, onMove, 'cat-sub')
    expect(items[0].id).toBe('move:none')
    const sub = findItem(items, 'move:cat-sub')
    expect(sub).toBeTruthy()
    expect(sub.label.startsWith('　')).toBe(true)
    sub.action()
    expect(onMove).toHaveBeenCalledWith('cat-sub')
    findItem(items, 'move:none').action()
    expect(onMove).toHaveBeenLastCalledWith(null)
  })

  it('扁平化分类保留父子顺序与深度', () => {
    const flat = flattenCategories(CATEGORIES)
    expect(flat.map((c) => c.id)).toEqual(['cat-dev', 'cat-sub', 'cat-life'])
    expect(flat.find((c) => c.id === 'cat-sub').depth).toBe(1)
  })

  it('多选批量菜单按普通视图 / 回收站区分', () => {
    const normal = buildBatchBookmarkMenu(3, { collection: 'all', categories: CATEGORIES })
    expect(normal[0]).toMatchObject({ type: 'heading', label: '已选 3 项' })
    expect(idsOf(normal)).toEqual(
      expect.arrayContaining([
        'batch-move', 'batch-validate', 'batch-refresh', 'batch-tags',
        'batch-star', 'batch-export', 'batch-archive', 'batch-recycle'
      ])
    )

    const recycled = buildBatchBookmarkMenu(2, { collection: 'recycled', categories: CATEGORIES })
    const ids = idsOf(recycled)
    expect(ids).toContain('batch-restore')
    expect(ids).toContain('batch-delete')
    expect(ids).not.toContain('batch-recycle')
    expect(ids).not.toContain('batch-archive')
  })

  it('文件夹菜单包含查看 / 新建 / 重命名 / 复制 / 自动分类 / 导出 / 展开折叠 / 删除', () => {
    const onRemove = vi.fn()
    const items = buildFolderMenu({ id: 'cat-dev', name: '开发' }, { actions: { remove: onRemove } })
    expect(idsOf(items)).toEqual([
      'folder-view', 'folder-new-child', 'folder-rename', 'folder-copy',
      'folder-auto-classify', 'folder-export',
      'folder-expand-all', 'folder-collapse-all', 'folder-delete'
    ])
    expect(findItem(items, 'folder-delete').danger).toBe(true)
    findItem(items, 'folder-delete').action()
    expect(onRemove).toHaveBeenCalled()
  })

  it('回收站 / 归档集合菜单', () => {
    const bin = buildCollectionMenu('recycled', {})
    expect(idsOf(bin)).toEqual(['collection-open', 'collection-empty'])
    expect(findItem(bin, 'collection-empty').danger).toBe(true)

    const archived = buildCollectionMenu('archived', {})
    expect(idsOf(archived)).toEqual(['collection-open', 'collection-unarchive-all'])
    expect(buildCollectionMenu('starred', {})).toEqual([])
  })

  it('画布空白菜单包含新建 / 剪贴板 / 维护动作与三种布局', () => {
    const items = buildCanvasMenu('list', {})
    expect(idsOf(items)).toEqual([
      'canvas-new', 'canvas-clipboard', 'canvas-validate', 'canvas-diagnose', 'canvas-security',
      'canvas-previews', 'canvas-auto-classify', 'layout:grid', 'layout:list', 'layout:table'
    ])
    expect(findItem(items, 'layout:list').checked).toBe(true)
    expect(findItem(items, 'layout:grid').checked).toBe(false)
  })

  it('多环境时书签/批量菜单生成「发送到其他环境」复制与移动项', () => {
    const environments = [
      { id: 'default', name: '默认环境' },
      { id: 'env-b', name: '学习环境' },
      { id: 'env-c', name: '工作环境' }
    ]
    const onTransfer = vi.fn()
    const single = buildBookmarkMenu(BOOKMARK, {
      collection: 'all',
      categories: CATEGORIES,
      environments,
      currentEnvId: 'default',
      actions: { transferEnv: onTransfer }
    })
    const transfer = findItem(single, 'transfer-env')
    expect(transfer).toBeTruthy()
    expect(transfer.children.map((child) => child.id)).toEqual([
      'env-copy:env-b', 'env-move:env-b', 'env-copy:env-c', 'env-move:env-c'
    ])
    transfer.children[0].action()
    expect(onTransfer).toHaveBeenCalledWith(BOOKMARK, environments[1], 'copy')
    transfer.children[1].action()
    expect(onTransfer).toHaveBeenCalledWith(BOOKMARK, environments[1], 'move')

    const batch = buildBatchBookmarkMenu(3, {
      collection: 'all',
      categories: CATEGORIES,
      environments,
      currentEnvId: 'env-b',
      actions: { transferEnv: vi.fn() }
    })
    const batchTransfer = findItem(batch, 'batch-transfer-env')
    expect(batchTransfer.children.map((child) => child.id)).toEqual([
      'env-copy:default', 'env-move:default', 'env-copy:env-c', 'env-move:env-c'
    ])

    expect(buildEnvTransferSubmenu([{ id: 'default', name: '默认' }], 'default', vi.fn())).toEqual([])
  })
})

describe('redirect validation safety', () => {
  it('validateOne 检测到官方跳转时只提示，不自动覆盖原 URL', async () => {
    setActivePinia(createPinia())
    globalThis.window = {
      api: {
        invoke: vi.fn((channel) => {
          if (channel === 'env:list') {
            return Promise.resolve({ currentEnvId: 'default', environments: [{ id: 'default', name: '默认' }] })
          }
          if (channel === 'url:resolve') {
            return Promise.resolve({ redirected: true, finalUrl: 'https://new.example' })
          }
          if (channel === 'job:create') return Promise.resolve({ id: 'job-1' })
          return Promise.resolve({})
        })
      },
      $toast: vi.fn(),
      dispatchEvent: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn()
    }
    const menu = useAppContextMenu()
    menu.validateOne({ id: 'bm-1', url: 'https://old.example', title: '示例' })
    await new Promise((resolve) => setTimeout(resolve, 0))
    const channels = window.api.invoke.mock.calls.map(([channel]) => channel)
    expect(channels).toContain('url:resolve')
    expect(channels).not.toContain('bm:update')
    expect(channels).not.toContain('bm:updateBatch')
    useOverlay().closeAll()
  })
})

describe('folder menu actions', () => {
  function setup() {
    setActivePinia(createPinia())
    const overlay = useOverlay()
    overlay.closeAll()
    globalThis.window = {
      api: {
        invoke: vi.fn((channel) => {
          if (channel === 'env:list') return Promise.resolve({ currentEnvId: 'default', environments: [] })
          if (channel === 'cat:save') return Promise.resolve(true)
          if (channel === 'bm:updateBatch') return Promise.resolve({ count: 1 })
          return Promise.resolve({})
        })
      },
      $toast: vi.fn(),
      dispatchEvent: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn()
    }
    const cats = useCategoriesStore()
    cats.categories = [
      { id: 'cat-root', name: '根', parentId: null, order: 0 },
      { id: 'cat-child', name: '子', parentId: 'cat-root', order: 0 },
      { id: 'cat-leaf', name: '孙', parentId: 'cat-child', order: 0 }
    ]
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'bm-1', url: 'https://x.example', title: 'X', categoryId: 'cat-leaf' }]
    return { cats, bm, overlay, menu: useAppContextMenu() }
  }

  const event = () => ({
    clientX: 30,
    clientY: 40,
    target: { closest: () => null },
    preventDefault: vi.fn(),
    stopPropagation: vi.fn()
  })

  it('重命名文件夹使用「保存」按钮文案', () => {
    const { menu, overlay } = setup()
    menu.openFolderMenu({ id: 'cat-root', name: '根', parentId: null }, event())
    const rename = findItem(contextMenuState.items, 'folder-rename')
    rename.action()
    const top = overlay.top.value
    expect(top?.name).toBe('folderName')
    expect(top?.props?.confirmText).toBe('保存')
    overlay.closeAll()
  })

  it('删除文件夹时把整棵子树交给展开态清理', async () => {
    const { menu, overlay } = setup()
    const onRemoved = vi.fn()
    menu.openFolderMenu({ id: 'cat-root', name: '根', parentId: null }, event(), { onRemoved })
    const remove = findItem(contextMenuState.items, 'folder-delete')
    remove.action()
    const top = overlay.top.value
    expect(top?.name).toBe('confirm')
    await top.props.onConfirm()
    expect(onRemoved).toHaveBeenCalledTimes(1)
    const [removedId, subtree] = onRemoved.mock.calls[0]
    expect(removedId).toBe('cat-root')
    expect(subtree).toBeInstanceOf(Set)
    expect([...subtree].sort()).toEqual(['cat-child', 'cat-leaf', 'cat-root'])
    overlay.closeAll()
  })
})
