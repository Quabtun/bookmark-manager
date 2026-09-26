<template>
  <div class="flex h-full" @mousemove="trackMouse">
    <Sidebar />

    <main
      class="flex-1 flex flex-col min-w-0 relative bg-theme"
      @contextmenu.prevent="onSurfaceContext"
      @dragover.prevent="onDragOver"
      @drop.prevent="onDrop"
      @dragleave="onDragLeave"
    >
      <!-- 拖入 URL 时的落区提示 -->
      <div v-if="dropOverlay" class="absolute inset-0 z-40 bg-[var(--scrim)] backdrop-blur-sm flex items-center justify-center pointer-events-none">
        <div class="glass rounded-lg shadow-glass px-8 py-6 text-center animate-pop border-2 border-dashed border-[var(--accent-500)]">
          <div class="text-4xl mb-2">📥</div>
          <div class="text-sm font-medium text-[var(--text-secondary)]">拖放 URL 到此处添加书签</div>
        </div>
      </div>

      <!-- 回收站 / 归档 / 批量操作三种工具条由同一组件按模式渲染 -->
      <BulkActionBar />

      <!-- 左右分栏整理区 -->
      <div v-show="inOrganizer" class="flex-1 min-h-0 p-3">
        <PaneContainer>
          <template #left>
            <OrganizerPane
              side="left"
              v-on="leftHandlers"
              :preview-cache-mb="cacheMb"
              :preview-cache-limit-mb="settings.settings.previewCacheLimitMB ?? 100"
              :search-history="searchHistoryList"
              :show-search-suggestions="showSuggestions"
              :validate-running="ui.batchProgress.validate.active"
              :preview-running="ui.batchProgress.preview.active"
            />
          </template>
          <template #right>
            <OrganizerPane side="right" v-on="rightHandlers" />
          </template>
        </PaneContainer>
      </div>

      <!-- 回收站 / 归档：单窗全量语义，继续走旧分页视图 -->
      <div v-show="!inOrganizer" class="flex-1 overflow-y-auto p-5">
        <div v-if="bm.loaded && legacyList.length === 0" class="h-full flex flex-col items-center justify-center text-[var(--text-tertiary)]">
          <div class="text-6xl mb-3">📭</div>
          <div class="text-sm">{{ bm.bookmarks.length === 0 ? '还没有书签' : '没有匹配的书签' }}</div>
        </div>
        <BookmarkGrid
          v-else
          :groups="[{ key: 'root', label: '', items: legacyList }]"
          layout="tile"
          :page="navInfo.page"
          :page-size="bm.pageSize"
          :selected-ids="bm.selected"
          :focused-index="focusedIndex"
          v-on="legacyHandlers"
        />
      </div>
    </main>

    <PreviewPopup :visible="previewVisible" :bookmark="previewBookmark" :pos="previewPos" />

    <EditModal v-model="editVisible" :bookmark="editing" @save="onSave" @delete="onDelete" />

    <ContextMenu
      :open="cardMenuState.visible" :x="cardMenuState.x" :y="cardMenuState.y"
      :items="cardMenuState.items" @close="closeCardMenu" @select="selectCardMenu"
    />
    <ContextMenu :open="surfaceMenu.visible" :x="surfaceMenu.x" :y="surfaceMenu.y" :items="surfaceMenuItems"
                 @close="surfaceMenu.visible = false" @select="onSurfaceSelect" />

    <WebPreview
      :visible="previewPanel.visible" :current-url="previewPanel.url" :current-title="previewPanel.title"
      :panel-width="previewPanel.width"
      @close="previewPanel.visible = false" @open="previewPanel.visible = true"
      @update:current-title="(t) => previewPanel.title = t"
    />
    <TabbedPreview
      :tabs="previewTabs" :active-tab-id="activePreviewTab"
      @select="selectTab" @close="closeTab" @close-all="closeAllTabs"
    />
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import Sidebar from '../components/Sidebar.vue'
import OrganizerPane from '../components/OrganizerPane.vue'
import PaneContainer from '../components/home/PaneContainer.vue'
import BulkActionBar from '../components/home/BulkActionBar.vue'
import BookmarkGrid from '../components/pane/BookmarkGrid.vue'
import EditModal from '../components/EditModal.vue'
import ContextMenu from '../components/ContextMenu.vue'
import PreviewPopup from '../components/PreviewPopup.vue'
import WebPreview from '../components/WebPreview.vue'
import TabbedPreview from '../components/TabbedPreview.vue'
import { useOverlay } from '../composables/useOverlay.js'
import { useSpotlight } from '../composables/useSpotlight.js'
import { useImport } from '../composables/useImport.js'
import { useExport } from '../composables/useExport.js'
import { useValidation } from '../composables/useValidation.js'
import { usePreview } from '../composables/usePreview.js'
import { useAutoCategorize } from '../composables/useAutoCategorize.js'
import { useDedupe } from '../composables/useDedupe.js'
import { useMaintenance } from '../composables/useMaintenance.js'
import { useBulkActions } from '../composables/useBulkActions.js'
import { useBookmarkActions } from '../composables/useBookmarkActions.js'
import { useBookmarkMenu } from '../composables/useBookmarkMenu.js'
import { useSearchHistory } from '../composables/useSearchHistory.js'
import { useGridNavigation } from '../composables/useGridNavigation.js'
import { useHoverPreview } from '../composables/useHoverPreview.js'
import { useUrlDrop } from '../composables/useUrlDrop.js'
import { useKeyboardShortcuts, SHORTCUT_REGISTRY } from '../composables/useKeyboardShortcuts.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useUiStore } from '../stores/ui.js'
import { useSettingsStore } from '../stores/settings.js'
import { useViewStateStore } from '../stores/viewState.js'

const bm = useBookmarksStore()
const cats = useCategoriesStore()
const ui = useUiStore()
const settings = useSettingsStore()
const viewState = useViewStateStore()
const overlay = useOverlay()

const spotlight = useSpotlight()
const importer = useImport()
const exporter = useExport()
const validation = useValidation()
const { cacheMb, refreshCacheSize, loadAllPreviews } = usePreview()
const categorize = useAutoCategorize()
const dedupe = useDedupe()
const maintenance = useMaintenance()
const bulk = useBulkActions()
const actions = useBookmarkActions()
const { dropOverlay, onDragOver, onDragLeave, onDrop } = useUrlDrop()
const { history: searchHistoryList, showSuggestions, onFocus, onBlur, onInput, select: selectSuggestion } = useSearchHistory()

const {
  visible: previewVisible, bookmark: previewBookmark, pos: previewPos,
  panel: previewPanel, tabs: previewTabs, activeTabId: activePreviewTab,
  trackMouse, onHover, onLeave, openInPanel, selectTab, closeTab, closeAllTabs, togglePanel
} = useHoverPreview()
const { state: cardMenuState, openFor: openCardMenuFor, close: closeCardMenu, select: selectCardMenu } = useBookmarkMenu()
const { focusedIndex, list: navList, info: navInfo, current: focusedBookmark, move: moveFocus } = useGridNavigation()

/** 是否处于左右分栏视图（回收站 / 归档时切到旧单窗视图） */
const inOrganizer = computed(() => !bm.showRecycled && !bm.showArchived)
/** 旧视图渲染的当页列表 */
const legacyList = computed(() => (inOrganizer.value ? [] : navList.value))

// ---- 编辑弹窗 ----
const editVisible = ref(false)
const editing = ref(null)
function openEdit(b) {
  editing.value = b || null
  editVisible.value = true
}
async function onSave(data) {
  const saved = data.id
    ? await bm.update(data.id, data, { isManual: true })
    : await bm.add({ ...data, manualSet: true })
  if (saved) {
    window.$toast?.(data.id ? '已保存' : '已添加', 'success')
    if (data.id) ui.clearPreview(data.url)
  }
  refreshCacheSize()
}
async function onDelete(id) {
  if (bm.showRecycled) {
    await window.api.invoke('bm:delete', id)
    bm.bookmarks = bm.bookmarks.filter((x) => x.id !== id)
    window.$toast?.('已永久删除', 'info')
    return
  }
  await bm.remove(id)
  window.$toast?.('已移入回收站', 'info')
}

// ---- 详情侧滑面板（P0-08）：单卡单击打开 ----
function openDetail(b) {
  if (!b) return
  overlay.open('detail', {
    bookmarkId: b.id,
    onClose: () => {},
    onEdit: (bookmark) => openEdit(bookmark),
    onOpen: (bookmark) => actions.openExternal(bookmark),
    onCopyUrl: (bookmark) => { actions.copyUrl(bookmark); return false },
    onDelete: (bookmark) => actions.remove(bookmark)
  })
}

// ---- 快速备注 ----
function saveQuickNote(id, notes) {
  bm.update(id, { notes }).catch(() => {})
  window.$toast?.('备注已保存', 'success')
}

// ---- 新建文件夹（应用内输入框，Electron 无 prompt） ----
function openNewFolder(side) {
  const selected = side === 'left' ? viewState.organizer.leftSelectedKey : viewState.organizer.rightSelectedKey
  const virtual = side === 'left' ? ['all', 'unclassified'] : ['']
  const parentId = selected && !virtual.includes(selected) ? selected : null
  overlay.open('newFolder', {
    parentName: parentId ? (cats.byId[parentId]?.name || '') : '',
    onSubmit: (name) => createFolder(side, name, parentId)
  })
}
async function createFolder(side, name, parentId) {
  const created = await cats.add({ name: name.trim(), icon: '📁', color: '#64748b', parentId: parentId || null, tags: [], origin: 'manual' })
  if (!created?.id) return
  if (parentId) viewState.setExpandedIds(side, [...new Set([...(side === 'left' ? viewState.organizer.leftExpandedIds : viewState.organizer.rightExpandedIds), parentId])])
  if (side === 'left') bm.activeCategory = created.id
  else viewState.selectRight(created.id)
  window.$toast?.(`文件夹「${name}」已创建`, 'success')
}

// ---- 右窗导出菜单路由（P0-11：导出分类直接下载） ----
function onExportAction(actionId) {
  const map = {
    exportCategory: () => exporter.exportCurrentFolder(viewState.organizer.rightSelectedKey, cats.byId[viewState.organizer.rightSelectedKey]?.name),
    exportHtml: exporter.exportHtml,
    exportStyledHtml: exporter.exportStyledHtml,
    exportJson: exporter.exportJson,
    exportMarkdown: exporter.exportMarkdown
  }
  map[actionId]?.()
}

// ---- 卡片 / 顶栏事件：两组动作表 → v-on 对象 ----
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1)

/** 双击卡片：走右侧内部预览栏（Ctrl+双击在 BookmarkCard 内部直接开外部浏览器） */
const openCard = (b) => openInPanel(b.url, b.title || b.url)
const TOOLBAR_ACTIONS = {
  add: () => openEdit(null),
  validateAll: () => validation.validateAll(),
  loadAllPreviews: () => loadAllPreviews(),
  autoClassify: () => categorize.autoClassify(),
  refreshAllFavicons: () => maintenance.refreshAllFavicons(),
  removeDuplicates: () => dedupe.removeDuplicates(),
  clearAll: () => maintenance.clearAll(),
  archiveSelected: () => bulk.archiveSelected(),
  batchDeleteSelected: () => bulk.deleteSelected(),
  manageCategories: () => overlay.open('categoryManager', {}),
  openEnvManager: () => { viewState.envManagerOpen = true },
  exportAction: (id) => onExportAction(id),
  importHtml: () => importer.importHtml(),
  importCsv: () => importer.importCsv(),
  importPocketCsv: () => importer.importPocketCsv(),
  importJson: () => importer.importJson(),
  importFromBrowser: (b) => importer.importFromBrowser(b),
  searchFocus: () => onFocus(),
  searchBlur: () => onBlur(),
  searchInput: () => onInput(),
  selectSearchSuggestion: (q) => selectSuggestion(q),
  surfaceMenu: (evt) => onSurfaceContext(evt)
}
const CARD_ACTIONS = {
  open: openCard,
  edit: (b) => openEdit(b),
  validate: (b) => validation.validateOne(b),
  geo: (b) => actions.showGeo(b),
  archive: (b) => actions.archive(b),
  unarchive: (b) => actions.unarchive(b),
  restore: (b) => actions.restore(b),
  delete: (b) => actions.remove(b),
  context: (b, evt) => openCardMenuFor(b, evt, actions),
  hover: (b) => onHover(b),
  leave: () => onLeave(),
  quickNote: ({ id, notes }) => saveQuickNote(id, notes)
}
function buildHandlers(map, prefix) {
  for (const [name, fn] of Object.entries(TOOLBAR_ACTIONS)) map['on' + cap(name)] = fn
  for (const [name, fn] of Object.entries(CARD_ACTIONS)) map[prefix + cap(name)] = fn
  return map
}
function buildPaneHandlers(side) {
  const map = buildHandlers({}, 'onCard')
  // 双击卡片 → 右侧内部预览栏；单击卡片（Ctrl/Shift 已在 OrganizerPane 排除）→ 详情面板
  map.onCardPreview = openCard
  map.onCardOpen = openDetail
  map.onNewFolder = () => openNewFolder(side)
  return map
}
const leftHandlers = buildPaneHandlers('left')
const rightHandlers = buildPaneHandlers('right')
/** 回收站 / 归档旧视图：BookmarkGrid 直接发卡片原生事件，无需 card 前缀 */
const legacyHandlers = buildHandlers({}, 'on')

// ---- 空白区右键菜单 ----
const surfaceMenu = ref({ visible: false, x: 0, y: 0 })
const surfaceMenuItems = computed(() => [
  { id: 'new-bookmark', label: '新建书签', icon: '+', shortcut: 'Ctrl+N', action: () => openEdit(null) },
  { type: 'separator' },
  { id: 'paste-url', label: '从剪贴板添加', icon: '⧉', action: openQuickAdd },
  { id: 'refresh', label: '刷新书签图标', icon: '↻', action: () => maintenance.refreshAllFavicons() },
  { id: 'manage-categories', label: '分类管理', icon: '🗂️', action: () => overlay.open('categoryManager', {}) }
])
/** 空白区右键：卡片上的右键由 BookmarkCard 自行 emit('context')，这里直接放行 */
function onSurfaceContext(e) {
  if (e.target.closest('[data-bookmark-card]')) return
  surfaceMenu.value = { visible: true, x: e.clientX, y: e.clientY }
}
function onSurfaceSelect(item) {
  item.action?.()
  surfaceMenu.value = { ...surfaceMenu.value, visible: false }
}

// ---- 快速添加（全局热键 + 菜单项共用） ----
async function openQuickAdd() {
  let clipboardUrl = ''
  try {
    const text = (await navigator.clipboard.readText() || '').trim()
    if (/^https?:\/\//i.test(text)) clipboardUrl = text
  } catch { /* 剪贴板不可读则留空 */ }
  overlay.open('quickAdd', {
    url: clipboardUrl,
    onSubmit: async ({ url, title }) => {
      const clean = String(url || '').trim()
      if (!clean) return
      await bm.add({ url: clean, title: (title || '').trim() || clean, manualSet: true })
      window.$toast?.('书签已添加', 'success')
    }
  })
}

// ---- 数字键 1-9 快速归类当前窗选中项 ----
function quickAssign(n) {
  const target = cats.sorted[n - 1]
  if (!target || bulk.count.value === 0) return
  bulk.moveToCategory(target.id)
}

// ---- 全局快捷键 ----
useKeyboardShortcuts({
  add: () => openEdit(null),
  spotlight: () => spotlight.toggle(),
  focusMode: () => { bm.focusMode = !bm.focusMode },
  previewPanel: () => togglePanel(),
  undo: () => {
    if (bm.undoStack.length === 0) return
    bm.undo()
    window.$toast?.('已撤销', 'info')
  },
  selectAll: () => bulk.selectAllVisible(),
  clearSelection: () => bulk.clear(),
  shortcutHelp: () => overlay.open('shortcutHelp', { items: SHORTCUT_REGISTRY.map((i) => ({ keys: i.keys, label: i.label })) }),
  deleteSelected: () => bulk.deleteSelected(),
  move: (delta) => moveFocus(delta),
  enter: (e) => onNavEnter(e),
  toggleFocus: () => {
    const b = focusedBookmark.value
    if (b) bm.paneToggle(bm.activeSide, b.id)
  },
  quickCategory: (n) => quickAssign(n),
  escape: () => { if (bm.focusMode) bm.focusMode = false }
})

/** Enter：多选时批量开多标签预览，否则打开当前高亮项 */
function onNavEnter(e) {
  if (bulk.count.value > 1) {
    for (const id of bulk.ids.value) {
      const b = bm.getById(id)
      if (b) openInPanel(b.url, b.title || b.url)
    }
    return
  }
  const b = focusedBookmark.value
  if (!b) return
  if (e?.shiftKey) actions.openExternal(b)
  else openCard(b)
}

// ---- 生命周期 ----
let quickAddUnlisten = null
onMounted(async () => {
  await Promise.all([bm.load(), cats.load()])
  // 回填孤儿分类，保证导入树一定可渲染
  try { cats.backfillOrphans(bm.bookmarks) } catch { /* 静默 */ }
  // settings 在 App.vue 挂载时加载，这里可能早于其就绪
  if (!settings.loaded) {
    await new Promise((resolve) => {
      const stop = watch(() => settings.loaded, (v) => { if (v) { stop(); resolve() } })
    })
  }
  viewState.load()
  refreshCacheSize()
  if (settings.settings?.autoValidate?.onStartup) validation.validateAll()
  quickAddUnlisten = window.api?.on?.('quickAdd', openQuickAdd)
})
onUnmounted(() => {
  if (quickAddUnlisten) quickAddUnlisten()
})
</script>
