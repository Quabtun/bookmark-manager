<template>
  <div class="w-[420px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-3">{{ title || '新建文件夹' }}</h3>
    <input
      ref="inputRef"
      v-model="name"
      class="input text-sm"
      :placeholder="placeholder || '输入文件夹名称'"
      @keydown.enter.prevent="submit"
    />
    <div v-if="parentName" class="text-[10px] text-[var(--text-tertiary)] mt-1">
      将创建为「{{ parentName }}」的子文件夹
    </div>
    <div class="flex justify-end gap-2 mt-4">
      <button class="btn-ghost text-xs" @click="emit('cancel')">取消</button>
      <button class="btn-accent text-xs" :disabled="!name.trim()" @click="submit">创建</button>
    </div>
  </div>
</template>

<script setup>
import { nextTick, onMounted, ref } from 'vue'

const props = defineProps({
  title: { type: String, default: '新建文件夹' },
  placeholder: { type: String, default: '输入文件夹名称' },
  parentName: { type: String, default: '' },
  defaultValue: { type: String, default: '' }
})
const emit = defineEmits(['submit', 'cancel'])

const name = ref(props.defaultValue || '')
const inputRef = ref(null)

onMounted(() => {
  nextTick(() => inputRef.value?.focus())
})

function submit() {
  const v = name.value.trim()
  if (!v) return
  emit('submit', v)
}
</script>
