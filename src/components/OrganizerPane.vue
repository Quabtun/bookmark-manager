<template>
  <section class="flex flex-col h-full min-w-0 win-surface overflow-hidden">

    <PaneToolbar
      :side="side"
      :category-node="currentCategoryNode"
      :running="{ validate: validateRunning, preview: previewRunning }"
      :preview-cache-mb="previewCacheMb"
      :preview-cache-limit-mb="previewCacheLimitMb"
      :search-history="searchHistory"
      :show-search-suggestions="showSearchSuggestions"
      :subtitle="headerSubtitle"
      @action="onToolbarAction"
      @search-focus="emit('searchFocus')"
      @search-blur="emit('searchBlur')"
      @search-input="emit('searchInput', $event)"
      @select-search-suggestion="emit('selectSearchSuggestion', $event)"
      @save-smart-folder="saveSmartFolder"
      @apply-smart-folder="(_s, id) => smart.apply(_s, id)"
      @remove-smart-folder="(id) => smart.remove(id)"
    />

    <div class="flex-1 min-h-0 grid" :style="{ gridTemplateColumns: '200px minmax(0, 1fr)' }">
      <!-- 分类区（左窗=导入树，右窗=手动树） -->
      <div class="overflow-y-auto px-1.5 py-2 border-r border-[var(--stroke-subtle)] min-h-0 select-none">
        <button v-if="side === 'left'" type="button" class="menu-item mb-1"
                :class="selectedKey === 'unclassified' ? 'bg-[var(--surface-selected)] text-[var(--accent-600)]' : ''"
                @click="selectKey('unclassified')">
          <span>📥</span><span class="flex-1">未分类</span><span class="badge">{{ unclassifiedCount }}</span>
        </button>
        <CategoryTree
          :nodes="wrappedTreeNodes"
          :expanded-ids="treeExpandedIds"
          :selected-id="selectedKey"
          :on-drop-bookmark="handleDropBookmark"
          :on-drop-category="handleDropCategory"
          :on-select="selectKey"
          :on-toggle-expand="toggleExpand"
          :on-context-menu="openTreeMenu"
          empty-text="暂无分类，去分类管理新建"
        />
      </div>

      <!-- 列表区：三种空状态 + 唯一渲染器 -->
      <div class="overflow-y-auto px-3 py-2 min-w-0 min-h-0 flex-1 transition-colors"
           :class="[
             listDragOver ? 'ring-2 ring-inset ring-accent bg-[var(--accent-50)]' : '',
             dropDisallowed ? 'ring-2 ring-inset ring-[var(--status-dead)]' : ''
           ]"
           @dragover.stop.prevent="onListDragOver"
           @drop.stop.prevent="onListDrop"
           @dragleave="onListDragLeave"
           @contextmenu.prevent="openSurfaceMenu">
        <PaneEmptyState v-if="emptyState" :state="emptyState" :side="side" @action="onEmptyAction" />
        <BookmarkGrid
          v-else
          :groups="groups"
          :layout="layout"
          :page="pageInfo.page"
          :page-size="pageInfo.pageSize"
          :selected-ids="selectedIds"
          :focused-index="focusedIndex"
          v-on="cardHandlers"
        />
      </div>
    </div>

    <PaneStatusBar :total="pageInfo.total" :page="pageInfo.page" :total-pages="pageInfo.totalPages"
                   @update:page="(p) => bm.setPanePage(side, p)" />

    <ContextMenu :open="treeMenu.visible" :x="treeMenu.x" :y="treeMenu.y"
                 :items="treeMenuItems" @close="closeTreeMenu" @select="onMenuSelect" />
  </section>
</template>

<script setup>
import { computed, ref, watch } from 'vue'
import PaneToolbar from './pane/PaneToolbar.vue'
import BookmarkGrid from './pane/BookmarkGrid.vue'
import PaneStatusBar from './pane/PaneStatusBar.vue'
import PaneEmptyState from './pane/PaneEmptyState.vue'
import CategoryTree from './CategoryTree.vue'
import ContextMenu from './ContextMenu.vue'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useViewStateStore } from '../stores/viewState.js'
import { useOverlay } from '../composables/useOverlay.js'
import { useSmartFolder } from '../composables/useSmartFolder.js'
import { useDragDrop } from '../composables/useDragDrop.js'
import { useContextMenu } from '../composables/useContextMenu.js'
import { useGridNavigation } from '../composables/useGridNavigation.js'

const props = defineProps({
  side: { type: String, default: 'right' },
  previewCacheMb: { type: Number, default: null },
  previewCacheLimitMb: { type: Number, default: 100 },
  searchHistory: { type: Array, default: () => [] },
  showSearchSuggestions: { type: Boolean, default: false },
  validateRunning: { type: Boolean, default: false },
  previewRunning: { type: Boolean, default: false }
})
const emit = defineEmits(['add', 'validateAll', 'loadAllPreviews', 'autoClassify', 'refreshAllFavicons',
  'removeDuplicates', 'clearAll', 'archiveSelected', 'batchDeleteSelected', 'openEnvManager',
  'manageCategories', 'newFolder', 'exportAction', 'surfaceMenu',
  'importHtml', 'importCsv', 'importPocketCsv', 'importJson', 'importFromBrowser',
  'searchFocus', 'searchBlur', 'searchInput', 'selectSearchSuggestion',
  'cardPreview', 'cardEdit', 'cardValidate', 'cardGeo', 'cardArchive', 'cardUnarchive', 'cardRestore',
  'cardDelete', 'cardContext', 'cardHover', 'cardLeave', 'cardQuickNote'])

const bm = useBookmarksStore()
const cats = useCategoriesStore()
const viewState = useViewStateStore()
const overlay = useOverlay()
const smart = useSmartFolder()

// ---- 列表 / 分页 / 选中：数据全部来自 store，本组件不再自算 filteredBookmarks ----
const groups = computed(() => bm.groupsFor(props.side))
const pageInfo = computed(() => bm.pageInfoFor(props.side))
const selectedIds = computed(() => bm.paneSet(props.side))
const filtered = computed(() => bm.filteredFor(props.side))
const layout = computed(() => viewState.paneLayout[props.side] || 'detail')
// 焦点位置按窗隔离且跨组件共享（模块级单例），索引的是本窗**当页**列表（P0-12）
const nav = useGridNavigation(() => props.side)
const focusedIndex = computed({
  get: () => nav.focusedIndex.value,
  set: (v) => { nav.focusedIndex.value = v }
})
const emptyState = computed(() => {
  if (!bm.loaded) return 'loading'
  if (filtered.value.length > 0) return null
  return bm.baseListFor(props.side).length > 0 ? 'no-result' : 'empty'
})
function onEmptyAction(id) {
  if (id === 'clear-filters') bm.resetPaneFilters(props.side)
  else emit(id === 'import' ? 'importHtml' : 'add')
}

// ---- 卡片事件：卡片原生 emit → 本组件对外 emit（单击 vs 双击要分开，避免抢同一个出口） ----
const CARD_EMIT = {
  open: 'cardPreview', edit: 'cardEdit', validate: 'cardValidate', geo: 'cardGeo',
  archive: 'cardArchive', unarchive: 'cardUnarchive', restore: 'cardRestore',
  delete: 'cardDelete', context: 'cardContext', hover: 'cardHover', leave: 'cardLeave',
  quickNote: 'cardQuickNote'
}
function buildCardHandlers() {
  const map = {}
  for (const [key, name] of Object.entries(CARD_EMIT)) {
    map['on' + key.charAt(0).toUpperCase() + key.slice(1)] = (...args) => emit(name, ...args)
  }
  map.onClick = (payload) => onCardClick(payload)
  map.onPin = (id) => bm.togglePin(id)
  map.onReorder = ({ dragId, dropId }) => reorderCard(dragId, dropId)
  return map
}
const cardHandlers = buildCardHandlers()

let anchorId = ''
/** Ctrl 加选 / Shift 范围选 / 普通单击打开详情（P1-06） */
function onCardClick({ bm: bookmark, ctrl, shift }) {
  bm.setActiveSide(props.side)
  if (ctrl || shift) {
    if (shift) bm.paneSelectAll(props.side, rangeIds(anchorId, bookmark.id))
    else bm.paneToggle(props.side, bookmark.id)
    anchorId = bookmark.id
    return
  }
  anchorId = bookmark.id
  emit('cardOpen', bookmark)
}function rangeIds(fromId, toId) {
  const ids = filtered.value.map((b) => b.id)
  const a = Math.max(0, ids.indexOf(fromId))
  const z = Math.max(0, ids.indexOf(toId))
  const [lo, hi] = a < z ? [a, z] : [z, a]
  return ids.slice(lo, hi + 1)
}
function reorderCard(dragId, dropId) {
  const ids = filtered.value.map((b) => b.id)
  const from = ids.indexOf(dragId)
  const to = ids.indexOf(dropId)
  if (from === -1 || to === -1) return
  const next = [...ids]
  next.splice(from, 1)
  next.splice(to, 0, dragId)
  bm.reorder(next.map((id, i) => ({ id, order: i })))
}

// ---- 顶栏动作分发 ----
const ACTION_EMIT = {
  add: 'add', validateAll: 'validateAll', loadAllPreviews: 'loadAllPreviews',
  autoClassify: 'autoClassify', refreshAllFavicons: 'refreshAllFavicons',
  removeDuplicates: 'removeDuplicates', clearAll: 'clearAll',
  archiveSelected: 'archiveSelected', batchDeleteSelected: 'batchDeleteSelected',
  openEnvManager: 'openEnvManager', manageCategories: 'manageCategories', newFolder: 'newFolder',
  importHtml: 'importHtml', importCsv: 'importCsv', importPocketCsv: 'importPocketCsv',
  importJson: 'importJson', importFromBrowser: 'importFromBrowser'
}
function onToolbarAction(id, payload) {
  if (id === 'resetFilters') bm.resetPaneFilters(props.side)
  else if (id === 'exportAction') emit('exportAction', payload)
  else if (ACTION_EMIT[id]) emit(ACTION_EMIT[id], payload)
}
/** 保存为智能文件夹：条件摘要读的是「当前窗」的 pane（P0-10） */
function saveSmartFolder(side) {
  overlay.open('smartFolder', {
    side, summary: smart.summary(side), onSubmit: (name) => smart.save(side, name)
  })
}

// ---- 分类树：包一层虚拟根，让两级树有单一入口 ----
const selectedKey = computed(() => bm.selectedKeyFor(props.side) || '')
const treeNodes = computed(() => (props.side === 'right'
  ? (cats.manualTree?.value || cats.manualTree || [])
  : (cats.importedTree?.value || cats.importedTree || [])))
const treeExpandedIds = computed(() => (props.side === 'left'
  ? viewState.organizer.leftExpandedIds : viewState.organizer.rightExpandedIds))
const rootId = computed(() => 'pane-root-' + props.side)
const wrappedTreeNodes = computed(() => [{
  id: rootId.value, name: props.side === 'right' ? '我的整理' : '已导入',
  icon: props.side === 'right' ? '🗂️' : '📥', children: treeNodes.value
}])
function selectKey(key) {
  if (key === rootId.value) return toggleExpand(key)
  if (props.side === 'left') viewState.selectLeft(key)
  else viewState.selectRight(key)
  try { bm.setActiveSide(props.side) } catch { /* store 未就绪 */ }
}
function toggleExpand(id) {
  if (props.side === 'left') viewState.toggleLeftExpanded(id)
  else viewState.toggleRightExpanded(id)
}
function expandAll() {
  const ids = []
  const walk = (nodes) => { for (const n of nodes || []) { ids.push(n.id); walk(n.children) } }
  walk(treeNodes.value)
  viewState.setExpandedIds(props.side, ids)
}
/** 分类回流（导入 / 新建）后补回展开态，保证用户一眼看到完整目录 */
function ensureRootExpanded() {
  const ids = new Set(treeExpandedIds.value || [])
  const size = ids.size
  ids.add(rootId.value)
  const walk = (nodes) => { for (const n of nodes || []) { if (n && n.id) ids.add(n.id); walk(n.children) } }
  walk(treeNodes.value)
  if (ids.size !== size) viewState.setExpandedIds(props.side, [...ids])
}
watch(treeNodes, ensureRootExpanded, { immediate: true })

// ---- 顶栏文案 ----
const currentCategoryNode = computed(() => {
  const key = selectedKey.value
  if (!key || key === 'all' || key === 'unclassified' || key.startsWith('smart:')) return null
  return cats.byId[key] || null
})
const unclassifiedCount = computed(() => (props.side === 'left'
  ? (bm.bookmarks || []).filter((b) => !b.recycled && !b.archived && !b.categoryId).length : 0))
const headerSubtitle = computed(() => {
  const n = filtered.value.length
  if (currentCategoryNode.value) return `${currentCategoryNode.value.name} · 显示 ${n} 条`
  if (!selectedKey.value) return props.side === 'left' ? '未分类' : '请选择右侧文件夹'
  if (selectedKey.value === 'all') return `所有书签 · 显示 ${n} 条`
  if (selectedKey.value === 'unclassified') return `未分类 · 显示 ${n}/${unclassifiedCount.value} 条`
  if (selectedKey.value.startsWith('smart:')) return `智能文件夹 · 显示 ${n} 条`
  return `显示 ${n} 条`
})

// ---- 拖拽 / 右键菜单：抽到 composable，本组件只做装配 ----
const { listDragOver, dropDisallowed, onListDragOver, onListDragLeave, onListDrop,
  handleDropBookmark, handleDropCategory } = useDragDrop(() => props.side)
const { menu: treeMenu, items: treeMenuItems, open: openTreeMenu,
  close: closeTreeMenu, select: onMenuSelect } = useContextMenu(() => props.side, {
  selectKey,
  expandAll,
  manageCategories: () => emit('manageCategories')
})
function openSurfaceMenu(e) {
  if (e.target?.closest('[data-bookmark-card]')) return
  emit('surfaceMenu', e)
}
</script>
