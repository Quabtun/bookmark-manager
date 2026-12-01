<template>
  <div class="w-[400px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-3">{{ title || '输入' }}</h3>
    <label v-if="label" class="block text-xs text-[var(--text-secondary)] mb-1">{{ label }}</label>
    <input
      ref="inputRef"
      v-model="value"
      class="input text-sm"
      :type="type || 'text'"
      :placeholder="placeholder || ''"
      @keydown.enter.prevent="submit"
      @keydown.esc.prevent="cancel"
    />
    <div v-if="hint" class="text-[12px] text-[var(--text-tertiary)] mt-1">{{ hint }}</div>
    <div class="flex justify-end gap-2 mt-4">
      <button class="btn-ghost text-xs" @click="cancel">{{ cancelText || '取消' }}</button>
      <button class="btn-accent text-xs" :disabled="!value.trim()" @click="submit">{{ confirmText || '确定' }}</button>
    </div>
  </div>
</template>

<script setup>
import { nextTick, onMounted, ref } from 'vue'

const props = defineProps({
  title: { type: String, default: '输入' },
  label: { type: String, default: '' },
  placeholder: { type: String, default: '' },
  defaultValue: { type: String, default: '' },
  confirmText: { type: String, default: '确定' },
  cancelText: { type: String, default: '取消' },
  type: { type: String, default: 'text' },
  hint: { type: String, default: '' }
})
const emit = defineEmits(['submit', 'cancel'])

const value = ref(props.defaultValue || '')
const inputRef = ref(null)

onMounted(() => {
  nextTick(() => {
    inputRef.value?.focus()
    inputRef.value?.select()
  })
})

function submit() {
  const v = value.value.trim()
  if (!v) return
  emit('submit', v)
}
function cancel() {
  emit('cancel')
}
</script>
