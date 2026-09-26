<template>
  <div v-if="loading" class="w-64 glass rounded-lg shadow-glass p-5 text-center">
    <div class="text-3xl mb-2">⏳</div>
    <div class="text-xs text-[var(--text-secondary)]">正在{{ source }}…</div>
  </div>

  <div v-else class="w-80 glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-3">导入完成</h3>
    <div class="space-y-2 text-xs">
      <div class="flex justify-between gap-2">
        <span class="text-[var(--text-secondary)]">来源</span>
        <span class="truncate">{{ source }}</span>
      </div>
      <div class="flex justify-between gap-2">
        <span class="text-[var(--text-secondary)]">成功导入</span>
        <span class="font-medium text-[var(--status-ok)]">{{ imported }} 条</span>
      </div>
      <div class="flex justify-between gap-2">
        <span class="text-[var(--text-secondary)]">跳过（重复）</span>
        <span class="text-[var(--status-warn)]">{{ skipped || 0 }} 条</span>
      </div>
      <div class="flex justify-between gap-2">
        <span class="text-[var(--text-secondary)]">总计解析</span>
        <span>{{ parsed }} 条</span>
      </div>
    </div>
    <div class="flex justify-end mt-4">
      <button class="btn-accent text-xs" @click="emit('close')">关闭</button>
    </div>
  </div>
</template>

<script setup>
defineProps({
  loading: { type: Boolean, default: false },
  source: { type: String, default: '' },
  imported: { type: Number, default: 0 },
  skipped: { type: Number, default: 0 },
  parsed: { type: Number, default: 0 }
})
const emit = defineEmits(['close'])
</script>
