<template>
  <div class="h-full flex flex-col items-center justify-center gap-2 px-6 text-center select-none">
    <div class="text-5xl">{{ icon }}</div>
    <div class="text-sm font-medium">{{ title }}</div>
    <div class="text-xs text-[var(--text-tertiary)] max-w-sm">{{ hint }}</div>
    <div v-if="actions.length > 0" class="flex items-center gap-2 mt-1">
      <button v-for="a in actions" :key="a.id"
              type="button"
              class="btn-ghost text-xs py-0.5"
              @click="emit('action', a.id)">
        {{ a.icon }} {{ a.label }}
      </button>
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  /** empty = 完全没有数据；no-result = 有数据但被筛选掉；loading = 加载中 */
  state: { type: String, default: 'empty' },
  side: { type: String, default: 'right' }
})
const emit = defineEmits(['action'])

const left = computed(() => props.side === 'left')

const icon = computed(() => ({ empty: '📭', 'no-result': '🔍', loading: '⏳' }[props.state] || '📭'))

const title = computed(() => ({
  empty: left.value ? '待分类区是空的' : '这个文件夹还没有书签',
  'no-result': '没有匹配的书签',
  loading: '正在载入…'
}[props.state] || ''))

const hint = computed(() => ({
  empty: left.value
    ? '从左侧「导入」菜单选择浏览器书签文件开始整理'
    : '把左侧书签拖到右边的文件夹，或在树里新建文件夹后再拖入',
  'no-result': '试着清空搜索关键词、状态或阅读筛选条件',
  loading: '首次启动需要读取本地数据，请稍候'
}[props.state] || ''))

const actions = computed(() => {
  if (props.state === 'no-result') {
    return [{ id: 'clear-filters', icon: '🧹', label: '清空筛选条件' }]
  }
  if (props.state === 'empty') {
    return left.value
      ? [{ id: 'import', icon: '⬇', label: '导入书签' }]
      : [{ id: 'add', icon: '＋', label: '新建书签' }]
  }
  return []
})
</script>
