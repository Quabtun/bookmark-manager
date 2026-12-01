<template>
  <div class="wb-content-head">
    <header class="wb-toolbar">
      <div class="wb-toolbar__title">
        <span class="wb-toolbar__scope">{{ scopeLabel }}</span>
        <span class="wb-toolbar__count">{{ wb.visible.length }}</span>
      </div>

      <div class="wb-toolbar__right">
        <!-- 回收站专属：全部还原 / 清空回收站 -->
        <template v-if="wb.collection === 'recycled'">
          <button class="btn text-xs" @click="restoreAllRecycled">
            <FluentIcon name="refresh" :size="13" /> 全部还原
          </button>
          <button class="btn btn-danger text-xs" @click="emptyRecycleBin">
            <FluentIcon name="trash" :size="13" /> 清空回收站
          </button>
        </template>

        <!-- 潜在重复：一键清理 -->
        <button v-if="wb.collection === 'duplicates'" class="btn-accent text-xs" @click="emit('action', 'removeDuplicates')">
          <FluentIcon name="filter" :size="13" /> 一键清理重复项
        </button>

        <!-- 失效异常：一键清理已确认失效（可随时从回收站还原） -->
        <button
          v-if="wb.collection === 'dead' && confirmedDeadIds.length"
          class="btn text-xs"
          :title="`把 ${confirmedDeadIds.length} 条已确认失效的链接移入回收站`"
          @click="cleanDeadLinks"
        >
          <FluentIcon name="trash" :size="13" /> 一键清理失效（{{ confirmedDeadIds.length }}）
        </button>

        <!-- 全选当前视图：方便不用快捷键的用户一键进入多选 -->
        <button
          class="wb-filter-btn"
          :data-active="wb.selectedIds.size > 0"
          :title="allSelected ? '取消全选' : '全选当前视图 (Ctrl+A)'"
          @click="toggleSelectAll"
        >
          <FluentIcon name="check" :size="14" />
          <span>全选</span>
          <span v-if="wb.selectedIds.size" class="wb-filter-btn__count">{{ wb.selectedIds.size }}</span>
        </button>

        <!-- 安全风险：有风险时复扫，无风险时直接全库扫描（绝不静默失活） -->
        <button v-if="wb.collection === 'risky'" class="btn-accent text-xs" @click="emit('action', 'securityScanRisky')">
          <FluentIcon name="shield" :size="13" />
          {{ wb.visible.length ? '一键复扫风险链接' : '开始全库安全扫描' }}
        </button>

        <!-- 标签布尔矩阵入口 -->
        <button
          class="wb-filter-btn"
          :data-active="filterCount > 0 || tagOpen"
          title="标签筛选矩阵"
          @click.stop="toggleTag"
        >
          <FluentIcon name="filter" :size="14" />
          <span>标签</span>
          <span v-if="filterCount" class="wb-filter-btn__count">{{ filterCount }}</span>
        </button>

        <select class="wb-select" :value="sortValue" title="排序方式" @change="onSortChange">
          <option value="addedAt-desc">最近添加</option>
          <option value="addedAt-asc">最早添加</option>
          <option value="title-asc">标题 A→Z</option>
          <option value="title-desc">标题 Z→A</option>
          <option value="domain-asc">域名 A→Z</option>
          <option value="status-asc">健康优先</option>
          <option value="frequency-desc">常用优先</option>
        </select>

        <div class="wb-segment" role="group" aria-label="布局切换">
          <button
            v-for="item in LAYOUTS"
            :key="item.id"
            class="wb-segment__btn"
            :data-active="wb.layout === item.id"
            :title="item.label"
            @click="wb.setLayout(item.id)"
          >
            <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.3">
              <template v-if="item.id === 'list'">
                <circle cx="2.5" cy="4" r="1" fill="currentColor" stroke="none" />
                <circle cx="2.5" cy="8" r="1" fill="currentColor" stroke="none" />
                <circle cx="2.5" cy="12" r="1" fill="currentColor" stroke="none" />
                <path d="M5.5 4h8M5.5 8h8M5.5 12h8" stroke-linecap="round" />
              </template>
              <template v-else-if="item.id === 'grid'">
                <rect x="2" y="2" width="5" height="5" rx="1" />
                <rect x="9" y="2" width="5" height="5" rx="1" />
                <rect x="2" y="9" width="5" height="5" rx="1" />
                <rect x="9" y="9" width="5" height="5" rx="1" />
              </template>
              <template v-else>
                <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
                <path d="M2 6h12M2 9.5h12M7 6v7.5" />
              </template>
            </svg>
          </button>
        </div>

        <div class="wb-menu">
          <button class="wb-icon-btn" title="更多操作" @click.stop="toggleMenu">
            <FluentIcon name="more" :size="15" />
          </button>
          <Transition name="wb-pop">
            <div v-if="menuOpen" class="wb-menu__panel" @click.stop>
              <button
                v-for="item in MENU_ITEMS"
                :key="item.id"
                class="wb-menu__item"
                :class="{ 'is-separator': item.separator }"
                :disabled="item.separator || (previewing && IMPORT_IDS.has(item.id))"
                @click="run(item)"
              >
                <FluentIcon v-if="item.icon" :name="item.icon" :size="14" />
                <span>{{ previewing && IMPORT_IDS.has(item.id) ? '解析中…' : item.label }}</span>
              </button>
            </div>
          </Transition>
        </div>

        <button
          class="wb-icon-btn"
          :data-active="wb.inspectorOpen"
          title="详情面板 (Space)"
          @click="wb.inspectorOpen = !wb.inspectorOpen"
        >
          <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.3">
            <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
            <path d="M10 2.5v11" />
          </svg>
        </button>
      </div>

      <!-- 标签矩阵浮层 -->
      <Transition name="wb-pop">
        <div v-if="tagOpen" class="wb-menu__panel wb-tag-matrix" @click.stop>
        <div class="wb-tag-matrix__head">
          <span>标签矩阵</span>
          <button
            class="wb-tag-matrix__mode"
            :title="wb.tagMode === 'and' ? '切换为 OR（任一命中）' : '切换为 AND（全部命中）'"
            @click="wb.tagMode = wb.tagMode === 'and' ? 'or' : 'and'"
          >{{ wb.tagMode === 'and' ? 'AND' : 'OR' }}</button>
          <button v-if="filterCount" class="wb-inspector__link" @click="wb.clearTagFilter()">清空</button>
        </div>
        <div class="wb-tag-matrix__hint">点击标签包含；点击右侧「−」排除</div>
        <div class="wb-tag-matrix__list">
          <div v-for="item in bm.allTags.slice(0, 60)" :key="item.tag" class="wb-tag-matrix__row">
            <button
              class="wb-tag-matrix__tag"
              :data-state="stateOf(item.tag)"
              @click="wb.toggleIncludeTag(item.tag)"
            >
              <span class="truncate">#{{ item.tag }}</span>
              <span class="wb-tag-matrix__count">{{ item.count }}</span>
            </button>
            <button
              class="wb-tag-matrix__exclude"
              :data-active="wb.excludeTags.includes(item.tag)"
              title="排除该标签"
              @click="wb.toggleExcludeTag(item.tag)"
            >−</button>
          </div>
          <div v-if="!bm.allTags.length" class="wb-tag-matrix__empty">还没有标签</div>
        </div>
        </div>
      </Transition>
    </header>

    <!-- 失效异常：细分筛选 + 联网深度复核（可反复执行，不受冷却拦截） -->
    <div v-if="wb.collection === 'dead'" class="wb-status-bar">
      <div class="wb-status-bar__tabs" role="group" aria-label="失效细分">
        <button
          v-for="item in DEAD_SUB_FILTERS"
          :key="item.id"
          class="wb-status-bar__tab"
          :data-active="wb.deadSubFilter === item.id"
          @click="wb.setDeadSubFilter(item.id)"
        >
          {{ item.label }}
          <span class="wb-status-bar__count">{{ deadSubCount(item.id) }}</span>
        </button>
      </div>
      <button class="btn-accent text-xs" :disabled="!wb.visible.length" @click="emit('action', 'diagnoseVisible')">
        <FluentIcon name="refresh" :size="13" /> 联网复核（判迁移/关闭）
      </button>
    </div>

    <!-- 需代理访问：批量复测 + 代理设置快捷入口 -->
    <div v-if="wb.collection === 'proxy'" class="wb-status-bar">
      <span class="wb-status-bar__hint">
        <FluentIcon name="globe" :size="13" />
        这些站点直连受阻，需要代理才能访问，不属于失效链接
      </span>
      <div class="wb-status-bar__actions">
        <button class="btn-accent text-xs" :disabled="!wb.visible.length" @click="emit('action', 'diagnoseVisible')">
          <FluentIcon name="refresh" :size="13" /> 用代理批量复测
        </button>
        <button class="btn text-xs" @click="emit('action', 'openProxySettings')">
          <FluentIcon name="settings" :size="13" /> 代理设置
        </button>
      </div>
    </div>

    <!-- 本地服务：一键重新探活（运行中 / 未启动 一目了然） -->
    <div v-if="wb.collection === 'local'" class="wb-status-bar">
      <span class="wb-status-bar__hint">
        <FluentIcon name="home" :size="13" />
        本地 / 内网服务探活结果，未启动不计入失效
      </span>
      <button class="btn-accent text-xs" :disabled="!wb.visible.length" @click="emit('action', 'probeLocal')">
        <FluentIcon name="refresh" :size="13" /> 重新探活本地服务
      </button>
    </div>

    <!-- 当前筛选条件胶囊 -->
    <TransitionGroup v-if="filterCount" name="wb-chip" tag="div" class="wb-filter-chips">
      <span
        v-for="tag in wb.includeTags"
        :key="'in-' + tag"
        class="wb-filter-chip"
        :data-kind="wb.tagMode"
        @click="wb.toggleIncludeTag(tag)"
      >
        {{ wb.tagMode === 'and' ? '且' : '或' }} #{{ tag }}
        <FluentIcon name="close" :size="10" />
      </span>
      <span
        v-for="tag in wb.excludeTags"
        :key="'out-' + tag"
        class="wb-filter-chip wb-filter-chip--exclude"
        @click="wb.toggleExcludeTag(tag)"
      >
        非 #{{ tag }}
        <FluentIcon name="close" :size="10" />
      </span>
      <button key="clear" class="wb-filter-chips__clear" @click="wb.clearTagFilter()">清空筛选</button>
    </TransitionGroup>
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useWorkbenchStore, DEAD_SUB_FILTERS } from '../../stores/workbench.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useCategoriesStore } from '../../stores/categories.js'
import { useConfirm } from '../../composables/useConfirm.js'
import { useImportWizard } from '../../composables/useImportWizard.js'

const emit = defineEmits(['action'])
const wb = useWorkbenchStore()
const bm = useBookmarksStore()
const cats = useCategoriesStore()
const confirmAction = useConfirm()
const importWizard = useImportWizard()

/** 解析期间禁用导入入口，防止连点重复解析大文件 */
const previewing = computed(() => importWizard.previewing.value)
const IMPORT_IDS = new Set(['importBrowser', 'importHtml', 'importJson', 'importCsv', 'importArchive', 'batchAddUrls'])

const LAYOUTS = [
  { id: 'list', label: '紧凑列表' },
  { id: 'grid', label: '网格卡片' },
  { id: 'table', label: '详细表格' }
]

const MENU_ITEMS = [
  { id: 'importBrowser', label: '从本机浏览器一键导入…', icon: 'globe' },
  { id: 'importHtml', label: '导入浏览器书签', icon: 'download' },
  { id: 'importJson', label: '导入 JSON 备份', icon: 'download' },
  { id: 'importCsv', label: '导入 CSV / Pocket', icon: 'download' },
  { id: 'importArchive', label: '导入加密归档', icon: 'download' },
  { id: 'batchAddUrls', label: '批量粘贴 URL', icon: 'plus' },
  { separator: true, id: 'sep-import' },
  { id: 'exportBrowser', label: '导出到常用浏览器（防重复）…', icon: 'globe' },
  { id: 'exportDialog', label: '自定义导出…', icon: 'upload' },
  { id: 'exportHtml', label: '导出浏览器书签', icon: 'upload' },
  { id: 'exportJson', label: '导出 JSON 备份', icon: 'upload' },
  { id: 'exportCsv', label: '导出 CSV', icon: 'upload' },
  { id: 'exportMarkdown', label: '导出 Markdown', icon: 'upload' },
  { id: 'exportArchive', label: '导出加密归档', icon: 'upload' },
  { separator: true, id: 'sep1' },
  { id: 'autoClassify', label: '自动分类', icon: 'sparkle' },
  { id: 'snapshots', label: '分类快照', icon: 'camera' },
  { id: 'refreshFavicons', label: '刷新全部图标', icon: 'globe' },
  { id: 'inspectAll', label: '全维站点体检', icon: 'refresh' },
  { id: 'diagnoseAll', label: '联网诊断失效链接', icon: 'warning' },
  { id: 'securityScanAll', label: '批量安全扫描', icon: 'shield' },
  { id: 'fetchPreviews', label: '抓取全部预览', icon: 'camera' },
  { id: 'resolveGeoAll', label: '解析全部位置', icon: 'globe' },
  { id: 'removeDuplicates', label: '清理重复项', icon: 'filter' },
  { separator: true, id: 'sep2' },
  { id: 'manageCategories', label: '分类管理', icon: 'folder' },
  { id: 'manageTags', label: '标签管理', icon: 'filter' }
]

const focused = ref(false)
const menuOpen = ref(false)
const tagOpen = ref(false)

const filterCount = computed(() => wb.includeTags.length + wb.excludeTags.length)

/** 已确认失效（status === 'dead'）的可见书签：一键清理只动这些确定的死链 */
const confirmedDeadIds = computed(() =>
  wb.collection === 'dead'
    ? wb.visible.filter((item) => item.status === 'dead' && !item.recycled).map((item) => item.id)
    : []
)

const allSelected = computed(
  () => wb.visible.length > 0 && wb.visible.every((item) => wb.selectedIds.has(item.id))
)

/** 全选 / 取消全选切换：与 Ctrl+A 走同一份逻辑 */
function toggleSelectAll() {
  if (allSelected.value) wb.clearSelection()
  else wb.selectAll()
}

/** 一键清理失效：移到回收站，可随时还原 */
function cleanDeadLinks() {
  const ids = confirmedDeadIds.value
  if (!ids.length) return
  confirmAction(
    `将 ${ids.length} 条已确认失效的链接移入回收站？\n\n这些书签可随时从回收站还原。`,
    async () => {
      await bm.removeBatch(ids)
      wb.clearSelection()
      window.$toast?.(`已移入回收站 ${ids.length} 条失效链接（按 Ctrl+Z 撤销）`, 'info')
    },
    { title: '清理失效链接', confirmText: '移入回收站' }
  )
}

const scopeLabel = computed(() => {
  if (wb.categoryId) return cats.byId[wb.categoryId]?.name || '文件夹'
  const map = {
    unclassified: '未分类',
    starred: '星标置顶',
    reading: '稍后阅读',
    duplicates: '潜在重复',
    local: '本地服务',
    proxy: '需代理访问',
    dead: '失效与异常',
    risky: '安全风险',
    recycled: '回收站',
    archived: '归档'
  }
  return map[wb.collection] || '全部书签'
})

/** 失效细分计数：与侧栏 counts 同源，保证筛选条上的数字永远一致 */
function deadSubCount(id) {
  if (id === 'migrated') return wb.counts.deadMigrated
  if (id === 'warn') return wb.counts.deadWarn
  if (id === 'closed') return wb.counts.deadClosed
  return wb.counts.dead
}

const sortValue = computed({
  get: () => `${wb.sortBy}-${wb.sortOrder}`,
  set: (value) => {
    const [field, order] = String(value).split('-')
    wb.setSort(field, order)
  }
})

function onSortChange(event) {
  sortValue.value = event.target.value
}

function stateOf(tag) {
  if (wb.includeTags.includes(tag)) return 'include'
  if (wb.excludeTags.includes(tag)) return 'exclude'
  return 'off'
}

function run(item) {
  if (item.separator) return
  menuOpen.value = false
  emit('action', item.id)
}

/** 回收站：全部还原（可逆，仍走应用内确认） */
function restoreAllRecycled() {
  const ids = bm.bookmarks.filter((b) => b.recycled).map((b) => b.id)
  if (!ids.length) {
    window.$toast?.('回收站为空', 'info')
    return
  }
  confirmAction(
    `还原回收站中的 ${ids.length} 条书签？`,
    async () => {
      // 单次批量还原：逐条 update 在回收站较大时会明显卡顿
      let r = null
      try {
        r = await window.api.invoke('bm:restoreBatch', ids)
      } catch (err) {
        // 通道不可用 / 后端异常时必须给出反馈，不能静默失败
        window.$toast?.(`还原失败: ${err?.message || err}`, 'error')
        return
      }
      if (r && r.error) {
        window.$toast?.(`还原失败: ${r.error}`, 'error')
        return
      }
      const set = new Set(ids)
      bm.bookmarks = bm.bookmarks.map((b) => (set.has(b.id) ? { ...b, recycled: false, recycledAt: null } : b))
      wb.clearSelection()
      window.$toast?.(`已还原 ${ids.length} 条书签`, 'success')
    },
    { title: '全部还原', confirmText: '还原', danger: false }
  )
}

/** 回收站：清空（永久删除，必须应用内确认） */
function emptyRecycleBin() {
  const count = bm.recycledCount
  if (!count) {
    window.$toast?.('回收站为空', 'info')
    return
  }
  confirmAction(
    `清空回收站将永久删除 ${count} 条书签。\n\n此操作不可恢复！`,
    async () => {
      const ok = await bm.emptyRecycleBin()
      if (ok) {
        wb.clearSelection()
        window.$toast?.(`已清空回收站（${count} 条）`, 'info')
      }
    },
    { title: '清空回收站', confirmText: '永久删除' }
  )
}

function onDocumentClick() {
  menuOpen.value = false
  tagOpen.value = false
}

/** 两个工具栏浮层互斥，杜绝同时打开重叠 */
function toggleMenu() {
  menuOpen.value = !menuOpen.value
  if (menuOpen.value) tagOpen.value = false
}

function toggleTag() {
  tagOpen.value = !tagOpen.value
  if (tagOpen.value) menuOpen.value = false
}

onMounted(() => document.addEventListener('click', onDocumentClick))
onUnmounted(() => document.removeEventListener('click', onDocumentClick))
</script>
