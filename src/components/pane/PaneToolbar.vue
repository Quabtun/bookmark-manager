<template>
  <header class="shrink-0 border-b border-[var(--stroke-subtle)] bg-[var(--surface-subtle)] select-none"
          @click="viewState.setLastActiveSide(side)">

    <!-- 收纳态：只留标题 + 展开按钮 -->
    <div v-if="collapsed" class="flex items-center gap-2 px-3 py-1">
      <FluentIcon :name="paneIcon" :size="16" class="shrink-0 text-[var(--text-secondary)]" />
      <div class="flex-1 min-w-0">
        <div class="text-[12px] font-semibold truncate">{{ paneName }}</div>
        <div class="text-[10px] text-[var(--text-tertiary)] truncate">{{ subtitle }}</div>
      </div>
      <button type="button" class="icon-button" title="展开功能栏" @click.stop="collapsed = false">
        <FluentIcon name="chevronDown" :size="14" />
      </button>
    </div>

    <template v-else>
      <!-- 第一行：窗标题 + 窗口级操作 -->
      <div class="flex items-center gap-1.5 px-3 py-2 flex-wrap" @dblclick.stop="collapsed = true">
        <FluentIcon :name="paneIcon" :size="17" class="shrink-0 text-accent" />
        <div class="leading-tight shrink-0 min-w-0">
          <div class="text-[13px] font-semibold truncate">{{ paneName }}</div>
          <div class="text-[10px] text-[var(--text-tertiary)] truncate">{{ subtitle }}</div>
        </div>

        <!-- 左窗专属：导入 / 批量选择 / 整理工具 -->
        <template v-if="side === 'left'">
          <ToolbarMenuButton label="导入" icon="download" caption="导入书签" accent
                             :items="importItems" @select="onImport" />
          <template v-if="selectedSize > 0">
            <button type="button" class="chip-accent text-[10px] py-0"
                    :title="'删除选中的 ' + selectedSize + ' 个书签'"
                    @click.stop="emit('action', 'batchDeleteSelected')">
              <FluentIcon name="trash" :size="12" /> 删除选中 ({{ selectedSize }})
            </button>
            <button type="button" class="icon-button" style="width:24px;height:24px" title="清除选择" @click.stop="clearSelection">
              <FluentIcon name="close" :size="12" />
            </button>
          </template>
          <button v-if="selectedKey !== 'all' && selectedKey !== 'unclassified'"
                  type="button" class="btn-ghost text-[10px] py-0"
                  @click.stop="selectKey('unclassified')">返回未分类</button>
          <span v-if="previewCacheMb !== null"
                class="inline-flex items-center gap-1 text-[10px] px-2 py-0.5 text-[var(--text-tertiary)]"
                title="预览图缓存占用">
            <FluentIcon name="camera" :size="12" /> {{ previewCacheMb }} / {{ previewCacheLimitMb }} MB
          </span>
          <button type="button" class="icon-button" style="width:24px;height:24px"
                  :title="allSelected ? '取消全选' : '全选当前可见书签 (' + total + ')'"
                  @click.stop="toggleSelectAll">
            <FluentIcon name="check" :size="13" />
          </button>
          <button type="button" class="icon-button" style="width:24px;height:24px" title="自动分类" @click.stop="emit('action', 'autoClassify')">
            <FluentIcon name="sparkle" :size="13" />
          </button>
          <button type="button" class="icon-button" style="width:24px;height:24px" title="刷新全部图标" @click.stop="emit('action', 'refreshAllFavicons')">
            <FluentIcon name="refresh" :size="13" />
          </button>
          <button type="button" class="icon-button" style="width:24px;height:24px" title="去重" @click.stop="emit('action', 'removeDuplicates')">
            <FluentIcon name="copy" :size="13" />
          </button>
          <button type="button" class="icon-button" style="width:24px;height:24px" title="清空" @click.stop="emit('action', 'clearAll')">
            <FluentIcon name="trash" :size="13" class="text-[var(--status-dead)]" />
          </button>
        </template>

        <!-- 右窗专属：环境 / 导出 / 智能夹 -->
        <template v-else>
          <button type="button" class="btn-ghost text-[11px] py-0" title="分类环境（多套分类方案）"
                  @click.stop="emit('action', 'openEnvManager')">
            <FluentIcon name="globe" :size="13" /> 环境
          </button>
          <ToolbarMenuButton label="导出" icon="upload" caption="导出" :items="exportItems" @select="onExport" />
          <SmartFolderMenu :side="side" @save="(s) => emit('save-smart-folder', s)"
                           @apply="(s, id) => emit('apply-smart-folder', s, id)"
                           @remove="(id) => emit('remove-smart-folder', id)" />
        </template>

        <ToolbarMenuButton :label="displayLabel" :icon="displayIcon" caption="显示方式"
                           align="right" :items="DISPLAY_MODES" @select="onDisplay" />
        <button type="button" class="icon-button" style="width:24px;height:24px" title="收起功能栏 (向上折叠)" @click.stop="collapsed = true">
          <FluentIcon name="chevronDown" :size="13" style="transform: rotate(180deg)" />
        </button>
      </div>

      <!-- 第二行：筛选行（专注模式下除搜索框外整体隐藏） -->
      <div class="flex items-center gap-1.5 px-3 pb-2 flex-wrap" @click.stop>
        <div class="relative flex-1 min-w-[140px] max-w-md">
          <FluentIcon name="search" :size="13" class="absolute left-2 top-1/2 -translate-y-1/2 text-[var(--text-tertiary)]" />
          <input v-model="searchQuery" class="input pl-7 text-xs py-0.5" placeholder="搜索此窗书签…"
                 @focus="onSearchFocus" @blur="onSearchBlur" @input="emit('search-input', $event.target.value)" />
          <div v-if="showSuggestions"
               class="absolute top-full left-0 right-0 mt-1 win-surface shadow-glass py-1 z-50 max-h-48 overflow-y-auto">
            <button v-for="q in suggestions" :key="q" type="button" class="menu-item"
                    @mousedown.prevent="applySuggestion(q)">
              <FluentIcon name="search" :size="12" class="text-[var(--text-tertiary)]" />
              <span class="truncate">{{ q }}</span>
            </button>
          </div>
        </div>

        <select v-model="statusFilter" class="input w-auto text-xs py-0.5 pane-toolbar-secondary" title="校验状态">
          <option value="all">全部状态</option>
          <option value="ok">正常</option>
          <option value="warn">异常</option>
          <option value="dead">失效</option>
          <option value="redirect">跳转</option>
          <option value="unknown">未检查</option>
        </select>

        <select v-model="readFilter" class="input w-auto text-xs py-0.5 pane-toolbar-secondary" title="阅读状态">
          <option value="">阅读状态</option>
          <option value="unread">未读</option>
          <option value="reading">在读</option>
          <option value="done">已读</option>
        </select>

        <select v-model="sortBy" class="input w-auto text-xs py-0.5 pane-toolbar-secondary" title="排序字段">
          <option v-for="o in SORT_OPTIONS" :key="o.value" :value="o.value">{{ o.label }}</option>
        </select>

        <button type="button" class="btn-ghost text-[10px] py-0 pane-toolbar-secondary"
                :title="pane.sortOrder === 'asc' ? '当前升序，点击切换为降序' : '当前降序，点击切换为升序'"
                @click.stop="toggleSortOrder">
          {{ pane.sortOrder === 'asc' ? '↑ 升序' : '↓ 降序' }}
        </button>

        <template v-if="side === 'left'">
          <button type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary" @click.stop="emit('action', 'add')">
            <FluentIcon name="plus" :size="13" /> 新建
          </button>
          <button type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary"
                  :disabled="running.validate" @click.stop="emit('action', 'validateAll')">
            <FluentIcon name="check" :size="13" /> 校验
          </button>
          <button type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary"
                  :disabled="running.preview" @click.stop="emit('action', 'loadAllPreviews')">
            <FluentIcon name="camera" :size="13" /> 预览
          </button>
          <button v-if="selectedSize > 0" type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary"
                  :title="`归档选中 ${selectedSize} 项`" @click.stop="emit('action', 'archiveSelected')">
            <FluentIcon name="archive" :size="13" /> 归档选中
          </button>
        </template>
        <template v-else>
          <button type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary"
                  @click.stop="emit('action', 'newFolder')">
            <FluentIcon name="plus" :size="13" /> 新建文件夹
          </button>
          <button type="button" class="btn-ghost text-xs py-0.5 pane-toolbar-secondary"
                  title="清空本窗筛选条件" @click.stop="emit('action', 'resetFilters')">
            <FluentIcon name="refresh" :size="13" /> 重置
          </button>
        </template>
      </div>
    </template>
  </header>
</template>

<script setup>
import { computed, ref, watch } from 'vue'
import ToolbarMenuButton from './ToolbarMenuButton.vue'
import SmartFolderMenu from '../home/SmartFolderMenu.vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useViewStateStore } from '../../stores/viewState.js'
import { DEFAULT_SORT_ORDER } from '../../utils/paneFilter.js'

const props = defineProps({
  side: { type: String, default: 'right' },
  previewCacheMb: { type: Number, default: null },
  previewCacheLimitMb: { type: Number, default: 100 },
  searchHistory: { type: Array, default: () => [] },
  showSearchSuggestions: { type: Boolean, default: false },
  running: { type: Object, default: () => ({ validate: false, preview: false }) },
  subtitle: { type: String, default: '' },
  /** 右窗当前打开的分类节点（用于「导出当前分类」菜单项） */
  categoryNode: { type: Object, default: null }
})
const emit = defineEmits([
  'action', 'search-focus', 'search-blur', 'search-input',
  'select-search-suggestion', 'save-smart-folder', 'apply-smart-folder', 'remove-smart-folder'
])

const bm = useBookmarksStore()
const viewState = useViewStateStore()

const pane = computed(() => bm.getPane(props.side))
const selectedKey = computed(() => bm.selectedKeyFor(props.side) || '')
const total = computed(() => bm.filteredFor(props.side).length)
const selectedSize = computed(() => bm.paneSize(props.side))
const paneIcon = computed(() => (props.side === 'left' ? 'inbox' : 'folder'))
const paneName = computed(() => (props.side === 'left' ? '待分类区' : '分类区'))

const HEADER_KEY = `organizer-header-collapsed-${props.side}`
const collapsed = ref(localStorage.getItem(HEADER_KEY) === '1')
watch(collapsed, (v) => localStorage.setItem(HEADER_KEY, v ? '1' : '0'))

// ---- 显示方式（持久化到 settings.organizer.paneLayout） ----
const DISPLAY_MODES = [
  { id: 'detail', key: 'detail', label: '详细信息', icon: '≡' },
  { id: 'iconS', key: 'iconS', label: '并行排列', icon: '⫶' },
  { id: 'iconM', key: 'iconM', label: '三行排列', icon: '☰' },
  { id: 'iconL', key: 'iconL', label: '四行排列', icon: '☱' },
  { id: 'tile', key: 'tile', label: '平铺', icon: '▦' },
  { id: 'list', key: 'list', label: '列表', icon: '☷' },
  { id: 'content', key: 'content', label: '内容', icon: '▤' }
]
const LEGACY_KEY = `organizer-display-mode-${props.side}`
const displayMode = computed(() => viewState.paneLayout[props.side] || 'detail')
const displayIcon = computed(() => DISPLAY_MODES.find((m) => m.key === displayMode.value)?.icon || '≡')
const displayLabel = computed(() => DISPLAY_MODES.find((m) => m.key === displayMode.value)?.label || '显示方式')

// 兼容旧版本保存在 localStorage 的显示方式
const legacyMode = localStorage.getItem(LEGACY_KEY)
if (legacyMode && DISPLAY_MODES.some((m) => m.key === legacyMode)) {
  viewState.setPaneLayout(props.side, legacyMode)
  localStorage.removeItem(LEGACY_KEY)
}

function onDisplay(id) {
  viewState.setPaneLayout(props.side, id)
}

// ---- 排序：字段下拉 + 方向按钮（白名单校验由 store 负责） ----
const SORT_OPTIONS = [
  { value: 'custom', label: '手动排序' },
  { value: 'title', label: '标题' },
  { value: 'addedAt', label: '添加时间' },
  { value: 'status', label: '校验状态' },
  { value: 'url', label: 'URL' },
  { value: 'frequency', label: '打开次数' }
]
const sortBy = computed({
  get: () => pane.value.sortBy,
  set: (v) => bm.setPaneSort(props.side, v, DEFAULT_SORT_ORDER[v] || 'desc')
})
function toggleSortOrder() {
  bm.setPaneSort(props.side, pane.value.sortBy)
}

// ---- 状态 / 阅读 / 搜索 ----
const statusFilter = computed({
  get: () => pane.value.statusFilter,
  set: (v) => { pane.value.statusFilter = v }
})
const readFilter = computed({
  get: () => pane.value.readFilter,
  set: (v) => { pane.value.readFilter = v }
})
const searchQuery = computed({
  get: () => pane.value.searchQuery || '',
  set: (v) => { pane.value.searchQuery = v }
})

// ---- 搜索建议 ----
const focused = ref(false)
const suggestions = computed(() => {
  const q = searchQuery.value.trim().toLowerCase()
  return (props.searchHistory || []).filter((h) => !q || h.toLowerCase().includes(q)).slice(0, 8)
})
const showSuggestions = computed(() => props.showSearchSuggestions && focused.value && suggestions.value.length > 0)
function onSearchFocus() {
  focused.value = true
  emit('search-focus')
}
function onSearchBlur() {
  // 延迟关闭，保证 mousedown 选中建议先执行
  setTimeout(() => { focused.value = false }, 150)
  emit('search-blur')
}
function applySuggestion(q) {
  searchQuery.value = q
  focused.value = false
  emit('select-search-suggestion', q)
}

// ---- 选择 ----
const allSelected = computed(() => total.value > 0 && selectedSize.value === total.value)
function toggleSelectAll() {
  if (selectedSize.value === total.value && total.value > 0) bm.paneClear(props.side)
  else bm.paneSelectAll(props.side, bm.filteredFor(props.side).map((b) => b.id))
}
function clearSelection() {
  bm.paneClear(props.side)
}
function selectKey(key) {
  if (props.side === 'left') viewState.selectLeft(key)
  else viewState.selectRight(key)
}

// ---- 导入菜单 ----
const detectedBrowsers = ref([])
const importItems = computed(() => {
  const list = [
    { id: 'importHtml', icon: '📄', label: '从 HTML 文件导入' },
    { id: 'importCsv', icon: '📊', label: '从 CSV 导入' },
    { id: 'importPocketCsv', icon: '🐶', label: '从 Pocket 导入' },
    { id: 'importJson', icon: '♻️', label: '导入 JSON 备份' }
  ]
  if (detectedBrowsers.value.length > 0) {
    list.push({ type: 'separator' })
    for (const b of detectedBrowsers.value) {
      list.push({ id: 'browser:' + b.browser, icon: b.icon || '🌐', label: '从 ' + b.name + ' 导入' })
    }
  }
  return list
})
function loadBrowsers() {
  if (detectedBrowsers.value.length > 0) return
  try {
    window.api.invoke('io:detectBrowsers').then((r) => {
      if (Array.isArray(r)) detectedBrowsers.value = r
    }).catch(() => {})
  } catch { /* api 未就绪 */ }
}
loadBrowsers()
function onImport(id) {
  if (id.startsWith('browser:')) {
    const b = detectedBrowsers.value.find((x) => x.browser === id.slice(8))
    if (b) emit('action', 'importFromBrowser', b)
    return
  }
  emit('action', id)
}

// ---- 导出菜单 ----
const exportItems = computed(() => {
  const list = []
  if (props.categoryNode) {
    list.push({ id: 'exportCategory', icon: '📁', label: `导出「${props.categoryNode.name}」` })
    list.push({ type: 'separator' })
  }
  list.push(
    { id: 'exportHtml', icon: '📤', label: '导出 Chrome 书签' },
    { id: 'exportStyledHtml', icon: '🌐', label: '导出为网页' },
    { id: 'exportMarkdown', icon: '📝', label: '导出为 Markdown' },
    { id: 'exportJson', icon: '💾', label: '导出 JSON 备份' }
  )
  return list
})

/**
 * 导出「当前分类」走本地 IPC 直接下载文件（P0-11）；
 * 其余导出动作透传给上层（HomeView 的 useExport）。
 * @param {string} id
 */
async function onExport(id) {
  if (id !== 'exportCategory') {
    emit('action', 'exportAction', id)
    return
  }
  const node = props.categoryNode
  if (!node) return
  try {
    const r = await window.api.invoke('io:exportCategory', node.id)
    if (r && r.exported && window.$toast) window.$toast(`已导出「${node.name}」(${r.count} 个书签)`, 'success')
    else if (r && !r.canceled && window.$toast) window.$toast('导出失败：' + (r.error || ''), 'warn')
  } catch (e) {
    if (window.$toast) window.$toast('导出失败：' + (e.message || e), 'error')
  }
}
</script>
