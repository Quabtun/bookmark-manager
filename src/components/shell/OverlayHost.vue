<template>
  <!-- 全项目唯一一处上层浮层出口（其余 teleport 均由各存量面板自持） -->
  <teleport to="body">
    <template v-for="(item, index) in stack" :key="item.id">
      <!-- ① 自托管浮层：组件自带 teleport + 遮罩，直接挂载不加壳 -->
      <component
        v-if="isSelfHosted(item.name)"
        :is="resolve(item.name)"
        v-bind="bindProps(item)"
        v-on="bindHandlers(item)"
      />

      <!-- ② 抽屉式（右滑面板，无遮罩） -->
      <div
        v-else-if="overlayType(item.name) === 'drawer'"
        class="fixed inset-0 flex justify-end pointer-events-none"
        :style="{ zIndex: 400 + index * 10 }"
      >
        <div class="pointer-events-auto h-full animate-pop">
          <component :is="resolve(item.name)" v-bind="bindProps(item)" v-on="bindHandlers(item)" />
        </div>
      </div>

      <!-- ③ 受管模态：OverlayHost 提供遮罩 + 层级 -->
      <div
        v-else
        class="fixed inset-0 flex items-center justify-center p-4"
        :style="{ zIndex: 400 + index * 10 }"
      >
        <div class="absolute inset-0 bg-[var(--scrim)] backdrop-blur-sm" @click="onBackdrop(item)" />
        <div class="relative flex justify-center max-w-full animate-pop">
          <component :is="resolve(item.name)" v-bind="bindProps(item)" v-on="bindHandlers(item)" />
        </div>
      </div>
    </template>
  </teleport>
</template>

<script setup>
import { computed, onMounted, onUnmounted } from 'vue'
import { useOverlay } from '../../composables/useOverlay.js'
import { hasOverlay, isSelfHosted, overlayType, resolve, usesVModel } from '../../composables/overlayRegistry.js'

const overlay = useOverlay()
const stack = computed(() => overlay.stack.value.filter((item) => hasOverlay(item.name)))

/**
 * 拆出「普通 props」与「回调 props」：
 * - 以 onXxx 命名且为函数的 prop 视为回调，转成事件监听并在触发后关闭浮层
 * - 其余作为普通 props 透传
 * @param {{name:string, props:Record<string,any>}} item
 */
function bindProps(item) {
  const out = {}
  if (usesVModel(item.name)) out.modelValue = true
  const source = item.props || {}
  for (const [key, value] of Object.entries(source)) {
    if (typeof value === 'function' && /^on[A-Z]/.test(key)) continue
    out[key] = value
  }
  return out
}

/**
 * 构造 v-on 对象。key 用事件名（camelCase），Vue 会转成 onXxx 监听。
 * @param {{id:number, props:Record<string,any>}} item
 */
function bindHandlers(item) {
  /** @type {Record<string, Function>} */
  const handlers = {}
  if (usesVModel(item.name)) {
    handlers['update:modelValue'] = (v) => {
      if (v === false) overlay.close(item.id)
    }
  }
  const source = item.props || {}
  for (const [key, value] of Object.entries(source)) {
    if (typeof value !== 'function' || !/^on[A-Z]/.test(key)) continue
    const event = key.charAt(2).toLowerCase() + key.slice(3)
    handlers[event] = (payload) => {
      const result = value(payload)
      // 回调返回 false 表示「不要关闭」（例如校验未通过）
      if (result !== false) overlay.close(item.id)
    }
  }
  handlers.cancel = handlers.cancel || (() => overlay.close(item.id))
  return handlers
}

function onBackdrop(item) {
  if (item.closable === false) return
  overlay.close(item.id)
}

/**
 * ESC 统一处理：capture 阶段拦截，仅关闭栈顶。
 * 这样 HomeView 里那一长串 `if (editVisible || qrDialog.visible || ...) return` 可以整体删除。
 * @param {KeyboardEvent} e
 */
function onEsc(e) {
  if (e.key !== 'Escape') return
  if (stack.value.length === 0) return
  e.preventDefault()
  e.stopPropagation()
  overlay.closeTop()
}

onMounted(() => {
  window.addEventListener('keydown', onEsc, true)
})
onUnmounted(() => {
  window.removeEventListener('keydown', onEsc, true)
})
</script>
