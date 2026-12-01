<template>
  <div class="wb-app">
    <WorkbenchTopBar ref="topbarRef" @new="openEdit()" />

    <div class="wb-shell" :data-layout="wb.layout" :data-scope="wb.collection">
      <WorkbenchSidebar />

      <main
        class="wb-canvas"
        @dragover="onDragOver"
        @dragleave="onDragLeave"
        @drop.prevent="onDrop"
        @contextmenu="onCanvasContext"
      >
        <WorkbenchToolbar @action="onToolbarAction" />

        <VirtualBookmarkList
          ref="listRef"
          :items="wb.visible"
          :layout="wb.layout"
          :selected-ids="wb.selectedIds"
          :active-id="wb.activeId || ''"
          :empty-title="emptyTitle"
          :empty-hint="emptyHint"
          :empty-action-label="emptyActionLabel"
          :empty-action-icon="emptyActionIcon"
          :reserve-bottom="wb.selectedIds.size >= 1 || !!clipboardUrl"
          @select="onSelect"
          @open="actions.openExternal"
          @star="wb.toggleStar"
          @context="onBookmarkContext"
          @hover="onRowHover"
          @leave="onRowLeave"
          @empty-action="onEmptyAction"
        />

        <BulkActionBar />

        <!-- 剪贴板嗅探胶囊 -->
        <Transition name="wb-rise">
          <div v-if="clipboardUrl" class="wb-clipboard" :data-raised="wb.selectedIds.size >= 1">
            <FluentIcon name="download" :size="14" />
            <span class="wb-clipboard__label">检测到链接</span>
            <span class="wb-clipboard__url" :title="clipboardUrl">{{ clipboardUrl }}</span>
            <button class="wb-clipboard__add" @click="addClipboard">回车入库</button>
            <button class="wb-clipboard__close" title="忽略" @click="clipboardUrl = ''">
              <FluentIcon name="close" :size="12" />
            </button>
          </div>
        </Transition>

        <footer class="wb-hints">
          <button
            type="button"
            class="wb-hints__status wb-hints__cloud"
            :data-state="webdav.syncing ? 'busy' : (webdav.configured ? 'ok' : 'idle')"
            title="打开 WebDAV 同步设置"
            @click="overlay.open('webdav', {})"
          >
            <i></i>云端 {{ webdav.syncing ? '同步中' : (webdav.configured ? '就绪' : '未配置') }}
          </button>
        </footer>

        <!-- 首屏骨架：数据未就绪时占位 -->
        <Transition name="fade">
          <div v-if="!bm.loaded" class="wb-loading">
            <div v-for="i in 8" :key="i" class="wb-loading__row"></div>
          </div>
        </Transition>

        <Transition name="fade">
          <div v-if="dropOverlay" class="wb-drop">
            <div class="wb-drop__card">
              <FluentIcon name="download" :size="22" />
              <span>{{ dropKind === 'file' ? '松开鼠标，导入书签文件（HTML / JSON / CSV）' : '松开鼠标，把链接添加为书签' }}</span>
            </div>
          </div>
        </Transition>
      </main>

      <Transition name="wb-drawer-right">
        <InspectorPanel v-if="wb.inspectorOpen" />
      </Transition>
    </div>

    <EditModal v-model="editVisible" @save="onSave" />

    <!-- 列表 / 表格悬停预览浮窗：显隐交给组件内部的 Transition，保证退场动画 -->
    <HoverPreviewCard
      :visible="hoverVisible"
      :bookmark="hoverBookmark || {}"
      :x="hoverPos.x"
      :y="hoverPos.y"
    />
  </div>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import WorkbenchSidebar from '../components/workbench/WorkbenchSidebar.vue'
import WorkbenchTopBar from '../components/workbench/WorkbenchTopBar.vue'
import WorkbenchToolbar from '../components/workbench/WorkbenchToolbar.vue'
import VirtualBookmarkList from '../components/workbench/VirtualBookmarkList.vue'
import HoverPreviewCard from '../components/workbench/HoverPreviewCard.vue'
import BulkActionBar from '../components/workbench/BulkActionBar.vue'
import InspectorPanel from '../components/workbench/InspectorPanel.vue'
import EditModal from '../components/EditModal.vue'
import FluentIcon from '../components/shell/FluentIcon.vue'
import { useWorkbenchStore } from '../stores/workbench.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useSettingsStore } from '../stores/settings.js'
import { useOverlay } from '../composables/useOverlay.js'
import { useConfirm } from '../composables/useConfirm.js'
import { useExport } from '../composables/useExport.js'
import { useAutoCategorize } from '../composables/useAutoCategorize.js'
import { useDedupe } from '../composables/useDedupe.js'
import { useBookmarkActions } from '../composables/useBookmarkActions.js'
import { useUrlDrop } from '../composables/useUrlDrop.js'
import { useAppContextMenu } from '../composables/useAppContextMenu.js'
import { useEnrichment } from '../composables/useEnrichment.js'
import { useJobsStore } from '../stores/jobs.js'
import { useWebDavStore } from '../stores/webdav.js'
import { useImportWizard } from '../composables/useImportWizard.js'
import { useWorkspaceStore } from '../stores/workspace.js'
import { securityScanOptionsForRisky } from '../utils/securityScan.js'
import { diagnoseTargetIds } from '../utils/linkDiagnosis.js'
import { useRouter } from 'vue-router'

const wb = useWorkbenchStore()
const bm = useBookmarksStore()
const cats = useCategoriesStore()
const settings = useSettingsStore()
const overlay = useOverlay()
const confirmAction = useConfirm()
const exporter = useExport()
const categorize = useAutoCategorize()
const dedupe = useDedupe()
const actions = useBookmarkActions()
const jobs = useJobsStore()
const webdav = useWebDavStore()
const importWizard = useImportWizard()
const workspace = useWorkspaceStore()
const appMenu = useAppContextMenu()
const enrichment = useEnrichment()
const router = useRouter()
const { dropOverlay, dropKind, onDragOver, onDragLeave, onDrop } = useUrlDrop()

const topbarRef = ref(null)
const listRef = ref(null)
const editVisible = ref(false)
const clipboardUrl = ref('')
let lastClipboardUrl = ''
let disposed = false
const idleHandles = []

/** TopNavBar 搜索按钮跨页跳转后请求聚焦顶部搜索框 */
function onFocusSearch() {
  topbarRef.value?.focus()
}

const emptyTitle = computed(() => {
  if (bm.bookmarks.length === 0) return '还没有书签'
  if (wb.searchQuery) return `没有找到「${wb.searchQuery}」`
  if (wb.collection === 'risky') return '未发现安全风险'
  if (wb.collection === 'local') return '没有本地 / 内网服务书签'
  if (wb.collection === 'proxy') return '没有需要代理的站点'
  if (wb.collection === 'dead') {
    return wb.deadSubFilter === 'all' ? '没有失效链接' : '该细分下没有链接'
  }
  return '当前视图没有书签'
})
const emptyHint = computed(() => {
  if (bm.bookmarks.length === 0) return '按 Ctrl+N 新建，或从浏览器导入书签'
  if (wb.collection === 'risky' && !wb.searchQuery) return '保持定期安全扫描，命中钓鱼 / 恶意规则的链接会出现在这里'
  if (wb.collection === 'local' && !wb.searchQuery) return '添加 http://192.168.x.x 或 http://localhost:端口 这类地址后会自动归到这里'
  if (wb.collection === 'proxy' && !wb.searchQuery) {
    return '直连受阻但能经代理访问的站点会归到这里，可在顶部用代理批量复测'
  }
  if (wb.collection === 'dead' && !wb.searchQuery) {
    return '在顶部执行「联网复核」可区分网址已转移、主站存活与确认关闭'
  }
  return '试试切换文件夹或清空搜索条件'
})
/** 安全风险空态：给出醒目的一键扫描入口；空库：给出浏览器导入入口 */
const emptyActionLabel = computed(() => {
  if (wb.searchQuery) return ''
  if (bm.bookmarks.length === 0) return '从本机浏览器导入'
  return wb.collection === 'risky' ? '立即扫描全部书签' : ''
})
const emptyActionIcon = computed(() => (bm.bookmarks.length === 0 ? 'globe' : 'shield'))

function onEmptyAction() {
  if (bm.bookmarks.length === 0) {
    importWizard.openBrowserImport()
    return
  }
  runSecurityScan({ all: true })
}

// ---- 选中 ----
function onSelect(bookmark, event) {
  if (event?.shiftKey) wb.selectRange(bookmark.id)
  else if (event?.ctrlKey || event?.metaKey) wb.toggleSelect(bookmark.id)
  else wb.selectOne(bookmark.id)
}

// ---- 右键菜单 ----
function onBookmarkContext(bookmark, event) {
  appMenu.openBookmarkMenu(bookmark, event)
}

/** 画布空白处右键：命中卡片 / 工具栏 / 输入框时让位给各自处理 */
function onCanvasContext(event) {
  const target = event.target
  if (target?.closest?.('.wb-tile, .wb-row, .wb-table-row, .wb-toolbar, .wb-bulk, .wb-inspector, input, textarea, select, [contenteditable]')) {
    return
  }
  appMenu.openCanvasMenu(event, {
    newBookmark: () => openEdit(),
    addClipboard: () => addClipboardLink()
  })
}

/** 虚拟滚动卸载拖拽源后 dragend 可能不触发：window 级兜底清理 */
function onWindowDragEnd() {
  wb.endDrag()
}

// ---- 悬停预览（仅列表 / 表格）----
const hoverId = ref('')
const hoverVisible = ref(false)
const hoverPos = ref({ x: 0, y: 0 })
let hoverTimer = null
const hoverBookmark = computed(() => {
  if (!hoverId.value) return null
  return bm.getById(hoverId.value) || wb.visible.find((item) => item.id === hoverId.value) || null
})

function clearHoverTimer() {
  if (hoverTimer) {
    clearTimeout(hoverTimer)
    hoverTimer = null
  }
}

function closeHover() {
  clearHoverTimer()
  // 只隐藏不清空 hoverId：退场动画（120ms）期间卡片仍有数据，避免闪白成「未知站点」
  hoverVisible.value = false
}

function onRowHover(bookmark, event) {
  if (wb.layout === 'grid') return
  // 视口轻检统一由 BookmarkRow 的共享队列触发，这里只负责悬停预览浮窗
  if (settings.settings.hoverPreview === false) return
  if (!bookmark?.id || !event) return
  clearHoverTimer()
  const x = event.clientX
  const y = event.clientY
  hoverTimer = setTimeout(() => {
    hoverId.value = bookmark.id
    hoverPos.value = { x, y }
    hoverVisible.value = true
  }, 350)
}

function onRowLeave() {
  closeHover()
}

function scrollActive() {
  nextTick(() => listRef.value?.scrollToId(wb.activeId))
}

// ---- 新增 ----
function openEdit() {
  editVisible.value = true
}

async function onSave(data) {
  const saved = await bm.add({ ...data, manualSet: !!data.categoryId })
  if (saved) {
    window.$toast?.('已添加', 'success')
    enrichment.enrichAfterAdd(saved)
  }
}

// ---- 数字键 1~9 极速归类 ----
async function quickMove(index) {
  const folders = cats.sorted.filter((cat) => !cat.parentId).slice(0, 9)
  const target = folders[index]
  if (!target) {
    window.$toast?.(`没有第 ${index + 1} 个收藏夹`, 'info')
    return
  }
  if (!wb.activeId && wb.selectedIds.size === 0) return
  await wb.moveSelected(target.id)
}

// ---- 剪贴板嗅探 ----
function isUrlCollected(url) {
  const normalized = String(url).trim().replace(/\/+$/, '').toLowerCase()
  return bm.bookmarks.some((item) => String(item.url || '').replace(/\/+$/, '').toLowerCase() === normalized)
}

/** 优先走 Rust 原生剪贴板（不受 WebView 权限弹窗限制），失败再退回浏览器 API。 */
async function readClipboardText() {
  try {
    const result = await window.api.invoke('clipboard:read')
    if (result && typeof result.text === 'string') return result.text
  } catch {
    /* 演示模式或原生读取失败时回退 */
  }
  try {
    return await navigator.clipboard.readText()
  } catch {
    return ''
  }
}

async function sniffClipboard() {
  if (document.visibilityState !== 'visible') return
  try {
    const text = ((await readClipboardText()) || '').trim()
    if (!/^https?:\/\//i.test(text)) {
      clipboardUrl.value = ''
      return
    }
    if (text === lastClipboardUrl || isUrlCollected(text)) {
      clipboardUrl.value = ''
      return
    }
    lastClipboardUrl = text
    clipboardUrl.value = text
  } catch {
    /* 剪贴板权限不可用则静默 */
  }
}

async function addClipboard() {
  const url = clipboardUrl.value.trim()
  if (!url) return
  clipboardUrl.value = ''
  const created = await bm.add({ url, manualSet: false })
  if (created) {
    window.$toast?.('链接已入库', 'success')
    enrichment.enrichAfterAdd(created)
  }
}

// ---- 工具栏动作 ----
/**
 * 安全扫描统一入口：自动巡检关闭时先询问再开启，创建失败时不再假报「已提交」。
 * @param {{all?:boolean, bookmarkIds?:string[]}} options
 */
async function runSecurityScan(options) {
  const current = settings.settings.security || {}
  if (current.enabled === false) {
    confirmAction(
      '站点安全检测当前处于关闭状态，是否立即开启并开始扫描？',
      async () => {
        const ok = await settings.save({ security: { ...current, enabled: true } })
        if (!ok) return
        await startSecurityJob(options)
      },
      { title: '开启安全检测', confirmText: '开启并扫描', danger: false }
    )
    return
  }
  await startSecurityJob(options)
}

async function startSecurityJob(options) {
  const created = await jobs.create('security', options)
  if (!created) return
  const count = Array.isArray(options?.bookmarkIds) ? options.bookmarkIds.length : 0
  window.$toast?.(count ? `已提交 ${count} 条安全扫描` : '已提交全库安全扫描', 'info')
}

/**
 * 联网深度诊断：对当前视图（或全库）执行多轮实测 + 迁移/停放/域名过期核验。
 * 支持反复点击，每次都是真实联网复检，不走冷却。
 * @param {{bookmarkIds?:string[], all?:boolean}} options
 */
async function runDiagnose(options) {
  const ids = Array.isArray(options?.bookmarkIds) ? options.bookmarkIds.filter(Boolean) : []
  if (!options?.all && ids.length === 0) {
    window.$toast?.('当前视图没有可诊断的书签', 'info')
    return
  }
  const created = await jobs.create('diagnose', options?.all ? { all: true } : { bookmarkIds: ids })
  if (!created) return
  window.$toast?.(ids.length ? `已提交 ${ids.length} 条联网深度诊断` : '已提交全库联网诊断', 'info')
}

/**
 * 全库诊断：只挑异常 / 失效 / 需代理 / 本地未启动的书签。
 * 此前直接传 `all: true` 会把所有健康书签也拉去做联网核验，既慢又毫无意义。
 */
async function diagnoseBrokenBookmarks() {
  const ids = diagnoseTargetIds(bm.bookmarks)
  if (ids.length === 0) {
    window.$toast?.('当前没有需要诊断的异常或失效链接', 'info')
    return
  }
  return runDiagnose({ bookmarkIds: ids })
}

/** 本地服务视图：一键重新探活（有本地书签才有意义） */
function probeLocalServices() {
  const ids = wb.visible
    .filter((b) => ['local_ok', 'local_offline'].includes(b.status || ''))
    .map((b) => b.id)
  if (ids.length === 0) {
    window.$toast?.('当前没有本地服务书签', 'info')
    return
  }
  return runDiagnose({ bookmarkIds: ids })
}

/** 打开代理设置（设置页的代理分组） */
function openProxySettings() {
  router.push({ path: '/settings', query: { section: 'proxy' } })
}

const TOOLBAR_ACTIONS = {
  importBrowser: () => importWizard.openBrowserImport(),
  importHtml: () => importWizard.importHtml(),
  importJson: () => importWizard.importJson(),
  importArchive: () => importWizard.importArchive(),
  importCsv: () => importWizard.importCsv(),
  batchAddUrls: () => importWizard.openBatchUrls(),
  exportBrowser: () => {
    const selected = [...wb.selectedIds]
    // 有勾选优先导出勾选；其次当前文件夹；否则全部
    const scope = selected.length > 0 ? 'selection' : wb.categoryId ? 'category' : 'all'
    return overlay.open('browserSync', {
      initialTab: 'export',
      scope,
      ids: selected,
      categoryId: wb.categoryId || '',
      categoryName: wb.categoryId ? cats.byId[wb.categoryId]?.name || '' : '',
      viewIds: wb.visible.map((item) => item.id),
      totalCount: bm.bookmarks.filter((item) => !item.recycled).length
    })
  },
  exportDialog: () =>
    exporter.openExportDialog({
      categoryName: wb.categoryId ? cats.byId[wb.categoryId]?.name || '' : ''
    }),
  exportJson: () => exporter.exportJson(),
  exportCsv: () => exporter.exportCsv(),
  exportHtml: () => exporter.exportHtml(),
  exportMarkdown: () => exporter.exportMarkdown(),
  exportArchive: () => importWizard.exportArchive(),
  refreshFavicons: () => jobs.create('favicon', { all: true }),
  inspectAll: () => jobs.create('inspect', { all: true }),
  diagnoseAll: () => diagnoseBrokenBookmarks(),
  diagnoseVisible: () => runDiagnose({ bookmarkIds: wb.visible.map((b) => b.id) }),
  probeLocal: () => probeLocalServices(),
  openProxySettings: () => openProxySettings(),
  securityScanAll: () => runSecurityScan({ all: true }),
  securityScanRisky: () => {
    // 风险列表为空时回退全库扫描：按钮绝不能点了没反应
    return runSecurityScan(securityScanOptionsForRisky(wb.visible.map((b) => b.id)))
  },
  fetchPreviews: () => jobs.create('preview', { all: true }),
  resolveGeoAll: () => jobs.create('geo', { all: true }),
  autoClassify: () => categorize.autoClassify(),
  removeDuplicates: () => dedupe.removeDuplicates(),
  snapshots: () => overlay.open('snapshot', {}),
  manageCategories: () => overlay.open('categoryManager', {}),
  manageTags: () => overlay.open('tagManager', {})
}

function onToolbarAction(id) {
  TOOLBAR_ACTIONS[id]?.()
}

// ---- 撤销 ----
/**
 * 调用 store 撤销栈。
 * 只有 store 返回 true（真的撤销成功）才弹绿色提示，
 * 空栈 / 后端拒绝都保持「没有可撤销的操作」这类中性反馈，不制造假成功。
 */
async function undoLast() {
  if (!bm.undoStack || bm.undoStack.length === 0) {
    window.$toast?.('没有可撤销的操作', 'info')
    return
  }
  const ok = await bm.undo()
  if (ok) window.$toast?.('已撤销上一步操作', 'success')
}

// ---- 键盘导航 ----
function isTyping(event) {
  const el = event.target
  if (!el) return false
  const tag = el.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable
}

function deleteByKey(shift) {
  const ids = [...wb.selectedIds]
  const single = wb.activeId ? [wb.activeId] : []
  const targets = ids.length ? ids : single
  if (targets.length === 0) return

  if (wb.collection === 'recycled') {
    confirmAction(
      `永久删除选中的 ${targets.length} 条书签？\n\n此操作不可恢复。`,
      async () => {
        const r = await window.api.invoke('bm:deleteBatch', targets)
        if (r?.error) {
          window.$toast?.('永久删除失败: ' + r.error, 'error')
          return
        }
        const set = new Set(targets)
        bm.bookmarks = bm.bookmarks.filter((b) => !set.has(b.id))
        // 永久删除后这些 ID 的撤销记录必然失败，提前剪掉
        bm.pruneUndoForIds(targets)
        wb.clearSelection()
        window.$toast?.('已永久删除', 'info')
      },
      { title: '永久删除', confirmText: '永久删除' }
    )
    return
  }

  if (shift) {
    if (targets.length > 1) wb.deleteSelected()
    else bm.softDelete(targets[0]).then(() => wb.clearSelection())
  } else if (targets.length > 1) {
    wb.archiveSelected()
  } else {
    bm.archive(targets[0]).then(() => wb.clearSelection())
  }
}

function onKeydown(event) {
  // 浮层（阅读器 / 对话框）或编辑弹窗打开时，快捷键让位
  if (overlay.stack.value.length > 0 || editVisible.value) return
  const meta = event.ctrlKey || event.metaKey

  if (meta && event.key.toLowerCase() === 'k') {
    event.preventDefault()
    topbarRef.value?.focus()
    return
  }
  if (meta && event.key.toLowerCase() === 'n') {
    event.preventDefault()
    openEdit()
    return
  }
  if (meta && event.key.toLowerCase() === 'a' && !isTyping(event)) {
    event.preventDefault()
    wb.selectAll()
    return
  }
  // 撤销闭环：Ctrl+Z 复原上一步删除 / 移动 / 标签等操作（输入框内让位给原生撤销）。
  // Shift / Alt 组合是浏览器的「重做」等语义，不能被拦截。
  if (meta && event.key.toLowerCase() === 'z' && !event.shiftKey && !event.altKey && !isTyping(event)) {
    event.preventDefault()
    undoLast()
    return
  }
  if (isTyping(event)) return

  if (event.key === 'Enter' && clipboardUrl.value) {
    event.preventDefault()
    addClipboard()
    return
  }

  if (/^[1-9]$/.test(event.key) && !meta) {
    event.preventDefault()
    quickMove(Number(event.key) - 1)
    return
  }

  switch (event.key) {
    case 'ArrowDown':
      event.preventDefault()
      wb.move(1)
      scrollActive()
      break
    case 'ArrowUp':
      event.preventDefault()
      wb.move(-1)
      scrollActive()
      break
    case ' ':
      event.preventDefault()
      if (!wb.inspectorOpen) {
        wb.inspectorOpen = true
        if (!wb.activeId && wb.visible.length) wb.selectOne(wb.visible[0].id)
      } else {
        wb.inspectorOpen = false
      }
      break
    case 'Enter':
      if (wb.activeBookmark) {
        event.preventDefault()
        actions.openExternal(wb.activeBookmark)
      }
      break
    case 'r':
    case 'R':
      if (wb.activeBookmark) {
        event.preventDefault()
        overlay.open('reader', {
          bookmarkId: wb.activeBookmark.id,
          url: wb.activeBookmark.url,
          title: wb.activeBookmark.title
        })
      }
      break
    case 'Delete':
      event.preventDefault()
      deleteByKey(event.shiftKey)
      break
    case 'Escape':
      if (clipboardUrl.value) clipboardUrl.value = ''
      else if (wb.searchInput) wb.searchInput = ''
      else if (wb.selectedIds.size) wb.clearSelection()
      else wb.inspectorOpen = false
      break
    case '/':
      event.preventDefault()
      topbarRef.value?.focus()
      break
    default:
      break
  }
}

// ---- 从剪贴板添加 ----
async function addClipboardLink() {
  let text = ''
  try {
    text = (await readClipboardText() || '').trim()
  } catch {
    text = ''
  }
  if (!/^https?:\/\//i.test(text)) {
    window.$toast?.('剪贴板中没有可添加的链接', 'warn')
    return
  }
  const created = await bm.add({ url: text, manualSet: false })
  if (created) {
    window.$toast?.('书签已添加', 'success')
    enrichment.enrichAfterAdd(created)
  }
}

// ---- 生命周期 ----
watch(
  () => wb.visible,
  (list) => {
    if (wb.activeId && !list.some((b) => b.id === wb.activeId)) wb.activeId = null
  }
)

let renderReported = false
let envSwitchTimer = null
let startupInspectTimer = null

/** 切环境完成后空闲期补齐新环境未检测书签（switchTo 已完成数据刷新） */
function onEnvSwitched() {
  if (disposed) return
  if (settings.settings?.autoInspectOnStartup === false) return
  clearTimeout(envSwitchTimer)
  envSwitchTimer = setTimeout(() => {
    if (disposed) return
    enrichment
      .autoInspectDue()
      .then((queued) => {
        if (queued > 0) window.$toast?.(`已提交 ${queued} 条书签的全维站点检测`, 'info')
      })
      .catch(() => {})
  }, 1200)
}
// 首屏渲染完成指标：等首屏书签真正进入 DOM 后再量一次（双 rAF 保证已绘制）。
// 只在启动后第一次上报，不影响交互期间性能。
watch(
  () => bm.loaded && wb.visible.length,
  async (ready) => {
    if (!ready || renderReported) return
    renderReported = true
    await nextTick()
    const report = () => {
      const count = wb.visible.length
      if (count > 0 && typeof window.api?.invokeTyped === 'function') {
        window.api.invokeTyped('boot_render', {
          renderMs: performance.now(),
          count,
          bootstrapped: bm.bootstrapped === true
        }).catch(() => {})
      }
    }
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => requestAnimationFrame(report))
    } else {
      report()
    }
  },
  { immediate: true }
)

onMounted(async () => {
  // 先注册搜索聚焦监听，避免从其他页面跳转时事件早于 mount 丢失
  window.addEventListener('bm:focus-search', onFocusSearch)
  await Promise.all([bm.load(), cats.load()])

  // 首帧之后再跑非关键启动任务：迁移提示、补分类、自动体检、
  // 云端/保险箱状态加载都走空闲期，避免和首屏 60 条渲染抢主线程与 IPC。
  const defer = (fn) => {
    if (disposed) return
    if (typeof requestIdleCallback === 'function') {
      const handle = requestIdleCallback(() => {
        if (disposed) return
        fn()
      }, { timeout: 800 })
      idleHandles.push(handle)
    } else {
      Promise.resolve().then(() => {
        if (!disposed) fn()
      })
    }
  }
  defer(async () => {
    // 切环境期间旧书签/旧分类可能短暂并存：禁止回填，避免写入幽灵分类
    if (!bm.loaded || !cats.loaded || workspace.switching) return
    try {
      cats.backfillOrphans(bm.bookmarks)
    } catch {
      /* 静默 */
    }
    try {
      const legacy = await window.api.invoke('legacy:status')
      if (legacy && !localStorage.getItem('bm.legacyNotified')) {
        localStorage.setItem('bm.legacyNotified', '1')
        window.$toast?.('旧版数据已迁移到 SQLite，原文件已备份为 .bak', 'success')
      }
    } catch {
      /* 浏览器演示模式没有该通道 */
    }
    if (settings.settings?.autoInspectOnStartup !== false) {
      // 首帧完成后再等 1.5s：只提交「从未检测 / 缺站点画像 / 已超过 intervalDays」的书签
      startupInspectTimer = setTimeout(async () => {
        if (disposed) return
        const queued = await enrichment.autoInspectDue()
        if (queued > 0) window.$toast?.(`已提交 ${queued} 条书签的全维站点检测`, 'info')
      }, 1500)
    }
    if (!disposed) webdav.startAutoSync().catch(() => {})
  })

  window.addEventListener('keydown', onKeydown)
  window.addEventListener('focus', sniffClipboard)
  window.addEventListener('dragend', onWindowDragEnd)
  window.addEventListener('dragstart', closeHover, true)
  window.addEventListener('contextmenu', closeHover, true)
  window.addEventListener('scroll', closeHover, true)
  window.addEventListener('bm:env-switched', onEnvSwitched)
  // 启动时窗口已处于焦点，focus 事件不会再触发：空闲时补一次嗅探
  defer(() => sniffClipboard())
})

onUnmounted(() => {
  disposed = true
  idleHandles.forEach((handle) => {
    if (typeof cancelIdleCallback === 'function') cancelIdleCallback(handle)
  })
  idleHandles.length = 0
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('focus', sniffClipboard)
  window.removeEventListener('bm:focus-search', onFocusSearch)
  window.removeEventListener('dragend', onWindowDragEnd)
  window.removeEventListener('dragstart', closeHover, true)
  window.removeEventListener('contextmenu', closeHover, true)
  window.removeEventListener('scroll', closeHover, true)
  clearHoverTimer()
  clearTimeout(envSwitchTimer)
  clearTimeout(startupInspectTimer)
  window.removeEventListener('bm:env-switched', onEnvSwitched)
  webdav.stopAutoSync()
})
</script>
