<template>
  <div class="glass rounded-lg px-6 py-4 flex items-center gap-3">
    <div class="w-5 h-5 border-2 border-accent border-t-transparent rounded-full animate-spin"></div>
    <span class="text-sm text-[var(--text-primary)]">{{ text || '处理中…' }}</span>
  </div>
</template>

<script setup>
/**
 * 通用加载遮罩（由 OverlayHost 提供遮罩与层级）。
 * 以 `closable: false` 打开，避免任务进行中被 ESC / 遮罩点击关掉。
 */
defineProps({
  modelValue: Boolean,
  text: { type: String, default: '' }
})
</script>
