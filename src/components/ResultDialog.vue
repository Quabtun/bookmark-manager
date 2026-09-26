<template>
  <div class="w-full max-w-md glass rounded-lg shadow-glass p-5">
    <div class="flex items-center justify-between mb-4">
      <h3 class="text-sm font-semibold">{{ title }}</h3>
      <button class="icon-button" title="关闭" @click="close">✕</button>
    </div>

    <div class="flex flex-col items-center py-4 gap-3">
      <div class="text-5xl leading-none">{{ icon }}</div>
      <p class="text-xs text-center text-[var(--text-secondary)]">{{ message }}</p>
      <div v-if="details && details.length" class="text-[11px] text-[var(--text-tertiary)] text-center space-y-1">
        <div v-for="(d, i) in details" :key="i">{{ d }}</div>
      </div>
    </div>

    <div class="flex justify-center">
      <button class="btn-accent px-6 text-xs" @click="close">确定</button>
    </div>
  </div>
</template>

<script setup>
defineProps({
  modelValue: Boolean,
  title: String,
  icon: String,
  message: String,
  details: { type: Array, default: () => [] }
})
const emit = defineEmits(['update:modelValue'])

function close() {
  emit('update:modelValue', false)
}
</script>
