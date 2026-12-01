<template>
  <div class="w-[320px] max-w-[92vw] glass rounded-lg shadow-glass p-6 text-center">
    <h3 class="text-sm font-semibold mb-1">书签二维码</h3>
    <p class="text-xs text-[var(--text-secondary)] mb-4 truncate" :title="props.url">{{ props.title || props.url }}</p>

    <!-- 固定 192×192 占位，加载 / 失败 / 成功切换时弹窗高度不跳变 -->
    <div class="mx-auto w-48 h-48 flex items-center justify-center">
      <Transition name="fade" mode="out-in">
        <div v-if="loading" key="loading" class="text-xs text-[var(--text-tertiary)]">生成中…</div>
        <div v-else-if="error" key="error" class="text-xs text-[var(--status-dead)]">{{ error }}</div>
        <img v-else-if="dataUrl" key="img" :src="dataUrl" alt="QR Code" class="rounded-lg w-48 h-48 object-contain" />
      </Transition>
    </div>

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

/** 从 data:image/svg+xml;base64,... 中还原 SVG 文本 */
function svgTextFromDataUrl(value) {
  const comma = value.indexOf(',')
  if (comma < 0) return value
  const meta = value.slice(0, comma)
  const payload = value.slice(comma + 1)
  if (!meta.includes(';base64')) return decodeURIComponent(payload)
  const bin = atob(payload)
  const bytes = Uint8Array.from(bin, (ch) => ch.charCodeAt(0))
  return new TextDecoder().decode(bytes)
}

/** 离屏 canvas 把 SVG 光栅化为真正的 PNG Blob */
async function svgToPngBlob(svgText) {
  const svgBlob = new Blob([svgText], { type: 'image/svg+xml;charset=utf-8' })
  const url = URL.createObjectURL(svgBlob)
  try {
    const img = new Image()
    await new Promise((resolve, reject) => {
      img.onload = () => resolve()
      img.onerror = () => reject(new Error('SVG 解码失败'))
      img.src = url
    })
    const size = 512
    const canvas = document.createElement('canvas')
    canvas.width = size
    canvas.height = size
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error('当前环境不支持 canvas')
    ctx.fillStyle = '#ffffff'
    ctx.fillRect(0, 0, size, size)
    ctx.drawImage(img, 0, 0, size, size)
    const pngBlob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/png'))
    if (!pngBlob) throw new Error('PNG 编码失败')
    return pngBlob
  } finally {
    URL.revokeObjectURL(url)
  }
}

async function copyImage() {
  let svgText = ''
  try {
    svgText = svgTextFromDataUrl(dataUrl.value)
    const pngBlob = await svgToPngBlob(svgText)
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': pngBlob })])
    window.$toast?.('二维码已复制到剪贴板', 'success')
  } catch {
    // 剪贴板图片不可用时兜底复制 SVG 源码，避免静默失败
    try {
      await navigator.clipboard.writeText(svgText || dataUrl.value)
      window.$toast?.('复制 PNG 失败，已复制 SVG 源码', 'warn')
    } catch {
      window.$toast?.('复制失败（当前环境不支持剪贴板图片）', 'warn')
    }
  }
}
</script>
