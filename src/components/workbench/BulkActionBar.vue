<template>
  <transition name="wb-rise">
    <div v-if="count >= 1" class="wb-bulk">
      <span class="wb-bulk__count">已选 {{ count }} 条</span>
      <button class="wb-bulk__link" title="全选当前视图 (Ctrl+A)" @click="wb.selectAll()">全选</button>
      <button class="wb-bulk__link" title="反选当前视图" @click="invertSelection">反选</button>
      <span class="wb-bulk__divider"></span>

      <!-- 回收站视图：批量还原走单次 IPC -->
      <button v-if="isRecycled" class="wb-bulk__btn" @click="restoreSelected">
        <FluentIcon name="refresh" :size="13" /> 还原选中
      </button>
      <!-- 归档视图：主动作切换为取消归档 -->
      <button v-else-if="isArchived" class="wb-bulk__btn" @click="wb.unarchiveSelected()">
        <FluentIcon name="inbox" :size="13" /> 取消归档
      </button>
      <button v-else class="wb-bulk__btn" @click="wb.archiveSelected()">
        <FluentIcon name="archive" :size="13" /> 归档
      </button>

      <div v-if="!isRecycled" class="wb-bulk__move">
        <CategorySelect model-value="" placeholder="移动到分类…" @update:model-value="moveTo" />
      </div>
      <button v-if="!isRecycled" class="wb-bulk__btn" @click="addTag">
        <FluentIcon name="filter" :size="13" /> 标签
      </button>
      <button v-if="!isRecycled" class="wb-bulk__btn" @click="scanSelected">
        <FluentIcon name="shield" :size="13" /> 安全扫描
      </button>
      <button class="wb-bulk__btn" @click="exportSelected">
        <FluentIcon name="download" :size="13" /> 导出
      </button>
      <button class="wb-bulk__btn wb-bulk__btn--danger" @click="removeSelected">
        <FluentIcon name="trash" :size="13" /> {{ isRecycled ? '彻底删除' : '删除' }}
      </button>
      <button class="wb-icon-btn" title="取消选择 (Esc)" @click="wb.clearSelection()">
        <FluentIcon name="close" :size="13" />
      </button>
    </div>
  </transition>
</template>

<script setup>
import { computed } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import CategorySelect from './CategorySelect.vue'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useOverlay } from '../../composables/useOverlay.js'
import { useConfirm } from '../../composables/useConfirm.js'
import { useExport } from '../../composables/useExport.js'
import { useBookmarkActions } from '../../composables/useBookmarkActions.js'

const wb = useWorkbenchStore()
const bm = useBookmarksStore()
const overlay = useOverlay()
const confirmAction = useConfirm()
const exporter = useExport()
const actions = useBookmarkActions()
const count = computed(() => wb.selectedIds.size)
const isRecycled = computed(() => wb.collection === 'recycled')
const isArchived = computed(() => wb.collection === 'archived')

/** 批量安全扫描：直接复用右键菜单同款任务入队逻辑 */
function scanSelected() {
  actions.scanSecurityBatch([...wb.selectedIds])
}

/** 反选当前视图：已选中的取消、未选的补上 */
function invertSelection() {
  const next = wb.visible.filter((item) => !wb.selectedIds.has(item.id)).map((item) => item.id)
  wb.selectedIds = new Set(next)
  // 反选结果为空时 activeId 必须一起清空，否则详情面板会指向一条未选中的书签
  wb.activeId = next.length ? next[0] : null
}

/** 回收站内「还原选中」：单次 IPC，避免逐条 update 打满 SQLite */
async function restoreSelected() {
  const ids = [...wb.selectedIds]
  if (!ids.length) return
  let r = null
  try {
    r = await window.api.invoke('bm:restoreBatch', ids)
  } catch (err) {
    // 通道不可用 / 后端异常时也必须给出反馈，不能静默什么都不发生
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
}

/** 回收站内批量删除是永久删除，必须先二次确认 */
function removeSelected() {
  if (isRecycled.value) {
    confirmAction(
      `永久删除选中的 ${count.value} 条书签？\n\n此操作不可恢复。`,
      () => wb.deleteSelected(),
      { title: '永久删除', confirmText: '永久删除' }
    )
    return
  }
  wb.deleteSelected()
}

function moveTo(categoryId) {
  if (categoryId !== undefined) wb.moveSelected(categoryId || null)
}

/** 打开统一导出弹窗（默认聚焦「已选书签」范围） */
function exportSelected() {
  exporter.openExportDialog({
    scope: 'selection',
    selectedIds: [...wb.selectedIds]
  })
}

function addTag() {
  overlay.open('prompt', {
    title: '批量添加标签',
    placeholder: '输入标签名后回车',
    confirmText: '添加',
    onSubmit: (tag) => wb.addTagToSelected(String(tag || '').trim())
  })
}
</script>
