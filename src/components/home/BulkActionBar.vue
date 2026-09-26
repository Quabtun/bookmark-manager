<template>
  <!-- 回收站工具条 -->
  <div v-if="mode === 'recycle'" class="px-5 py-2 flex items-center gap-3 text-xs bg-[var(--status-dead-bg)] border-b border-[var(--stroke-subtle)]">
    <span class="font-medium text-[var(--status-dead)]">🗑️ 回收站</span>
    <span class="text-[var(--text-secondary)]">{{ bm.recycledCount }} 项</span>
    <div class="w-px h-4 bg-[var(--stroke-subtle)]"></div>
    <template v-if="count > 0">
      <span class="badge">已选 {{ count }}</span>
      <button class="btn-ghost text-xs py-0.5" @click="bulk.restoreSelected()">✅ 恢复选中</button>
      <button class="btn-ghost text-xs py-0.5 text-[var(--status-dead)]" @click="bulk.deleteSelected()">永久删除选中</button>
    </template>
    <button v-else class="btn-ghost text-xs py-0.5" :disabled="bm.recycledCount === 0" @click="bulk.emptyRecycleBin()">清空回收站</button>
    <button class="btn-ghost text-xs py-0.5 ml-auto" @click="backToBookmarks()">← 返回书签</button>
  </div>

  <!-- 归档工具条 -->
  <div v-else-if="mode === 'archive'" class="px-5 py-2 flex items-center gap-3 text-xs bg-[var(--status-warn-bg)] border-b border-[var(--stroke-subtle)]">
    <span class="font-medium text-[var(--status-warn)]">📦 归档</span>
    <span class="text-[var(--text-secondary)]">{{ bm.archivedCount }} 项</span>
    <div class="w-px h-4 bg-[var(--stroke-subtle)]"></div>
    <template v-if="count > 0">
      <span class="badge">已选 {{ count }}</span>
      <button class="btn-ghost text-xs py-0.5" @click="bulk.unarchiveSelected()">📤 取消归档选中</button>
      <button class="btn-ghost text-xs py-0.5 text-[var(--status-dead)]" @click="bulk.deleteSelected()">永久删除选中</button>
    </template>
    <button class="btn-ghost text-xs py-0.5 ml-auto" @click="backToBookmarks()">← 返回书签</button>
  </div>

  <!-- 批量操作条：按窗选择模型，只显示当前活动窗的选中数量 -->
  <div v-else-if="mode === 'bulk'" class="px-5 py-2 flex items-center gap-3 text-xs bg-[var(--accent-50)] border-b border-[var(--stroke-subtle)]">
    <span class="font-medium">已选 {{ count }} 项</span>
    <span class="badge">{{ sideText }}</span>
    <button class="btn-ghost text-xs py-0.5" @click="bulk.selectAllVisible()">全选当前</button>
    <button class="btn-ghost text-xs py-0.5" @click="bulk.clear()">取消</button>
    <div class="w-px h-4 bg-[var(--stroke-subtle)]"></div>
    <select v-model="categoryId" class="input w-auto text-xs py-0.5">
      <option value="">移动到分类…</option>
      <option v-for="c in cats.sorted" :key="c.id" :value="c.id">{{ c.icon }} {{ c.name }}</option>
    </select>
    <button class="btn-accent text-xs py-0.5" :disabled="!categoryId" @click="move()">移动</button>
    <div class="w-px h-4 bg-[var(--stroke-subtle)]"></div>
    <div class="flex items-center gap-1">
      <input v-model.trim="tagInput" class="input w-28 text-xs py-0.5" placeholder="标签（回车添加）" @keydown.enter="addTags()" />
      <button class="btn-ghost text-xs py-0.5" :disabled="!tagInput" @click="addTags()">+ 标签</button>
    </div>
    <div class="w-px h-4 bg-[var(--stroke-subtle)]"></div>
    <button class="btn-ghost text-xs py-0.5" title="重新抓取选中项图标" @click="bulk.refreshFavicons()">🔄 刷新图标</button>
    <button class="btn-ghost text-xs py-0.5" @click="bulk.archiveSelected()">📦 归档选中</button>
    <button class="btn-ghost text-xs py-0.5 text-[var(--status-dead)]" @click="bulk.deleteSelected()">🗑️ 删除选中</button>
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'
import { useBulkActions } from '../../composables/useBulkActions.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useCategoriesStore } from '../../stores/categories.js'

const bm = useBookmarksStore()
const cats = useCategoriesStore()
const bulk = useBulkActions()

const count = computed(() => bulk.count.value)
const sideText = computed(() => (bulk.side.value === 'left' ? '待分类区' : '分类区'))

/** 当前应该展示哪一种工具条；无内容时不渲染任何东西 */
const mode = computed(() => {
  if (bm.showRecycled) return 'recycle'
  if (bm.showArchived) return 'archive'
  return count.value > 0 ? 'bulk' : ''
})

const categoryId = ref('')
const tagInput = ref('')

async function move() {
  if (!categoryId.value) return
  await bulk.moveToCategory(categoryId.value)
  categoryId.value = ''
}
async function addTags() {
  if (!tagInput.value) return
  await bulk.addTags(tagInput.value)
  tagInput.value = ''
}
function backToBookmarks() {
  bm.showRecycled = false
  bm.showArchived = false
}
</script>
