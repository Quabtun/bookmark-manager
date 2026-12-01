<template>
  <div class="w-full max-w-2xl glass rounded-lg shadow-glass p-5 max-h-[80vh] flex flex-col" style="min-width: min(640px, 92vw)">
    <div class="flex items-center justify-between mb-4 shrink-0">
      <h3 class="text-sm font-semibold">去重预览</h3>
      <button class="icon-button" title="关闭" @click="emit('cancel')">✕</button>
    </div>

    <div class="text-xs text-[var(--text-secondary)] mb-3 shrink-0">
      发现 {{ duplicates.length }} 组重复，共 {{ removeTotal }} 项待删除
    </div>

    <div class="flex-1 overflow-y-auto space-y-3 mb-4 min-h-0">
      <div v-for="g in duplicates" :key="g.key" class="win-section p-3">
        <div class="text-[12px] text-[var(--text-tertiary)] mb-2 truncate font-mono" :title="g.key">{{ g.key }}</div>
        <div class="text-xs mb-1 flex items-center gap-1">
          <span class="chip-ok shrink-0">保留</span>
          <span class="truncate font-medium">{{ g.keep.title || g.keep.url }}</span>
        </div>
        <div v-for="r in g.remove" :key="r.id" class="text-xs flex items-center gap-1 ml-3">
          <span class="chip-danger shrink-0">删除</span>
          <span class="truncate text-[var(--text-secondary)]">{{ r.title || r.url }}</span>
        </div>
      </div>
    </div>

    <div class="flex justify-end gap-2 pt-3 border-t border-[var(--stroke-subtle)] shrink-0">
      <button class="btn-ghost text-xs" @click="emit('cancel')">取消</button>
      <button class="btn-primary text-xs" :disabled="removeTotal === 0" @click="emit('confirm')">
        确认删除 {{ removeTotal }} 项
      </button>
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  /** @type {Array<{key:string, keep:any, remove:any[]}>} */
  duplicates: { type: Array, default: () => [] }
})
const emit = defineEmits(['confirm', 'cancel'])

const removeTotal = computed(() => props.duplicates.reduce((sum, g) => sum + (g.remove?.length || 0), 0))
</script>
