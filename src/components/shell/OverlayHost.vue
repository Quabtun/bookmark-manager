<template>
  <!-- 全项目唯一一处上层浮层出口（其余 teleport 均由各存量面板自持） -->
  <teleport to="body">
    <template v-for="(item, index) in stack" :key="item.id">
      <!-- ① 自托管浮层：组件自带 teleport + 遮罩，先置 modelValue=false 播放退场 -->
      <component
        v-if="isSelfHosted(item.name)"
        :is="resolve(item.name)"
        v-bind="bindProps(item)"
        v-on="bindHandlers(item)"
      />

      <!-- ② 抽屉式（右滑面板，无遮罩） -->
      <Transition v-else-if="overlayType(item.name) === 'drawer'" name="wb-drawer-right" appear>
        <div
          v-show="!isClosing(item.id)"
          class="fixed inset-0 flex justify-end pointer-events-none"
          :style="{ zIndex: `calc(var(--z-overlay) + ${index * 10})` }"
        >
          <div
            class="wb-drawer-panel pointer-events-auto h-full"
            :style="{ pointerEvents: isClosing(item.id) ? 'none' : 'auto' }"
          >
            <component :is="resolve(item.name)" v-bind="bindProps(item)" v-on="bindHandlers(item)" />
          </div>
        </div>
      </Transition>

      <!-- ③ 受管模态：OverlayHost 提供遮罩 + 层级，遮罩淡入、对话框缩放上浮 -->
      <Transition v-else name="wb-modal" appear>
        <div
          v-show="!isClosing(item.id)"
          class="fixed inset-0 flex items-center justify-center p-4"
          :class="{ 'pointer-events-none': isClosing(item.id) }"
          :style="{ zIndex: `calc(var(--z-overlay) + ${index * 10})` }"
        >
          <div class="absolute inset-0 bg-[var(--scrim)] backdrop-blur-sm" @click="onBackdrop(item)" />
          <div class="wb-modal__dialog relative flex w-full max-w-full justify-center">
            <component :is="resolve(item.name)" v-bind="bindProps(item)" v-on="bindHandlers(item)" />
          </div>
        </div>
      </Transition>
    </template>
  </teleport>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useOverlay } from '../../composables/useOverlay.js'
import { hasOverlay, isSelfHosted, overlayType, resolve, usesVModel } from '../../composables/overlayRegistry.js'
import { contextMenuState } from '../../composables/useAppContextMenu.js'
import { canStartClose, clearClosing, markClosing, notifyCancelOnce } from '../../utils/overlayClose.js'

const overlay = useOverlay()
const stack = computed(() => overlay.stack.value.filter((item) => hasOverlay(item.name)))

/** 正在播放退场动画的浮层 id：渲染层据此延后移除，避免「瞬移消失」 */
const closingIds = ref(new Set())
/** 已通知过 onCancel 的浮层 id：同一次关闭只回调一次 */
const cancelNotified = new Set()
/** 退场定时器：卸载时统一清理 */
const closeTimers = new Set()

function isClosing(id) {
  return closingIds.value.has(id)
}

/**
 * 统一关闭流程：先标记 closing 播放 200–260ms 退场，再真正从栈内移除。
 * 自托管面板通过 modelValue=false 触发其内部过渡；受管模态由外层 Transition 接管。
 * 关闭来源（update:modelValue / 遮罩 / Esc）都只走这里，`onCancel` 只触发一次。
 */
function requestClose(item, { notifyCancel = true } = {}) {
  if (!canStartClose(item, closingIds.value)) return
  closingIds.value = markClosing(closingIds.value, item.id)
  if (notifyCancel) notifyCancelOnce(item, cancelNotified)
  const timer = setTimeout(() => {
    closeTimers.delete(timer)
    overlay.close(item.id)
    closingIds.value = clearClosing(closingIds.value, item.id)
    cancelNotified.delete(item.id)
  }, 260)
  closeTimers.add(timer)
}

/**
 * 拆出「普通 props」与「回调 props」：
 * - 以 onXxx 命名且为函数的 prop 视为回调，转成事件监听并在触发后关闭浮层
 * - 其余作为普通 props 透传
 * @param {{name:string, props:Record<string,any>}} item
 */
function bindProps(item) {
  const out = {}
  if (usesVModel(item.name)) out.modelValue = !isClosing(item.id)
  const source = item.props || {}
  for (const [key, value] of Object.entries(source)) {
    if (typeof value === 'function' && /^on[A-Z]/.test(key)) continue
    out[key] = value
  }
  return out
}

/**
 * 构造 v-on 对象。key 用事件名（camelCase），Vue 会转成 onXxx 监听。
 * @param {{id:number, name:string, props:Record<string,any>}} item
 */
function bindHandlers(item) {
  /** @type {Record<string, Function>} */
  const handlers = {}
  if (usesVModel(item.name)) {
    handlers['update:modelValue'] = (v) => {
      if (isClosing(item.id)) return
      if (v === false) requestClose(item)
    }
  }
  const source = item.props || {}
  for (const [key, value] of Object.entries(source)) {
    if (typeof value !== 'function' || !/^on[A-Z]/.test(key)) continue
    // onCancel 统一由 requestClose 通知一次，避免事件与关闭流程各调一次
    if (key === 'onCancel') continue
    const event = key.charAt(2).toLowerCase() + key.slice(3)
    handlers[event] = (payload) => {
      // 260ms 退场期间拒绝二次点击，杜绝重复触发「永久删除」等回调
      if (isClosing(item.id)) return
      const result = value(payload)
      // 回调返回 false 表示「不要关闭」（例如校验未通过）
      if (result !== false) requestClose(item, { notifyCancel: false })
    }
  }
  handlers.cancel = () => {
    if (isClosing(item.id)) return
    requestClose(item)
  }
  return handlers
}

function onBackdrop(item) {
  if (item.closable === false) return
  requestClose(item)
}

/**
 * ESC 统一处理：**冒泡阶段**监听，后挂弹窗 / 右键菜单可先行消费；
 * 仅关闭最顶层且不处于退场中的活跃浮层。
 * @param {KeyboardEvent} e
 */
function onEsc(e) {
  if (e.key !== 'Escape' || e.defaultPrevented) return
  // 右键菜单打开时由 ContextMenu 自行处理，绝不能穿透关闭下层弹窗
  if (contextMenuState.open) return
  let active = null
  for (let i = stack.value.length - 1; i >= 0; i -= 1) {
    if (!isClosing(stack.value[i].id)) {
      active = stack.value[i]
      break
    }
  }
  if (!active || active.closable === false) return
  e.preventDefault()
  e.stopPropagation()
  requestClose(active)
}

onMounted(() => {
  window.addEventListener('keydown', onEsc, false)
})
onUnmounted(() => {
  window.removeEventListener('keydown', onEsc, false)
  for (const timer of closeTimers) clearTimeout(timer)
  closeTimers.clear()
  cancelNotified.clear()
})
</script>
