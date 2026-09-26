<template>
  <div class="w-[400px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <h3 class="text-sm font-semibold mb-3">快速添加书签</h3>
    <input
      ref="urlInputRef"
      v-model="url"
      class="input text-sm mb-2 font-mono"
      placeholder="URL（已尝试自动读取剪贴板）"
      @keydown.enter.prevent="submit"
    />
    <input v-model="title" class="input text-sm mb-3" placeholder="标题（可选）" @keydown.enter.prevent="submit" />
    <div class="flex justify-end gap-2">
      <button class="btn-ghost text-xs" @click="emit('cancel')">取消</button>
      <button class="btn-accent text-xs" :disabled="!url.trim()" @click="submit">添加</button>
    </div>
  </div>
</template>

<script setup>
import { nextTick, onMounted, ref } from 'vue'

const props = defineProps({
  /** 预填 URL（通常来自剪贴板） */
  url: { type: String, default: '' },
  title: { type: String, default: '' }
})
const emit = defineEmits(['submit', 'cancel'])

const url = ref(props.url || '')
const title = ref(props.title || '')
const urlInputRef = ref(null)

onMounted(() => {
  nextTick(() => urlInputRef.value?.focus())
})

function submit() {
  const u = url.value.trim()
  if (!u) return
  emit('submit', { url: u, title: title.value.trim() })
}
</script>
