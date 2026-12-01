/**
 * Prompt B2 / B3-F 前端回归：批量导入 / 统一导出 / 可视化多选与撤销闭环。
 *
 * 覆盖：
 * - `bookmarks.emptyRecycleBin()` 只发一次 `bm:emptyTrash`，并清掉相关撤销项；
 * - `bookmarks.undo()` 对 `batchDelete` 走单次 `bm:restoreBatch` 并恢复内存状态；
 * - `useExport` 成功 Toast 使用后端真实 `count` 与文件名；
 * - `BulkActionBar` 在归档 / 回收站视图下切换主动作并隐藏无关按钮；
 * - 批量右键菜单在归档 / 回收站视图下的项集合；
 * - `BatchAddUrlsDialog` / `ExportDialog` 已注册为受管模态浮层；
 * - B3-F：卡片勾选框、共享 `previewing`、撤销栈剪枝、拖放内容通道。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createRenderer, createSSRApp } from 'vue'
import { renderToString } from '@vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { useBookmarksStore } from '../src/stores/bookmarks.js'
import { useWorkbenchStore } from '../src/stores/workbench.js'
import { useExport, fileNameOf } from '../src/composables/useExport.js'
import { useOverlay } from '../src/composables/useOverlay.js'
import { buildBatchBookmarkMenu } from '../src/composables/useAppContextMenu.js'
import { useImportWizard } from '../src/composables/useImportWizard.js'
import {
  hasOverlay,
  isSelfHosted,
  overlayType,
  usesVModel
} from '../src/composables/overlayRegistry.js'
import BulkActionBar from '../src/components/workbench/BulkActionBar.vue'
import BatchAddUrlsDialog from '../src/components/dialogs/BatchAddUrlsDialog.vue'
import ExportDialog from '../src/components/dialogs/ExportDialog.vue'
import BookmarkCard from '../src/components/workbench/BookmarkCard.vue'
import { MAX_IMPORT_BYTES, extractUrls, useUrlDrop } from '../src/composables/useUrlDrop.js'

/** 最小 window / localStorage 桩：Pinia store 与 toast 都依赖它 */
function installWindow(invoke) {
  const storage = new Map()
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key)
  }
  const toast = vi.fn()
  globalThis.window = {
    api: { invoke, on: () => () => {} },
    $toast: toast,
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    dispatchEvent: () => {},
    addEventListener: () => {},
    removeEventListener: () => {}
  }
  return { toast, storage }
}

const idsOf = (items) => items.filter((item) => !item.type).map((item) => item.id)

beforeEach(() => {
  setActivePinia(createPinia())
})

describe('bookmarks.emptyRecycleBin · 单次 IPC 清空', () => {
  it('只发 1 次 bm:emptyTrash，并清掉单条 / 批量两种撤销记录', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'bm:emptyTrash') return { count: 2 }
      return {}
    })
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'a', url: 'https://a.example.com/', title: 'A', recycled: true },
      { id: 'b', url: 'https://b.example.com/', title: 'B', recycled: true },
      { id: 'c', url: 'https://c.example.com/', title: 'C', recycled: false }
    ]
    bm.undoStack = [
      { type: 'delete', bookmarkId: 'a', data: {} },
      { type: 'batchDelete', bookmarkIds: ['b', 'c'], data: [] },
      { type: 'update', bookmarkId: 'c', data: {} }
    ]

    const ok = await bm.emptyRecycleBin()
    expect(ok).toBe(true)

    // 只允许一次清空 IPC，绝不再逐条 bm:delete
    expect(invoke).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('bm:emptyTrash')

    // 回收站项被移出，未回收项保留
    expect(bm.bookmarks.map((b) => b.id)).toEqual(['c'])
    // 命中被删条目的撤销项全部清理（含批量里的部分命中）
    expect(bm.undoStack.map((a) => a.type)).toEqual(['update'])
  })

  it('通道失败时不删本地数据并给出错误提示', async () => {
    const invoke = vi.fn(async () => {
      throw new Error('boom')
    })
    const { toast } = installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'a', url: 'https://a.example.com/', recycled: true }]

    const ok = await bm.emptyRecycleBin()
    expect(ok).toBe(false)
    expect(bm.bookmarks).toHaveLength(1)
    expect(toast).toHaveBeenCalled()
  })
})

describe('bookmarks.undo · batchDelete 走单次 restoreBatch', () => {
  it('撤销批量软删时只发 1 次 bm:restoreBatch 并恢复列表状态', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'bm:restoreBatch') return { count: 2 }
      return {}
    })
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'a', url: 'https://a.example.com/', title: 'A', recycled: true, recycledAt: '2026-01-01' },
      { id: 'b', url: 'https://b.example.com/', title: 'B', recycled: true, recycledAt: '2026-01-01' }
    ]
    bm.undoStack = [
      {
        type: 'batchDelete',
        bookmarkIds: ['a', 'b'],
        data: [
          { id: 'a', url: 'https://a.example.com/', title: 'A', recycled: false, recycledAt: null },
          { id: 'b', url: 'https://b.example.com/', title: 'B', recycled: false, recycledAt: null }
        ]
      }
    ]

    await bm.undo()

    expect(invoke).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('bm:restoreBatch', ['a', 'b'])
    // 撤销栈已消费
    expect(bm.undoStack).toHaveLength(0)
    // 内存状态恢复为未回收
    expect(bm.bookmarks.every((b) => b.recycled === false)).toBe(true)
    expect(bm.bookmarks.every((b) => b.recycledAt === null)).toBe(true)
  })

  it('批量还原失败时回退逐条 update，仍尽力恢复', async () => {
    const invoke = vi.fn(async (channel, id) => {
      if (channel === 'bm:restoreBatch') throw new Error('no channel')
      if (channel === 'bm:update') return { id }
      return {}
    })
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'a', url: 'https://a.example.com/', recycled: true, recycledAt: 'x' }]
    bm.undoStack = [{ type: 'batchDelete', bookmarkIds: ['a'], data: [{ id: 'a', recycled: false, recycledAt: null }] }]

    await bm.undo()

    expect(invoke).toHaveBeenCalledWith('bm:restoreBatch', ['a'])
    expect(invoke).toHaveBeenCalledWith('bm:update', 'a', { recycled: false, recycledAt: null })
    expect(bm.bookmarks[0].recycled).toBe(false)
  })
})

describe('useExport · 成功 Toast 使用后端真实条数与文件名', () => {
  it('fileNameOf 兼容 Windows 反斜杠路径', () => {
    expect(fileNameOf('C:\\Users\\me\\bookmarks.csv')).toBe('bookmarks.csv')
    expect(fileNameOf('/home/me/bookmarks.html')).toBe('bookmarks.html')
    expect(fileNameOf('')).toBe('')
    expect(fileNameOf(null)).toBe('')
  })

  it('导出成功后 Toast 含真实 count 与文件名', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'io:exportCsv') return { exported: true, count: 42, path: 'D:\\out\\bookmarks.csv' }
      return {}
    })
    const { toast } = installWindow(invoke)
    const bm = useBookmarksStore()
    // 本地库只有 3 条：若误用本地估算，Toast 会是 3 而不是 42
    bm.bookmarks = [
      { id: 'a', url: 'https://a.example.com/' },
      { id: 'b', url: 'https://b.example.com/' },
      { id: 'c', url: 'https://c.example.com/' }
    ]
    const exporter = useExport()

    await exporter.exportCsv()

    expect(toast).toHaveBeenCalledTimes(1)
    const [message, type] = toast.mock.calls[0]
    expect(type).toBe('success')
    expect(message).toContain('42')
    expect(message).toContain('bookmarks.csv')
    expect(message).not.toContain('3 个书签')
  })

  it('用户取消保存时不弹成功 Toast', async () => {
    const invoke = vi.fn(async () => ({ exported: false, canceled: true }))
    const { toast } = installWindow(invoke)
    const exporter = useExport()

    await exporter.exportJson()

    expect(toast).not.toHaveBeenCalled()
  })

  it('统一导出弹窗的 onDone 走同一条 Toast 口径（含条数与文件名）', async () => {
    const { toast } = installWindow(async () => ({}))
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'a', url: 'https://a.example.com/' },
      { id: 'b', url: 'https://b.example.com/', recycled: true }
    ]
    const wb = useWorkbenchStore()
    wb.selectedIds = new Set(['a'])
    const exporter = useExport()
    const overlay = useOverlay()

    exporter.openExportDialog({ scope: 'selection', selectedIds: ['a'] })
    const opened = overlay.stack.value.find((item) => item.name === 'exportDialog')
    expect(opened).toBeTruthy()
    // 范围参数：已选 1 条、全部有效 1 条、回收站 1 条
    expect(opened.props.selectedIds).toEqual(['a'])
    expect(opened.props.totalCount).toBe(1)
    expect(opened.props.recycledCount).toBe(1)
    expect(opened.props.defaultScope).toBe('selection')

    opened.props.onDone({ exported: true, count: 42, path: 'C:\\out\\bookmarks.md' })
    expect(toast).toHaveBeenCalledTimes(1)
    expect(toast.mock.calls[0][0]).toBe('已导出 42 条书签 → bookmarks.md')
    expect(toast.mock.calls[0][1]).toBe('success')

    // 收起浮层，避免污染后续用例
    overlay.close(opened.id)
    expect(overlay.stack.value.some((item) => item.name === 'exportDialog')).toBe(false)
  })
})

describe('BulkActionBar · 视图适配', () => {
  function renderBar(collection) {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const wb = useWorkbenchStore()
    wb.collection = collection
    wb.selectedIds = new Set(['a'])
    const app = createSSRApp(BulkActionBar)
    app.use(pinia)
    return renderToString(app)
  }

  it('归档视图的主动作是「取消归档」，不再显示「归档」', async () => {
    const html = await renderBar('archived')
    expect(html).toContain('取消归档')
    expect(html).not.toContain('还原选中')
    // 不存在独立的「归档」按钮（只有「取消归档」这一个按钮文案）
    expect(html).not.toMatch(/>\s*归档\s*<\/button>/)
    expect(html).toMatch(/>\s*取消归档\s*<\/button>/)
  })

  it('回收站视图提供「还原选中」并隐藏标签 / 移动 / 安全扫描', async () => {
    const html = await renderBar('recycled')
    expect(html).toContain('还原选中')
    expect(html).not.toContain('取消归档')
    expect(html).not.toContain('安全扫描')
    expect(html).not.toContain('移动到分类')
    expect(html).not.toContain('>标签<')
    expect(html).toContain('彻底删除')
  })
})

describe('批量右键菜单 · 归档 / 回收站', () => {
  const CATEGORIES = [{ id: 'cat-dev', name: '开发', parentId: null, order: 0 }]

  it('归档视图提供「批量取消归档」，不出现「批量归档」', () => {
    const items = buildBatchBookmarkMenu(2, { collection: 'archived', categories: CATEGORIES })
    const ids = idsOf(items)
    expect(ids).toContain('batch-unarchive')
    expect(ids).not.toContain('batch-archive')
  })

  it('回收站视图隐藏移动 / 校验 / 扫描 / 刷新 / 星标等无效项', () => {
    const ids = idsOf(buildBatchBookmarkMenu(2, { collection: 'recycled', categories: CATEGORIES }))
    expect(ids).toEqual(expect.arrayContaining(['batch-restore', 'batch-delete', 'batch-export']))
    for (const hidden of [
      'batch-move',
      'batch-validate',
      'batch-security',
      'batch-refresh',
      'batch-star',
      'batch-tags',
      'batch-recycle',
      'batch-archive',
      'batch-unarchive'
    ]) {
      expect(ids).not.toContain(hidden)
    }
  })
})

describe('新增浮层注册与核心参数', () => {
  it('batchAddUrls / exportDialog 注册为受管模态（非 v-model、非自托管）', () => {
    for (const name of ['batchAddUrls', 'exportDialog']) {
      expect(hasOverlay(name)).toBe(true)
      expect(overlayType(name)).toBe('modal')
      expect(usesVModel(name)).toBe(false)
      expect(isSelfHosted(name)).toBe(false)
    }
  })

  it('BatchAddUrlsDialog 初始统计为 0，且空输入时按钮禁用', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const app = createSSRApp(BatchAddUrlsDialog)
    app.use(pinia)
    const html = await renderToString(app)
    expect(html).toContain('识别到')
    expect(html).toContain('>0<')
    expect(html).toContain('disabled')
    expect(html).toContain('下一步：预览导入')
  })

  it('ExportDialog 无选中时不默认 selection，回退到「全部有效书签」', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const app = createSSRApp(ExportDialog, {
      selectedIds: [],
      categoryId: '',
      viewIds: [],
      totalCount: 5
    })
    app.use(pinia)
    const html = await renderToString(app)
    expect(html).toContain('已选 0 条')
    expect(html).toContain('全部有效书签')
    // 「包含回收站」只在 all 范围出现，默认范围已是 all
    expect(html).toContain('包含回收站中的书签')
  })
})

describe('B3-F · 卡片勾选框不再崩溃', () => {
  it('renderToString 能渲染出勾选框，且不含未定义函数告警', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const app = createSSRApp(BookmarkCard, {
      bookmark: { id: 'bm-1', url: 'https://a.example.com/', title: 'A' },
      selected: false
    })
    app.use(pinia)
    const html = await renderToString(app)
    // toggleSelect 已定义 → 渲染期不会抛错，勾选框按钮存在且带 dblclick 阻断
    expect(html).toContain('wb-check')
    expect(html).toContain('选择该书签')
  })

  it('勾选框 emit 带 ctrlKey 的伪事件，父级 select 走切换分支', async () => {
    // 直接验证组件源码里的契约：点击不会触发 open，只会 select
    const source = await import('node:fs').then((fs) =>
      fs.readFileSync(new URL('../src/components/workbench/BookmarkCard.vue', import.meta.url), 'utf8')
    )
    expect(source).toContain("emit('select', props.bookmark, { ctrlKey: true, metaKey: true, shiftKey: false })")
    expect(source).toContain('function toggleSelect()')
    // 三处勾选框都必须阻断 dblclick，否则双击会穿透到卡片打开链接
    expect(source).toMatch(/@click\.stop="toggleSelect"\s*\n\s*@dblclick\.stop/)
  })

  it('卡片样式不写死亮/暗割裂色值，改用媒体覆盖层 token', async () => {
    const fs = await import('node:fs')
    const card = fs.readFileSync(
      new URL('../src/components/workbench/BookmarkCard.vue', import.meta.url),
      'utf8'
    )
    // 红线：不得出现写死的 #fff / #000 / bg-white / text-black
    expect(card).not.toMatch(/#fff\b/i)
    expect(card).not.toMatch(/#000\b/i)
    expect(card).not.toMatch(/bg-white|text-black/)
    // 必须引用语义化覆盖层 token
    expect(card).toContain('var(--media-overlay-bg)')
    expect(card).toContain('var(--media-overlay-fg-strong)')

    const style = fs.readFileSync(new URL('../src/style.css', import.meta.url), 'utf8')
    for (const token of [
      '--media-overlay-bg',
      '--media-overlay-bg-strong',
      '--media-overlay-bg-solid',
      '--media-overlay-fg',
      '--media-overlay-fg-strong'
    ]) {
      expect(style).toContain(token)
    }
  })
})

describe('B3-F · previewing 模块级单例', () => {
  it('两个 useImportWizard() 实例共享同一个 ref', () => {
    setActivePinia(createPinia())
    installWindow(async () => ({}))
    const a = useImportWizard()
    const b = useImportWizard()
    expect(a.previewing).toBe(b.previewing)
    a.previewing.value = true
    expect(b.previewing.value).toBe(true)
    a.previewing.value = false
  })
})

describe('B3-F · 撤销栈清理与剪枝', () => {
  it('clearUndoStack 清空全部记录', () => {
    const bm = useBookmarksStore()
    installWindow(async () => ({}))
    bm.undoStack = [{ type: 'update', bookmarkId: 'a' }, { type: 'add', bookmarkId: 'b' }]
    bm.clearUndoStack()
    expect(bm.undoStack).toHaveLength(0)
  })

  it('pruneUndoForIds 覆盖单条 / batchDelete / moveBatch 三种形态', () => {
    const bm = useBookmarksStore()
    installWindow(async () => ({}))
    bm.undoStack = [
      { type: 'update', bookmarkId: 'a' },
      { type: 'delete', bookmarkId: 'keep' },
      { type: 'batchDelete', bookmarkIds: ['b', 'keep'], data: [] },
      { type: 'moveBatch', items: [{ id: 'c', data: {} }, { id: 'keep', data: {} }] },
      { type: 'addTag', bookmarkId: 'keep', data: { tags: [] } }
    ]

    bm.pruneUndoForIds(['a', 'b', 'c'])

    // a 命中单条；batchDelete 因含 b 被整条删除；moveBatch 因含 c 被整条删除
    expect(bm.undoStack).toEqual([
      { type: 'delete', bookmarkId: 'keep' },
      { type: 'addTag', bookmarkId: 'keep', data: { tags: [] } }
    ])
  })

  it('pruneUndoForIds 传入空数组时不动撤销栈', () => {
    const bm = useBookmarksStore()
    installWindow(async () => ({}))
    bm.undoStack = [{ type: 'update', bookmarkId: 'a' }]
    bm.pruneUndoForIds([])
    bm.pruneUndoForIds(null)
    expect(bm.undoStack).toHaveLength(1)
  })

  it('undo 空栈返回 false，后端报错也返回 false', async () => {
    const invoke = vi.fn(async () => ({ error: '拒绝' }))
    installWindow(invoke)
    const bm = useBookmarksStore()

    // 空栈
    expect(await bm.undo()).toBe(false)

    // 后端报错：必须返回 false，不能假报成功
    bm.undoStack = [{ type: 'update', bookmarkId: 'a', data: { title: 'x' } }]
    expect(await bm.undo()).toBe(false)
    expect(bm.undoStack).toHaveLength(0)
  })

  it('undo 成功返回 true', async () => {
    const invoke = vi.fn(async (channel) =>
      channel === 'bm:update' ? { id: 'a' } : {}
    )
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'a', url: 'https://a.example.com/', title: '旧' }]
    bm.undoStack = [{ type: 'update', bookmarkId: 'a', data: { title: '旧' } }]
    expect(await bm.undo()).toBe(true)
  })

  it('bm:restoreBatch 返回 count=0 时视为撤销失败，不假报成功', async () => {
    const invoke = vi.fn(async (channel) =>
      channel === 'bm:restoreBatch' ? { count: 0 } : {}
    )
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [{ id: 'a', url: 'https://a.example.com/', recycled: true }]
    bm.undoStack = [{ type: 'batchDelete', bookmarkIds: ['a'], data: [] }]
    expect(await bm.undo()).toBe(false)
    // 通道存在但零恢复：不能再回退逐条 update，也不能把内存状态标记为已恢复
    expect(invoke).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('bm:restoreBatch', ['a'])
    expect(bm.bookmarks[0].recycled).toBe(true)
  })

  it('emptyRecycleBin 用 pruneUndoForIds 清掉三类记录', async () => {
    const invoke = vi.fn(async (channel) => (channel === 'bm:emptyTrash' ? { count: 2 } : {}))
    installWindow(invoke)
    const bm = useBookmarksStore()
    bm.bookmarks = [
      { id: 'a', url: 'https://a.example.com/', recycled: true },
      { id: 'b', url: 'https://b.example.com/', recycled: true },
      { id: 'c', url: 'https://c.example.com/', recycled: false }
    ]
    bm.undoStack = [
      { type: 'delete', bookmarkId: 'a', data: {} },
      { type: 'batchDelete', bookmarkIds: ['b', 'c'], data: [] },
      { type: 'moveBatch', items: [{ id: 'c', data: {} }] },
      { type: 'update', bookmarkId: 'c', data: {} }
    ]
    await bm.emptyRecycleBin()
    // a 命中单条；batchDelete 含 b；moveBatch 含 c（保留，因为 c 未被删）
    expect(bm.undoStack.map((a) => a.type)).toEqual(['moveBatch', 'update'])
  })
})

describe('B3-F · 拖放文件走内容通道', () => {
  /** 构造一个可被 useUrlDrop 消费的 File 替身 */
  function makeFile(name, content, size = content.length) {
    return {
      name,
      size,
      text: async () => content
    }
  }

  function dropEvent(files) {
    return {
      preventDefault: vi.fn(),
      dataTransfer: { types: ['Files'], files, getData: () => '' },
      relatedTarget: null,
      currentTarget: null
    }
  }

  it('extractUrls 跳过 # 注释行', () => {
    const raw = '# comment\nhttps://a.example.com/\n# another\nhttps://b.example.com/'
    expect(extractUrls(raw)).toEqual(['https://a.example.com/', 'https://b.example.com/'])
  })

  it('HTML 文件原样交给 io:previewImportContent（不压扁成纯文本）', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'io:previewImportContent') {
        return { token: 'tk', total: 1, newCount: 1, exactCount: 0, similarCount: 0, categoryCount: 0, conflicts: [] }
      }
      return {}
    })
    installWindow(invoke)
    const html = '<DT><A HREF="https://a.example.com/">A</A>'
    const { onDrop } = useUrlDrop()

    await onDrop(dropEvent([makeFile('bookmarks.html', html)]))

    const call = invoke.mock.calls.find(([ch]) => ch === 'io:previewImportContent')
    expect(call).toBeTruthy()
    expect(call[1]).toMatchObject({ kind: 'html', content: html })
    // 关键：绝不能退化成 io:previewImportText
    expect(invoke.mock.calls.some(([ch]) => ch === 'io:previewImportText')).toBe(false)
  })

  it('JSON 文件按 kind=json 上传，保留备注与标签等元数据', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'io:previewImportContent') {
        return { token: 'tk', total: 1, newCount: 1, exactCount: 0, similarCount: 0, categoryCount: 0, conflicts: [] }
      }
      return {}
    })
    installWindow(invoke)
    const json = JSON.stringify({
      bookmarks: [{ url: 'https://a.example.com/', title: 'A', notes: '- todo', tags: ['@work'] }],
      categories: []
    })
    const { onDrop } = useUrlDrop()

    await onDrop(dropEvent([makeFile('backup.json', json)]))

    const call = invoke.mock.calls.find(([ch]) => ch === 'io:previewImportContent')
    expect(call[1]).toMatchObject({ kind: 'json', content: json })
    // 元数据必须原样在 content 里，而不是被拆成 "A | url"
    expect(call[1].content).toContain('"- todo"')
    expect(call[1].content).toContain('"@work"')
  })

  it('超过 50MB 在读取前拦截并报错', async () => {
    const invoke = vi.fn(async () => ({}))
    const { toast } = installWindow(invoke)
    const { onDrop } = useUrlDrop()

    const file = makeFile('huge.html', 'x', MAX_IMPORT_BYTES + 1)
    await onDrop(dropEvent([file]))

    expect(invoke).not.toHaveBeenCalled()
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('超过 50MB'), 'error')
  })

  it('不支持的后缀给出明确提示，不静默失败', async () => {
    const invoke = vi.fn(async () => ({}))
    const { toast } = installWindow(invoke)
    const { onDrop } = useUrlDrop()

    await onDrop(dropEvent([makeFile('archive.zip', 'x')]))

    expect(invoke).not.toHaveBeenCalled()
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('仅支持拖入'), 'warn')
  })

  it('.txt 退化为逐行抽链接，走 previewImportText', async () => {
    const invoke = vi.fn(async (channel) => {
      if (channel === 'io:previewImportText') {
        return { token: 'tk', total: 1, newCount: 1, exactCount: 0, similarCount: 0, categoryCount: 0, conflicts: [] }
      }
      return {}
    })
    installWindow(invoke)
    const { onDrop } = useUrlDrop()

    await onDrop(dropEvent([makeFile('links.txt', '# 注释\nhttps://x.example.com/\n')]))

    const call = invoke.mock.calls.find(([ch]) => ch === 'io:previewImportText')
    expect(call[1]).toMatchObject({ text: 'https://x.example.com/' })
  })
})

describe('B3-F · ExportDialog 归档与分类条数', () => {
  it('categoryCount 参与 folder 范围计数，归档模式锁定 all', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const app = createSSRApp(ExportDialog, {
      selectedIds: [],
      categoryId: 'cat-1',
      categoryName: '开发',
      categoryCount: 7,
      viewIds: ['x'],
      totalCount: 10
    })
    app.use(pinia)
    const html = await renderToString(app)
    // 文件夹卡片显示递归统计出的 7 条，而不是 viewIds.length
    expect(html).toContain('开发（含子文件夹）7 条')
  })

  it('totalCount 为 0 但回收站仍有内容时，「全部有效书签」不被禁用', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    installWindow(async () => ({}))
    const app = createSSRApp(ExportDialog, {
      selectedIds: [],
      categoryId: '',
      viewIds: [],
      totalCount: 0,
      recycledCount: 3
    })
    app.use(pinia)
    const html = await renderToString(app)
    // 禁用态会被渲染成 disabled + 对应的 disabledHint；此处绝不能出现「库里还没有书签」
    expect(html).not.toContain('title="库里还没有书签"')
    // 「全部有效书签」卡片本身存在且被自动选中
    expect(html).toMatch(/data-active="true"[^>]*>\s*<span[^>]*>全部有效书签/)
  })
})

describe('B4 · ExportDialog 空范围守卫', () => {
  /**
   * 无 DOM 环境下的最小自绘渲染器：只为拿到组件实例，直接调用 setup 暴露的方法。
   * 测试环境是 node，不能依赖 document / @vue/test-utils。
   *
   * 注意：Vitest 在 node 下按 SSR 编译 .vue，plugin-vue 会在 setup 外层读取
   * `ssrContext.modules`（key 是全局 Symbol.for('v-scx')）。这里补一个最小上下文，
   * 并覆写 render，让组件能在自绘渲染器里真正跑完 setup。
   */
  function mountHeadless(Component, props) {
    const renderer = createRenderer({
      createElement: (type) => ({ type, children: [] }),
      createText: (text) => ({ type: '#text', text }),
      createComment: (text) => ({ type: '#comment', text }),
      setText: () => {},
      setElementText: () => {},
      insert: (child, parent) => {
        child.parent = parent
        parent.children.push(child)
      },
      remove: () => {},
      parentNode: (node) => node.parent || null,
      nextSibling: (node) => {
        const siblings = node.parent?.children || []
        return siblings[siblings.indexOf(node) + 1] || null
      },
      patchProp: () => {}
    })
    const app = renderer.createApp({ ...Component, render: () => null }, props)
    app.provide(Symbol.for('v-scx'), { modules: new Set() })
    app.mount({ type: 'root', children: [] })
    // `<script setup>` 绑定不会暴露在公共 proxy 上（hasSetupBinding 明确排除
    // __isScriptSetup），无 DOM 的单测只能直读内部 setupState。
    return app._instance.setupState
  }

  it('exportCount 为 0 时 Enter 与 submit 都被拦截，不发任何 IPC', async () => {
    const invoke = vi.fn(async () => ({}))
    installWindow(invoke)
    const dialog = mountHeadless(ExportDialog, {
      selectedIds: [],
      categoryId: '',
      viewIds: [],
      totalCount: 0,
      recycledCount: 0
    })
    expect(dialog.exportCount).toBe(0)

    const event = { key: 'Enter', target: { tagName: 'DIV' }, preventDefault: vi.fn() }
    dialog.onEnterKey(event)
    await dialog.submit()

    // 禁用保护不能被 Enter 绕过：既不阻止默认行为，也不触发任何导出 IPC
    expect(event.preventDefault).not.toHaveBeenCalled()
    expect(invoke).not.toHaveBeenCalled()
  })
})

