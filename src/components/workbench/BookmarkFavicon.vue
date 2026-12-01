<template>
  <span
    class="wb-favicon"
    :style="{ width: size + 'px', height: size + 'px', background: source ? 'transparent' : fallbackBg }"
  >
    <img
      v-if="source"
      :src="source"
      alt=""
      loading="lazy"
      draggable="false"
      :data-loaded="loaded"
      @load="loaded = true"
      @error="source = ''"
    />
    <span v-else class="wb-favicon__letter" :style="{ fontSize: Math.max(12, Math.round(size * 0.42)) + 'px' }">{{ initial }}</span>
  </span>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useUiStore } from '../../stores/ui.js'

const props = defineProps({
  bookmark: { type: Object, default: null },
  size: { type: Number, default: 22 }
})

const ui = useUiStore()
const source = ref('')
const loaded = ref(false)

async function loadFavicon(name) {
  loaded.value = false
  if (!name) {
    source.value = ''
    return
  }
  try {
    const url = await ui.getFavicon(name)
    // 过时守卫：列表虚拟复用 / 快速切换图标时，旧请求结果不能覆盖当前图标
    if (props.bookmark?.favicon !== name) return
    source.value = url || ''
  } catch {
    if (props.bookmark?.favicon === name) source.value = ''
  }
}

watch(() => props.bookmark?.favicon, loadFavicon, { immediate: true })

/** 后台图标刷新后强制重读缓存，解决「文件名不变导致图标不更新」 */
function onFaviconUpdated(event) {
  const detail = event?.detail
  if (!detail || !props.bookmark?.id || detail.id !== props.bookmark.id) return
  // 事件里的 favicon 是本次最新值，优先于 props（事件可能先于父级 re-render 到达）
  const next = detail.favicon || props.bookmark?.favicon
  if (!next) return
  ui.clearFavicon(next)
  loadFavicon(next)
}

onMounted(() => window.addEventListener('favicon-updated', onFaviconUpdated))
onUnmounted(() => window.removeEventListener('favicon-updated', onFaviconUpdated))

const domain = computed(() => {
  try {
    return new URL(props.bookmark?.url || '').hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
})

const initial = computed(() => (domain.value[0] || '?').toUpperCase())

const fallbackBg = computed(() => {
  let hue = 0
  for (const ch of domain.value) hue = (hue * 31 + ch.charCodeAt(0)) % 360
  return `linear-gradient(135deg, hsl(${hue} 72% 90%), hsl(${(hue + 38) % 360} 68% 82%))`
})
</script>
