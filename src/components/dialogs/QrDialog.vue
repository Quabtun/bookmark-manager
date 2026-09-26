<template>
  <div class="w-[320px] max-w-[92vw] glass rounded-lg shadow-glass p-6 text-center">
    <h3 class="text-sm font-semibold mb-1">书签二维码</h3>
    <p class="text-xs text-[var(--text-secondary)] mb-4 truncate" :title="props.url">{{ props.title || props.url }}</p>

    <div v-if="loading" class="py-12 text-xs text-[var(--text-tertiary)]">生成中…</div>
    <div v-else-if="error" class="py-8 text-xs text-[var(--status-dead)]">{{ error }}</div>
    <img v-else-if="dataUrl" :src="dataUrl" alt="QR Code" class="mx-auto rounded-lg w-48 h-48 object-contain" />

    <div class="mt-4 flex gap-2 justify-center">
      <button class="btn-ghost text-xs" @click="emit('cancel')">关闭</button>
      <button v-if="dataUrl" class="btn-accent text-xs" @click="copyImage">复制图片</button>
    </div>
  </div>
</template>

<script setup>
import { onMounted, ref } from 'vue'

const props = defineProps({
  url: { type: String, default: '' },
  title: { type: String, default: '' }
})
const emit = defineEmits(['cancel'])

const loading = ref(true)
const error = ref('')
const dataUrl = ref('')

onMounted(async () => {
  try {
    const r = await window.api.invoke('bm:qrcode', props.url, 256)
    if (r && r.dataUrl) dataUrl.value = r.dataUrl
    else error.value = r?.error || '生成失败'
  } catch (e) {
    error.value = e?.message || '生成失败'
  }
  loading.value = false
})

async function copyImage() {
  try {
    const res = await fetch(dataUrl.value)
    const blob = await res.blob()
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })])
    window.$toast?.('二维码已复制到剪贴板', 'success')
  } catch {
    window.$toast?.('复制失败（当前环境不支持复制图片）', 'warn')
  }
}
</script>
