<template>
  <div class="grid h-full min-h-0" :style="gridStyle">
    <div class="min-w-0 min-h-0">
      <slot name="left" />
    </div>
    <PaneSplitter :model-value="ratio" @update:model-value="onResize" />
    <div class="min-w-0 min-h-0">
      <slot name="right" />
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import PaneSplitter from '../PaneSplitter.vue'
import { useViewStateStore } from '../../stores/viewState.js'

const viewState = useViewStateStore()

/** 左窗占比（0.25 ~ 0.75，由 setLeftPaneWidth 钳制） */
const ratio = computed(() => viewState.organizer.leftPaneWidth)

/**
 * 三列布局：左窗（按比例）+ 6px 分隔条 + 右窗（剩余空间）。
 * 用 CSS 变量驱动，便于专注模式等场景通过覆盖 `--pane-left` 调整。
 */
const gridStyle = computed(() => ({
  '--pane-left': ratio.value,
  gridTemplateColumns: 'calc(var(--pane-left) * 100%) 6px minmax(0, 1fr)'
}))

/**
 * 分隔条拖拽回调；钳制由 store 负责。
 * @param {number} next
 */
function onResize(next) {
  viewState.setLeftPaneWidth(next)
}
</script>
