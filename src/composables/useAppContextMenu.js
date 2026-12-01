/**
 * 全软件统一右键上下文菜单：单例状态 + 四套业务菜单（书签 / 批量 / 文件夹 / 特殊集合 / 画布）。
 *
 * 菜单项只描述「显示什么 + 点击后做什么」，渲染交给 `components/shell/ContextMenu.vue`。
 * 生成器保持纯函数，便于单测（不触碰 Pinia / window）。
 */
import { nextTick, reactive } from 'vue'
import { isEditableTarget } from '../utils/dragDrop.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useJobsStore } from '../stores/jobs.js'
import { useWorkspaceStore } from '../stores/workspace.js'
import { useSettingsStore } from '../stores/settings.js'
import { useOverlay } from './useOverlay.js'
import { useConfirm } from './useConfirm.js'
import { useExport } from './useExport.js'
import { useBookmarkActions } from './useBookmarkActions.js'
import { folderDialogConfirmText } from '../utils/folderState.js'
import { securityModel, applySiteInspection } from '../utils/siteCard.js'
import { diagnoseTargetIds } from '../utils/linkDiagnosis.js'

/** 全局单例菜单状态：App.vue 只挂一个 ContextMenu */
export const contextMenuState = reactive({
  open: false,
  x: 0,
  y: 0,
  items: []
})

/**
 * 打开菜单。输入框 / 文本域 / contenteditable 上不拦截原生菜单。
 * @param {MouseEvent|null} event
 * @param {Array} items
 * @returns {boolean} 是否成功打开
 */
export function openMenu(event, items) {
  if (!Array.isArray(items) || items.length === 0) return false
  if (event && isEditableTarget(event.target)) return false
  if (event?.preventDefault) event.preventDefault()
  if (event?.stopPropagation) event.stopPropagation()
  contextMenuState.items = items
  contextMenuState.x = event?.clientX ?? 0
  contextMenuState.y = event?.clientY ?? 0
  contextMenuState.open = true
  return true
}

export function closeMenu() {
  contextMenuState.open = false
  contextMenuState.items = []
}

/** 扁平化分类树（保留层级顺序，用缩进表达子级） */
export function flattenCategories(categories) {
  const byParent = new Map()
  for (const c of categories) {
    const key = c.parentId || ''
    if (!byParent.has(key)) byParent.set(key, [])
    byParent.get(key).push(c)
  }
  for (const list of byParent.values()) list.sort((a, b) => (a.order ?? 0) - (b.order ?? 0))
  const out = []
  const walk = (parentId, depth) => {
    for (const c of (byParent.get(parentId) || [])) {
      out.push({ ...c, depth })
      walk(c.id, depth + 1)
    }
  }
  walk('', 0)
  return out
}

/** 「移至文件夹 ▸」子菜单：未分类 + 全量分类树（不截断） */
export function buildMoveSubmenu(categories, onMove, currentCategoryId = null) {
  return [
    { id: 'move:none', label: '未分类', icon: 'inbox', checked: !currentCategoryId, action: () => onMove(null) },
    { type: 'separator' },
    ...flattenCategories(categories).map((c) => ({
      id: `move:${c.id}`,
      label: `${'　'.repeat(c.depth)}${c.name}`,
      icon: 'folder',
      checked: c.id === currentCategoryId,
      action: () => onMove(c.id)
    }))
  ]
}

/** 「发送到其他环境 ▸」子菜单：仅列出其他环境。 */
export function buildEnvTransferSubmenu(environments, currentEnvId, onTransfer) {
  const others = (environments || []).filter((env) => env.id !== currentEnvId)
  if (others.length === 0) return []
  return others.flatMap((env) => [
    {
      id: `env-copy:${env.id}`,
      label: `复制到「${env.name}」`,
      icon: 'copy',
      action: () => onTransfer(env, 'copy')
    },
    {
      id: `env-move:${env.id}`,
      label: `移动到「${env.name}」`,
      icon: 'archive',
      action: () => onTransfer(env, 'move')
    }
  ])
}

/**
 * 菜单项：存在检出风险或已信任时提供「标记为信任站点 / 取消信任」。
 * 无风险且未信任时返回 null，避免菜单噪音。
 *
 * 信任判定必须走 `securityModel`：单书签 `security.trusted` 之外，
 * 命中 `trustedDomains` 白名单同样算已信任，否则右键会显示错误的「标记为信任站点」。
 */
function securityTrustItem(bookmark, actions, trustedDomains = []) {
  if (!bookmark || typeof bookmark !== 'object') return null
  // 不能因为缺 security 报告就提前退出：仅命中 trustedDomains 白名单的书签
  // 同样需要「取消信任」入口，否则用户无从撤销域名白名单。
  const model = securityModel(bookmark, trustedDomains)
  const trusted = model.trusted === true
  const risky = model.level === 'danger' || model.level === 'caution'
  if (!trusted && !risky) return null
  return {
    id: 'security-trust',
    label: trusted ? '取消信任' : '标记为信任站点',
    icon: 'shield',
    action: () => actions.securityTrust?.(bookmark, !trusted)
  }
}

/**
 * 单条书签菜单。
 * @param {object} bookmark
 * @param {{collection?:string, categories?:Array, environments?:Array, currentEnvId?:string, trustedDomains?:Array, actions?:object}} ctx
 */
export function buildBookmarkMenu(bookmark, ctx = {}) {
  const {
    collection = 'all',
    categories = [],
    environments = [],
    currentEnvId = '',
    trustedDomains = [],
    actions = {}
  } = ctx
  const recycled = collection === 'recycled' || bookmark?.recycled === true
  const envChildren = buildEnvTransferSubmenu(environments, currentEnvId, (env, mode) =>
    actions.transferEnv?.(bookmark, env, mode)
  )
  const trustItem = securityTrustItem(bookmark, actions, trustedDomains)
  const items = [
    { id: 'open', label: '在浏览器打开', icon: 'external', shortcut: 'Enter', action: () => actions.open?.(bookmark) },
    { id: 'reader', label: '离线阅读', icon: 'reader', shortcut: 'R', action: () => actions.reader?.(bookmark) },
    { id: 'inspect', label: '在右侧检视', icon: 'info', shortcut: 'Space', action: () => actions.inspect?.(bookmark) },
    { id: 'edit', label: '编辑书签…', icon: 'edit', action: () => actions.edit?.(bookmark) },
    { type: 'separator' },
    {
      id: 'star',
      label: bookmark?.pinned ? '取消星标' : '星标置顶',
      icon: 'star',
      action: () => actions.star?.(bookmark)
    },
    {
      id: 'reading',
      label: '稍后阅读',
      icon: 'bookmark',
      children: [
        { id: 'reading:reading', label: '待读', checked: bookmark?.readStatus === 'reading', action: () => actions.reading?.(bookmark, 'reading') },
        { id: 'reading:done', label: '已读', checked: bookmark?.readStatus === 'done', action: () => actions.reading?.(bookmark, 'done') },
        { id: 'reading:none', label: '无', checked: !bookmark?.readStatus, action: () => actions.reading?.(bookmark, '') }
      ]
    },
    {
      id: 'move',
      label: '移至文件夹',
      icon: 'folder',
      children: buildMoveSubmenu(categories, (categoryId) => actions.move?.(bookmark, categoryId), bookmark?.categoryId)
    },
    ...(envChildren.length
      ? [{
          id: 'transfer-env',
          label: '发送到其他环境',
          icon: 'archive',
          children: envChildren
        }]
      : []),
    { type: 'separator' },
    { id: 'validate', label: '校验链接与跳转', icon: 'refresh', action: () => actions.validate?.(bookmark) },
    {
      id: 'diagnose',
      label: '联网深度诊断（查迁移/关闭）',
      icon: 'warning',
      action: () => actions.diagnose?.(bookmark)
    },
    { id: 'security-scan', label: '安全扫描', icon: 'shield', action: () => actions.securityScan?.(bookmark) },
    // 仅在存在风险或已信任时提供信任切换，避免菜单噪音
    ...(trustItem ? [trustItem] : []),
    { id: 'refresh', label: '刷新预览与图标', icon: 'camera', action: () => actions.refresh?.(bookmark) },
    {
      id: 'server',
      label: '查看服务器 / WHOIS',
      icon: 'globe',
      children: [
        { id: 'server:geo', label: '右侧服务器区块', icon: 'globe', action: () => actions.server?.(bookmark) },
        { id: 'server:whois', label: 'WHOIS 注册信息', icon: 'info', action: () => actions.whois?.(bookmark) }
      ]
    },
    { type: 'separator' },
    { id: 'copy-url', label: '复制 URL', icon: 'copy', shortcut: 'Ctrl+C', action: () => actions.copyUrl?.(bookmark) },
    { id: 'copy-title', label: '复制标题', icon: 'copy', action: () => actions.copyTitle?.(bookmark) },
    { id: 'copy-markdown', label: '复制 Markdown 链接', icon: 'copy', action: () => actions.copyMarkdown?.(bookmark) },
    { id: 'qr', label: '生成二维码', icon: 'qr', action: () => actions.qr?.(bookmark) },
    { id: 'tags', label: '管理标签', icon: 'filter', action: () => actions.tags?.(bookmark) },
    { type: 'separator' }
  ]

  if (recycled) {
    items.push({ id: 'restore', label: '还原书签', icon: 'refresh', action: () => actions.restore?.(bookmark) })
    items.push({ id: 'delete', label: '彻底删除', icon: 'trash', danger: true, action: () => actions.deleteForever?.(bookmark) })
  } else {
    items.push({
      id: 'archive',
      label: bookmark?.archived ? '取消归档' : '归档',
      icon: 'archive',
      action: () => actions.archive?.(bookmark)
    })
    items.push({ id: 'recycle', label: '移入回收站', icon: 'trash', danger: true, action: () => actions.recycle?.(bookmark) })
  }
  return items
}

/**
 * 多选批量菜单。
 * @param {number} count
 * @param {{collection?:string, categories?:Array, actions?:object}} ctx
 */
export function buildBatchBookmarkMenu(count, ctx = {}) {
  const {
    collection = 'all',
    categories = [],
    environments = [],
    currentEnvId = '',
    actions = {}
  } = ctx
  const recycled = collection === 'recycled'
  const archived = collection === 'archived'
  const envChildren = buildEnvTransferSubmenu(environments, currentEnvId, (env, mode) =>
    actions.transferEnv?.(env, mode)
  )
  // 回收站内的书签无法校验 / 扫描 / 刷新 / 星标：这些操作要么无意义，
  // 要么会被后端直接忽略，全部隐藏避免用户点了没反应。
  const archivedOnly = archived
    ? [{ id: 'batch-unarchive', label: '批量取消归档', icon: 'inbox', action: () => actions.unarchiveBatch?.() }]
    : recycled
      ? []
      : [{ id: 'batch-archive', label: '批量归档', icon: 'archive', action: () => actions.archiveBatch?.() }]
  return [
    { type: 'heading', label: `已选 ${count} 项` },
    ...(recycled
      ? []
      : [{
          id: 'batch-move',
          label: '移至文件夹',
          icon: 'folder',
          children: buildMoveSubmenu(categories, (categoryId) => actions.moveBatch?.(categoryId))
        }]),
    ...(envChildren.length && !recycled
      ? [{ id: 'batch-transfer-env', label: '发送到其他环境', icon: 'archive', children: envChildren }]
      : []),
    { type: 'separator' },
    ...(recycled
      ? []
      : [
          { id: 'batch-validate', label: '批量校验链接', icon: 'refresh', action: () => actions.validateBatch?.() },
          { id: 'batch-security', label: '批量安全扫描', icon: 'shield', action: () => actions.securityScanBatch?.() },
          { id: 'batch-refresh', label: '批量刷新预览与图标', icon: 'camera', action: () => actions.refreshBatch?.() },
          { id: 'batch-tags', label: '批量添加标签', icon: 'filter', action: () => actions.addTagsBatch?.() },
          { id: 'batch-star', label: '批量星标', icon: 'star', action: () => actions.starBatch?.() }
        ]),
    { id: 'batch-export', label: '导出选中项', icon: 'download', action: () => actions.exportBatch?.() },
    { type: 'separator' },
    ...archivedOnly,
    recycled
      ? { id: 'batch-restore', label: '批量还原', icon: 'refresh', action: () => actions.restoreBatch?.() }
      : null,
    recycled
      ? { id: 'batch-delete', label: '彻底删除', icon: 'trash', danger: true, action: () => actions.deleteBatch?.() }
      : { id: 'batch-recycle', label: '移入回收站', icon: 'trash', danger: true, action: () => actions.recycleBatch?.() }
  ].filter(Boolean)
}

/** 文件夹树菜单 */
export function buildFolderMenu(node, ctx = {}) {
  const { actions = {} } = ctx
  return [
    { id: 'folder-view', label: '查看该文件夹', icon: 'folder', action: () => actions.view?.(node) },
    { id: 'folder-new-child', label: '新建子文件夹', icon: 'plus', action: () => actions.newChild?.(node) },
    { id: 'folder-rename', label: '重命名', icon: 'edit', action: () => actions.rename?.(node) },
    { id: 'folder-copy', label: '复制文件夹', icon: 'copy', action: () => actions.copy?.(node) },
    { type: 'separator' },
    { id: 'folder-auto-classify', label: '自动分类该文件夹', icon: 'sparkle', action: () => actions.autoClassify?.(node) },
    { id: 'folder-export', label: '导出该文件夹', icon: 'download', action: () => actions.exportFolder?.(node) },
    { type: 'separator' },
    { id: 'folder-expand-all', label: '全部展开', icon: 'chevronDown', action: () => actions.expandAll?.() },
    { id: 'folder-collapse-all', label: '全部折叠', icon: 'chevronRight', action: () => actions.collapseAll?.() },
    { type: 'separator' },
    { id: 'folder-delete', label: '删除文件夹', icon: 'trash', danger: true, action: () => actions.remove?.(node) }
  ]
}

/** 侧边栏特殊集合菜单（回收站 / 归档） */
export function buildCollectionMenu(collection, ctx = {}) {
  const { actions = {} } = ctx
  if (collection === 'recycled') {
    return [
      { id: 'collection-open', label: '打开回收站', icon: 'trash', action: () => actions.open?.(collection) },
      { type: 'separator' },
      { id: 'collection-empty', label: '清空回收站', icon: 'trash', danger: true, action: () => actions.empty?.() }
    ]
  }
  if (collection === 'archived') {
    return [
      { id: 'collection-open', label: '打开归档', icon: 'archive', action: () => actions.open?.(collection) },
      { type: 'separator' },
      { id: 'collection-unarchive-all', label: '全部取消归档', icon: 'refresh', danger: true, action: () => actions.unarchiveAll?.() }
    ]
  }
  return []
}

/** 主画布空白处菜单 */
export function buildCanvasMenu(layout, ctx = {}) {
  const { actions = {} } = ctx
  return [
    { id: 'canvas-new', label: '新建书签', icon: 'plus', shortcut: 'Ctrl+N', action: () => actions.newBookmark?.() },
    { id: 'canvas-clipboard', label: '从剪贴板添加链接', icon: 'download', action: () => actions.addClipboard?.() },
    { type: 'separator' },
    { id: 'canvas-validate', label: '立即校验全部链接', icon: 'refresh', action: () => actions.validateAll?.() },
    {
      id: 'canvas-diagnose',
      label: '联网诊断失效链接（判迁移/关闭）',
      icon: 'warning',
      action: () => actions.diagnoseBroken?.()
    },
    {
      id: 'canvas-security',
      label: '全库安全扫描（钓鱼/病毒/行为）',
      icon: 'shield',
      action: () => actions.securityScanAll?.()
    },
    { id: 'canvas-previews', label: '抓取缺失预览与图标', icon: 'camera', action: () => actions.fetchPreviews?.() },
    { id: 'canvas-auto-classify', label: '自动分类未分类书签', icon: 'sparkle', action: () => actions.autoClassify?.() },
    { type: 'separator' },
    { type: 'heading', label: '布局' },
    { id: 'layout:grid', label: '网格卡片', icon: 'folder', checked: layout === 'grid', action: () => actions.setLayout?.('grid') },
    { id: 'layout:list', label: '紧凑列表', icon: 'sort', checked: layout === 'list', action: () => actions.setLayout?.('list') },
    { id: 'layout:table', label: '详细表格', icon: 'stats', checked: layout === 'table', action: () => actions.setLayout?.('table') }
  ]
}

export function useAppContextMenu() {
  const bm = useBookmarksStore()
  const cats = useCategoriesStore()
  const wb = useWorkbenchStore()
  const jobs = useJobsStore()
  const workspace = useWorkspaceStore()
  const settings = useSettingsStore()
  const overlay = useOverlay()
  const confirmAction = useConfirm()
  const exporter = useExport()
  const actions = useBookmarkActions()
  // 侧栏/画布首次右键前就准备环境列表（供「发送到其他环境」子菜单使用）
  if (!workspace.loaded) workspace.load()

  const toast = (msg, type = 'info') => window.$toast?.(msg, type)

  /** 批量写入补丁，并同步内存（避免每次右键都重载整库） */
  async function patchIds(ids, patch) {
    if (!ids.length) return false
    const updates = ids.map((id) => ({ id, data: patch }))
    const r = await window.api.invoke('bm:updateBatch', updates)
    if (r && r.error) {
      toast(`操作失败: ${r.error}`, 'error')
      return false
    }
    const set = new Set(ids)
    bm.bookmarks = bm.bookmarks.map((b) => (set.has(b.id) ? { ...b, ...patch } : b))
    return true
  }

  async function moveBatch(ids, categoryId) {
    if (!ids.length) return
    await bm.moveBatchToCategory(ids, categoryId, { manual: true })
    toast(`已移动 ${ids.length} 条书签到「${cats.byId[categoryId]?.name || '未分类'}」`, 'success')
    wb.clearSelection()
  }

  async function validateOne(bookmark) {
    if (!bookmark?.id) return
    // 先确认任务真的创建成功，再弹「已加入队列」，避免后端拒绝时给了假提示
    if (!(await jobs.create('validate', { bookmarkIds: [bookmark.id] }))) return
    // 解析官方跳转只做提示，绝不静默覆盖用户原始 URL
    window.api
      .invoke('url:resolve', bookmark.url)
      .then((r) => {
        if (r?.redirected && r.finalUrl && r.finalUrl !== bookmark.url) {
          confirmAction(
            `检测到「${bookmark.title || bookmark.url}」已发生官方跳转：\n${r.finalUrl}\n\n原 URL 不会被自动修改，是否更新？`,
            async () => {
              await bm.update(bookmark.id, { url: r.finalUrl })
              toast('已更新为官方跳转地址', 'success')
            },
            { title: '检测到官方跳转', confirmText: '更新 URL', danger: false }
          )
        }
      })
      .catch(() => {})
    toast('已加入校验队列', 'info')
  }

  /** 复制 / 移动书签到其他环境。 */
  function sendToEnv(env, mode, ids) {
    return workspace.transferBookmarks({ targetEnvId: env.id, bookmarkIds: ids, mode })
  }

  async function refreshOne(bookmark) {
    if (!bookmark?.id) return
    // 两个任务都创建成功后再提示，避免「提示了但任务没跑」
    const favicon = await jobs.create('favicon', { bookmarkIds: [bookmark.id] })
    const preview = await jobs.create('preview', { bookmarkIds: [bookmark.id] })
    if (!favicon && !preview) return
    toast('已开始刷新预览与图标', 'info')
  }

  /**
   * 单条联网深度诊断：多轮实测 + 迁移 / 停放 / 域名过期 / Wayback 核验。
   * 用 toast 汇报精确诊断结论（可反复执行，不走冷却）。
   */
  async function diagnoseOne(bookmark) {
    if (!bookmark?.id) return
    toast('正在联网深度诊断…', 'info')
    try {
      const result = await window.api.invoke('link:diagnose', bookmark.url, bookmark.id, {
        attempts: 2,
        preferProxy: true
      })
      if (!result || result.error) {
        toast(result?.error || '诊断失败', 'error')
        return
      }
      const patch = {}
      for (const key of [
        'status', 'statusCode', 'responseTime', 'statusMessage', 'statusCheckedAt',
        'finalUrl', 'remoteTitle', 'diagnosis', 'checkAttempts', 'consecutiveFailures',
        'suggestedUrl', 'lastEnrichedAt'
      ]) {
        if (Object.prototype.hasOwnProperty.call(result, key)) patch[key] = result[key]
      }
      // 后端已完成落库与事件广播：前端只把结果并回内存，
      // 不再 bm.update —— 否则会双写 SQLite 并污染 Ctrl+Z 撤销栈。
      const live = bm.getById(bookmark.id) || bookmark
      applySiteInspection(live, patch)
      toast(diagnosisToastText({ ...bookmark, ...patch }), patch.status === 'dead' ? 'warn' : 'success')
    } catch {
      toast('当前环境不支持联网诊断', 'warn')
    }
  }

  /** 诊断结论 → 一行可读 toast 文案 */
  function diagnosisToastText(bookmark) {
    const kind = String(bookmark?.diagnosis?.kind || '')
    // 顶层 suggestedUrl 是历史落库字段：diagnosis 内可能没有，必须两处都看
    const suggested = String(bookmark?.diagnosis?.suggestedUrl || bookmark?.suggestedUrl || '').trim()
    switch (kind) {
      case 'migrated':
        return suggested ? `已转移 → ${suggested}` : '检测到站点已转移'
      case 'page_gone':
        return '原页面已失效，但主站仍可访问'
      case 'proxy_confirmed':
        return '直连受阻，经代理可正常访问'
      case 'proxy_suspected':
        return '直连受阻，疑似需要代理'
      case 'local_ok':
        return '本地服务运行中'
      case 'local_offline':
        return '本地服务未启动（不计入失效）'
      case 'domain_expired':
        return '域名已过期或注销'
      case 'domain_parked':
        return '域名处于停放 / 出售状态'
      case 'closed':
        return '确认站点已关闭或长期不可达'
      default:
        return '诊断完成'
    }
  }

  function showServer(bookmark) {
    if (!bookmark?.id) return
    wb.selectOne(bookmark.id)
    wb.inspectorOpen = true
    // Inspector 由 v-if 控制：等它挂载后再派发滚动事件
    nextTick(() => window.dispatchEvent(new CustomEvent('bm:focus-server')))
  }

  function deleteOne(bookmark) {
    if (!bookmark?.id) return
    confirmAction(
      `永久删除书签「${bookmark.title || bookmark.url}」？\n\n此操作不可恢复。`,
      async () => {
        const r = await window.api.invoke('bm:delete', bookmark.id)
        if (r?.error) return toast('永久删除失败: ' + r.error, 'error')
        bm.bookmarks = bm.bookmarks.filter((b) => b.id !== bookmark.id)
        // 已不存在于库中的书签不能再被撤销栈引用，否则下次 Ctrl+Z 必然空操作
        bm.pruneUndoForIds([bookmark.id])
        wb.clearSelection()
        toast('已永久删除', 'info')
      },
      { title: '永久删除', confirmText: '永久删除' }
    )
  }

  function recycleOne(bookmark) {
    if (!bookmark?.id) return
    confirmAction(
      `将书签「${bookmark.title || bookmark.url}」移入回收站？\n可随时还原。`,
      async () => {
        const ok = await bm.softDelete(bookmark.id)
        if (ok) {
          wb.clearSelection()
          toast('已移入回收站', 'info')
        }
      },
      { title: '移入回收站', confirmText: '移入', danger: false }
    )
  }

  /** 单个书签的全部菜单动作 */
  function bookmarkHandlers(bookmark) {
    return {
      open: (b) => actions.openExternal(b),
      reader: (b) =>
        overlay.open('reader', { bookmarkId: b.id, url: b.url, title: b.title }),
      inspect: (b) => {
        wb.selectOne(b.id)
        wb.inspectorOpen = true
      },
      edit: (b) => {
        wb.selectOne(b.id)
        wb.inspectorOpen = true
        // 聚焦检视面板顶部标题输入框（而不是滚到最底的服务器区块）
        nextTick(() => window.dispatchEvent(new CustomEvent('bm:focus-title')))
      },
      whois: async (b) => {
        wb.selectOne(b.id)
        wb.inspectorOpen = true
        try {
          const result = await window.api.invoke('whois:lookup', b.url, b.id)
          if (result && !result.error) {
            const slim = { ...result }
            delete slim.raw
            await bm.update(b.id, { whois: slim })
          }
        } catch {
          /* 网络不可用时保留已有缓存 */
        }
        nextTick(() => window.dispatchEvent(new CustomEvent('bm:focus-server')))
      },
      star: async (b) => {
        const current = bm.getById(b.id) || b
        await bm.update(b.id, { pinned: !current.pinned })
      },
      reading: (b, status) => bm.setReadStatus(b.id, status),
      move: async (b, categoryId) => {
        if (categoryId) {
          await actions.assignTo(b, categoryId)
          return
        }
        const ok = await bm.moveToCategory(b.id, null, { manual: true })
        if (ok) toast('已移至未分类', 'success')
      },
      validate: (b) => validateOne(b),
      diagnose: (b) => diagnoseOne(b),
      securityScan: (b) => actions.scanSecurity(b),
      securityTrust: async (b, trusted) => {
        const result = await window.api.invoke('security:trust', b.id, trusted, 'domain')
        if (result?.error) {
          toast(result.error, 'error')
          return
        }
        const live = bm.getById(b.id) || b
        if (result?.security) live.security = result.security
        await useSettingsStore().load()
        toast(trusted ? '已标记为信任站点' : '已取消信任', 'success')
      },
      transferEnv: (b, env, mode) => sendToEnv(env, mode, [b.id]),
      refresh: (b) => refreshOne(b),
      server: (b) => showServer(b),
      copyUrl: (b) => actions.copyUrl(b),
      copyTitle: (b) => actions.copyTitle(b),
      copyMarkdown: (b) => actions.copyMarkdown(b),
      qr: (b) => actions.showQrCode(b),
      tags: () => actions.openTagManager(),
      archive: async (b) => {
        const current = bm.getById(b.id) || b
        if (current.archived) await actions.unarchive(current)
        else await actions.archive(current)
        wb.clearSelection()
      },
      restore: async (b) => {
        if (await bm.restore(b.id)) {
          wb.clearSelection()
          toast('已还原书签', 'success')
        }
      },
      recycle: (b) => recycleOne(b),
      deleteForever: (b) => deleteOne(b)
    }
  }

  function openBookmarkMenu(bookmark, event) {
    if (!bookmark?.id) return
    // 右键未选中项时先选中它；直接写状态，避免右键顺带把 Inspector 弹出来
    if (!wb.selectedIds.has(bookmark.id)) {
      wb.activeId = bookmark.id
      wb.selectedIds = new Set([bookmark.id])
    }
    const selected = [...wb.selectedIds]
    if (selected.length > 1) {
      openBatchMenu(event)
      return
    }
    openMenu(
      event,
      buildBookmarkMenu(bookmark, {
        collection: wb.collection,
        categories: cats.categories,
        environments: workspace.environments,
        currentEnvId: workspace.currentEnvId,
        trustedDomains: settings.settings?.security?.trustedDomains || [],
        actions: bookmarkHandlers(bookmark)
      })
    )
  }

  function openBatchMenu(event) {
    const ids = [...wb.selectedIds]
    if (!ids.length) return
    openMenu(
      event,
      buildBatchBookmarkMenu(ids.length, {
        collection: wb.collection,
        categories: cats.categories,
        environments: workspace.environments,
        currentEnvId: workspace.currentEnvId,
        actions: {
          moveBatch: (categoryId) => moveBatch(ids, categoryId),
          transferEnv: (env, mode) => sendToEnv(env, mode, ids),
          validateBatch: async () => {
            if (!(await jobs.create('validate', { bookmarkIds: ids }))) return
            toast(`已校验 ${ids.length} 条书签`, 'info')
          },
          securityScanBatch: () => actions.scanSecurityBatch(ids),
          refreshBatch: async () => {
            const favicon = await jobs.create('favicon', { bookmarkIds: ids })
            const preview = await jobs.create('preview', { bookmarkIds: ids })
            if (!favicon && !preview) return
            toast(`已刷新 ${ids.length} 条书签`, 'info')
          },
          addTagsBatch: () =>
            overlay.open('prompt', {
              title: '批量添加标签',
              placeholder: '输入标签名后回车',
              confirmText: '添加',
              onSubmit: (tag) => wb.addTagToSelected(String(tag || '').trim())
            }),
          starBatch: async () => {
            if (await patchIds(ids, { pinned: true })) toast(`已星标 ${ids.length} 条书签`, 'success')
          },
          exportBatch: () => exporter.exportSelection(ids),
          archiveBatch: async () => {
            if (await patchIds(ids, { archived: true })) {
              wb.clearSelection()
              toast(`已归档 ${ids.length} 条书签`, 'info')
            }
          },
          unarchiveBatch: async () => {
            if (await patchIds(ids, { archived: false })) {
              wb.clearSelection()
              toast(`已取消归档 ${ids.length} 条书签`, 'info')
            }
          },
          restoreBatch: async () => {
            // 单次批量还原 IPC，避免逐条 update
            let ok = false
            try {
              const r = await window.api.invoke('bm:restoreBatch', ids)
              ok = !!(r && !r.error)
            } catch {
              ok = false
            }
            if (!ok) {
              ok = await patchIds(ids, { recycled: false, recycledAt: null })
            } else {
              const set = new Set(ids)
              bm.bookmarks = bm.bookmarks.map((b) =>
                set.has(b.id) ? { ...b, recycled: false, recycledAt: null } : b
              )
            }
            if (ok) {
              wb.clearSelection()
              toast(`已还原 ${ids.length} 条书签`, 'success')
            }
          },
          recycleBatch: () => {
            confirmAction(
              `将选中的 ${ids.length} 条书签移入回收站？\n可随时还原。`,
              async () => {
                await bm.removeBatch(ids)
                wb.clearSelection()
                toast(`已移入回收站 ${ids.length} 条（按 Ctrl+Z 撤销）`, 'info')
              },
              { title: '移入回收站', confirmText: '移入', danger: false }
            )
          },
          deleteBatch: () => {
            confirmAction(
              `永久删除选中的 ${ids.length} 条书签？\n\n此操作不可恢复。`,
              async () => {
                const r = await window.api.invoke('bm:deleteBatch', ids)
                if (r?.error) return toast('永久删除失败: ' + r.error, 'error')
                const set = new Set(ids)
                bm.bookmarks = bm.bookmarks.filter((b) => !set.has(b.id))
                // 永久删除后这些 ID 的撤销记录必然失败，提前剪掉
                bm.pruneUndoForIds(ids)
                wb.clearSelection()
                toast(`已永久删除 ${ids.length} 条书签`, 'info')
              },
              { title: '永久删除', confirmText: '永久删除' }
            )
          }
        }
      })
    )
  }

  async function copyFolder(node) {
    const sub = cats.descendantIds(node.id)
    const originals = cats.categories.filter((c) => sub.has(c.id))
    if (!originals.length) return
    const idMap = new Map()
    const stamp = Date.now()
    const maxOrder = cats.categories.reduce((m, c) => Math.max(m, c.order ?? 0), -1)
    const clones = originals.map((c, i) => {
      const nid = `cat-${stamp}-${i}-${Math.random().toString(36).slice(2, 5)}`
      idMap.set(c.id, nid)
      return { ...c, id: nid, order: maxOrder + 1 + i }
    })
    clones.forEach((clone, i) => {
      const orig = originals[i]
      clone.parentId = sub.has(orig.parentId) ? idMap.get(orig.parentId) : (orig.parentId || null)
      if (orig.id === node.id) clone.name = `${orig.name} 副本`
    })
    await cats.save([...cats.categories, ...clones])
    toast(`已复制文件夹「${node.name}」`, 'success')
  }

  function removeFolder(node, helpers = {}) {
    const sub = cats.descendantIds(node.id)
    const affected = bm.bookmarks.filter((b) => b.categoryId && sub.has(b.categoryId))
    confirmAction(
      `删除文件夹「${node.name}」及其子文件夹？\n\n${affected.length ? `${affected.length} 条书签将变为未分类。` : '该文件夹内没有书签。'}`,
      async () => {
        if (affected.length) {
          const updates = affected.map((b) => ({
            id: b.id,
            data: { categoryId: null, manualCategoryId: null, manualSet: false }
          }))
          const r = await window.api.invoke('bm:updateBatch', updates)
          if (r?.error) return toast(`删除失败: ${r.error}`, 'error')
          bm.bookmarks = bm.bookmarks.map((b) =>
            sub.has(b.categoryId)
              ? { ...b, categoryId: null, manualCategoryId: null, manualSet: false }
              : b
          )
        }
        try {
          await cats.save(cats.categories.filter((c) => !sub.has(c.id)))
        } catch (err) {
          toast(`删除文件夹失败: ${err?.message || err}`, 'error')
          return
        }
        if (wb.categoryId && sub.has(wb.categoryId)) wb.setCategory(null)
        wb.clearSelection()
        helpers.onRemoved?.(node.id, sub)
        toast(`已删除文件夹「${node.name}」`, 'info')
      },
      { title: '删除文件夹', confirmText: '删除' }
    )
  }

  /** 用 classify:suggest 为一批书签取建议分类并落库，返回实际移动条数 */
  async function suggestAndMove(list) {
    const pending = list.filter((b) => !b.manualSet)
    const groups = new Map()
    const CHUNK = 8
    for (let i = 0; i < pending.length; i += CHUNK) {
      const chunk = pending.slice(i, i + CHUNK)
      const results = await Promise.all(
        chunk.map(async (b) => {
          try {
            return [b, await window.api.invoke('classify:suggest', b)]
          } catch {
            return [b, null]
          }
        })
      )
      for (const [b, suggested] of results) {
        if (!suggested || !cats.byId[suggested] || suggested === b.categoryId) continue
        if (!groups.has(suggested)) groups.set(suggested, [])
        groups.get(suggested).push(b.id)
      }
    }
    let moved = 0
    for (const [categoryId, ids] of groups.entries()) {
      await bm.moveBatchToCategory(ids, categoryId, { manual: false })
      moved += ids.length
    }
    return moved
  }

  async function autoClassifyFolder(node) {
    const sub = cats.descendantIds(node.id)
    const list = bm.bookmarks.filter(
      (b) => b.categoryId && sub.has(b.categoryId) && !b.recycled && !b.archived
    )
    if (!list.length) {
      toast('该文件夹内没有可分类的书签', 'info')
      return
    }
    confirmAction(
      `对「${node.name}」内的 ${list.length} 条书签执行自动分类？\n手动分类过的书签会保留。`,
      async () => {
        const moved = await suggestAndMove(list)
        if (moved === 0) toast('没有匹配到可用的自动分类', 'info')
        else toast(`已自动归类 ${moved} 条书签`, 'success')
      },
      { title: '自动分类文件夹', confirmText: '开始分类' }
    )
  }

  /** 画布右键：只自动分类「未分类且非手动」的书签 */
  function autoClassifyUnclassified() {
    const list = bm.bookmarks.filter(
      (b) => !b.recycled && !b.archived && !b.categoryId && !b.manualSet
    )
    if (!list.length) {
      toast('没有需要自动分类的未分类书签', 'info')
      return
    }
    confirmAction(
      `对 ${list.length} 条未分类书签执行自动分类？`,
      async () => {
        const result = await bm.applyAutoClassify({ protectManual: true, onlyUnclassified: true })
        if (!result) return
        await bm.reload()
        const moved = Number(result.classified) || 0
        const skipped = Number(result.skipped) || 0
        if (moved === 0) toast('没有匹配到可用的自动分类', 'info')
        else toast(`本次自动归类 ${moved} 条书签（跳过手动保护 ${skipped} 条）`, 'success')
      },
      { title: '自动分类未分类书签', confirmText: '开始分类', danger: false }
    )
  }

  /**
   * 打开文件夹菜单。
   * @param {object} node FolderTree 递归节点
   * @param {MouseEvent} event
   * @param {{ensureExpanded?:Function, expandAll?:Function, collapseAll?:Function, rename?:Function, newChild?:Function, onRemoved?:Function}} [helpers]
   */
  function openFolderMenu(node, event, helpers = {}) {
    if (!node?.id) return
    openMenu(
      event,
      buildFolderMenu(node, {
        actions: {
          view: (n) => {
            wb.setCategory(n.id)
            helpers.ensureExpanded?.(n.id)
          },
          newChild: (n) => helpers.newChild?.(n.id),
          rename: (n) =>
            overlay.open('folderName', {
              title: '重命名文件夹',
              label: '文件夹名称',
              placeholder: '输入新的文件夹名称',
              defaultValue: n.name,
              confirmText: folderDialogConfirmText('rename'),
              onSubmit: (name) => {
                const clean = String(name || '').trim()
                if (clean && clean !== n.name) cats.update(n.id, { name: clean })
              }
            }),
          copy: (n) => copyFolder(n),
          autoClassify: (n) => autoClassifyFolder(n),
          exportFolder: (n) => exporter.exportCurrentFolder(n.id, n.name),
          expandAll: () => helpers.expandAll?.(),
          collapseAll: () => helpers.collapseAll?.(),
          remove: (n) => removeFolder(n, helpers)
        }
      })
    )
  }

  function openCollectionMenu(collection, event) {
    const items = buildCollectionMenu(collection, {
      actions: {
        open: (id) => wb.setCollection(id),
        empty: () => {
          const count = bm.recycledCount
          if (!count) return toast('回收站为空', 'info')
          confirmAction(
            `清空回收站将永久删除 ${count} 条书签。\n\n此操作不可恢复！`,
            async () => {
              const ok = await bm.emptyRecycleBin()
              if (ok) {
                wb.clearSelection()
                toast(`已清空回收站（${count} 条）`, 'info')
              }
            },
            { title: '清空回收站', confirmText: '永久删除' }
          )
        },
        unarchiveAll: () => {
          const ids = bm.bookmarks.filter((b) => b.archived && !b.recycled).map((b) => b.id)
          if (!ids.length) return toast('归档为空', 'info')
          confirmAction(
            `取消全部 ${ids.length} 条书签的归档状态？`,
            async () => {
              if (await patchIds(ids, { archived: false })) {
                wb.clearSelection()
                toast(`已取消归档 ${ids.length} 条书签`, 'success')
              }
            },
            { title: '取消全部归档', confirmText: '取消归档', danger: false }
          )
        }
      }
    })
    if (items.length) openMenu(event, items)
  }

  function openCanvasMenu(event, handlers = {}) {
    openMenu(
      event,
      buildCanvasMenu(wb.layout, {
        actions: {
          newBookmark: () => handlers.newBookmark?.(),
          addClipboard: () => handlers.addClipboard?.(),
          validateAll: async () => {
            if (!(await jobs.create('validate', { all: true }))) return
            toast('已开始校验全部链接', 'info')
          },
          diagnoseBroken: async () => {
            // 只挑「失效 / 异常 / 需代理」的书签，避免把全库健康书签都拉去联网核验
            const ids = diagnoseTargetIds(bm.bookmarks)
            if (!ids.length) {
              toast('没有需要诊断的失效或异常链接', 'info')
              return
            }
            if (await jobs.create('diagnose', { bookmarkIds: ids })) {
              toast(`已提交 ${ids.length} 条联网深度诊断`, 'info')
            }
          },
          securityScanAll: async () => {
            const security = settings.settings?.security || {}
            if (security.enabled === false) {
              confirmAction(
                '站点安全检测当前处于关闭状态，是否立即开启并开始扫描？',
                async () => {
                  const ok = await settings.save({
                    security: { ...security, enabled: true }
                  })
                  if (!ok) return
                  if (await jobs.create('security', { all: true })) {
                    toast('已提交全库安全扫描', 'info')
                  }
                },
                { title: '开启安全检测', confirmText: '开启并扫描', danger: false }
              )
              return
            }
            // 与其余入口一致：确认任务真的创建成功再提示
            if (await jobs.create('security', { all: true })) {
              toast('已提交全库安全扫描', 'info')
            }
          },
          fetchPreviews: async () => {
            const ids = bm.bookmarks
              .filter((b) => !b.recycled && !b.archived && (!b.favicon || !b.previewHash))
              .map((b) => b.id)
            if (!ids.length) {
              toast('所有书签都已有图标与预览', 'info')
              return
            }
            const preview = await jobs.create('preview', { bookmarkIds: ids })
            const favicon = await jobs.create('favicon', { bookmarkIds: ids })
            if (!preview && !favicon) return
            toast(`已开始补齐 ${ids.length} 条书签的预览与图标`, 'info')
          },
          autoClassify: () => autoClassifyUnclassified(),
          setLayout: (layout) => wb.setLayout(layout)
        }
      })
    )
  }

  return {
    openBookmarkMenu,
    openBatchMenu,
    openFolderMenu,
    openCollectionMenu,
    openCanvasMenu,
    validateOne,
    closeMenu
  }
}
