<template>
  <div class="w-[480px] max-w-[92vw] glass rounded-lg shadow-glass p-5 max-h-[80vh] flex flex-col">
    <div class="flex items-center justify-between mb-4 shrink-0">
      <h3 class="text-sm font-semibold">⌨️ 快捷键速查</h3>
      <button class="icon-button" title="关闭" @click="emit('cancel')">✕</button>
    </div>

    <div class="flex-1 overflow-y-auto min-h-0">
      <div class="win-section divide-y divide-[var(--stroke-subtle)]">
        <div v-for="row in items" :key="row.keys" class="flex items-center gap-3 px-3 py-2">
          <kbd class="text-[12px] px-2 py-0.5 rounded-[var(--radius-control)] bg-[var(--surface-hover)] text-[var(--text-secondary)] shrink-0">
            {{ row.keys }}
          </kbd>
          <span class="text-xs text-[var(--text-primary)] truncate">{{ row.label }}</span>
        </div>
        <div v-if="items.length === 0" class="px-3 py-6 text-center text-xs text-[var(--text-tertiary)]">
          暂无快捷键
        </div>
      </div>
    </div>

    <div class="flex justify-end mt-4 shrink-0">
      <button class="btn-ghost text-xs" @click="emit('cancel')">关闭</button>
    </div>
  </div>
</template>

<script setup>
defineProps({
  /** @type {Array<{keys: string, label: string}>} 内容由 useKeyboardShortcuts 的注册表提供 */
  items: { type: Array, default: () => [] }
})
const emit = defineEmits(['cancel'])
</script>
