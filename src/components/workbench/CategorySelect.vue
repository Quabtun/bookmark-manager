<template>
  <div ref="root" class="wb-select-tree">
    <button ref="triggerEl" class="wb-field-btn" :title="currentLabel" @click="toggle">
      <span class="wb-field-btn__dot" :style="{ background: current?.color || '#94a3b8' }"></span>
      <span class="flex-1 truncate">{{ currentLabel }}</span>
      <FluentIcon name="chevronRight" :size="12" class="wb-select-tree__chevron" :data-open="open" />
    </button>

    <Teleport to="body">
      <Transition name="wb-pop">
        <div
          v-if="open"
          ref="panelEl"
          class="wb-popover wb-select-tree__panel wb-select-tree__panel--fixed"
          :style="panelStyle"
        >
          <button class="wb-select-tree__item" :data-active="!modelValue" @click="choose('')">
            <span class="wb-field-btn__dot" style="background: #cbd5e1"></span>
            <span>未分类</span>
          </button>
          <button
            v-for="item in flat"
            :key="item.id"
            class="wb-select-tree__item"
            :data-active="modelValue === item.id"
            :style="{ paddingLeft: 12 + item.depth * 14 + 'px' }"
            @click="choose(item.id)"
          >
            <span class="wb-field-btn__dot" :style="{ background: item.color || '#94a3b8' }"></span>
            <span class="truncate">{{ item.name }}</span>
            <FluentIcon v-if="modelValue === item.id" name="check" :size="12" class="ml-auto" />
          </button>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import FluentIcon from '../shell/FluentIcon.vue'
import { useCategoriesStore } from '../../stores/categories.js'
import { bindPanelReposition, computeFixedPanelStyle } from '../../utils/fixedPanel.js'

const props = defineProps({
  modelValue: { type: String, default: '' },
  placeholder: { type: String, default: '选择分类' }
})
const emit = defineEmits(['update:modelValue'])

const cats = useCategoriesStore()
const root = ref(null)
const triggerEl = ref(null)
const panelEl = ref(null)
const open = ref(false)
const panelStyle = ref({})

const flat = computed(() => {
  const out = []
  const walk = (nodes, depth) => {
    for (const node of nodes) {
      out.push({ ...node, depth })
      if (node.children?.length) walk(node.children, depth + 1)
    }
  }
  walk(cats.tree, 0)
  return out
})

const current = computed(() => (props.modelValue ? cats.byId[props.modelValue] : null))
const currentLabel = computed(() => current.value?.name || props.placeholder)

function choose(id) {
  emit('update:modelValue', id)
  open.value = false
}

/** 固定定位到触发器下方；空间不足时向上翻，避免被弹窗滚动容器裁切 */
function updatePosition() {
  const rect = triggerEl.value?.getBoundingClientRect?.()
  if (!rect) return
  const height = Math.min(260, (flat.value.length + 1) * 30 + 10)
  panelStyle.value = computeFixedPanelStyle(rect, height, window.innerHeight)
}

function toggle() {
  if (open.value) {
    open.value = false
    return
  }
  open.value = true
  // 展开前先同步算一次，消除首帧默认位置跳闪
  updatePosition()
  nextTick(updatePosition)
}

let unbindReposition = null
watch(open, (isOpen) => {
  unbindReposition?.()
  unbindReposition = null
  if (!isOpen) return
  updatePosition()
  unbindReposition = bindPanelReposition(updatePosition)
})

function onDocClick(event) {
  if (root.value?.contains(event.target)) return
  if (panelEl.value?.contains(event.target)) return
  open.value = false
}
onMounted(() => document.addEventListener('mousedown', onDocClick))
onUnmounted(() => {
  document.removeEventListener('mousedown', onDocClick)
  unbindReposition?.()
})
</script>

<style scoped>
.wb-select-tree__chevron {
  flex: 0 0 auto;
  transition: transform var(--dur-fast) var(--ease-out-expo);
}

.wb-select-tree__chevron[data-open="true"] {
  transform: rotate(90deg);
}

/* Teleport 后的下拉层：高于模态、低于右键菜单 */
.wb-select-tree__panel--fixed {
  position: fixed;
  top: auto;
  right: auto;
  z-index: calc(var(--z-overlay) + 60);
  max-height: 260px;
  overflow-y: auto;
}
</style>
