<template>
  <div class="wb-list" :data-layout="layout" :data-multi="multiActive ? 'true' : 'false'">
    <div
      ref="scrollEl"
      class="wb-scroll"
      :data-reserve-bottom="reserveBottom ? 'true' : 'false'"
      @scroll.passive="onScroll"
    >
      <div v-if="layout === 'table'" class="wb-table-head">
        <button class="wb-table-sort" :data-on="sortKey === 'title'" @click="toggleSort('title')">
          书签<span class="wb-table-sort__arrow">{{ sortArrow('title') }}</span>
        </button>
        <span>域名</span>
        <span>状态码</span>
        <button class="wb-table-sort wb-table-sort--right" :data-on="sortKey === 'latency'" @click="toggleSort('latency')">
          耗时<span class="wb-table-sort__arrow">{{ sortArrow('latency') }}</span>
        </button>
        <span>分类</span>
        <button class="wb-table-sort" :data-on="sortKey === 'addedAt'" @click="toggleSort('addedAt')">
          添加时间<span class="wb-table-sort__arrow">{{ sortArrow('addedAt') }}</span>
        </button>
        <span></span>
      </div>

      <template v-if="displayItems.length === 0">
        <Transition name="fade" appear>
          <div class="wb-empty">
            <span class="wb-empty__icon">
              <FluentIcon name="bookmark" :size="26" />
            </span>
            <p class="wb-empty__title">{{ emptyTitle }}</p>
            <p class="wb-empty__hint">{{ emptyHint }}</p>
            <!-- 空态引导：安全风险视图下给出一键扫描入口，空库下给出导入入口 -->
            <button
              v-if="emptyActionLabel"
              class="btn-accent text-xs wb-empty__action"
              @click="emit('empty-action')"
            >
              <FluentIcon :name="emptyActionIcon" :size="13" />
              {{ emptyActionLabel }}
            </button>
          </div>
        </Transition>
      </template>

      <template v-else>
        <div :style="{ height: offsetY + 'px' }"></div>

        <template v-if="layout === 'grid'">
          <div
            v-for="row in visibleIndices"
            :key="row"
            class="wb-grid-row"
            :style="{ height: rowHeight + 'px', gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }"
          >
            <BookmarkRow
              v-for="item in rowItems(row)"
              :key="item.id"
              :bookmark="item"
              layout="grid"
              :selected="selectedIds.has(item.id)"
              :active="activeId === item.id"
              @select="onSelect"
              @open="$emit('open', $event)"
              @star="$emit('star', $event)"
              @context="onContext"
              @hover="onHover"
              @leave="onLeave"
            />
          </div>
        </template>

        <template v-else>
          <BookmarkRow
            v-for="index in visibleIndices"
            :key="displayItems[index].id"
            :bookmark="displayItems[index]"
            :layout="layout"
            :selected="selectedIds.has(displayItems[index].id)"
            :active="activeId === displayItems[index].id"
            @select="onSelect"
            @open="$emit('open', $event)"
            @star="$emit('star', $event)"
            @context="onContext"
            @hover="onHover"
            @leave="onLeave"
          />
        </template>

        <div :style="{ height: paddingBottom + 'px' }"></div>
      </template>
    </div>
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'
import BookmarkRow from './BookmarkRow.vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useVirtualList } from '../../composables/useVirtualList.js'
import { gridColumnCount } from '../../utils/gridLayout.js'

const props = defineProps({
  items: { type: Array, default: () => [] },
  layout: { type: String, default: 'list' },
  selectedIds: { type: Object, default: () => new Set() },
  activeId: { type: String, default: '' },
  emptyTitle: { type: String, default: '没有匹配的书签' },
  emptyHint: { type: String, default: '试试更换筛选条件，或按 Ctrl+N 新建一条' },
  /** 空态引导按钮文案：为空则不显示按钮 */
  emptyActionLabel: { type: String, default: '' },
  /** 空态引导按钮图标：默认盾牌（安全扫描），空库导入时传 download */
  emptyActionIcon: { type: String, default: 'shield' },
  /** 批量栏 / 剪贴板胶囊显示时预留底部空间，避免最后一行被遮挡 */
  reserveBottom: { type: Boolean, default: false }
})

const emit = defineEmits(['select', 'open', 'star', 'context', 'hover', 'leave', 'empty-action'])

/** 表格排序：标题 / 耗时 / 添加时间，再次点击反向 */
const sortKey = ref('')
const sortDir = ref(1)

/** 批量选择态：只要有选中项，所有行的勾选框常驻可见，避免用户找不到入口 */
const multiActive = computed(() => (props.selectedIds?.size || 0) > 0)

function toggleSort(key) {
  if (sortKey.value === key) {
    sortDir.value *= -1
  } else {
    sortKey.value = key
    sortDir.value = 1
  }
}

function sortArrow(key) {
  if (sortKey.value !== key) return ''
  return sortDir.value === 1 ? ' ↑' : ' ↓'
}

const displayItems = computed(() => {
  const list = props.items
  if (props.layout !== 'table' || !sortKey.value) return list
  const dir = sortDir.value
  const valueOf = (bookmark) => {
    if (sortKey.value === 'title') return String(bookmark.title || bookmark.url || '').toLowerCase()
    if (sortKey.value === 'latency') return Number(bookmark.responseTime) || 0
    return Number(bookmark.addedAt) || 0
  }
  return [...list].sort((a, b) => {
    const left = valueOf(a)
    const right = valueOf(b)
    if (left === right) return 0
    return (left < right ? -1 : 1) * dir
  })
})

/** 行高：与 CSS 中的 --wb-row-h / --wb-tile-h 保持一致 */
const rowHeight = computed(() => {
  if (props.layout === 'table') return 44
  if (props.layout === 'grid') return 286
  return 44
})

/** 弹性网格：按可用净宽计算列数，计入 12px 间隙，永不右侧溢出。 */
const columns = computed(() => {
  if (props.layout !== 'grid') return 1
  return gridColumnCount(viewportWidth.value || 960)
})

const rowCount = computed(() =>
  props.layout === 'grid' ? Math.ceil(displayItems.value.length / columns.value) : displayItems.value.length
)

/** 预渲染行数：网格少渲染、列表多渲染，随布局响应式切换 */
const overscan = computed(() => (props.layout === 'grid' ? 3 : 8))

const {
  scrollEl,
  onScroll,
  viewportWidth,
  visibleIndices,
  offsetY,
  paddingBottom,
  scrollToIndex
} = useVirtualList({
  count: rowCount,
  rowHeight,
  overscan
})

function rowItems(row) {
  const start = row * columns.value
  return displayItems.value.slice(start, start + columns.value)
}

function onSelect(bookmark, event) {
  emit('select', bookmark, event)
}

function onContext(bookmark, event) {
  emit('context', bookmark, event)
}

function onHover(bookmark, event) {
  emit('hover', bookmark, event)
}

function onLeave(bookmark) {
  emit('leave', bookmark)
}

/** 键盘导航时把当前项滚入视口。 */
function scrollToId(id) {
  const index = displayItems.value.findIndex((b) => b.id === id)
  if (index === -1) return
  scrollToIndex(props.layout === 'grid' ? Math.floor(index / columns.value) : index)
}

function scrollToTop() {
  if (scrollEl.value) scrollEl.value.scrollTop = 0
}

defineExpose({ scrollToId, scrollToTop })
</script>

<style scoped>
.wb-table-sort {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  min-width: 0;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  letter-spacing: inherit;
  text-align: left;
  cursor: pointer;
  overflow: hidden;
  white-space: nowrap;
}

.wb-table-sort:hover,
.wb-table-sort[data-on="true"] {
  color: var(--text-secondary);
}

.wb-table-sort__arrow {
  color: var(--accent-500);
  font-size: 10px;
}
</style>
