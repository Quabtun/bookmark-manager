<template>
  <div class="h-screen flex flex-col bg-theme text-[var(--text-primary)]">
    <TopNavBar class="shrink-0" />

    <!-- 校验 / 预览进度卡（右下角浮动，可折叠） -->
    <div v-for="(progress, index) in activeBatchProgresses" :key="progress.kind">
      <div
        v-if="!progressCollapsed"
        class="fixed right-5 z-50 w-72 glass rounded-xl px-4 py-3"
        :style="{ bottom: (80 + index * 82) + 'px' }"
      >
        <div class="flex items-center gap-2 mb-2">
          <span class="text-base leading-none">{{ progress.kind === 'validate' ? '🩺' : '🖼️' }}</span>
          <span class="text-xs font-medium flex-1">{{ progress.kind === 'validate' ? '校验书签' : '加载预览' }}</span>
          <span class="text-[11px] text-[var(--text-tertiary)] tabular-nums">{{ progress.done }}/{{ progress.total }}</span>
          <button class="icon-button" style="width: 20px; height: 20px;" title="折叠" @click="progressCollapsed = true">⌃</button>
        </div>
        <div class="flex items-center gap-2">
          <div class="flex-1 h-2 rounded-full bg-[var(--surface-hover)] overflow-hidden">
            <div class="h-full rounded-full transition-all duration-300 bg-[var(--accent-500)]" :style="{ width: progressPercent(progress) + '%' }"></div>
          </div>
          <span class="text-[11px] font-medium text-[var(--text-secondary)] tabular-nums w-8 text-right">
            {{ progressPercent(progress) }}%
          </span>
        </div>
      </div>
    </div>

    <!-- 路由出口 -->
    <div class="flex-1 min-h-0">
      <router-view />
    </div>

    <!-- 全局通知 -->
    <div class="fixed bottom-5 left-1/2 -translate-x-1/2 z-50 flex w-[min(92vw,420px)] flex-col gap-2 md:left-auto md:right-5 md:translate-x-0 md:w-auto pointer-events-none">
      <transition-group name="toast">
        <div
          v-for="t in toasts"
          :key="t.id"
          class="glass rounded-xl px-4 py-2.5 text-xs flex items-center gap-2 w-full md:min-w-[200px] md:w-auto pointer-events-auto"
        >
          <span class="leading-none">{{ toastIcon(t.type) }}</span>
          <span>{{ t.msg }}</span>
        </div>
      </transition-group>
    </div>

    <!-- 浮层统一出口 -->
    <OverlayHost />
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref } from 'vue'
import TopNavBar from './components/shell/TopNavBar.vue'
import OverlayHost from './components/shell/OverlayHost.vue'
import { useSettingsStore } from './stores/settings.js'
import { useUiStore } from './stores/ui.js'

const settings = useSettingsStore()
const ui = useUiStore()
const toasts = ref([])
let toastId = 0
const progressCollapsed = ref(false)

const activeBatchProgresses = computed(() => Object.values(ui.batchProgress).filter((progress) => progress.active))

/**
 * 进度百分比。
 * @param {{done:number,total:number}} progress
 * @returns {number}
 */
function progressPercent(progress) {
  if (!progress.total) return 0
  return Math.round((progress.done / progress.total) * 100)
}

/**
 * 全局 toast。
 * @param {string} msg
 * @param {'info'|'success'|'error'|'warn'} [type]
 */
function toast(msg, type = 'info') {
  const id = ++toastId
  toasts.value.push({ id, msg, type })
  setTimeout(() => {
    toasts.value = toasts.value.filter((t) => t.id !== id)
  }, 2800)
}
// 在 Vue 挂载前就暴露 toast，防竞态
window.$toast = toast

/**
 * toast 图标。
 * @param {string} type
 * @returns {string}
 */
function toastIcon(type) {
  return { info: 'ℹ️', success: '✅', error: '❌', warn: '⚠️' }[type] || 'ℹ️'
}

let offs = []
onMounted(async () => {
  await settings.load()
  offs.push(
    window.api.on('bm:favicon-updated', ({ id, favicon }) => {
      // 触发 store 中对应书签 favicon 更新
      window.dispatchEvent(new CustomEvent('favicon-updated', { detail: { id, favicon } }))
    })
  )
  offs.push(window.api.on('validate:progress', (p) => ui.updateBatchProgress('validate', p)))
  offs.push(window.api.on('preview:progress', (p) => ui.updateBatchProgress('preview', p)))
})
onUnmounted(() => offs.forEach((f) => f && f()))
</script>

<style>
.toast-enter-active,
.toast-leave-active {
  transition: all 0.3s ease;
}
.toast-enter-from {
  opacity: 0;
  transform: translateX(20px);
}
.toast-leave-to {
  opacity: 0;
  transform: translateX(20px);
}
</style>
