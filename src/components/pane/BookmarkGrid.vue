<template>
  <div class="space-y-2">
    <section v-for="group in pagedGroups" :key="group.key" class="min-w-0">
      <div v-if="group.label" class="sticky top-0 z-[1] px-2 py-1 mb-1 rounded-md text-[11px] font-semibold text-[var(--text-secondary)] bg-[var(--surface-subtle)] backdrop-blur">
        {{ group.label }} <span class="opacity-60">({{ group.items.length }})</span>
      </div>

      <div :class="layoutClass">
        <BookmarkCard
          v-for="b in group.items"
          :key="b.id"
          :bm="b"
          :layout="layout"
          :selected="selectedIds.has(b.id)"
          :focused="focusedIndex === flatItems.indexOf(b)"
          v-on="cardHandlers"
        />
      </div>
    </section>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import BookmarkCard from '../BookmarkCard.vue'

const props = defineProps({
  /** 分组视图：[{ key, label, items }] */
  groups: { type: Array, default: () => [] },
  /** 显示方式：detail|iconS|iconM|iconL|tile|list|content */
  layout: { type: String, default: 'detail' },
  /** 当前页码（1 起） */
  page: { type: Number, default: 1 },
  pageSize: { type: Number, default: 60 },
  /** 本窗已选中的书签 id */
  selectedIds: { type: Object, default: () => new Set() },
  /** 键盘导航焦点在扁平列表中的下标（-1 = 无焦点） */
  focusedIndex: { type: Number, default: -1 }
})
const emit = defineEmits([
  'open', 'click', 'toggle', 'pin', 'context', 'hover', 'leave',
  'edit', 'validate', 'geo', 'archive', 'unarchive', 'restore', 'delete',
  'reorder', 'quick-note'
])

/** 7 种显示方式 → 容器网格 class（信息密度由卡的 layout prop 决定） */
const LAYOUT = {
  detail: 'grid gap-2',
  iconS: 'grid gap-1 grid-cols-[repeat(auto-fill,minmax(70px,1fr))]',
  iconM: 'grid gap-2 grid-cols-[repeat(auto-fill,minmax(150px,1fr))]',
  iconL: 'grid gap-3 grid-cols-[repeat(auto-fill,minmax(220px,1fr))]',
  tile: 'grid gap-2 grid-cols-[repeat(auto-fill,minmax(var(--card-min-w),1fr))]',
  list: 'grid gap-1',
  content: 'grid gap-2'
}

const layoutClass = computed(() => LAYOUT[props.layout] || LAYOUT.detail)

/** 分组展开后的扁平列表（与键盘导航、下标计算共用同一顺序） */
const flatItems = computed(() => props.groups.reduce((acc, g) => acc.concat(g.items || []), []))

const currentPage = computed(() => {
  const pages = Math.max(1, Math.ceil(flatItems.value.length / props.pageSize))
  return Math.min(Math.max(1, props.page), pages)
})

/**
 * 按当前页把分组切片：保持分组标题与组内顺序，跨页连续推进游标。
 * @returns {Array<{key:string,label:string,items:Array<any>}>}
 */
const pagedGroups = computed(() => {
  const start = (currentPage.value - 1) * props.pageSize
  const end = start + props.pageSize
  let cursor = 0
  const out = []
  for (const group of props.groups) {
    const items = group.items || []
    const localStart = Math.max(cursor, start) - cursor
    const localEnd = Math.min(cursor + items.length, end) - cursor
    if (localEnd > localStart) {
      out.push({ key: group.key, label: group.label || '', items: items.slice(localStart, localEnd) })
    }
    cursor += items.length
  }
  return out
})

/**
 * 把子组件 emit 批量透传给父组件。
 *
 * key 用 camelCase 生成 `onXxx`，与 Vue 对 kebab-case emit 的 camelize 分支匹配。
 * @returns {Record<string, Function>}
 */
const cardHandlers = (() => {
  const map = {}
  for (const name of ['open', 'click', 'toggle', 'pin', 'context', 'hover', 'leave',
    'edit', 'validate', 'geo', 'archive', 'unarchive', 'restore', 'delete',
    'reorder', 'quick-note']) {
    const key = 'on' + name.replace(/(^|-)(\w)/g, (_, __, ch) => ch.toUpperCase())
    map[key] = (...args) => emit(name, ...args)
  }
  return map
})()
</script>
