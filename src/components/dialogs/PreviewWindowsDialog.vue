<template>
  <div class="w-[520px] max-w-[92vw] glass rounded-lg shadow-glass p-5">
    <div class="flex items-center justify-between mb-4">
      <h3 class="text-sm font-semibold">预览窗口</h3>
      <span class="text-xs text-[var(--text-tertiary)]">{{ windows.length }} 个已打开</span>
    </div>

    <div class="max-h-72 overflow-y-auto space-y-1.5 mb-4">
      <div
        v-for="w in windows"
        :key="w.id"
        class="flex items-center gap-2 px-3 py-2 rounded-[var(--radius-control)] win-section"
      >
        <span
          class="w-1.5 h-1.5 rounded-full shrink-0"
          :class="w.isFocused ? 'bg-[var(--accent-500)]' : 'bg-[var(--text-tertiary)]'"
          :title="w.isFocused ? '当前聚焦' : '未聚焦'"
        ></span>
        <div class="flex-1 min-w-0">
          <div class="text-sm truncate">{{ w.title || '无标题' }}</div>
          <div class="text-xs text-[var(--text-tertiary)] truncate" :title="w.url">{{ w.url }}</div>
        </div>
        <button class="text-xs text-[var(--text-secondary)] hover:text-[var(--accent-500)] transition shrink-0" @click="focusOne(w.id)">
          聚焦
        </button>
        <button class="text-xs menu-item-danger transition shrink-0" @click="closeOne(w.id)">关闭</button>
      </div>
      <div v-if="windows.length === 0" class="text-center py-8 text-xs text-[var(--text-tertiary)]">
        当前没有打开的预览窗口
      </div>
    </div>

    <div class="flex justify-between">
      <button
        class="btn-ghost text-xs"
        :disabled="windows.length === 0"
        :class="{ 'opacity-40 pointer-events-none': windows.length === 0 }"
        @click="closeAll"
      >
        全部关闭
      </button>
      <div class="flex gap-2">
        <button class="btn-ghost text-xs" @click="refresh">刷新</button>
        <button class="btn-ghost text-xs" @click="emit('cancel')">关闭</button>
      </div>
    </div>
  </div>
</template>

<script setup>
/**
 * 预览窗口管理（补 previewWindow:list / focus / close / closeAll 的入口）。
 *
 * 这四个通道后端一直有实现，但前端只接了 previewWindow:create ——
 * 结果就是窗口能开、却没有任何地方能关/聚焦/查看。
 * Tauri 阶段一的多窗口是空壳，此时列表为空，界面会显示空态而非报错。
 */
import { onMounted, ref } from 'vue'

const emit = defineEmits(['cancel'])

const windows = ref([])

async function refresh() {
  try {
    const list = await window.api.invoke('previewWindow:list')
    windows.value = Array.isArray(list) ? list : []
  } catch {
    windows.value = []
  }
}

async function focusOne(id) {
  await window.api.invoke('previewWindow:focus', id)
  await refresh()
}

async function closeOne(id) {
  await window.api.invoke('previewWindow:close', id)
  await refresh()
}

async function closeAll() {
  await window.api.invoke('previewWindow:closeAll')
  await refresh()
}

onMounted(refresh)
</script>
