<template>
  <div
    class="w-1.5 flex-shrink-0 cursor-col-resize bg-transparent hover:bg-accent/30 transition-colors relative z-10"
    title="拖动调整左右窗宽度（25% ~ 75%）"
    @mousedown.prevent="startDrag"
  >
    <div class="absolute inset-y-0 left-1/2 -translate-x-1/2 w-px bg-[var(--stroke-strong)]"></div>
  </div>
</template>

<script setup>
const props = defineProps({
  /** 0..1，左侧分栏占容器的比例 */
  modelValue: { type: Number, default: 0.5 }
})
const emit = defineEmits(['update:modelValue', 'drag-start', 'drag-end'])

/** 与 viewState.setLeftPaneWidth 的 clamp 保持一致 */
const MIN_RATIO = 0.25
const MAX_RATIO = 0.75

let dragging = false
let startX = 0
let startRatio = 0
let container = null

function startDrag(e) {
  dragging = true
  startX = e.clientX
  startRatio = props.modelValue
  container = e.currentTarget?.parentElement
  document.addEventListener('mousemove', onDrag)
  document.addEventListener('mouseup', stopDrag)
  document.body.style.cursor = 'col-resize'
  document.body.style.userSelect = 'none'
  emit('drag-start')
}

function onDrag(e) {
  if (!dragging) return
  const rect = container?.getBoundingClientRect()
  if (!rect || rect.width <= 0) return
  const deltaRatio = (e.clientX - startX) / rect.width
  const next = Math.max(MIN_RATIO, Math.min(MAX_RATIO, startRatio + deltaRatio))
  emit('update:modelValue', next)
}

function stopDrag() {
  if (!dragging) return
  dragging = false
  document.removeEventListener('mousemove', onDrag)
  document.removeEventListener('mouseup', stopDrag)
  document.body.style.cursor = ''
  document.body.style.userSelect = ''
  emit('drag-end')
}
</script>
