<template>
  <div class="w-[440px] max-w-[92vw] h-full glass shadow-glass flex flex-col">
    <div class="px-4 py-3 flex items-center gap-2 border-b border-[var(--stroke-subtle)] shrink-0">
      <span class="text-base leading-none">📄</span>
      <h3 class="text-sm font-semibold flex-1 truncate">书签详情</h3>
      <button class="icon-button" title="关闭 (Esc)" @click="emit('close')">✕</button>
    </div>

    <div v-if="bookmark" class="flex-1 overflow-y-auto p-4">
      <!-- Favicon + 标题 -->
      <div class="flex items-start gap-3 mb-4">
        <div class="w-12 h-12 rounded-[var(--radius-surface)] win-section flex items-center justify-center shrink-0 overflow-hidden">
          <img v-if="bookmark.favicon" :src="bookmark.favicon" class="w-7 h-7 object-contain" alt="" />
          <span v-else class="text-xl font-bold text-[var(--text-tertiary)]">{{ initial }}</span>
        </div>
        <div class="flex-1 min-w-0">
          <h4 class="text-sm font-bold leading-snug break-words">{{ bookmark.title || bookmark.url }}</h4>
          <div class="text-[10px] text-[var(--text-tertiary)] mt-0.5">ID: {{ (bookmark.id || '').slice(0, 8) }}</div>
        </div>
      </div>

      <!-- URL -->
      <section class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">URL</div>
        <a
          :href="bookmark.url"
          class="text-xs text-[var(--accent-500)] break-all underline decoration-dotted"
          @click.prevent="emit('open', bookmark)"
        >{{ bookmark.url }}</a>
      </section>

      <section v-if="bookmark.description" class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">描述</div>
        <p class="text-xs text-[var(--text-secondary)] leading-relaxed">{{ bookmark.description }}</p>
      </section>

      <section class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">备注</div>
        <p class="text-xs text-[var(--text-secondary)] whitespace-pre-wrap break-words">{{ bookmark.notes || '(无)' }}</p>
      </section>

      <section class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">分类</div>
        <span v-if="category" class="chip" :style="{ background: category.color + '22', color: category.color }">
          {{ category.icon }} {{ category.name }}
        </span>
        <span v-else-if="bookmark.manualSet" class="chip">✋ 手动</span>
        <span v-else class="text-xs text-[var(--text-tertiary)]">未分类</span>
      </section>

      <section v-if="bookmark.tags && bookmark.tags.length" class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">标签</div>
        <div class="flex flex-wrap gap-1">
          <span v-for="t in bookmark.tags" :key="t" class="chip">#{{ t }}</span>
        </div>
      </section>

      <section class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">状态</div>
        <div class="flex items-center gap-2">
          <span class="status-dot" :class="'status-dot-' + (bookmark.status || 'unknown')"></span>
          <span class="text-xs">{{ STATUS_TEXT[bookmark.status || 'unknown'] }}</span>
        </div>
        <div v-if="bookmark.statusCheckedAt" class="text-[10px] text-[var(--text-tertiary)] mt-1">
          最后检查：{{ formatTime(bookmark.statusCheckedAt) }}
        </div>
      </section>

      <section v-if="geoLine" class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">服务器位置</div>
        <p class="text-xs text-[var(--text-secondary)]">📍 {{ geoLine }}</p>
      </section>

      <section class="mb-4">
        <div class="text-[10px] uppercase tracking-wide text-[var(--text-tertiary)] mb-1">统计</div>
        <div class="grid grid-cols-2 gap-2 text-xs">
          <div class="win-section p-2">
            <div class="text-[10px] text-[var(--text-tertiary)]">打开次数</div>
            <div class="font-semibold">{{ bookmark.openCount || 0 }}</div>
          </div>
          <div class="win-section p-2">
            <div class="text-[10px] text-[var(--text-tertiary)]">最后打开</div>
            <div class="font-semibold text-[10px]">{{ bookmark.lastOpenedAt ? formatTime(bookmark.lastOpenedAt) : '从未' }}</div>
          </div>
          <div class="win-section p-2 col-span-2">
            <div class="text-[10px] text-[var(--text-tertiary)]">添加时间</div>
            <div class="font-semibold text-[10px]">{{ formatTime(bookmark.addedAt) }}</div>
          </div>
        </div>
      </section>

      <div class="flex flex-wrap gap-2 mt-5">
        <button class="btn-accent text-xs" @click="emit('edit', bookmark)">✏️ 编辑</button>
        <button class="btn-ghost text-xs" @click="emit('open', bookmark)">🔗 打开 URL</button>
        <button class="btn-ghost text-xs" @click="emit('copy-url', bookmark)">⧉ 复制 URL</button>
        <button class="btn-danger text-xs" @click="emit('delete', bookmark)">🗑️ 删除</button>
      </div>
    </div>

    <div v-else class="flex-1 flex items-center justify-center text-xs text-[var(--text-tertiary)]">
      书签不存在或已被删除
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useCategoriesStore } from '../../stores/categories.js'

const props = defineProps({
  bookmarkId: { type: String, default: '' }
})
const emit = defineEmits(['close', 'edit', 'open', 'copy-url', 'delete'])

const bm = useBookmarksStore()
const cats = useCategoriesStore()

const STATUS_TEXT = { ok: '正常', redirect: '跳转', warn: '异常', dead: '失效', unknown: '未检查' }

const bookmark = computed(() => (props.bookmarkId ? bm.getById(props.bookmarkId) : null))
const category = computed(() => (bookmark.value ? cats.byId[bookmark.value.categoryId] : null))
const initial = computed(() => (bookmark.value?.title || bookmark.value?.url || '?').charAt(0).toUpperCase())
const geoLine = computed(() => {
  const g = bookmark.value?.geo
  if (!g || g.error) return ''
  return [g.country, g.region, g.city, g.isp].filter(Boolean).join(' / ')
})

/**
 * 格式化时间戳为 YYYY-MM-DD HH:mm。
 * @param {number|undefined} ts
 * @returns {string}
 */
function formatTime(ts) {
  if (!ts) return ''
  const d = new Date(ts)
  const p = (n) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}
</script>
