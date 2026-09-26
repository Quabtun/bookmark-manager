<template>
  <div class="w-[420px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <div class="flex items-start gap-3 mb-3">
      <span class="text-xl leading-none shrink-0">{{ danger ? '⚠️' : 'ℹ️' }}</span>
      <h3 class="text-sm font-semibold flex-1 min-w-0 break-words">{{ title || '请确认' }}</h3>
    </div>
    <p v-if="message" class="text-xs text-[var(--text-secondary)] whitespace-pre-wrap leading-relaxed mb-4">
      {{ message }}
    </p>
    <div class="flex justify-end gap-2">
      <button class="btn-ghost text-xs" @click="emit('cancel')">{{ cancelText || '取消' }}</button>
      <button :class="danger ? 'btn-danger text-xs' : 'btn-accent text-xs'" @click="emit('confirm')">
        {{ confirmText || '确定' }}
      </button>
    </div>
  </div>
</template>

<script setup>
defineProps({
  title: { type: String, default: '请确认' },
  message: { type: String, default: '' },
  confirmText: { type: String, default: '确定' },
  cancelText: { type: String, default: '取消' },
  danger: { type: Boolean, default: false }
})
const emit = defineEmits(['confirm', 'cancel'])
</script>
