<template>
  <div data-bookmark-card draggable="true"
       @dragover.prevent="onDragOver" @dragleave="onDragLeave" @drop="onDrop"
       @dragstart="onDragStart" @dragend="onDragEnd"
       @mouseenter="emit('hover', props.bm)" @mouseleave="emit('leave', props.bm)"
       @dblclick="onDblClick"
       @click="onClick"
       @contextmenu.prevent="onContext"
       :class="['group relative rounded-[var(--radius-surface)] p-3 cursor-pointer transition-all duration-150 hover:shadow-card select-none win-surface hover:border-accent/40',
                isSelected ? 'ring-2 ring-accent bg-[var(--surface-selected)]' : '',
                props.focused ? 'ring-2 ring-[var(--accent-400)]' : '',
                props.bm.status === 'dead' ? 'opacity-60' : '']">
    <!-- 置顶星标 -->
    <button draggable="false" @click.stop="emit('pin', props.bm.id)"
            class="absolute top-2.5 left-3 text-lg opacity-0 group-hover:opacity-100 transition-opacity z-10"
            :class="props.bm.pinned ? 'opacity-100' : ''"
            :title="props.bm.pinned ? '取消置顶' : '置顶'">
      {{ props.bm.pinned ? '⭐' : '☆' }}
    </button>
    <!-- 状态点 -->
    <span class="status-dot absolute top-3 right-3 ring-2 ring-[var(--surface-base)]" :class="'status-dot-' + (props.bm.status || 'unknown')"
          :title="statusText"></span>

    <!-- 网页截图缩略图 -->
    <div v-if="screenshotUrl" class="relative -mx-3 -mt-3 mb-3 h-32 overflow-hidden rounded-t-[var(--radius-surface)] bg-[var(--surface-subtle)]">
      <img :src="screenshotUrl" class="w-full h-full object-cover object-top" @error="onScreenshotError" loading="lazy" alt="" />
      <div v-if="capturing" class="absolute inset-0 flex items-center justify-center bg-[var(--surface-base)]/80">
        <span class="text-xs text-[var(--text-secondary)] animate-pulse">截图生成中…</span>
      </div>
      <!-- 删除截图（screenshot:delete，此前后端有实现但无入口） -->
      <button @click.stop="deleteShot"
              class="absolute top-1.5 right-1.5 w-6 h-6 rounded-full bg-[var(--surface-base)]/85 hover:bg-red-500 hover:text-white text-[11px] leading-none shadow-card transition"
              title="删除截图">✕</button>
    </div>

    <div class="flex items-start gap-3">
      <!-- 图标 -->
      <div :class="['rounded-xl bg-[var(--surface-base)] flex items-center justify-center shrink-0 overflow-hidden ring-1 ring-[var(--stroke-subtle)]',
                     screenshotUrl ? 'w-7 h-7' : (dense ? 'w-8 h-8' : 'w-10 h-10')]">
        <img v-if="faviconUrl" :src="faviconUrl" :class="screenshotUrl ? 'w-4 h-4 object-contain' : 'w-6 h-6 object-contain'" @error="onImgError" alt="" />
        <span v-else :class="screenshotUrl ? 'text-xs font-semibold' : 'text-lg font-semibold'"
              :style="{ color: letterColor }">{{ letter }}</span>
      </div>

      <div class="flex-1 min-w-0">
        <div class="font-medium text-sm truncate" :title="props.bm.title">{{ props.bm.title || props.bm.url }}</div>
        <div v-if="!dense" class="text-xs text-[var(--text-tertiary)] truncate" :title="props.bm.url">{{ host }}</div>
        <div v-if="props.bm.description && showRich" class="text-xs text-[var(--text-secondary)] mt-1 line-clamp-2">{{ props.bm.description }}</div>
      </div>

      <!-- 截图操作按钮 -->
      <button v-if="!screenshotUrl && !dense" @click.stop="captureShot"
              class="shrink-0 w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card transition"
              title="生成网页截图">📷</button>
      <button v-else-if="!dense" @click.stop="recaptureShot"
              class="shrink-0 w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card transition"
              title="重新截图">🔄</button>
    </div>

    <!-- 底部标签 -->
    <div v-if="showRich" class="flex items-center gap-1.5 mt-2.5 flex-wrap">
      <span v-if="cat" class="chip" :style="{ background: cat.color + '22', color: cat.color }">
        {{ cat.icon }} {{ cat.name }}
      </span>
      <span v-if="props.bm.manualSet" class="chip" title="手动分类">✋ 手动</span>
      <span v-if="props.bm.tags && props.bm.tags.length" v-for="t in props.bm.tags.slice(0,2)" :key="t" class="chip">#{{ t }}</span>
      <span v-if="geoText" class="chip" :title="geoTextFull">📍 {{ geoText }}</span>
      <span v-if="readStatusLabel" class="chip" :class="readStatusChipClass">{{ readStatusLabel }}</span>
    </div>

    <!-- 快速备注 -->
    <div class="mt-2" @click.stop @mousedown.stop @dblclick.stop @mouseup.stop
         @contextmenu.stop @keydown.stop @keyup.stop @input.stop @focus.stop>
      <div v-if="editingNotes" class="relative">
        <textarea ref="notesTextarea"
                  v-model="tempNotes"
                  @keydown.exact="onNotesKeydown"
                  @keyup.exact.stop
                  @blur="saveNotes"
                  @input="autoresize"
                  @mousedown.stop
                  @click.stop
                  @dblclick.stop
                  @contextmenu.stop
                  class="w-full text-xs bg-[var(--surface-base)] border border-[var(--stroke-strong)] rounded-[var(--radius-control)] px-2 py-1 resize-none focus:outline-none focus:ring-1 ring-accent overflow-hidden"
                  rows="1"
                  placeholder="输入备注… Shift+Enter 换行"></textarea>
      </div>
      <div v-else @click="startEditNotes"
           :title="props.bm.notes"
           class="cursor-pointer text-xs break-words whitespace-pre-wrap leading-snug max-h-16 overflow-hidden"
           :class="props.bm.notes ? 'text-[var(--text-secondary)]' : 'text-[var(--text-tertiary)] opacity-70'">
        {{ props.bm.notes ? props.bm.notes : '+ 备注' }}
      </div>
    </div>

    <!-- 悬浮操作 -->
    <div class="absolute bottom-2 right-2 flex gap-1 opacity-0 group-hover:opacity-100 transition z-30"
         @click.stop @dblclick.stop @mousedown.stop @mouseup.stop
         @contextmenu.stop @dragstart.stop @dragend.stop>
      <button draggable="false" @click.stop="toggleReadStatus"
              class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card"
              :class="currentReadStatus === 'done' ? 'chip-ok' : currentReadStatus === 'reading' ? 'chip-info' : ''"
              :title="readStatusTooltip">{{ readStatusIcon }}</button>
      <button draggable="false" @click.stop="emit('edit', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="编辑">✏️</button>
      <button draggable="false" @click.stop="emit('validate', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="重新校验">🩺</button>
      <button draggable="false" @click.stop="emit('geo', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="服务器位置">📍</button>
      <!-- 回收站/归档视图下用恢复按钮替代归档/删除 -->
      <template v-if="props.bm.recycled">
        <button draggable="false" @click.stop="emit('restore', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] chip-ok hover:bg-accent hover:text-white text-xs shadow-card" title="还原（恢复到书签列表）">↩️</button>
        <button draggable="false" @click.stop="emit('delete', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="永久删除">✕</button>
      </template>
      <template v-else-if="props.bm.archived">
        <button draggable="false" @click.stop="emit('unarchive', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] chip-ok hover:bg-accent hover:text-white text-xs shadow-card" title="还原（取消归档）">↩️</button>
        <button draggable="false" @click.stop="emit('delete', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="永久删除">✕</button>
      </template>
      <template v-else>
        <button draggable="false" @click.stop="emit('archive', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="归档">📦</button>
        <button draggable="false" @click.stop="emit('delete', props.bm)" class="w-7 h-7 rounded-[var(--radius-control)] bg-[var(--surface-hover)] hover:bg-accent hover:text-white text-xs shadow-card" title="删除">✕</button>
      </template>
    </div>
  </div>
</template>

<script setup>
import { computed, getCurrentInstance, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useCategoriesStore } from '../stores/categories.js'
import { useBookmarksStore } from '../stores/bookmarks.js'
import { useUiStore } from '../stores/ui.js'

const props = defineProps({
  bm: { type: Object, required: true },
  /** 布局模式：detail|iconS|iconM|iconL|tile|list|content —— 控制信息密度 */
  layout: { type: String, default: 'detail' },
  /** 键盘导航焦点项 */
  focused: { type: Boolean, default: false },
  /** 是否选中（未显式传入时回落到全局 activeSide 视图） */
  selected: { type: Boolean, default: undefined }
})

const emit = defineEmits([
  'open', 'click', 'toggle', 'pin', 'context', 'hover', 'leave',
  'edit', 'validate', 'geo', 'archive', 'unarchive', 'restore', 'delete',
  'reorder', 'quick-note'
])

const cats = useCategoriesStore()
const bmStore = useBookmarksStore()
const ui = useUiStore()

const faviconUrl = ref(null)
const screenshotUrl = ref(null)
const capturing = ref(false)

/** 紧凑布局（并行排列 / 列表）不再显示标签与描述 */
const dense = computed(() => props.layout === 'iconS' || props.layout === 'list')
/** 富信息布局才显示描述与标签 */
const showRich = computed(() => !dense.value)

const cat = computed(() => cats.byId[props.bm.categoryId])
const host = computed(() => { try { return new URL(props.bm.url).hostname } catch { return props.bm.url } })
const letter = computed(() => (props.bm.title || host.value || '?').charAt(0).toUpperCase())
const letterColor = computed(() => cat.value?.color || 'var(--text-secondary)')

const isSelected = computed(() => (props.selected === undefined ? bmStore.isSelected(props.bm.id) : props.selected))

const statusText = computed(() => ({
  ok: '正常', redirect: '跳转', warn: '异常', dead: '失效', unknown: '未检查'
}[props.bm.status || 'unknown']))

const geoText = computed(() => {
  const g = props.bm.geo
  if (!g || g.error) return ''
  return [g.country, g.city].filter(Boolean).join(' ')
})
const geoTextFull = computed(() => {
  const g = props.bm.geo
  if (!g) return '点击查询服务器位置'
  if (g.error) return '查询失败：' + g.error
  return [g.country, g.region, g.city, g.isp && ('服务商: ' + g.isp), g.asn && ('ASN: ' + g.asn), '(' + (g.source === 'offline' ? '离线' : g.source === 'online' ? '在线兜底' : '未知') + ')'].filter(Boolean).join(' / ')
})

async function loadFavicon() {
  faviconUrl.value = props.bm.favicon ? await ui.getFavicon(props.bm.favicon) : null
}
watch(() => props.bm.favicon, loadFavicon, { immediate: true })

async function loadScreenshot() {
  screenshotUrl.value = props.bm.screenshot ? await ui.getScreenshot(props.bm.url) : null
}
watch(() => props.bm.screenshot, loadScreenshot, { immediate: true })

async function captureShot() {
  capturing.value = true
  try {
    const result = await ui.captureScreenshot(props.bm.url)
    if (result.ok) {
      bmStore.update(props.bm.id, { screenshot: result.file }).catch(() => {})
      await loadScreenshot()
    }
  } catch { /* ignore */ }
  capturing.value = false
}

async function recaptureShot() {
  ui.clearScreenshot(props.bm.url)
  await captureShot()
}

/** 删除本条书签的网页截图（磁盘文件 + 缓存 + 书签字段） */
async function deleteShot() {
  try {
    await window.api.invoke('screenshot:delete', props.bm.url)
  } catch { /* 后端失败也要清掉本地展示 */ }
  ui.clearScreenshot(props.bm.url)
  screenshotUrl.value = null
  await bmStore.update(props.bm.id, { screenshot: '' }).catch(() => {})
}

function onScreenshotError() {
  screenshotUrl.value = null
}

/** 自动补全服务器位置（不直接改 props，走 store 更新） */
async function autoGeoLookup() {
  if (props.bm.geo) return
  try {
    const r = await window.api.invoke('geo:lookup', props.bm.url)
    if (r && !r.error) bmStore.update(props.bm.id, { geo: r }).catch(() => {})
  } catch { /* 静默失败 */ }
}
autoGeoLookup()

function onImgError() { faviconUrl.value = null }

function onDragStart(e) {
  window.__dragBookmarkId = props.bm.id
  e.dataTransfer.effectAllowed = 'move'
  e.dataTransfer.setData('text/bookmark-id', props.bm.id)
  e.dataTransfer.setData('text/plain', `bookmark:${props.bm.id}:${props.bm.categoryId || ''}`)
}
function onDragOver(e) { e.preventDefault(); e.dataTransfer.dropEffect = 'move' }
function onDragLeave() { /* 由 BookmarkGrid / 父层决定是否高亮，此处无需透出 */ }
function onDrop(e) {
  e.preventDefault()
  const draggedId = window.__dragBookmarkId
  window.__dragBookmarkId = null
  if (draggedId && draggedId !== props.bm.id) {
    emit('reorder', { dragId: draggedId, dropId: props.bm.id, position: 'before' })
  }
}
function onDragEnd() { window.__dragBookmarkId = null }

function onDblClick(e) {
  // 双击：内部预览；Ctrl/Cmd+双击：外部浏览器
  e.preventDefault()
  if (e && (e.ctrlKey || e.metaKey)) {
    bmStore.recordOpen(props.bm.id)
    window.api.invoke('browser:open', props.bm.url)
    return
  }
  bmStore.recordOpen(props.bm.id)
  emit('open', props.bm)
}

const instance = getCurrentInstance()

/**
 * 父层是否已注册某事件监听（用于给未提供 handler 的使用方兜底）。
 * @param {string} name
 * @returns {boolean}
 */
function hasListener(name) {
  const nodeProps = instance?.vnode?.props || {}
  const handlerKey = 'on' + name.charAt(0).toUpperCase() + name.slice(1)
  return typeof nodeProps[handlerKey] === 'function'
}

function onClick(e) {
  // 把原始修饰键状态交给父层处理（Ctrl 加选 / Shift 范围选 / 普通点击打开详情）
  if (hasListener('click')) {
    emit('click', { bm: props.bm, ctrl: e.ctrlKey, shift: e.shiftKey, meta: e.metaKey })
    return
  }
  // 兜底（未被编排层接管时）：保留旧的 Ctrl 切换 / Shift 范围选行为
  if (e && (e.ctrlKey || e.metaKey)) {
    bmStore.toggleSelect(props.bm.id)
    return
  }
  if (e && e.shiftKey) {
    const all = bmStore.bookmarks.filter((b) => !b.recycled && !b.archived).map((b) => b.id)
    const last = bmStore.__lastClickedId || props.bm.id
    const a = all.indexOf(last)
    const b = all.indexOf(props.bm.id)
    if (a !== -1 && b !== -1) {
      const [lo, hi] = a < b ? [a, b] : [b, a]
      const next = new Set(bmStore.selected)
      for (let i = lo; i <= hi; i += 1) next.add(all[i])
      bmStore.selected = next
    }
    bmStore.__lastClickedId = props.bm.id
  }
}

function onContext(e) {
  emit('context', props.bm, e)
}

// ---- 阅读状态 ----
const READ_STATUS_CYCLE = ['unread', 'reading', 'done']
const currentReadStatus = computed(() => props.bm.readStatus || 'unread')
const readStatusIcon = computed(() => {
  const s = currentReadStatus.value
  if (s === 'done') return '✅'
  return '📖'
})
const readStatusTooltip = computed(() => {
  const s = currentReadStatus.value
  if (s === 'done') return '已读（点击切换为未读）'
  if (s === 'reading') return '在读（点击切换为已读）'
  return '想读（点击切换为在读）'
})
const readStatusLabel = computed(() => {
  const s = currentReadStatus.value
  if (s === 'done') return '已读'
  if (s === 'reading') return '在读'
  return ''
})
const readStatusChipClass = computed(() => {
  const s = currentReadStatus.value
  if (s === 'done') return 'chip-ok'
  if (s === 'reading') return 'chip-info'
  return ''
})
function toggleReadStatus() {
  const idx = READ_STATUS_CYCLE.indexOf(currentReadStatus.value)
  bmStore.setReadStatus(props.bm.id, READ_STATUS_CYCLE[(idx + 1) % READ_STATUS_CYCLE.length])
}

// ---- 快速备注 ----
const editingNotes = ref(false)
const tempNotes = ref('')
const notesTextarea = ref(null)

function startEditNotes() {
  editingNotes.value = true
  tempNotes.value = props.bm.notes || ''
  nextTick(() => {
    autoresize()
    notesTextarea.value?.focus()
    if (notesTextarea.value) notesTextarea.value.selectionStart = notesTextarea.value.selectionEnd = notesTextarea.value.value.length
  })
}

function onNotesKeydown(e) {
  if (e.key === 'Escape') {
    editingNotes.value = false
    e.preventDefault()
    e.stopPropagation()
    return
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    saveNotes()
    e.preventDefault()
    e.stopPropagation()
  }
}

function autoresize() {
  const ta = notesTextarea.value
  if (!ta) return
  ta.style.height = 'auto'
  ta.style.height = Math.min(ta.scrollHeight, 160) + 'px'
}

function saveNotes() {
  if (!editingNotes.value) return
  editingNotes.value = false
  const newNotes = tempNotes.value.trim()
  if (newNotes !== (props.bm.notes || '')) {
    emit('quick-note', { id: props.bm.id, notes: newNotes })
  }
}

function onFaviconUpdated(e) {
  if (e.detail.id === props.bm.id) {
    bmStore.update(props.bm.id, { favicon: e.detail.favicon }).catch(() => {})
    ui.clearFavicon(e.detail.favicon)
    loadFavicon()
  }
}
function onScreenshotUpdated(e) {
  if (e.detail.id === props.bm.id) {
    bmStore.update(props.bm.id, { screenshot: e.detail.screenshot }).catch(() => {})
    ui.clearScreenshot(props.bm.url)
    loadScreenshot()
  }
}
onMounted(() => {
  window.addEventListener('favicon-updated', onFaviconUpdated)
  window.addEventListener('screenshot-updated', onScreenshotUpdated)
})
onUnmounted(() => {
  window.removeEventListener('favicon-updated', onFaviconUpdated)
  window.removeEventListener('screenshot-updated', onScreenshotUpdated)
})
</script>

<style scoped>
.line-clamp-2 {
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
</style>
